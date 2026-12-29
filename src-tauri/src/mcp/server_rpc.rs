//! JSON-RPC 2.0 and MCP Streamable HTTP method dispatcher for the per-server
//! Read-Only Diagnostics MCP Server.
//!
//! Pure protocol layer with zero TCP assumptions so every tool, resource, error
//! code, and security guard can be unit-tested deterministically.

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::domain::{AppError, AppResult};

use super::server_model::ServerMcpCapabilities;

pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";

pub const RESOURCE_SERVER_INFO: &str = "runory://server/info";
pub const RESOURCE_SERVER_METRICS: &str = "runory://server/metrics";

#[derive(Clone, Debug)]
pub(crate) struct McpToolFailure {
    pub code: &'static str,
    pub message: String,
}

impl McpToolFailure {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<AppError> for McpToolFailure {
    fn from(error: AppError) -> Self {
        Self {
            code: error.code(),
            message: error.to_string(),
        }
    }
}

#[async_trait]
pub(crate) trait ServerMcpBackend: Send + Sync {
    async fn capabilities(&self, profile_id: Uuid) -> ServerMcpCapabilities {
        let _ = profile_id;
        ServerMcpCapabilities::default()
    }
    async fn server_info(&self, profile_id: Uuid) -> Result<Value, McpToolFailure>;
    async fn server_metrics(&self, profile_id: Uuid) -> Result<Value, McpToolFailure>;
    async fn exec_readonly(
        &self,
        profile_id: Uuid,
        session_scope: Uuid,
        command: &str,
        timeout_secs: Option<u64>,
    ) -> Result<Value, McpToolFailure>;
    async fn read_file(
        &self,
        profile_id: Uuid,
        session_scope: Uuid,
        path: &str,
        start_line: Option<usize>,
        line_count: Option<usize>,
    ) -> Result<Value, McpToolFailure>;
    async fn list_directory(&self, profile_id: Uuid, path: &str) -> Result<Value, McpToolFailure>;
    async fn inspect_artifact(
        &self,
        profile_id: Uuid,
        artifact_id: Uuid,
        action: &str,
        query: Option<&str>,
        offset: Option<usize>,
        max_bytes: Option<usize>,
    ) -> Result<Value, McpToolFailure>;
}

#[derive(Debug)]
pub(crate) enum RpcDispatchOutcome {
    /// Standard JSON-RPC 2.0 response payload to return as `application/json`.
    Response {
        body: Value,
        /// Set on `initialize` so the HTTP layer can attach `Mcp-Session-Id`.
        is_initialize: bool,
    },
    /// Valid JSON-RPC notification (no `id`): HTTP layer returns `202 Accepted`.
    NotificationAccepted,
}

#[derive(Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

pub(crate) async fn handle_json_rpc_payload(
    backend: &dyn ServerMcpBackend,
    profile_id: Uuid,
    session_scope: Uuid,
    raw_body: &[u8],
) -> RpcDispatchOutcome {
    let request: JsonRpcRequest = match serde_json::from_slice(raw_body) {
        Ok(req) => req,
        Err(_) => {
            return RpcDispatchOutcome::Response {
                body: jsonrpc_error(Value::Null, -32700, "Parse error"),
                is_initialize: false,
            };
        }
    };

    if request.jsonrpc != "2.0" {
        return RpcDispatchOutcome::Response {
            body: jsonrpc_error(
                request.id.unwrap_or(Value::Null),
                -32600,
                "Invalid Request: jsonrpc must be '2.0'",
            ),
            is_initialize: false,
        };
    }

    // Notifications carry no `id` and expect HTTP 202 Accepted with no body.
    let Some(id) = request.id else {
        return RpcDispatchOutcome::NotificationAccepted;
    };

    match request.method.as_str() {
        "initialize" => {
            let requested = request
                .params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                DEFAULT_PROTOCOL_VERSION
            };
            RpcDispatchOutcome::Response {
                body: jsonrpc_result(
                    id,
                    json!({
                        "protocolVersion": negotiated,
                        "capabilities": {
                            "tools": { "listChanged": false },
                            "resources": { "subscribe": false, "listChanged": false }
                        },
                        "serverInfo": {
                            "name": "runory-server-mcp",
                            "version": env!("CARGO_PKG_VERSION")
                        },
                        "instructions": "Read-only diagnostics MCP server for a single connected Runory host. All shell commands are checked with a Fail-Closed POSIX Shell AST classifier; mutating or unknown commands are denied, and all outputs are secret-redacted."
                    }),
                ),
                is_initialize: true,
            }
        }
        "ping" => RpcDispatchOutcome::Response {
            body: jsonrpc_result(id, json!({})),
            is_initialize: false,
        },
        "tools/list" => {
            let caps = backend.capabilities(profile_id).await;
            RpcDispatchOutcome::Response {
                body: jsonrpc_result(id, json!({ "tools": tool_definitions(caps) })),
                is_initialize: false,
            }
        }
        "tools/call" => {
            let response =
                dispatch_tool_call(backend, profile_id, session_scope, id, &request.params).await;
            RpcDispatchOutcome::Response {
                body: response,
                is_initialize: false,
            }
        }
        "resources/list" => {
            let caps = backend.capabilities(profile_id).await;
            RpcDispatchOutcome::Response {
                body: jsonrpc_result(id, json!({ "resources": resource_definitions(caps) })),
                is_initialize: false,
            }
        }
        "resources/templates/list" => RpcDispatchOutcome::Response {
            body: jsonrpc_result(id, json!({ "resourceTemplates": [] })),
            is_initialize: false,
        },
        "resources/read" => {
            let response = dispatch_resource_read(backend, profile_id, id, &request.params).await;
            RpcDispatchOutcome::Response {
                body: response,
                is_initialize: false,
            }
        }
        _ => RpcDispatchOutcome::Response {
            body: jsonrpc_error(id, -32601, "Method not found"),
            is_initialize: false,
        },
    }
}

async fn dispatch_tool_call(
    backend: &dyn ServerMcpBackend,
    profile_id: Uuid,
    session_scope: Uuid,
    id: Value,
    params: &Value,
) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return jsonrpc_error(id, -32602, "Invalid params: missing tool name");
    };
    let arguments = params
        .get("arguments")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let result = match name {
        "server_exec_readonly" => {
            let Some(command) = arguments.get("command").and_then(Value::as_str) else {
                return jsonrpc_error(id, -32602, "Invalid params: missing 'command' string");
            };
            let timeout_secs = arguments.get("timeout_secs").and_then(Value::as_u64);
            backend
                .exec_readonly(profile_id, session_scope, command, timeout_secs)
                .await
        }
        "server_read_file" => {
            let Some(path) = arguments.get("path").and_then(Value::as_str) else {
                return jsonrpc_error(id, -32602, "Invalid params: missing 'path' string");
            };
            let start_line = arguments
                .get("start_line")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok());
            let line_count = arguments
                .get("line_count")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok());
            backend
                .read_file(profile_id, session_scope, path, start_line, line_count)
                .await
        }
        "server_list_directory" => {
            let Some(path) = arguments.get("path").and_then(Value::as_str) else {
                return jsonrpc_error(id, -32602, "Invalid params: missing 'path' string");
            };
            backend.list_directory(profile_id, path).await
        }
        "server_inspect_artifact" => {
            let Some(artifact_raw) = arguments.get("artifact_id").and_then(Value::as_str) else {
                return jsonrpc_error(id, -32602, "Invalid params: missing 'artifact_id'");
            };
            let Ok(artifact_id) = Uuid::parse_str(artifact_raw) else {
                return jsonrpc_error(id, -32602, "Invalid params: 'artifact_id' must be a UUID");
            };
            let Some(action) = arguments.get("action").and_then(Value::as_str) else {
                return jsonrpc_error(id, -32602, "Invalid params: missing 'action'");
            };
            let query = arguments.get("query").and_then(Value::as_str);
            let offset = arguments
                .get("offset")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok());
            let max_bytes = arguments
                .get("max_bytes")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok());
            backend
                .inspect_artifact(profile_id, artifact_id, action, query, offset, max_bytes)
                .await
        }
        _ => {
            return jsonrpc_error(id, -32601, "Unknown tool");
        }
    };

    match result {
        Ok(payload) => {
            let pretty = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into());
            jsonrpc_result(
                id,
                json!({
                    "content": [{ "type": "text", "text": pretty }],
                    "structuredContent": payload,
                    "isError": false
                }),
            )
        }
        Err(failure) => {
            let error_payload = json!({
                "errorCode": failure.code,
                "message": failure.message
            });
            let text =
                serde_json::to_string_pretty(&error_payload).unwrap_or_else(|_| failure.message);
            jsonrpc_result(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": true
                }),
            )
        }
    }
}

async fn dispatch_resource_read(
    backend: &dyn ServerMcpBackend,
    profile_id: Uuid,
    id: Value,
    params: &Value,
) -> Value {
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return jsonrpc_error(id, -32602, "Invalid params: missing 'uri'");
    };

    let result = match uri {
        RESOURCE_SERVER_INFO => backend.server_info(profile_id).await,
        RESOURCE_SERVER_METRICS => backend.server_metrics(profile_id).await,
        _ => return jsonrpc_error(id, -32602, "Unknown resource URI"),
    };

    match result {
        Ok(payload) => {
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into());
            jsonrpc_result(
                id,
                json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": text
                    }]
                }),
            )
        }
        Err(failure) => jsonrpc_error(
            id,
            -32000,
            &format!("{}: {}", failure.code, failure.message),
        ),
    }
}

fn tool_definitions(caps: ServerMcpCapabilities) -> Value {
    let read_only_annotations = json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    });
    let mut tools = Vec::new();
    if caps.exec_readonly {
        tools.push(json!({
            "name": "server_exec_readonly",
            "description": "Execute a non-interactive, provably read-only shell command on this connected server via an isolated SSH ExecChannel. Commands are validated with a Fail-Closed POSIX Shell AST classifier; any mutating, unknown, or interactive sudo command is rejected. Outputs are secret-redacted and oversized outputs are offloaded to a session artifact inspectable via server_inspect_artifact.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "Read-only POSIX shell command (e.g. 'ps aux', 'ss -tulnp', 'journalctl -u nginx -n 100 --no-pager', 'docker ps', 'df -h')."
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": caps.max_exec_timeout_secs,
                        "description": format!("Optional command timeout in seconds (max {}).", caps.max_exec_timeout_secs)
                    }
                },
                "required": ["command"],
                "additionalProperties": false
            },
            "annotations": read_only_annotations
        }));
    }
    if caps.read_file {
        tools.push(json!({
            "name": "server_read_file",
            "description": "Read a UTF-8 text file from this connected server via SFTP with optional line slicing. Returns line-numbered content, SHA-256 digest, total line count, and an optional artifact reference for large files. Private keys and shadow password files are blocked and secrets are redacted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Absolute or home-relative remote file path (e.g. '/etc/nginx/nginx.conf', '/var/log/nginx/error.log')."
                    },
                    "start_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional 1-based starting line number."
                    },
                    "line_count": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 400,
                        "description": "Optional maximum lines to return (default 200, max 400)."
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            },
            "annotations": read_only_annotations
        }));
    }
    if caps.list_directory {
        tools.push(json!({
            "name": "server_list_directory",
            "description": "List entries in a remote directory on this connected server via SFTP (read-only, capped at 500 entries).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Remote directory path to list (e.g. '/etc/nginx/conf.d' or '/var/log')."
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            },
            "annotations": read_only_annotations
        }));
    }
    if caps.exec_readonly || caps.read_file {
        tools.push(json!({
            "name": "server_inspect_artifact",
            "description": "Search, read, or tail a large output artifact previously offloaded by server_exec_readonly or server_read_file in this server's local memory without hitting the remote host again.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "artifact_id": {
                        "type": "string",
                        "description": "UUID of the offloaded artifact."
                    },
                    "action": {
                        "type": "string",
                        "enum": ["search", "read", "tail"],
                        "description": "Inspection operation: 'search' (case-insensitive substring match), 'read' (byte slice from offset), or 'tail' (last N bytes)."
                    },
                    "query": {
                        "type": "string",
                        "description": "Search term when action is 'search'."
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Byte offset when action is 'read'."
                    },
                    "max_bytes": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 4096,
                        "description": "Maximum bytes to return for 'read' or 'tail' (max 4096)."
                    }
                },
                "required": ["artifact_id", "action"],
                "additionalProperties": false
            },
            "annotations": read_only_annotations
        }));
    }
    Value::Array(tools)
}

fn resource_definitions(caps: ServerMcpCapabilities) -> Value {
    let mut resources = vec![json!({
        "uri": RESOURCE_SERVER_INFO,
        "name": "Server Profile & Connection Info",
        "description": "Non-secret host identity, OS distribution, environment tag, and live Runory session state.",
        "mimeType": "application/json"
    })];
    if caps.metrics {
        resources.push(json!({
            "uri": RESOURCE_SERVER_METRICS,
            "name": "Server Live Metrics",
            "description": "Live CPU, memory, uptime, network, and disk utilization snapshot for this connected server.",
            "mimeType": "application/json"
        }));
    }
    Value::Array(resources)
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

pub(crate) fn slice_lines_numbered(
    text: &str,
    start_line: Option<usize>,
    line_count: Option<usize>,
) -> String {
    let start = start_line.unwrap_or(1).max(1);
    let count = line_count.unwrap_or(200).clamp(1, 400);
    let mut out = String::new();
    for (idx, line) in text.lines().enumerate().skip(start - 1).take(count) {
        let line_no = idx + 1;
        out.push_str(&format!("{line_no:>6} | {line}\n"));
    }
    out
}

/// Validates that an error message returned from an internal `AppResult` stays
/// concise and code-oriented.
#[allow(dead_code)]
pub(crate) fn map_app_result<T>(result: AppResult<T>) -> Result<T, McpToolFailure> {
    result.map_err(McpToolFailure::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubBackend;

    #[async_trait]
    impl ServerMcpBackend for StubBackend {
        async fn server_info(&self, profile_id: Uuid) -> Result<Value, McpToolFailure> {
            Ok(json!({ "profileId": profile_id, "connected": true }))
        }

        async fn server_metrics(&self, _profile_id: Uuid) -> Result<Value, McpToolFailure> {
            Ok(json!({ "cpuUsagePercent": 12.5 }))
        }

        async fn exec_readonly(
            &self,
            _profile_id: Uuid,
            _session_scope: Uuid,
            command: &str,
            _timeout_secs: Option<u64>,
        ) -> Result<Value, McpToolFailure> {
            if command.contains("rm ") {
                return Err(McpToolFailure::new(
                    "MCP_READONLY_COMMAND_DENIED",
                    "Write command denied",
                ));
            }
            Ok(json!({ "exitCode": 0, "stdout": "ok\n" }))
        }

        async fn read_file(
            &self,
            _profile_id: Uuid,
            _session_scope: Uuid,
            path: &str,
            _start_line: Option<usize>,
            _line_count: Option<usize>,
        ) -> Result<Value, McpToolFailure> {
            Ok(json!({ "path": path, "content": "1 | hello\n" }))
        }

        async fn list_directory(
            &self,
            _profile_id: Uuid,
            path: &str,
        ) -> Result<Value, McpToolFailure> {
            Ok(json!({ "path": path, "entries": [] }))
        }

        async fn inspect_artifact(
            &self,
            _profile_id: Uuid,
            artifact_id: Uuid,
            action: &str,
            _query: Option<&str>,
            _offset: Option<usize>,
            _max_bytes: Option<usize>,
        ) -> Result<Value, McpToolFailure> {
            Ok(json!({ "artifactId": artifact_id, "action": action }))
        }
    }

    #[tokio::test]
    async fn handles_initialize_tools_list_and_readonly_call() {
        let backend = StubBackend;
        let profile_id = Uuid::new_v4();
        let scope = Uuid::new_v4();

        let init = handle_json_rpc_payload(
            &backend,
            profile_id,
            scope,
            br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        )
        .await;
        match init {
            RpcDispatchOutcome::Response {
                body,
                is_initialize,
            } => {
                assert!(is_initialize);
                assert_eq!(body["result"]["protocolVersion"], "2025-03-26");
                assert_eq!(body["result"]["serverInfo"]["name"], "runory-server-mcp");
            }
            _ => panic!("expected response"),
        }

        let notif = handle_json_rpc_payload(
            &backend,
            profile_id,
            scope,
            br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        )
        .await;
        assert!(matches!(notif, RpcDispatchOutcome::NotificationAccepted));

        let tools = handle_json_rpc_payload(
            &backend,
            profile_id,
            scope,
            br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        )
        .await;
        match tools {
            RpcDispatchOutcome::Response { body, .. } => {
                let list = body["result"]["tools"].as_array().expect("tools array");
                assert_eq!(list.len(), 4);
                assert_eq!(list[0]["annotations"]["readOnlyHint"], true);
            }
            _ => panic!("expected response"),
        }

        let denied = handle_json_rpc_payload(
            &backend,
            profile_id,
            scope,
            br#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"server_exec_readonly","arguments":{"command":"rm -rf /tmp/x"}}}"#,
        )
        .await;
        match denied {
            RpcDispatchOutcome::Response { body, .. } => {
                assert_eq!(body["result"]["isError"], true);
                let text = body["result"]["content"][0]["text"].as_str().unwrap_or("");
                assert!(text.contains("MCP_READONLY_COMMAND_DENIED"));
            }
            _ => panic!("expected response"),
        }
    }
}
