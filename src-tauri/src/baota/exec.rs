//! Guarded, background `/webssh` read-only execution adapter for Baota Panel profiles.
//!
//! Security & reliability invariants (`AGENTS.md` §26.3):
//! - Opens an isolated background `/webssh` WebSocket per invocation using the
//!   already-authenticated `CachedBaotaAuth` + TLS pin, never injecting keystrokes
//!   into the user's visible interactive terminal.
//! - Wraps the payload in a Base64-encoded POSIX `sh` script containing a fresh
//!   cryptographically random 128-bit sentinel nonce so PTY command echo can never
//!   masquerade as command output or spoof exit codes.
//! - Always exits the remote background shell upon completion and sends Ctrl-C +
//!   WebSocket Close on timeout or error.

use std::time::{Duration, Instant};

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use getrandom::rand_core::TryRng;
use getrandom::SysRng;
use serde::Serialize;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{COOKIE, ORIGIN, REFERER, USER_AGENT};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, connect_async_tls_with_config, Connector};

use crate::domain::{AppError, AppResult};

use super::auth::CachedBaotaAuth;
use super::session::{build_handshake_message, build_resize_message};
use super::tls::build_rustls_config;
use super::ParsedBaotaUrl;

const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const SHELL_READY_MAX_WAIT: Duration = Duration::from_secs(3);
const SHELL_READY_QUIET_WINDOW: Duration = Duration::from_millis(300);
const MAX_CAPTURE_BYTES: usize = 2 * 1024 * 1024;
const MAX_READ_FILE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct BaotaExecOutput {
    pub exit_code: u32,
    pub output: String,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BaotaDirectoryEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub permissions: String,
    pub modified_at: Option<String>,
}

/// Runs a POSIX `sh` script on a dedicated, isolated Baota `/webssh` WebSocket
/// session and extracts exact output + exit code via one-time random sentinels.
pub(crate) async fn run_baota_webssh_script(
    parsed: &ParsedBaotaUrl,
    auth: &CachedBaotaAuth,
    pinned_fingerprint: Option<&str>,
    script_body: &str,
    exec_timeout: Duration,
) -> AppResult<BaotaExecOutput> {
    let mut request = parsed
        .ws_url
        .as_str()
        .into_client_request()
        .map_err(|_| AppError::InvalidProfile)?;
    let headers = request.headers_mut();
    headers.insert(
        COOKIE,
        HeaderValue::from_str(auth.cookie_header.as_str())
            .map_err(|_| AppError::BaotaAuthExpired)?,
    );
    headers.insert(
        ORIGIN,
        HeaderValue::from_str(&parsed.origin).map_err(|_| AppError::InvalidProfile)?,
    );
    headers.insert(
        REFERER,
        HeaderValue::from_str(parsed.base_url.as_str()).map_err(|_| AppError::InvalidProfile)?,
    );
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        ),
    );

    let ws_stream = if parsed.is_https {
        let tls_config = build_rustls_config(pinned_fingerprint)?;
        let connector = Connector::Rustls(tls_config);
        let (stream, _response) = timeout(
            WS_CONNECT_TIMEOUT,
            connect_async_tls_with_config(request, None, false, Some(connector)),
        )
        .await
        .map_err(|_| AppError::ConnectionTimeout)?
        .map_err(|_| AppError::BaotaAuthExpired)?;
        stream
    } else {
        let (stream, _response) = timeout(WS_CONNECT_TIMEOUT, connect_async(request))
            .await
            .map_err(|_| AppError::ConnectionTimeout)?
            .map_err(|_| AppError::BaotaAuthExpired)?;
        stream
    };

    let (mut ws_sink, mut ws_source) = ws_stream.split();

    let handshake = build_handshake_message(auth.x_http_token.as_str())?;
    ws_sink
        .send(Message::Text(handshake.into()))
        .await
        .map_err(|_| AppError::ConnectionLost)?;

    if let Ok(resize_json) = build_resize_message(240, 48) {
        let _ = ws_sink.send(Message::Text(resize_json.into())).await;
    }

    // Drain initial shell login banner / prompt until a short quiet window elapses.
    let ready_deadline = Instant::now() + SHELL_READY_MAX_WAIT;
    let mut saw_initial_output = false;
    loop {
        let remaining = ready_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let wait_step = if saw_initial_output {
            remaining.min(SHELL_READY_QUIET_WINDOW)
        } else {
            remaining
        };
        match timeout(wait_step, ws_source.next()).await {
            Ok(Some(Ok(Message::Text(_) | Message::Binary(_)))) => {
                saw_initial_output = true;
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => {
                return Err(AppError::BaotaAuthExpired);
            }
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(_))) => return Err(AppError::ConnectionLost),
            Err(_) => break,
        }
    }

    let nonce = generate_sentinel_nonce()?;
    let start_marker = format!("__RN_S_{nonce}__");
    let end_prefix = format!("__RN_E_{nonce}__:");
    let wrapped_script = format!(
        "printf '\\n{start_marker}\\n'\n{script_body}\n__rn_rc=$?\nprintf '\\n{end_prefix}%d\\n' \"$__rn_rc\"\n"
    );
    let encoded = base64::engine::general_purpose::STANDARD.encode(wrapped_script.as_bytes());
    let launch_line =
        format!("stty -echo 2>/dev/null; printf '%s' '{encoded}' | base64 -d | sh; exit\n");

    let started = Instant::now();
    ws_sink
        .send(Message::Text(launch_line.into()))
        .await
        .map_err(|_| AppError::ConnectionLost)?;

    let mut raw_bytes: Vec<u8> = Vec::with_capacity(8192);
    let deadline = Instant::now() + exec_timeout;
    let parsed_outcome: Option<(String, u32)>;

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = ws_sink.send(Message::Text("\x03\n".into())).await;
            let _ = ws_sink.send(Message::Close(None)).await;
            return Err(AppError::ExecTimedOut);
        }

        match timeout(remaining, ws_source.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => {
                append_bounded(&mut raw_bytes, text.as_bytes(), MAX_CAPTURE_BYTES);
            }
            Ok(Some(Ok(Message::Binary(bytes)))) => {
                append_bounded(&mut raw_bytes, &bytes, MAX_CAPTURE_BYTES);
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => {
                let cleaned = strip_ansi_and_cr(&String::from_utf8_lossy(&raw_bytes));
                parsed_outcome = extract_sentinel_output(&cleaned, &start_marker, &end_prefix);
                break;
            }
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(_))) => {
                let _ = ws_sink.send(Message::Close(None)).await;
                return Err(AppError::ConnectionLost);
            }
            Err(_) => {
                let _ = ws_sink.send(Message::Text("\x03\n".into())).await;
                let _ = ws_sink.send(Message::Close(None)).await;
                return Err(AppError::ExecTimedOut);
            }
        }

        let cleaned = strip_ansi_and_cr(&String::from_utf8_lossy(&raw_bytes));
        if let Some(found) = extract_sentinel_output(&cleaned, &start_marker, &end_prefix) {
            parsed_outcome = Some(found);
            break;
        }
    }

    let _ = ws_sink.send(Message::Close(None)).await;
    let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

    let Some((output, exit_code)) = parsed_outcome else {
        return Err(AppError::ExecFailed);
    };

    Ok(BaotaExecOutput {
        exit_code,
        output,
        duration_ms,
    })
}

/// Builds a parameterized, injection-safe POSIX `sh` script to read a bounded UTF-8 file.
pub(crate) fn build_baota_read_file_script(path: &str) -> String {
    let path_b64 = base64::engine::general_purpose::STANDARD.encode(path.as_bytes());
    format!(
        r#"
__rn_p=$(printf '%s' '{path_b64}' | base64 -d)
case "$__rn_p" in
  "~") __rn_p="$HOME" ;;
  "~/"*) __rn_p="$HOME/${{__rn_p#~/}}" ;;
esac
if [ ! -e "$__rn_p" ]; then
  printf '__RN_ERR__:NOT_FOUND\n'
  exit 11
fi
if [ -d "$__rn_p" ]; then
  printf '__RN_ERR__:NOT_FILE\n'
  exit 12
fi
if [ ! -r "$__rn_p" ]; then
  printf '__RN_ERR__:PERMISSION_DENIED\n'
  exit 13
fi
__rn_sz=$(wc -c < "$__rn_p" 2>/dev/null | tr -d '[:space:]')
if [ -n "$__rn_sz" ] && [ "$__rn_sz" -gt {MAX_READ_FILE_BYTES} ]; then
  printf '__RN_ERR__:TOO_LARGE\n'
  exit 14
fi
__rn_res=$(readlink -f "$__rn_p" 2>/dev/null || printf '%s' "$__rn_p")
printf '__RN_RESOLVED__:%s\n__RN_BODY__\n' "$__rn_res"
cat -- "$__rn_p"
"#
    )
}

pub(crate) fn parse_baota_read_file_output(
    exit_code: u32,
    raw: &str,
) -> AppResult<(String, String)> {
    if exit_code != 0 {
        return Err(match exit_code {
            11 => AppError::SftpNotFound,
            12 => AppError::SftpNotFile,
            13 => AppError::SftpPermissionDenied,
            14 => AppError::SftpTextTooLarge,
            _ => AppError::SftpOperationFailed,
        });
    }
    let Some(header_idx) = raw.find("__RN_RESOLVED__:") else {
        return Err(AppError::SftpOperationFailed);
    };
    let rest = &raw[header_idx + "__RN_RESOLVED__:".len()..];
    let Some((resolved_line, after_resolved)) = rest.split_once('\n') else {
        return Err(AppError::SftpOperationFailed);
    };
    let Some(body) = after_resolved.strip_prefix("__RN_BODY__\n") else {
        return Err(AppError::SftpOperationFailed);
    };
    Ok((resolved_line.trim().to_owned(), body.to_owned()))
}

/// Builds a parameterized, injection-safe POSIX `sh` script to list directory entries.
pub(crate) fn build_baota_list_dir_script(path: &str, max_entries: usize) -> String {
    let path_b64 = base64::engine::general_purpose::STANDARD.encode(path.as_bytes());
    let limit = max_entries.saturating_add(1);
    format!(
        r#"
__rn_p=$(printf '%s' '{path_b64}' | base64 -d)
case "$__rn_p" in
  ""|"~") __rn_p="$HOME" ;;
  "~/"*) __rn_p="$HOME/${{__rn_p#~/}}" ;;
esac
if [ ! -e "$__rn_p" ]; then
  exit 11
fi
if [ ! -d "$__rn_p" ]; then
  exit 12
fi
if [ ! -r "$__rn_p" ]; then
  exit 13
fi
__rn_res=$(readlink -f "$__rn_p" 2>/dev/null || printf '%s' "$__rn_p")
printf '__RN_DIR__:%s\n' "$__rn_res"
LC_ALL=C ls -la --time-style=full-iso -- "$__rn_p" 2>/dev/null | head -n {limit_plus} || LC_ALL=C ls -la -- "$__rn_p" | head -n {limit_plus}
"#,
        limit_plus = limit.saturating_add(3)
    )
}

pub(crate) fn parse_baota_list_dir_output(
    exit_code: u32,
    raw: &str,
    max_entries: usize,
) -> AppResult<(String, Vec<BaotaDirectoryEntry>, bool)> {
    if exit_code != 0 {
        return Err(match exit_code {
            11 => AppError::SftpNotFound,
            12 => AppError::SftpNotDirectory,
            13 => AppError::SftpPermissionDenied,
            _ => AppError::SftpOperationFailed,
        });
    }
    let Some(header_idx) = raw.find("__RN_DIR__:") else {
        return Err(AppError::SftpOperationFailed);
    };
    let rest = &raw[header_idx + "__RN_DIR__:".len()..];
    let (resolved_line, body) = rest.split_once('\n').unwrap_or((rest, ""));
    let resolved_dir = resolved_line.trim().to_owned();

    let mut entries = Vec::new();
    let mut truncated = false;

    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("total ") {
            continue;
        }
        let Some(entry) = parse_ls_line(&resolved_dir, trimmed) else {
            continue;
        };
        if entry.name == "." || entry.name == ".." {
            continue;
        }
        if entries.len() >= max_entries {
            truncated = true;
            break;
        }
        entries.push(entry);
    }

    Ok((resolved_dir, entries, truncated))
}

fn parse_ls_line(dir: &str, line: &str) -> Option<BaotaDirectoryEntry> {
    let mut parts = line.split_whitespace();
    let perms = parts.next()?;
    let first = perms.as_bytes().first().copied()?;
    if !matches!(first, b'-' | b'd' | b'l' | b'c' | b'b' | b'p' | b's') {
        return None;
    }
    let _links = parts.next()?;
    let _owner = parts.next()?;
    let _group = parts.next()?;
    let size_str = parts.next()?;
    let size = size_str.parse::<u64>().unwrap_or(0);
    let date_or_month = parts.next()?;
    let time_or_day = parts.next()?;
    let tz_or_year = parts.next()?;

    // Reconstruct the remaining tail verbatim so filenames with spaces are preserved.
    let prefix_end = find_nth_field_start(line, 8)?;
    let raw_name = line[prefix_end..].trim();
    if raw_name.is_empty() {
        return None;
    }
    let name = if first == b'l' {
        raw_name.split(" -> ").next().unwrap_or(raw_name).to_owned()
    } else {
        raw_name.to_owned()
    };
    let full_path = if dir == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", dir.trim_end_matches('/'))
    };
    Some(BaotaDirectoryEntry {
        name,
        path: full_path,
        is_dir: first == b'd',
        size,
        permissions: perms.to_owned(),
        modified_at: Some(format!("{date_or_month} {time_or_day} {tz_or_year}")),
    })
}

fn find_nth_field_start(line: &str, field_index: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut idx = 0;
    let mut current_field = 0;
    while idx < bytes.len() {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() {
            return None;
        }
        if current_field == field_index {
            return Some(idx);
        }
        while idx < bytes.len() && !bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        current_field += 1;
    }
    None
}

fn generate_sentinel_nonce() -> AppResult<String> {
    let mut bytes = [0_u8; 16];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| AppError::ExecFailed)?;
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

fn append_bounded(buf: &mut Vec<u8>, chunk: &[u8], limit: usize) {
    if buf.len() >= limit {
        return;
    }
    let remaining = limit - buf.len();
    buf.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
}

/// Strips ANSI CSI/OSC escape sequences and carriage returns from PTY output.
pub(crate) fn strip_ansi_and_cr(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                i += 1;
            }
            0x1b => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                match bytes[i] {
                    // CSI: ESC [ ... final byte 0x40..=0x7e
                    b'[' => {
                        i += 1;
                        while i < bytes.len() {
                            let b = bytes[i];
                            i += 1;
                            if (0x40..=0x7e).contains(&b) {
                                break;
                            }
                        }
                    }
                    // OSC: ESC ] ... BEL (0x07) or ST (ESC \)
                    b']' => {
                        i += 1;
                        while i < bytes.len() {
                            if bytes[i] == 0x07 {
                                i += 1;
                                break;
                            }
                            if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                                i += 2;
                                break;
                            }
                            i += 1;
                        }
                    }
                    // Charset / two-byte escape
                    b'(' | b')' | b'*' | b'+' => {
                        i = (i + 2).min(bytes.len());
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Extracts exact stdout and exit code between one-time random sentinel markers.
pub(crate) fn extract_sentinel_output(
    cleaned: &str,
    start_marker: &str,
    end_prefix: &str,
) -> Option<(String, u32)> {
    let start_pos = cleaned.find(start_marker)?;
    let mut body_start = start_pos + start_marker.len();
    if cleaned.as_bytes().get(body_start) == Some(&b'\n') {
        body_start += 1;
    }
    let after_start = &cleaned[body_start..];
    let end_rel = after_start.find(end_prefix)?;
    let mut content = &after_start[..end_rel];
    if let Some(stripped) = content.strip_suffix('\n') {
        content = stripped;
    }
    let rc_tail = &after_start[end_rel + end_prefix.len()..];
    let rc_line = rc_tail.split_once('\n')?.0.trim();
    let exit_code = rc_line.parse::<u32>().ok()?;
    Some((content.to_owned(), exit_code))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::baota::parse_baota_panel_url;
    use tokio::net::TcpListener;
    use zeroize::Zeroizing;

    #[test]
    fn strips_ansi_csi_osc_and_extracts_sentinel_with_exit_code() {
        let raw = "\x1b]0;root@bt\x07\x1b[32mroot@bt:~#\x1b[0m \r\n__RN_S_abc__\r\n\x1b[31mhello world\x1b[0m\r\nline 2\r\n__RN_E_abc__:42\r\nlogout\r\n";
        let cleaned = strip_ansi_and_cr(raw);
        let (body, rc) =
            extract_sentinel_output(&cleaned, "__RN_S_abc__", "__RN_E_abc__:").expect("parsed");
        assert_eq!(rc, 42);
        assert_eq!(body, "hello world\nline 2");
    }

    #[test]
    fn parses_read_file_and_list_directory_outputs() {
        let read_raw =
            "__RN_RESOLVED__:/etc/nginx/nginx.conf\n__RN_BODY__\nworker_processes auto;\n";
        let (path, content) = parse_baota_read_file_output(0, read_raw).expect("read");
        assert_eq!(path, "/etc/nginx/nginx.conf");
        assert_eq!(content, "worker_processes auto;\n");
        assert!(matches!(
            parse_baota_read_file_output(11, ""),
            Err(AppError::SftpNotFound)
        ));

        let ls_raw = "__RN_DIR__:/var/log\ntotal 12\ndrwxr-xr-x 2 root root 4096 2026-12-29 10:00:00.000 +0800 .\ndrwxr-xr-x 2 root root 4096 2026-12-29 10:00:00.000 +0800 nginx\n-rw-r--r-- 1 root root 1234 2026-12-29 10:01:00.000 +0800 auth log.txt\n";
        let (dir, entries, truncated) =
            parse_baota_list_dir_output(0, ls_raw, 10).expect("list dir");
        assert_eq!(dir, "/var/log");
        assert!(!truncated);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "nginx");
        assert!(entries[0].is_dir);
        assert_eq!(entries[1].name, "auth log.txt");
        assert_eq!(entries[1].size, 1234);
    }

    #[tokio::test]
    async fn executes_script_over_mock_baota_webssh_websocket() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();

        let server_task = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.expect("accept");
            let mut ws = tokio_tungstenite::accept_async(tcp)
                .await
                .expect("ws accept");
            // 1. Receive Baota JSON handshake.
            let hs = ws.next().await.expect("hs").expect("msg");
            let hs_text = hs.into_text().expect("text");
            assert!(hs_text.contains("\"x-http-token\":\"tok-123\""));

            // Send initial shell prompt banner.
            ws.send(Message::Text("root@bt:~# ".into()))
                .await
                .expect("prompt");

            // Read until we receive the base64 launch command.
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg {
                    if let Some(start) = text.find("printf '%s' '") {
                        let rest = &text[start + "printf '%s' '".len()..];
                        let b64 = rest.split('\'').next().unwrap_or("");
                        let decoded = base64::engine::general_purpose::STANDARD
                            .decode(b64)
                            .expect("decode b64");
                        let script = String::from_utf8(decoded).expect("utf8");
                        // Extract sentinel markers from the decoded script and simulate execution.
                        let start_line = script
                            .lines()
                            .find(|l| l.contains("__RN_S_"))
                            .expect("start line");
                        let nonce = start_line
                            .split("__RN_S_")
                            .nth(1)
                            .unwrap()
                            .split("__")
                            .next()
                            .unwrap();
                        let reply = format!(
                            "\r\n__RN_S_{nonce}__\r\n\x1b[32mlinux-ok\x1b[0m\r\n__RN_E_{nonce}__:0\r\n"
                        );
                        ws.send(Message::Text(reply.into())).await.expect("reply");
                        break;
                    }
                }
            }
        });

        let parsed =
            parse_baota_panel_url(&format!("http://127.0.0.1:{port}/login")).expect("parse url");
        let auth = CachedBaotaAuth {
            cookie_header: Zeroizing::new("session=abc".into()),
            x_http_token: Zeroizing::new("tok-123".into()),
            origin: parsed.origin.clone(),
        };

        let result =
            run_baota_webssh_script(&parsed, &auth, None, "uname -s", Duration::from_secs(10))
                .await
                .expect("exec");
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.output, "linux-ok");
        server_task.await.expect("server join");
    }
}
