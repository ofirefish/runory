use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::RwLock;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::domain::{AppError, AppResult};

use super::tls::build_rustls_config;
use super::ParsedBaotaUrl;

const HTTP_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HTML_BYTES: usize = 512 * 1024;
#[cfg(not(mobile))]
const LOGIN_POLL_INTERVAL: Duration = Duration::from_millis(600);
#[cfg(not(mobile))]
const LOGIN_WAIT_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub struct CachedBaotaAuth {
    pub cookie_header: Zeroizing<String>,
    pub x_http_token: Zeroizing<String>,
    pub origin: String,
}

pub struct BaotaAutofillCredentials {
    pub username: Option<String>,
    pub password: Option<Zeroizing<String>>,
}

#[derive(Clone, Default)]
pub struct BaotaAuthManager {
    cached: Arc<RwLock<HashMap<Uuid, CachedBaotaAuth>>>,
    session_tls_pins: Arc<RwLock<HashMap<Uuid, String>>>,
    active_cancellations: Arc<RwLock<HashMap<Uuid, Arc<AtomicBool>>>>,
}

impl BaotaAuthManager {
    pub async fn clear_all(&self) {
        self.cached.write().await.clear();
        self.session_tls_pins.write().await.clear();
        let cancels = self.active_cancellations.write().await;
        for flag in cancels.values() {
            flag.store(true, Ordering::Release);
        }
    }

    pub async fn clear_profile(&self, profile_id: Uuid) {
        self.cached.write().await.remove(&profile_id);
        self.session_tls_pins.write().await.remove(&profile_id);
        if let Some(flag) = self.active_cancellations.write().await.remove(&profile_id) {
            flag.store(true, Ordering::Release);
        }
    }

    pub async fn set_session_tls_pin(&self, profile_id: Uuid, fingerprint: String) {
        self.session_tls_pins
            .write()
            .await
            .insert(profile_id, fingerprint);
    }

    pub async fn effective_tls_pin(
        &self,
        profile_id: Uuid,
        persisted_fingerprint: Option<&str>,
    ) -> Option<String> {
        if let Some(fp) = persisted_fingerprint {
            return Some(fp.to_owned());
        }
        self.session_tls_pins.read().await.get(&profile_id).cloned()
    }

    pub async fn get_cached(&self, profile_id: Uuid) -> Option<CachedBaotaAuth> {
        self.cached.read().await.get(&profile_id).cloned()
    }

    pub async fn invalidate_cached(&self, profile_id: Uuid) {
        self.cached.write().await.remove(&profile_id);
    }

    pub async fn verify_cached_session(
        &self,
        profile_id: Uuid,
        parsed: &ParsedBaotaUrl,
        pinned_fingerprint: Option<&str>,
    ) -> Option<CachedBaotaAuth> {
        let existing = self.cached.read().await.get(&profile_id).cloned()?;
        if existing.origin != parsed.origin {
            self.cached.write().await.remove(&profile_id);
            return None;
        }
        match fetch_panel_token(parsed, existing.cookie_header.as_str(), pinned_fingerprint).await {
            Ok(Some(fresh_token)) => {
                let refreshed = CachedBaotaAuth {
                    cookie_header: existing.cookie_header,
                    x_http_token: Zeroizing::new(fresh_token),
                    origin: parsed.origin.clone(),
                };
                self.cached
                    .write()
                    .await
                    .insert(profile_id, refreshed.clone());
                Some(refreshed)
            }
            _ => {
                self.cached.write().await.remove(&profile_id);
                None
            }
        }
    }

    pub async fn cancel_login(&self, app: &tauri::AppHandle, profile_id: Uuid) {
        if let Some(flag) = self.active_cancellations.write().await.remove(&profile_id) {
            flag.store(true, Ordering::Release);
        }
        #[cfg(not(mobile))]
        {
            use tauri::Manager;
            let label = login_window_label(profile_id);
            if let Some(window) = app.get_webview_window(&label) {
                let _ = window.close();
            }
        }
        #[cfg(mobile)]
        let _ = app;
    }

    #[cfg(mobile)]
    pub async fn ensure_authenticated(
        &self,
        _app: &tauri::AppHandle,
        _profile_id: Uuid,
        _profile_name: &str,
        _parsed: &ParsedBaotaUrl,
        _pinned_fingerprint: Option<&str>,
        _autofill: Option<BaotaAutofillCredentials>,
    ) -> AppResult<CachedBaotaAuth> {
        Err(AppError::BaotaUnsupportedPlatform)
    }

    #[cfg(not(mobile))]
    pub async fn ensure_authenticated(
        &self,
        app: &tauri::AppHandle,
        profile_id: Uuid,
        profile_name: &str,
        parsed: &ParsedBaotaUrl,
        pinned_fingerprint: Option<&str>,
        autofill: Option<BaotaAutofillCredentials>,
    ) -> AppResult<CachedBaotaAuth> {
        use tauri::webview::PageLoadEvent;
        use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

        if let Some(cached) = self
            .verify_cached_session(profile_id, parsed, pinned_fingerprint)
            .await
        {
            return Ok(cached);
        }

        let label = login_window_label(profile_id);
        if let Some(existing) = app.get_webview_window(&label) {
            let _ = existing.close();
        }

        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.active_cancellations
            .write()
            .await
            .insert(profile_id, Arc::clone(&cancel_flag));

        let expected_origin = parsed.origin.clone();
        let autofill_slot = Arc::new(std::sync::Mutex::new(autofill));
        let autofill_done = Arc::new(AtomicBool::new(false));

        let title = profile_name.to_owned();
        let window = WebviewWindowBuilder::new(
            app,
            label.clone(),
            WebviewUrl::External(parsed.login_url.clone()),
        )
        .title(title)
        .inner_size(980.0, 720.0)
        .center()
        .on_page_load(move |webview, payload| {
            if !matches!(payload.event(), PageLoadEvent::Finished) {
                return;
            }
            if autofill_done.load(Ordering::Acquire) {
                return;
            }
            let current_url = payload.url();
            if !url_matches_origin(current_url, &expected_origin) {
                return;
            }
            let maybe_creds = autofill_slot
                .lock()
                .ok()
                .and_then(|mut guard| guard.take());
            let Some(creds) = maybe_creds else {
                return;
            };
            if let Some(script) = build_autofill_script(
                creds.username.as_deref(),
                creds.password.as_deref().map(String::as_str),
            ) {
                autofill_done.store(true, Ordering::Release);
                let _ = webview.eval(&script);
            }
        })
        .build()
        .map_err(|_| AppError::ConnectionLost)?;

        let deadline = tokio::time::Instant::now() + LOGIN_WAIT_TIMEOUT;
        let mut last_cookie_header = String::new();
        let mut poll_count: u32 = 0;
        let result = loop {
            if cancel_flag.load(Ordering::Acquire) {
                break Err(AppError::BaotaAuthCancelled);
            }
            if app.get_webview_window(&label).is_none() {
                if !last_cookie_header.is_empty() {
                    if let Ok(Some(token)) =
                        fetch_panel_token(parsed, &last_cookie_header, pinned_fingerprint).await
                    {
                        let auth = CachedBaotaAuth {
                            cookie_header: Zeroizing::new(last_cookie_header),
                            x_http_token: Zeroizing::new(token),
                            origin: parsed.origin.clone(),
                        };
                        self.cached.write().await.insert(profile_id, auth.clone());
                        break Ok(auth);
                    }
                }
                break Err(AppError::BaotaAuthCancelled);
            }
            if tokio::time::Instant::now() >= deadline {
                break Err(AppError::ConnectionTimeout);
            }

            poll_count = poll_count.saturating_add(1);
            let cookie_header = collect_window_cookies(&window, parsed);
            if !cookie_header.is_empty() {
                last_cookie_header = cookie_header.clone();
                match fetch_panel_token(parsed, &cookie_header, pinned_fingerprint).await {
                    Ok(Some(token)) => {
                        tracing::info!(
                            profile_id = %profile_id,
                            poll_count,
                            "Baota login verified and panel token extracted"
                        );
                        let auth = CachedBaotaAuth {
                            cookie_header: Zeroizing::new(cookie_header),
                            x_http_token: Zeroizing::new(token),
                            origin: parsed.origin.clone(),
                        };
                        self.cached.write().await.insert(profile_id, auth.clone());
                        break Ok(auth);
                    }
                    Ok(None) => {
                        if poll_count == 1 || poll_count % 5 == 0 {
                            tracing::info!(
                                profile_id = %profile_id,
                                poll_count,
                                "Baota login poll: cookies present, awaiting authenticated panel page"
                            );
                        }
                    }
                    Err(error) => {
                        if poll_count == 1 || poll_count % 5 == 0 {
                            tracing::warn!(
                                profile_id = %profile_id,
                                poll_count,
                                error_code = error.code(),
                                "Baota panel token probe returned error during login wait"
                            );
                        }
                    }
                }
            }

            tokio::time::sleep(LOGIN_POLL_INTERVAL).await;
        };

        self.active_cancellations.write().await.remove(&profile_id);
        if let Some(win) = app.get_webview_window(&label) {
            let _ = win.close();
        }
        result
    }
}

#[cfg(not(mobile))]
fn login_window_label(profile_id: Uuid) -> String {
    format!("baota-login-{profile_id}")
}

#[cfg(not(mobile))]
fn collect_window_cookies(window: &tauri::WebviewWindow, parsed: &ParsedBaotaUrl) -> String {
    let mut merged = std::collections::BTreeMap::<String, String>::new();
    for url in [parsed.base_url.clone(), parsed.login_url.clone()] {
        if let Ok(cookies) = window.cookies_for_url(url) {
            for cookie in cookies {
                merged.insert(cookie.name().to_owned(), cookie.value().to_owned());
            }
        }
    }
    merged
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(not(mobile))]
fn url_matches_origin(url: &url::Url, expected_origin: &str) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let Some(port) = url.port_or_known_default() else {
        return false;
    };
    let is_https = url.scheme() == "https";
    let host_part = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let port_part = if (is_https && port == 443) || (!is_https && port == 80) {
        String::new()
    } else {
        format!(":{port}")
    };
    format!("{}://{host_part}{port_part}", url.scheme()) == expected_origin
}

/// Build a one-shot same-origin autofill script that populates Baota login inputs
/// (compatible with both native inputs and Vue 2/3 reactive forms) without auto-submitting.
pub fn build_autofill_script(username: Option<&str>, password: Option<&str>) -> Option<String> {
    let user_val = username.map(str::trim).filter(|value| !value.is_empty());
    let pass_val = password.filter(|value| !value.is_empty());
    if user_val.is_none() && pass_val.is_none() {
        return None;
    }
    let user_json = serde_json::to_string(user_val.unwrap_or("")).ok()?;
    let pass_json = serde_json::to_string(pass_val.unwrap_or("")).ok()?;
    Some(format!(
        r#"(function(){{
  var u = {user_json};
  var p = {pass_json};
  var setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set;
  function fill(el, val){{
    if (!el || !val) return false;
    setter.call(el, val);
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    return true;
  }}
  function attempt(){{
    var userEl = document.querySelector('input[name="username"], input[autocomplete="username"], input[placeholder*="账号"], input[placeholder*="用户"], input[type="text"]');
    var passEl = document.querySelector('input[name="password"], input[autocomplete="current-password"], input[type="password"]');
    var okU = !u || fill(userEl, u);
    var okP = !p || fill(passEl, p);
    return okU && okP;
  }}
  if (!attempt()) {{
    var tries = 0;
    var timer = setInterval(function(){{
      tries += 1;
      if (attempt() || tries >= 12) clearInterval(timer);
    }}, 250);
  }}
}})();"#
    ))
}

/// Perform a minimal HTTP/1.1 GET (following up to 2 same-origin non-login redirects)
/// using the given Cookie header and extract `x-http-token` from the authenticated Baota panel HTML.
/// Returns `Ok(None)` when redirected to login or when no token is present.
pub async fn fetch_panel_token(
    parsed: &ParsedBaotaUrl,
    cookie_header: &str,
    pinned_fingerprint: Option<&str>,
) -> AppResult<Option<String>> {
    let mut path = "/".to_owned();
    for _ in 0..3 {
        let (status_code, headers_text, body) =
            http_get_panel_path(parsed, &path, cookie_header, pinned_fingerprint).await?;
        if (300..400).contains(&status_code) {
            let Some(location) = extract_header_value(&headers_text, "location") else {
                return Ok(None);
            };
            let lower = location.to_ascii_lowercase();
            if lower.contains("/login") || lower == "login" {
                return Ok(None);
            }
            if location.starts_with('/') {
                path = location;
                continue;
            }
            if let Ok(next_url) = url::Url::parse(&location) {
                if next_url.scheme() == parsed.base_url.scheme()
                    && next_url.host_str() == parsed.base_url.host_str()
                    && next_url.port_or_known_default() == parsed.base_url.port_or_known_default()
                {
                    let mut next_path = next_url.path().to_owned();
                    if let Some(q) = next_url.query() {
                        next_path.push('?');
                        next_path.push_str(q);
                    }
                    path = next_path;
                    continue;
                }
            }
            return Ok(None);
        }
        if status_code != 200 {
            tracing::debug!(status_code, path = %path, "Baota panel probe returned non-200 status");
            return Ok(None);
        }
        if let Some(token) = extract_x_http_token(&body) {
            return Ok(Some(token));
        }
        // Also check response headers in case a panel version exposes the token there.
        if let Some(token) = extract_header_value(&headers_text, "x-http-token")
            .filter(|value| is_plausible_token(value))
        {
            return Ok(Some(token));
        }
        tracing::debug!(
            path = %path,
            body_len = body.len(),
            "Baota panel 200 response did not contain a recognized x-http-token"
        );
        return Ok(None);
    }
    Ok(None)
}

async fn http_get_panel_path(
    parsed: &ParsedBaotaUrl,
    path: &str,
    cookie_header: &str,
    pinned_fingerprint: Option<&str>,
) -> AppResult<(u16, String, String)> {
    let host_header = if (parsed.is_https && parsed.port == 443)
        || (!parsed.is_https && parsed.port == 80)
    {
        parsed.host.clone()
    } else if parsed.host.contains(':') && !parsed.host.starts_with('[') {
        format!("[{}]:{}", parsed.host, parsed.port)
    } else {
        format!("{}:{}", parsed.host, parsed.port)
    };
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36\r\nCookie: {cookie_header}\r\nAccept: text/html,application/xhtml+xml,*/*\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n"
    );

    let tcp = timeout(
        HTTP_PROBE_TIMEOUT,
        TcpStream::connect((parsed.host.as_str(), parsed.port)),
    )
    .await
    .map_err(|_| AppError::ConnectionTimeout)?
    .map_err(|_| AppError::ConnectionRefused)?;

    let raw_response = if parsed.is_https {
        let config = build_rustls_config(pinned_fingerprint)?;
        let server_name =
            ServerName::try_from(parsed.host.clone()).map_err(|_| AppError::InvalidProfile)?;
        let mut tls_stream = timeout(
            HTTP_PROBE_TIMEOUT,
            TlsConnector::from(config).connect(server_name, tcp),
        )
        .await
        .map_err(|_| AppError::ConnectionTimeout)?
        .map_err(|_| AppError::BaotaTlsUntrusted)?;
        timeout(HTTP_PROBE_TIMEOUT, tls_stream.write_all(request.as_bytes()))
            .await
            .map_err(|_| AppError::ConnectionTimeout)?
            .map_err(|_| AppError::ConnectionLost)?;
        read_capped(&mut tls_stream, MAX_HTML_BYTES).await?
    } else {
        let mut tcp = tcp;
        timeout(HTTP_PROBE_TIMEOUT, tcp.write_all(request.as_bytes()))
            .await
            .map_err(|_| AppError::ConnectionTimeout)?
            .map_err(|_| AppError::ConnectionLost)?;
        read_capped(&mut tcp, MAX_HTML_BYTES).await?
    };

    let response_text = String::from_utf8_lossy(&raw_response);
    let Some((headers, raw_body)) = response_text.split_once("\r\n\r\n") else {
        return Ok((0, String::new(), String::new()));
    };
    let status_code = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let is_chunked = extract_header_value(headers, "transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked {
        decode_chunked_body(raw_body)
    } else {
        raw_body.to_owned()
    };
    Ok((status_code, headers.to_owned(), body))
}

fn extract_header_value(headers: &str, name: &str) -> Option<String> {
    for line in headers.lines().skip(1) {
        if let Some((key, value)) = line.split_once(':') {
            if key.trim().eq_ignore_ascii_case(name) {
                return Some(value.trim().to_owned());
            }
        }
    }
    None
}

fn decode_chunked_body(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((size_line, after_size)) = rest.split_once("\r\n") {
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            return raw.to_owned();
        };
        if size == 0 {
            break;
        }
        if after_size.len() < size {
            out.push_str(after_size);
            break;
        }
        out.push_str(&after_size[..size]);
        rest = after_size[size..].strip_prefix("\r\n").unwrap_or(&after_size[size..]);
    }
    out
}

async fn read_capped<R: AsyncReadExt + Unpin>(reader: &mut R, limit: usize) -> AppResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0_u8; 8192];
    while out.len() < limit {
        match timeout(HTTP_PROBE_TIMEOUT, reader.read(&mut buf)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => {
                let remaining = limit - out.len();
                out.extend_from_slice(&buf[..read.min(remaining)]);
            }
            // Baota's Python/gevent TLS server often closes TCP without a TLS close_notify
            // after sending the full HTTP response body. Treat UnexpectedEof as EOF once
            // response bytes have been received.
            Ok(Err(err))
                if !out.is_empty()
                    && matches!(
                        err.kind(),
                        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                    ) =>
            {
                break;
            }
            Ok(Err(err)) => {
                tracing::warn!(io_kind = ?err.kind(), bytes_read = out.len(), "Baota HTTP probe read failed");
                return Err(AppError::ConnectionLost);
            }
            Err(_) => return Err(AppError::ConnectionTimeout),
        }
    }
    Ok(out)
}

/// Extract Baota's `x-http-token` from authenticated panel HTML across 9.x / 10.x / 11.x layouts.
pub fn extract_x_http_token(html: &str) -> Option<String> {
    // 1. `<div ... id="request_token_head" token="...">` (token attr may appear before or after id)
    if let Some(pos) = html.find("request_token_head") {
        let safe_start = floor_char_boundary(html, pos.saturating_sub(240));
        let safe_end = ceil_char_boundary(html, (pos + 240).min(html.len()));
        let slice = &html[safe_start..safe_end];
        if let Some(token) = extract_quoted_attr(slice, "token=") {
            return Some(token);
        }
    }
    // 2. `<meta name="csrf-token" content="...">`
    if let Some(pos) = html.find("csrf-token") {
        let start = floor_char_boundary(html, pos.saturating_sub(120));
        let end = ceil_char_boundary(html, (pos + 240).min(html.len()));
        if let Some(token) = extract_quoted_attr(&html[start..end], "content=") {
            return Some(token);
        }
    }
    // 3. `vite_public_request_token = "..."` / `x-http-token` / `request_token`
    for marker in [
        "vite_public_request_token",
        "x-http-token",
        "request_token",
    ] {
        let mut search_from = 0;
        while let Some(rel) = html[search_from..].find(marker) {
            let start = search_from + rel + marker.len();
            let end = ceil_char_boundary(html, (start + 160).min(html.len()));
            let slice = &html[start..end];
            if let Some(token) = extract_assignment_value(slice) {
                if is_plausible_token(&token) {
                    return Some(token);
                }
            }
            search_from = start;
        }
    }
    None
}

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index < s.len() && !s.is_char_boundary(index) {
        index += 1;
    }
    index
}

fn extract_quoted_attr(slice: &str, attr: &str) -> Option<String> {
    let pos = slice.find(attr)?;
    let rest = slice[pos + attr.len()..].trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = &rest[1..];
    let end = inner.find(quote)?;
    let value = inner[..end].trim();
    if is_plausible_token(value) {
        Some(value.to_owned())
    } else {
        None
    }
}

fn extract_assignment_value(slice: &str) -> Option<String> {
    // Strip optional closing quote of a JSON key, whitespace, and `=` / `:` separator.
    let after_key = slice.trim_start_matches(|ch: char| ch == '"' || ch == '\'');
    let after_sep = after_key.trim_start();
    let after_op = after_sep
        .strip_prefix('=')
        .or_else(|| after_sep.strip_prefix(':'))?
        .trim_start();
    let first = after_op.chars().next()?;
    if first == '"' || first == '\'' {
        let inner = &after_op[1..];
        let end = inner.find(first)?;
        return Some(inner[..end].trim().to_owned());
    }
    let end = after_op
        .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_')
        .unwrap_or(after_op.len());
    Some(after_op[..end].to_owned())
}

fn is_plausible_token(value: &str) -> bool {
    value.len() >= 16
        && value.len() <= 128
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_token_from_baota_9_and_11_html_variants() {
        let html_9 = r#"<div id="request_token_head" token="o8UKGgBkc2DWVYjvER4ZLZvE1b1CSMCvm32t8eSm0YqVL2Hy"></div>"#;
        assert_eq!(
            extract_x_http_token(html_9).as_deref(),
            Some("o8UKGgBkc2DWVYjvER4ZLZvE1b1CSMCvm32t8eSm0YqVL2Hy")
        );

        let html_11 = r#"<script>window.vite_public_request_token = "9updWSrnzuM7YMV6eGAXDFaOejOXApANRIUfkjTK1BqLhkcS";</script>"#;
        assert_eq!(
            extract_x_http_token(html_11).as_deref(),
            Some("9updWSrnzuM7YMV6eGAXDFaOejOXApANRIUfkjTK1BqLhkcS")
        );

        assert_eq!(extract_x_http_token("<html><body>login</body></html>"), None);
    }

    #[test]
    fn builds_autofill_script_safely() {
        assert!(build_autofill_script(None, None).is_none());
        let script = build_autofill_script(Some("admin"), Some("p\"a's\\s")).expect("script");
        assert!(script.contains("admin"));
        assert!(script.contains("dispatchEvent"));
    }
}
