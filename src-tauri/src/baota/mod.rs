mod auth;
pub(crate) mod exec;
mod panel_webview;
mod session;
mod tls;

pub(crate) use auth::CachedBaotaAuth;
pub use auth::{BaotaAuthManager, BaotaAutofillCredentials};
pub use panel_webview::{
    build_jumpserver_luna_url, close_jumpserver_luna_webview, close_panel_webview,
    hide_jumpserver_luna_webviews, hide_panel_webviews, show_jumpserver_luna_webview,
    show_panel_webview,
};
pub use session::BaotaSessionManager;
pub use tls::{probe_tls_certificate, BaotaTlsStatus};

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::domain::{AppError, AppResult};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedBaotaUrl {
    pub login_url: Url,
    pub base_url: Url,
    pub ws_url: Url,
    pub origin: String,
    pub host: String,
    pub port: u16,
    pub is_https: bool,
}

pub fn parse_baota_panel_url(raw: &str) -> AppResult<ParsedBaotaUrl> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 512 {
        return Err(AppError::InvalidProfile);
    }
    let login_url = Url::parse(trimmed).map_err(|_| AppError::InvalidProfile)?;
    let is_https = match login_url.scheme() {
        "http" => false,
        "https" => true,
        _ => return Err(AppError::InvalidProfile),
    };
    let host = login_url
        .host_str()
        .filter(|value| !value.is_empty())
        .ok_or(AppError::InvalidProfile)?
        .to_owned();
    let port = login_url
        .port_or_known_default()
        .ok_or(AppError::InvalidProfile)?;
    let origin = format!(
        "{}://{}{}",
        login_url.scheme(),
        format_host_for_url(&host),
        format_optional_port(is_https, port)
    );
    let base_url = Url::parse(&format!("{origin}/")).map_err(|_| AppError::InvalidProfile)?;
    let ws_scheme = if is_https { "wss" } else { "ws" };
    let ws_url = Url::parse(&format!(
        "{ws_scheme}://{}{}/webssh",
        format_host_for_url(&host),
        format_optional_port(is_https, port)
    ))
    .map_err(|_| AppError::InvalidProfile)?;

    Ok(ParsedBaotaUrl {
        login_url,
        base_url,
        ws_url,
        origin,
        host,
        port,
        is_https,
    })
}

fn format_host_for_url(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

fn format_optional_port(is_https: bool, port: u16) -> String {
    let default_port = if is_https { 443 } else { 80 };
    if port == default_port {
        String::new()
    } else {
        format!(":{port}")
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "status")]
pub enum PrepareBaotaResponse {
    Ready,
    UntrustedTls {
        fingerprint: String,
    },
    ChangedTls {
        expected_fingerprint: String,
        actual_fingerprint: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareBaotaRequest {
    pub profile_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustBaotaTlsRequest {
    pub profile_id: Uuid,
    pub fingerprint: String,
    pub remember: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectBaotaRequest {
    pub profile_id: Uuid,
    pub cols: u32,
    pub rows: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelBaotaAuthRequest {
    pub profile_id: Uuid,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_and_https_baota_panel_urls() {
        let http = parse_baota_panel_url("http://192.168.1.10:39131/abc123").expect("parse http");
        assert!(!http.is_https);
        assert_eq!(http.host, "192.168.1.10");
        assert_eq!(http.port, 39131);
        assert_eq!(http.origin, "http://192.168.1.10:39131");
        assert_eq!(http.ws_url.as_str(), "ws://192.168.1.10:39131/webssh");

        let https =
            parse_baota_panel_url("https://panel.example.com:14031/entry").expect("parse https");
        assert!(https.is_https);
        assert_eq!(https.port, 14031);
        assert_eq!(https.origin, "https://panel.example.com:14031");
        assert_eq!(
            https.ws_url.as_str(),
            "wss://panel.example.com:14031/webssh"
        );
    }

    #[test]
    fn rejects_non_http_schemes() {
        assert!(parse_baota_panel_url("ftp://example.com:21").is_err());
        assert!(parse_baota_panel_url("javascript:alert(1)").is_err());
    }
}
