//! Loopback-only Streamable HTTP listener for the per-server Read-Only MCP Server.
//!
//! Security invariants:
//! - Binds strictly to `127.0.0.1:<port>`.
//! - Rejects non-loopback `Host` headers (DNS rebinding defense).
//! - Rejects requests carrying an `Origin` header (browser CSRF defense).
//! - Enforces constant-time Bearer token verification per `/mcp/servers/{profile_id}`.
//! - Caps header size, request body size, read timeouts, and concurrent connections.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::time::timeout;
use uuid::Uuid;

use crate::domain::{AppError, AppResult};

use super::server_rpc::{handle_json_rpc_payload, RpcDispatchOutcome, ServerMcpBackend};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 256 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONCURRENT_CONNECTIONS: usize = 64;

#[async_trait::async_trait]
pub(crate) trait ServerMcpHttpAuth: ServerMcpBackend {
    /// Constant-time check that `profile_id` is enabled and `bearer_token` matches.
    async fn verify_bearer(&self, profile_id: Uuid, bearer_token: &str) -> bool;
    /// Registers a newly initialized MCP session id for this server.
    async fn register_session(&self, profile_id: Uuid) -> Uuid;
    /// Resolves an optional `Mcp-Session-Id` header or returns a fresh scoped id.
    async fn resolve_session_scope(&self, profile_id: Uuid, header: Option<&str>) -> Option<Uuid>;
    /// Deletes an MCP session and purges its ephemeral artifacts.
    async fn close_session(&self, profile_id: Uuid, session_id: Uuid);
}

pub(crate) struct HttpListenerHandle {
    pub port: u16,
    shutdown_tx: watch::Sender<bool>,
}

impl HttpListenerHandle {
    pub(crate) fn stop(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for HttpListenerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) async fn start_loopback_listener(
    preferred_port: u16,
    fallback_ephemeral: bool,
    handler: Arc<dyn ServerMcpHttpAuth>,
) -> AppResult<HttpListenerHandle> {
    let listener = match TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], preferred_port))).await
    {
        Ok(listener) => listener,
        Err(_) if fallback_ephemeral => TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .map_err(|_| AppError::McpServerBindFailed)?,
        Err(_) => return Err(AppError::McpServerBindFailed),
    };

    let bound_port = listener
        .local_addr()
        .map_err(|_| AppError::McpServerBindFailed)?
        .port();
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));

    tracing::info!(port = bound_port, "started local server MCP HTTP listener");

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    let Ok((stream, _peer)) = accepted else {
                        continue;
                    };
                    let Ok(permit) = Arc::clone(&semaphore).try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let handler = Arc::clone(&handler);
                    tokio::spawn(async move {
                        let _permit = permit;
                        handle_connection(stream, bound_port, handler).await;
                    });
                }
            }
        }
        tracing::info!(port = bound_port, "stopped local server MCP HTTP listener");
    });

    Ok(HttpListenerHandle {
        port: bound_port,
        shutdown_tx,
    })
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn handle_connection(
    mut stream: TcpStream,
    bound_port: u16,
    handler: Arc<dyn ServerMcpHttpAuth>,
) {
    let request = match timeout(READ_TIMEOUT, read_http_request(&mut stream)).await {
        Ok(Ok(req)) => req,
        Ok(Err(ReadError::PayloadTooLarge)) => {
            let _ = write_response(
                &mut stream,
                413,
                "Payload Too Large",
                &[],
                b"{\"error\":\"PAYLOAD_TOO_LARGE\"}",
            )
            .await;
            return;
        }
        Ok(Err(ReadError::BadRequest)) => {
            let _ = write_response(
                &mut stream,
                400,
                "Bad Request",
                &[],
                b"{\"error\":\"BAD_REQUEST\"}",
            )
            .await;
            return;
        }
        Ok(Err(ReadError::Io)) | Err(_) => return,
    };

    // Defense-in-depth against browser CSRF: reject any request carrying an Origin header.
    if request
        .headers
        .get("origin")
        .is_some_and(|v| !v.trim().is_empty())
    {
        let _ = write_response(
            &mut stream,
            403,
            "Forbidden",
            &[],
            b"{\"error\":\"ORIGIN_NOT_ALLOWED\"}",
        )
        .await;
        return;
    }

    // Defense-in-depth against DNS rebinding: require exact loopback Host header.
    let host_ok = request
        .headers
        .get("host")
        .is_some_and(|host| is_allowed_loopback_host(host, bound_port));
    if !host_ok {
        let _ = write_response(
            &mut stream,
            403,
            "Forbidden",
            &[],
            b"{\"error\":\"HOST_NOT_ALLOWED\"}",
        )
        .await;
        return;
    }

    let Some(profile_id) = parse_server_profile_path(&request.path) else {
        let _ = write_response(
            &mut stream,
            404,
            "Not Found",
            &[],
            b"{\"error\":\"NOT_FOUND\"}",
        )
        .await;
        return;
    };

    // Require per-server Bearer token before inspecting method semantics.
    let bearer = request
        .headers
        .get("authorization")
        .and_then(|value| parse_bearer_header(value));
    let Some(token) = bearer else {
        let _ = write_response(
            &mut stream,
            401,
            "Unauthorized",
            &[("WWW-Authenticate", "Bearer")],
            b"{\"error\":\"UNAUTHORIZED\"}",
        )
        .await;
        return;
    };

    if !handler.verify_bearer(profile_id, token).await {
        let _ = write_response(
            &mut stream,
            401,
            "Unauthorized",
            &[("WWW-Authenticate", "Bearer")],
            b"{\"error\":\"UNAUTHORIZED\"}",
        )
        .await;
        return;
    }

    match request.method.as_str() {
        "GET" => {
            // Streamable HTTP spec allows returning 405 on GET when server-initiated SSE is unused.
            let _ = write_response(
                &mut stream,
                405,
                "Method Not Allowed",
                &[("Allow", "POST, DELETE")],
                b"{\"error\":\"METHOD_NOT_ALLOWED\"}",
            )
            .await;
        }
        "DELETE" => {
            if let Some(session_raw) = request.headers.get("mcp-session-id") {
                if let Ok(session_id) = Uuid::parse_str(session_raw.trim()) {
                    handler.close_session(profile_id, session_id).await;
                }
            }
            let _ = write_response(&mut stream, 204, "No Content", &[], b"").await;
        }
        "POST" => {
            let incoming_session = request.headers.get("mcp-session-id").map(String::as_str);
            let session_scope = match handler
                .resolve_session_scope(profile_id, incoming_session)
                .await
            {
                Some(scope) => scope,
                None => {
                    let _ = write_response(
                        &mut stream,
                        404,
                        "Not Found",
                        &[],
                        b"{\"error\":\"MCP_SESSION_NOT_FOUND\"}",
                    )
                    .await;
                    return;
                }
            };

            match handle_json_rpc_payload(
                handler.as_ref(),
                profile_id,
                session_scope,
                &request.body,
            )
            .await
            {
                RpcDispatchOutcome::NotificationAccepted => {
                    let _ = write_response(&mut stream, 202, "Accepted", &[], b"").await;
                }
                RpcDispatchOutcome::Response {
                    body,
                    is_initialize,
                } => {
                    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
                    if is_initialize {
                        let issued = handler.register_session(profile_id).await.to_string();
                        let _ = write_response(
                            &mut stream,
                            200,
                            "OK",
                            &[("Mcp-Session-Id", issued.as_str())],
                            &bytes,
                        )
                        .await;
                    } else {
                        let _ = write_response(&mut stream, 200, "OK", &[], &bytes).await;
                    }
                }
            }
        }
        _ => {
            let _ = write_response(
                &mut stream,
                405,
                "Method Not Allowed",
                &[("Allow", "POST, DELETE")],
                b"{\"error\":\"METHOD_NOT_ALLOWED\"}",
            )
            .await;
        }
    }
}

fn is_allowed_loopback_host(raw_host: &str, bound_port: u16) -> bool {
    let host = raw_host.trim().to_ascii_lowercase();
    host == format!("127.0.0.1:{bound_port}")
        || host == format!("localhost:{bound_port}")
        || host == format!("[::1]:{bound_port}")
        || host == "127.0.0.1"
        || host == "localhost"
        || host == "[::1]"
}

fn parse_server_profile_path(raw_path: &str) -> Option<Uuid> {
    let path_without_query = raw_path.split('?').next().unwrap_or(raw_path);
    let trimmed = path_without_query.trim_end_matches('/');
    let id_part = trimmed.strip_prefix("/mcp/servers/")?;
    if id_part.contains('/') {
        return None;
    }
    Uuid::parse_str(id_part).ok()
}

fn parse_bearer_header(value: &str) -> Option<&str> {
    let mut parts = value.split_whitespace();
    let scheme = parts.next()?;
    let token = parts.next()?;
    if parts.next().is_some() || !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    Some(token)
}

enum ReadError {
    BadRequest,
    PayloadTooLarge,
    Io,
}

async fn read_http_request(stream: &mut TcpStream) -> Result<ParsedHttpRequest, ReadError> {
    let mut buf = Vec::with_capacity(4096);
    let mut temp = [0_u8; 4096];

    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err(ReadError::PayloadTooLarge);
        }
        let n = stream.read(&mut temp).await.map_err(|_| ReadError::Io)?;
        if n == 0 {
            return Err(ReadError::Io);
        }
        buf.extend_from_slice(&temp[..n]);
    };

    let header_text = std::str::from_utf8(&buf[..header_end]).map_err(|_| ReadError::BadRequest)?;
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().ok_or(ReadError::BadRequest)?;
    let mut req_parts = request_line.split_whitespace();
    let method = req_parts
        .next()
        .ok_or(ReadError::BadRequest)?
        .to_ascii_uppercase();
    let path = req_parts.next().ok_or(ReadError::BadRequest)?.to_owned();
    let version = req_parts.next().ok_or(ReadError::BadRequest)?;
    if !version.starts_with("HTTP/1.") {
        return Err(ReadError::BadRequest);
    }

    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(ReadError::BadRequest);
        };
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
    }

    let body_start = header_end + 4;
    let mut body_buf = buf[body_start..].to_vec();

    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));

    let body = if is_chunked {
        read_chunked_body(stream, &mut body_buf).await?
    } else if let Some(len_str) = headers.get("content-length") {
        let content_length: usize = len_str.parse().map_err(|_| ReadError::BadRequest)?;
        if content_length > MAX_BODY_BYTES {
            return Err(ReadError::PayloadTooLarge);
        }
        while body_buf.len() < content_length {
            let n = stream.read(&mut temp).await.map_err(|_| ReadError::Io)?;
            if n == 0 {
                return Err(ReadError::BadRequest);
            }
            body_buf.extend_from_slice(&temp[..n]);
            if body_buf.len() > MAX_BODY_BYTES {
                return Err(ReadError::PayloadTooLarge);
            }
        }
        body_buf.truncate(content_length);
        body_buf
    } else {
        Vec::new()
    };

    Ok(ParsedHttpRequest {
        method,
        path,
        headers,
        body,
    })
}

async fn read_chunked_body(
    stream: &mut TcpStream,
    raw: &mut Vec<u8>,
) -> Result<Vec<u8>, ReadError> {
    let mut decoded = Vec::new();
    let mut temp = [0_u8; 4096];

    loop {
        let line_end = loop {
            if let Some(pos) = raw.windows(2).position(|w| w == b"\r\n") {
                break pos;
            }
            if raw.len() > MAX_BODY_BYTES {
                return Err(ReadError::PayloadTooLarge);
            }
            let n = stream.read(&mut temp).await.map_err(|_| ReadError::Io)?;
            if n == 0 {
                return Err(ReadError::BadRequest);
            }
            raw.extend_from_slice(&temp[..n]);
        };

        let size_line = std::str::from_utf8(&raw[..line_end]).map_err(|_| ReadError::BadRequest)?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_size = usize::from_str_radix(size_hex, 16).map_err(|_| ReadError::BadRequest)?;
        raw.drain(..line_end + 2);

        if chunk_size == 0 {
            return Ok(decoded);
        }
        if decoded.len().saturating_add(chunk_size) > MAX_BODY_BYTES {
            return Err(ReadError::PayloadTooLarge);
        }

        while raw.len() < chunk_size + 2 {
            let n = stream.read(&mut temp).await.map_err(|_| ReadError::Io)?;
            if n == 0 {
                return Err(ReadError::BadRequest);
            }
            raw.extend_from_slice(&temp[..n]);
        }
        decoded.extend_from_slice(&raw[..chunk_size]);
        if &raw[chunk_size..chunk_size + 2] != b"\r\n" {
            return Err(ReadError::BadRequest);
        }
        raw.drain(..chunk_size + 2);
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !body.is_empty() {
        head.push_str("Content-Type: application/json; charset=utf-8\r\n");
    }
    for (name, value) in extra_headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::server_rpc::McpToolFailure;
    use serde_json::json;

    struct TestHttpHandler {
        profile_id: Uuid,
        token: String,
    }

    #[async_trait::async_trait]
    impl ServerMcpBackend for TestHttpHandler {
        async fn server_info(&self, profile_id: Uuid) -> Result<serde_json::Value, McpToolFailure> {
            Ok(json!({ "profileId": profile_id, "connected": true }))
        }
        async fn server_metrics(
            &self,
            _profile_id: Uuid,
        ) -> Result<serde_json::Value, McpToolFailure> {
            Ok(json!({ "cpuUsagePercent": 5.0 }))
        }
        async fn exec_readonly(
            &self,
            _profile_id: Uuid,
            _session_scope: Uuid,
            command: &str,
            _timeout_secs: Option<u64>,
        ) -> Result<serde_json::Value, McpToolFailure> {
            Ok(json!({ "command": command, "exitCode": 0 }))
        }
        async fn read_file(
            &self,
            _profile_id: Uuid,
            _session_scope: Uuid,
            path: &str,
            _start_line: Option<usize>,
            _line_count: Option<usize>,
        ) -> Result<serde_json::Value, McpToolFailure> {
            Ok(json!({ "path": path }))
        }
        async fn list_directory(
            &self,
            _profile_id: Uuid,
            path: &str,
        ) -> Result<serde_json::Value, McpToolFailure> {
            Ok(json!({ "path": path }))
        }
        async fn inspect_artifact(
            &self,
            _profile_id: Uuid,
            artifact_id: Uuid,
            action: &str,
            _query: Option<&str>,
            _offset: Option<usize>,
            _max_bytes: Option<usize>,
        ) -> Result<serde_json::Value, McpToolFailure> {
            Ok(json!({ "artifactId": artifact_id, "action": action }))
        }
    }

    #[async_trait::async_trait]
    impl ServerMcpHttpAuth for TestHttpHandler {
        async fn verify_bearer(&self, profile_id: Uuid, bearer_token: &str) -> bool {
            profile_id == self.profile_id && bearer_token == self.token
        }
        async fn register_session(&self, _profile_id: Uuid) -> Uuid {
            Uuid::new_v4()
        }
        async fn resolve_session_scope(
            &self,
            _profile_id: Uuid,
            _header: Option<&str>,
        ) -> Option<Uuid> {
            Some(Uuid::new_v4())
        }
        async fn close_session(&self, _profile_id: Uuid, _session_id: Uuid) {}
    }

    async fn send_raw(port: u16, raw: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        stream.write_all(raw.as_bytes()).await.expect("write");
        let mut out = Vec::new();
        stream.read_to_end(&mut out).await.expect("read");
        String::from_utf8(out).expect("utf8")
    }

    #[tokio::test]
    async fn enforces_host_origin_auth_and_serves_streamable_http() {
        let profile_id = Uuid::new_v4();
        let token = "rnmcp_test_secret_token_1234567890".to_owned();
        let handler = Arc::new(TestHttpHandler {
            profile_id,
            token: token.clone(),
        });
        let listener = start_loopback_listener(0, true, handler)
            .await
            .expect("start listener");
        let port = listener.port;

        // 1. Reject browser Origin header (CSRF defense).
        let origin_resp = send_raw(
            port,
            &format!(
                "POST /mcp/servers/{profile_id} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
        )
        .await;
        assert!(origin_resp.starts_with("HTTP/1.1 403 Forbidden"));

        // 2. Reject non-loopback Host header (DNS rebinding defense).
        let host_resp = send_raw(
            port,
            &format!(
                "POST /mcp/servers/{profile_id} HTTP/1.1\r\nHost: evil.example:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
        )
        .await;
        assert!(host_resp.starts_with("HTTP/1.1 403 Forbidden"));

        // 3. Reject missing/wrong Bearer token.
        let unauth_resp = send_raw(
            port,
            &format!(
                "POST /mcp/servers/{profile_id} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer wrong\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
        )
        .await;
        assert!(unauth_resp.starts_with("HTTP/1.1 401 Unauthorized"));

        // 4. GET returns 405 Method Not Allowed per Streamable HTTP spec.
        let get_resp = send_raw(
            port,
            &format!(
                "GET /mcp/servers/{profile_id} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\r\n"
            ),
        )
        .await;
        assert!(get_resp.starts_with("HTTP/1.1 405 Method Not Allowed"));

        // 5. Valid POST initialize returns 200 OK with Mcp-Session-Id.
        let init_body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#;
        let init_resp = send_raw(
            port,
            &format!(
                "POST /mcp/servers/{profile_id} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{init_body}",
                init_body.len()
            ),
        )
        .await;
        assert!(init_resp.starts_with("HTTP/1.1 200 OK"));
        assert!(init_resp.contains("Mcp-Session-Id:"));
        assert!(init_resp.contains("runory-server-mcp"));

        listener.stop();
    }
}
