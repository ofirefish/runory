use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde::Serialize;
use tauri::ipc::Channel;
use tokio::sync::{mpsc, RwLock};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{COOKIE, ORIGIN, REFERER, USER_AGENT};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, connect_async_tls_with_config, Connector};
use uuid::Uuid;

use crate::domain::{AppError, AppResult, SessionId, SessionState, TerminalEvent};

use super::auth::CachedBaotaAuth;
use super::tls::build_rustls_config;
use super::ParsedBaotaUrl;

const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Serialize)]
struct BaotaHandshakePayload<'a> {
    id: String,
    host: &'a str,
    ps: &'a str,
    #[serde(rename = "x-http-token")]
    x_http_token: &'a str,
}

#[derive(Serialize)]
struct BaotaResizePayload {
    resize: u8,
    cols: u32,
    rows: u32,
}

struct BaotaSessionHandle {
    profile_id: Uuid,
    tx: mpsc::UnboundedSender<Message>,
    abort: tokio::task::AbortHandle,
}

#[derive(Clone, Default)]
pub struct BaotaSessionManager {
    sessions: Arc<RwLock<HashMap<SessionId, BaotaSessionHandle>>>,
}

impl BaotaSessionManager {
    pub async fn contains(&self, session_id: SessionId) -> bool {
        self.sessions.read().await.contains_key(&session_id)
    }

    /// Returns an active Baota WebSSH session for `profile_id` without
    /// initiating any background reconnection or login prompt.
    pub async fn active_session_for_profile(&self, profile_id: Uuid) -> Option<SessionId> {
        self.sessions
            .read()
            .await
            .iter()
            .find(|(_, handle)| handle.profile_id == profile_id)
            .map(|(session_id, _)| *session_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn connect(
        &self,
        profile_id: Uuid,
        parsed: &ParsedBaotaUrl,
        auth: &CachedBaotaAuth,
        pinned_fingerprint: Option<&str>,
        cols: u32,
        rows: u32,
        on_event: Channel<TerminalEvent>,
    ) -> AppResult<SessionId> {
        let _ = on_event.send(TerminalEvent::State {
            state: SessionState::Connecting,
        });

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
            HeaderValue::from_str(parsed.base_url.as_str())
                .map_err(|_| AppError::InvalidProfile)?,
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
            .map_err(|error| {
                tracing::warn!(error = %error, "Baota WSS /webssh handshake failed");
                AppError::ConnectionLost
            })?;
            stream
        } else {
            let (stream, _response) = timeout(WS_CONNECT_TIMEOUT, connect_async(request))
                .await
                .map_err(|_| AppError::ConnectionTimeout)?
                .map_err(|error| {
                    tracing::warn!(error = %error, "Baota WS /webssh handshake failed");
                    AppError::ConnectionLost
                })?;
            stream
        };

        let (mut ws_sink, mut ws_source) = ws_stream.split();

        let _ = on_event.send(TerminalEvent::State {
            state: SessionState::OpeningShell,
        });

        let handshake = build_handshake_message(auth.x_http_token.as_str())?;
        ws_sink
            .send(Message::Text(handshake.into()))
            .await
            .map_err(|_| AppError::ConnectionLost)?;

        if cols > 0 && rows > 0 {
            if let Ok(resize_json) = build_resize_message(cols, rows) {
                let _ = ws_sink.send(Message::Text(resize_json.into())).await;
            }
        }

        let session_id = Uuid::new_v4();
        let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
        let sessions = Arc::clone(&self.sessions);

        let _ = on_event.send(TerminalEvent::State {
            state: SessionState::Connected,
        });

        let task = tokio::spawn(async move {
            let writer_task = tokio::spawn(async move {
                while let Some(msg) = rx.recv().await {
                    let is_close = matches!(msg, Message::Close(_));
                    if ws_sink.send(msg).await.is_err() {
                        break;
                    }
                    if is_close {
                        break;
                    }
                }
            });

            let mut close_reason = None;
            while let Some(frame) = ws_source.next().await {
                match frame {
                    Ok(Message::Text(text)) => {
                        let _ = on_event.send(TerminalEvent::Output {
                            bytes: text.as_bytes().to_vec(),
                        });
                    }
                    Ok(Message::Binary(bytes)) => {
                        let _ = on_event.send(TerminalEvent::Output {
                            bytes: bytes.to_vec(),
                        });
                    }
                    Ok(Message::Close(frame)) => {
                        close_reason = frame
                            .map(|f| f.reason.to_string())
                            .filter(|reason| !reason.is_empty());
                        break;
                    }
                    Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {}
                    Err(_) => {
                        close_reason = Some("connection lost".into());
                        break;
                    }
                }
            }

            writer_task.abort();
            sessions.write().await.remove(&session_id);
            let _ = on_event.send(TerminalEvent::Closed {
                reason: close_reason,
            });
        });

        self.sessions.write().await.insert(
            session_id,
            BaotaSessionHandle {
                profile_id,
                tx,
                abort: task.abort_handle(),
            },
        );

        Ok(session_id)
    }

    pub async fn write(&self, session_id: SessionId, data: Vec<u8>) -> AppResult<()> {
        let tx = {
            let sessions = self.sessions.read().await;
            sessions
                .get(&session_id)
                .ok_or(AppError::SessionNotFound)?
                .tx
                .clone()
        };
        // Verified against Baota 9.0.0 and 11.8.1: interactive keystrokes are sent
        // as raw text frames directly to `/webssh` after the initial JSON handshake.
        let message = match String::from_utf8(data) {
            Ok(text) => Message::Text(text.into()),
            Err(err) => Message::Binary(err.into_bytes().into()),
        };
        tx.send(message).map_err(|_| AppError::ConnectionLost)
    }

    pub async fn resize(&self, session_id: SessionId, cols: u32, rows: u32) -> AppResult<()> {
        if cols == 0 || rows == 0 {
            return Ok(());
        }
        let tx = {
            let sessions = self.sessions.read().await;
            sessions
                .get(&session_id)
                .ok_or(AppError::SessionNotFound)?
                .tx
                .clone()
        };
        let payload = build_resize_message(cols, rows)?;
        tx.send(Message::Text(payload.into()))
            .map_err(|_| AppError::ConnectionLost)
    }

    pub async fn disconnect(&self, session_id: SessionId) -> AppResult<()> {
        let handle = self
            .sessions
            .write()
            .await
            .remove(&session_id)
            .ok_or(AppError::SessionNotFound)?;
        let _ = handle.tx.send(Message::Close(None));
        handle.abort.abort();
        Ok(())
    }

    pub async fn disconnect_all(&self) {
        let handles: Vec<BaotaSessionHandle> = self
            .sessions
            .write()
            .await
            .drain()
            .map(|(_, handle)| handle)
            .collect();
        for handle in handles {
            let _ = handle.tx.send(Message::Close(None));
            handle.abort.abort();
        }
    }
}

pub fn build_handshake_message(x_http_token: &str) -> AppResult<String> {
    let payload = BaotaHandshakePayload {
        id: random_baota_session_id(),
        host: "127.0.0.1",
        ps: "本地服务器",
        x_http_token,
    };
    serde_json::to_string(&payload).map_err(|_| AppError::InvalidProfile)
}

pub fn build_resize_message(cols: u32, rows: u32) -> AppResult<String> {
    let payload = BaotaResizePayload {
        resize: 1,
        cols,
        rows,
    };
    serde_json::to_string(&payload).map_err(|_| AppError::InvalidProfile)
}

fn random_baota_session_id() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::thread_rng();
    (0..8)
        .map(|_| {
            let idx = rng.gen_range(0..ALPHABET.len());
            ALPHABET[idx] as char
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_expected_baota_handshake_and_resize_payloads() {
        let handshake = build_handshake_message("demo-token-1234567890").expect("handshake");
        let parsed: serde_json::Value = serde_json::from_str(&handshake).expect("valid json");
        assert_eq!(parsed["host"], "127.0.0.1");
        assert_eq!(parsed["ps"], "本地服务器");
        assert_eq!(parsed["x-http-token"], "demo-token-1234567890");
        assert_eq!(parsed["id"].as_str().map(str::len), Some(8));

        let resize = build_resize_message(120, 36).expect("resize");
        let parsed_resize: serde_json::Value = serde_json::from_str(&resize).expect("valid json");
        assert_eq!(parsed_resize["resize"], 1);
        assert_eq!(parsed_resize["cols"], 120);
        assert_eq!(parsed_resize["rows"], 36);
    }
}
