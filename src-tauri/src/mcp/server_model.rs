//! Domain models, configuration, token generation, and safety helpers for the
//! per-server local Read-Only Streamable HTTP MCP Server.

use std::collections::BTreeMap;

use base64::Engine;
use getrandom::rand_core::TryRng;
use getrandom::SysRng;
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::domain::{AppError, AppResult, ConnectionRoute};

pub const DEFAULT_SERVER_MCP_PORT: u16 = 38471;
pub const MIN_SERVER_MCP_PORT: u16 = 1024;
pub const DEFAULT_MAX_EXEC_TIMEOUT_SECS: u64 = 30;
pub const MIN_EXEC_TIMEOUT_SECS: u64 = 5;
pub const MAX_EXEC_TIMEOUT_SECS: u64 = 120;
pub const SERVER_MCP_TOKEN_PREFIX: &str = "rnmcp_";
const SERVER_MCP_TOKEN_BYTES: usize = 32;

const fn default_true() -> bool {
    true
}

const fn default_max_exec_timeout_secs() -> u64 {
    DEFAULT_MAX_EXEC_TIMEOUT_SECS
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMcpCapabilities {
    #[serde(default = "default_true")]
    pub exec_readonly: bool,
    #[serde(default = "default_true")]
    pub read_file: bool,
    #[serde(default = "default_true")]
    pub list_directory: bool,
    #[serde(default = "default_true")]
    pub metrics: bool,
    #[serde(default)]
    pub allow_noninteractive_sudo: bool,
    #[serde(default = "default_max_exec_timeout_secs")]
    pub max_exec_timeout_secs: u64,
}

impl Default for ServerMcpCapabilities {
    fn default() -> Self {
        Self {
            exec_readonly: true,
            read_file: true,
            list_directory: true,
            metrics: true,
            allow_noninteractive_sudo: false,
            max_exec_timeout_secs: DEFAULT_MAX_EXEC_TIMEOUT_SECS,
        }
    }
}

impl ServerMcpCapabilities {
    pub(crate) fn normalized(self) -> Self {
        Self {
            max_exec_timeout_secs: self
                .max_exec_timeout_secs
                .clamp(MIN_EXEC_TIMEOUT_SECS, MAX_EXEC_TIMEOUT_SECS),
            ..self
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMcpPersistedConfig {
    #[serde(default = "default_config_version")]
    pub version: u32,
    #[serde(default = "default_preferred_port")]
    pub preferred_port: u16,
    #[serde(default)]
    pub servers: BTreeMap<Uuid, ServerMcpExposureConfig>,
}

impl Default for ServerMcpPersistedConfig {
    fn default() -> Self {
        Self {
            version: default_config_version(),
            preferred_port: DEFAULT_SERVER_MCP_PORT,
            servers: BTreeMap::new(),
        }
    }
}

const fn default_config_version() -> u32 {
    1
}

const fn default_preferred_port() -> u16 {
    DEFAULT_SERVER_MCP_PORT
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMcpExposureConfig {
    pub enabled: bool,
    #[serde(default = "default_persist_token")]
    pub persist_token: bool,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub capabilities: ServerMcpCapabilities,
    pub created_at_epoch_ms: u64,
    pub updated_at_epoch_ms: u64,
}

const fn default_persist_token() -> bool {
    true
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMcpEndpointStatus {
    pub profile_id: Uuid,
    pub supported: bool,
    pub platform_supported: bool,
    pub enabled: bool,
    pub persist_token: bool,
    pub alias: Option<String>,
    pub capabilities: ServerMcpCapabilities,
    pub vault_initialized: bool,
    pub vault_unlocked: bool,
    pub has_token: bool,
    pub token_locked: bool,
    pub listener_running: bool,
    pub preferred_port: u16,
    pub listening_port: Option<u16>,
    pub endpoint_url: Option<String>,
    pub session_connected: bool,
    pub total_requests: u64,
    pub last_request_at_epoch_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMcpStatusRequest {
    pub profile_id: Uuid,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMcpConfigureRequest {
    pub profile_id: Uuid,
    pub enabled: bool,
    pub persist_token: bool,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub capabilities: Option<ServerMcpCapabilities>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMcpRotateTokenRequest {
    pub profile_id: Uuid,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMcpPortRequest {
    pub port: u16,
}

/// Returned only on explicit user action to copy or inspect a single server's
/// local MCP connection config. Never contains SSH credentials or Vault keys.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMcpTokenReveal {
    pub profile_id: Uuid,
    pub endpoint_url: String,
    pub token: String,
    pub persist_token: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ServerMcpRuntimeStats {
    pub total_requests: u64,
    pub last_request_at_epoch_ms: Option<u64>,
}

pub(crate) fn validate_port(port: u16) -> AppResult<u16> {
    if port < MIN_SERVER_MCP_PORT {
        return Err(AppError::McpServerPortInvalid);
    }
    Ok(port)
}

/// Validates an optional user-defined MCP server alias (slug) used across
/// client configs (Codex, Claude Code, Cursor, Gemini CLI, OpenCode).
pub(crate) fn normalize_alias(raw: Option<String>) -> AppResult<Option<String>> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let trimmed = value.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() > 40
        || !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err(AppError::InvalidOperation);
    }
    Ok(Some(trimmed))
}

pub(crate) fn is_supported_route(route: &ConnectionRoute) -> bool {
    match route {
        ConnectionRoute::Direct
        | ConnectionRoute::JumpHost { .. }
        | ConnectionRoute::BaotaPanel { .. } => true,
        ConnectionRoute::Bastion { web_luna, .. } => !web_luna,
    }
}

pub(crate) fn endpoint_url(port: u16, profile_id: Uuid) -> String {
    format!("http://127.0.0.1:{port}/mcp/servers/{profile_id}")
}

pub(crate) fn generate_server_mcp_token() -> AppResult<Zeroizing<String>> {
    let mut bytes = Zeroizing::new([0_u8; SERVER_MCP_TOKEN_BYTES]);
    SysRng
        .try_fill_bytes(bytes.as_mut())
        .map_err(|_| AppError::VaultInvalid)?;
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes.as_ref());
    bytes.zeroize();
    Ok(Zeroizing::new(format!(
        "{SERVER_MCP_TOKEN_PREFIX}{encoded}"
    )))
}

pub(crate) fn constant_time_token_eq(expected: &str, actual: &str) -> bool {
    if expected.is_empty() || actual.is_empty() {
        return false;
    }
    // Compare fixed-length SHA-256 digests byte-by-byte without early exit
    // so neither token content nor length leaks via timing.
    let expected_hash = digest(&SHA256, expected.as_bytes());
    let actual_hash = digest(&SHA256, actual.as_bytes());
    let mut diff = 0_u8;
    for (&a, &b) in expected_hash
        .as_ref()
        .iter()
        .zip(actual_hash.as_ref().iter())
    {
        diff |= a ^ b;
    }
    diff == 0
}

/// Blocks reading high-value credential/private-key files directly via SFTP in
/// read-only external MCP mode as defense-in-depth alongside field redaction.
pub(crate) fn is_blocked_secret_file(path: &str) -> bool {
    let normalized = normalize_posix_path(path);
    let lower = normalized.to_ascii_lowercase();

    if matches!(
        lower.as_str(),
        "/etc/shadow"
            | "/etc/shadow-"
            | "/etc/gshadow"
            | "/etc/gshadow-"
            | "/etc/master.passwd"
            | "/etc/security/opasswd"
    ) {
        return true;
    }

    let file_name = lower.rsplit('/').next().unwrap_or("");
    if file_name.is_empty() {
        return false;
    }

    // Public keys are safe to inspect; private keys are never exposed.
    if file_name.ends_with(".pub") {
        return false;
    }

    if lower.contains("/.ssh/")
        && matches!(
            file_name,
            "id_rsa" | "id_ed25519" | "id_ecdsa" | "id_dsa" | "id_xmss" | "identity"
        )
    {
        return true;
    }

    if file_name.starts_with("id_rsa")
        || file_name.starts_with("id_ed25519")
        || file_name.starts_with("id_ecdsa")
        || file_name.starts_with("id_dsa")
    {
        return true;
    }

    matches!(
        file_name.rsplit('.').next(),
        Some("pem" | "key" | "p12" | "pfx" | "jks" | "kdbx")
    )
}

fn normalize_posix_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let absolute = path.starts_with('/');
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if absolute {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_high_entropy_prefixed_tokens() {
        let first = generate_server_mcp_token().expect("token 1");
        let second = generate_server_mcp_token().expect("token 2");
        assert!(first.starts_with(SERVER_MCP_TOKEN_PREFIX));
        assert!(first.len() >= 48);
        assert_ne!(first.as_str(), second.as_str());
        assert!(constant_time_token_eq(first.as_str(), first.as_str()));
        assert!(!constant_time_token_eq(first.as_str(), second.as_str()));
    }

    #[test]
    fn blocks_private_keys_and_shadow_files_but_allows_ops_configs() {
        assert!(is_blocked_secret_file("/etc/shadow"));
        assert!(is_blocked_secret_file("/etc/../etc/shadow"));
        assert!(is_blocked_secret_file("/root/.ssh/id_ed25519"));
        assert!(is_blocked_secret_file("/etc/ssl/private/server.key"));
        assert!(is_blocked_secret_file("/opt/app/cert.pem"));

        assert!(!is_blocked_secret_file("/etc/passwd"));
        assert!(!is_blocked_secret_file("/etc/nginx/nginx.conf"));
        assert!(!is_blocked_secret_file("/var/log/auth.log"));
        assert!(!is_blocked_secret_file("/root/.ssh/authorized_keys"));
        assert!(!is_blocked_secret_file("/root/.ssh/id_ed25519.pub"));
    }

    #[test]
    fn rejects_privileged_ports() {
        assert!(validate_port(0).is_err());
        assert!(validate_port(80).is_err());
        assert!(validate_port(1023).is_err());
        assert_eq!(validate_port(1024).expect("port 1024"), 1024);
        assert_eq!(
            validate_port(DEFAULT_SERVER_MCP_PORT).expect("default port"),
            DEFAULT_SERVER_MCP_PORT
        );
    }

    #[test]
    fn normalizes_and_validates_aliases() {
        assert_eq!(normalize_alias(None).expect("none"), None);
        assert_eq!(normalize_alias(Some("   ".into())).expect("blank"), None);
        assert_eq!(
            normalize_alias(Some(" Prod-API_1 ".into())).expect("valid"),
            Some("prod-api_1".into())
        );
        assert!(normalize_alias(Some("-leading-dash".into())).is_err());
        assert!(normalize_alias(Some("bad space".into())).is_err());
        assert!(normalize_alias(Some("a".repeat(41))).is_err());
    }
}
