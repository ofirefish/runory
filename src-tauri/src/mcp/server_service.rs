//! Authoritative Rust service for exposing per-server Read-Only Streamable HTTP
//! MCP endpoints over already connected Runory sessions.
//!
//! Security & architecture invariants:
//! - Reuses `UnifiedSessionTransport` (Direct SSH / JumpHost / Bastion).
//! - Never silently reconnects using stored Vault SSH credentials; requires a
//!   live, user-authenticated SSH session in Runory.
//! - Enforces Fail-Closed POSIX Shell AST classification (only L0/L1 read-only
//!   commands without interactive sudo are permitted), `AgentPolicyService`,
//!   `CloudPolicyService(AiExecute)`, semantic field-level secret redaction,
//!   ephemeral per-server Artifact isolation, and content-free audit logging.
//! - Persistent per-server MCP tokens live strictly in `CredentialVault` under
//!   `CredentialKind::ServerMcpToken`; never in profile JSON, logs, or audit.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::{watch, Mutex, RwLock};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::agent::artifact::{
    artifact_read, artifact_reference, artifact_search, artifact_tail, store_large_output,
    ArtifactStore, InMemoryArtifactStore,
};
use crate::agent::audit::{now_epoch_ms, AgentAuditRecord, AgentAuditService};
use crate::agent::primitives::{exec_run, fs_read, sha256_hex};
use crate::agent::redaction::redact_text;
use crate::agent::shell_ast::{classify_shell_command, ShellRiskTier};
use crate::agent::transport::{SessionTransport, UnifiedSessionTransport};
use crate::baota::exec::{
    build_baota_list_dir_script, build_baota_read_file_script, parse_baota_list_dir_output,
    parse_baota_read_file_output, run_baota_webssh_script,
};
use crate::baota::{parse_baota_panel_url, BaotaAuthManager, BaotaSessionManager, ParsedBaotaUrl};
use crate::cloud::{CloudPolicyAction, CloudPolicyService};
use crate::connection::BastionSessionBridge;
use crate::credentials::CredentialService;
use crate::dashboard::{parse_dashboard, DashboardService, METRICS_SCRIPT};
use crate::domain::{
    AppError, AppResult, ConnectionRoute, CredentialKind, ServerProfile, SessionId,
};
use crate::policy::{
    AgentPolicyService, PolicyDecision, PolicyEvaluationRequest, PolicyExecutionStrategy,
    PolicyInvocationSource, PolicyTarget,
};
use crate::profiles::ProfileService;
use crate::ssh::ServerSessionManager;
use crate::storage::JsonRepository;
use crate::tools::{NativeToolName, ResourceImpact, RiskLevel};

#[cfg(not(mobile))]
use super::server_http::{start_loopback_listener, HttpListenerHandle, ServerMcpHttpAuth};
use super::server_model::{
    constant_time_token_eq, endpoint_url, generate_server_mcp_token, is_blocked_secret_file,
    is_supported_route, normalize_alias, validate_port, ServerMcpCapabilities,
    ServerMcpConfigureRequest, ServerMcpEndpointStatus, ServerMcpExposureConfig,
    ServerMcpPersistedConfig, ServerMcpRuntimeStats, ServerMcpTokenReveal,
};
use super::server_rpc::{slice_lines_numbered, McpToolFailure, ServerMcpBackend};

const MAX_LIST_DIR_ENTRIES: usize = 500;
const MAX_READONLY_EXEC_TIMEOUT_SECS: u64 = 120;
const DEFAULT_READONLY_EXEC_TIMEOUT_SECS: u64 = 30;
const INLINE_OUTPUT_LIMIT_BYTES: usize = 8 * 1024;

struct ServerMcpRuntime {
    /// Active bearer tokens cached in memory while enabled. Never logged or persisted here.
    tokens: HashMap<Uuid, Zeroizing<String>>,
    /// Maps MCP session IDs (`Mcp-Session-Id`) to the owning `profile_id`.
    sessions: HashMap<Uuid, Uuid>,
    /// Ephemeral per-server artifact store (purged on disable, rotate, or shutdown).
    artifacts: HashMap<Uuid, Arc<InMemoryArtifactStore>>,
    /// Serializes background Baota `/webssh` executions per server profile.
    baota_locks: HashMap<Uuid, Arc<Mutex<()>>>,
    /// Content-free in-memory counters for UI feedback.
    stats: HashMap<Uuid, ServerMcpRuntimeStats>,
    #[cfg(not(mobile))]
    listener: Option<HttpListenerHandle>,
}

impl Default for ServerMcpRuntime {
    fn default() -> Self {
        Self {
            tokens: HashMap::new(),
            sessions: HashMap::new(),
            artifacts: HashMap::new(),
            baota_locks: HashMap::new(),
            stats: HashMap::new(),
            #[cfg(not(mobile))]
            listener: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct ServerMcpService {
    repository: JsonRepository<ServerMcpPersistedConfig>,
    config: Arc<RwLock<ServerMcpPersistedConfig>>,
    runtime: Arc<RwLock<ServerMcpRuntime>>,
    write_lock: Arc<Mutex<()>>,
    credentials: CredentialService,
    profiles: ProfileService,
    ssh: ServerSessionManager,
    bastion: BastionSessionBridge,
    baota_auth: BaotaAuthManager,
    baota_sessions: BaotaSessionManager,
    policy: AgentPolicyService,
    cloud_policy: CloudPolicyService,
    audit: AgentAuditService,
}

impl ServerMcpService {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        config_path: impl Into<PathBuf>,
        credentials: CredentialService,
        profiles: ProfileService,
        ssh: ServerSessionManager,
        bastion: BastionSessionBridge,
        baota_auth: BaotaAuthManager,
        baota_sessions: BaotaSessionManager,
        policy: AgentPolicyService,
        cloud_policy: CloudPolicyService,
        audit: AgentAuditService,
    ) -> Self {
        Self {
            repository: JsonRepository::new(config_path),
            config: Arc::new(RwLock::new(ServerMcpPersistedConfig::default())),
            runtime: Arc::new(RwLock::new(ServerMcpRuntime::default())),
            write_lock: Arc::new(Mutex::new(())),
            credentials,
            profiles,
            ssh,
            bastion,
            baota_auth,
            baota_sessions,
            policy,
            cloud_policy,
            audit,
        }
    }

    pub(crate) async fn load_and_start(&self) -> AppResult<()> {
        let loaded = self.repository.load_or_default().await?;
        let mut hydrated_tokens: Vec<(Uuid, Zeroizing<String>)> = Vec::new();
        for (&profile_id, entry) in &loaded.servers {
            if entry.enabled && entry.persist_token && self.credentials.is_vault_unlocked() {
                if let Ok(Some(token)) = self
                    .credentials
                    .get_stored_secret(profile_id, CredentialKind::ServerMcpToken)
                    .await
                {
                    hydrated_tokens.push((profile_id, token));
                }
            }
        }

        let has_enabled = loaded.servers.values().any(|entry| entry.enabled);
        *self.config.write().await = loaded;

        {
            let mut runtime = self.runtime.write().await;
            for (profile_id, token) in hydrated_tokens {
                runtime.tokens.insert(profile_id, token);
            }
        }

        if has_enabled {
            if let Err(error) = self.ensure_listener_running(true).await {
                tracing::warn!(
                    error_code = error.code(),
                    "could not start local server MCP listener on startup"
                );
            }
        }
        Ok(())
    }

    pub(crate) async fn list_statuses(&self) -> AppResult<Vec<ServerMcpEndpointStatus>> {
        let profiles = self.profiles.list().await?;
        let mut results = Vec::with_capacity(profiles.len());
        for profile in profiles {
            results.push(self.build_status(&profile).await);
        }
        Ok(results)
    }

    pub(crate) async fn status_for_profile(
        &self,
        profile_id: Uuid,
    ) -> AppResult<ServerMcpEndpointStatus> {
        let profile = self.profiles.get(profile_id).await?;
        self.hydrate_persistent_token_if_ready(profile_id).await;
        Ok(self.build_status(&profile).await)
    }

    pub(crate) async fn configure_server(
        &self,
        request: ServerMcpConfigureRequest,
    ) -> AppResult<ServerMcpEndpointStatus> {
        #[cfg(mobile)]
        {
            let _ = request;
            return Err(AppError::McpServerUnsupportedPlatform);
        }

        #[cfg(not(mobile))]
        {
            let _guard = self.write_lock.lock().await;
            let profile = self.profiles.get(request.profile_id).await?;
            if !is_supported_route(&profile.connection_route) {
                return Err(AppError::McpServerUnsupportedRoute);
            }

            let normalized_alias = match request.alias {
                Some(raw) => Some(normalize_alias(Some(raw))?),
                None => None,
            };
            let now = now_epoch_ms();
            if request.enabled {
                let token = self
                    .resolve_or_create_token(request.profile_id, request.persist_token)
                    .await?;
                {
                    let mut runtime = self.runtime.write().await;
                    runtime.tokens.insert(request.profile_id, token);
                }
            } else {
                // Disabling stops serving requests immediately and purges ephemeral artifacts.
                // Persistent Vault token is preserved unless explicitly rotated or profile deleted,
                // so toggling back on keeps the user's Codex config intact.
                let mut runtime = self.runtime.write().await;
                if !request.persist_token {
                    runtime.tokens.remove(&request.profile_id);
                }
                purge_profile_runtime_ephemeral(&mut runtime, request.profile_id);
                if !request.persist_token && self.credentials.is_vault_unlocked() {
                    let _ = self
                        .credentials
                        .forget(request.profile_id, CredentialKind::ServerMcpToken)
                        .await;
                }
            }

            let any_enabled = {
                let mut config = self.config.write().await;
                let existing = config.servers.get(&request.profile_id).cloned();
                let created_at = existing
                    .as_ref()
                    .map(|e| e.created_at_epoch_ms)
                    .unwrap_or(now);
                let alias = match normalized_alias {
                    Some(explicit) => explicit,
                    None => existing.as_ref().and_then(|e| e.alias.clone()),
                };
                let capabilities = request
                    .capabilities
                    .map(ServerMcpCapabilities::normalized)
                    .or_else(|| existing.as_ref().map(|e| e.capabilities))
                    .unwrap_or_default();
                config.servers.insert(
                    request.profile_id,
                    ServerMcpExposureConfig {
                        enabled: request.enabled,
                        persist_token: request.persist_token,
                        alias,
                        capabilities,
                        created_at_epoch_ms: created_at,
                        updated_at_epoch_ms: now,
                    },
                );
                self.repository.save_atomic(&*config).await?;
                config.servers.values().any(|entry| entry.enabled)
            };

            if any_enabled {
                self.ensure_listener_running(true).await?;
            } else {
                self.stop_listener().await;
            }

            Ok(self.build_status(&profile).await)
        }
    }

    pub(crate) async fn rotate_token(
        &self,
        profile_id: Uuid,
    ) -> AppResult<ServerMcpEndpointStatus> {
        #[cfg(mobile)]
        {
            let _ = profile_id;
            return Err(AppError::McpServerUnsupportedPlatform);
        }

        #[cfg(not(mobile))]
        {
            let _guard = self.write_lock.lock().await;
            let profile = self.profiles.get(profile_id).await?;
            let persist_token = {
                let config = self.config.read().await;
                config
                    .servers
                    .get(&profile_id)
                    .map(|entry| entry.persist_token)
                    .unwrap_or(true)
            };

            let new_token = generate_server_mcp_token()?;
            if persist_token {
                self.ensure_vault_ready_for_persistent_token().await?;
                self.credentials
                    .remember(
                        profile_id,
                        CredentialKind::ServerMcpToken,
                        new_token.clone(),
                    )
                    .await?;
            }

            {
                let mut runtime = self.runtime.write().await;
                runtime.tokens.insert(profile_id, new_token);
                purge_profile_runtime_ephemeral(&mut runtime, profile_id);
            }

            {
                let mut config = self.config.write().await;
                if let Some(entry) = config.servers.get_mut(&profile_id) {
                    entry.updated_at_epoch_ms = now_epoch_ms();
                    self.repository.save_atomic(&*config).await?;
                }
            }

            Ok(self.build_status(&profile).await)
        }
    }

    pub(crate) async fn reveal_token(&self, profile_id: Uuid) -> AppResult<ServerMcpTokenReveal> {
        #[cfg(mobile)]
        {
            let _ = profile_id;
            return Err(AppError::McpServerUnsupportedPlatform);
        }

        #[cfg(not(mobile))]
        {
            let _ = self.profiles.get(profile_id).await?;
            self.hydrate_persistent_token_if_ready(profile_id).await;

            let (enabled, persist_token, preferred_port) = {
                let config = self.config.read().await;
                let entry = config
                    .servers
                    .get(&profile_id)
                    .ok_or(AppError::InvalidOperation)?;
                (entry.enabled, entry.persist_token, config.preferred_port)
            };
            if !enabled {
                return Err(AppError::InvalidOperation);
            }

            let (token, port) = {
                let runtime = self.runtime.read().await;
                let token = runtime.tokens.get(&profile_id).cloned().ok_or(
                    if persist_token && !self.credentials.is_vault_unlocked() {
                        AppError::VaultLocked
                    } else {
                        AppError::CredentialNotFound
                    },
                )?;
                let port = runtime
                    .listener
                    .as_ref()
                    .map(|l| l.port)
                    .unwrap_or(preferred_port);
                (token, port)
            };

            Ok(ServerMcpTokenReveal {
                profile_id,
                endpoint_url: endpoint_url(port, profile_id),
                token: token.as_str().to_owned(),
                persist_token,
            })
        }
    }

    pub(crate) async fn update_port(&self, port: u16) -> AppResult<u16> {
        #[cfg(mobile)]
        {
            let _ = port;
            return Err(AppError::McpServerUnsupportedPlatform);
        }

        #[cfg(not(mobile))]
        {
            let port = validate_port(port)?;
            let _guard = self.write_lock.lock().await;
            let any_enabled = {
                let mut config = self.config.write().await;
                config.preferred_port = port;
                self.repository.save_atomic(&*config).await?;
                config.servers.values().any(|entry| entry.enabled)
            };

            if any_enabled {
                self.stop_listener().await;
                self.ensure_listener_running(false).await?;
            }
            Ok(port)
        }
    }

    pub(crate) async fn cleanup_profile(&self, profile_id: Uuid) {
        let _guard = self.write_lock.lock().await;
        let any_enabled = {
            let mut config = self.config.write().await;
            let removed = config.servers.remove(&profile_id).is_some();
            if removed {
                let _ = self.repository.save_atomic(&*config).await;
            }
            config.servers.values().any(|entry| entry.enabled)
        };
        {
            let mut runtime = self.runtime.write().await;
            runtime.tokens.remove(&profile_id);
            runtime.stats.remove(&profile_id);
            purge_profile_runtime_ephemeral(&mut runtime, profile_id);
        }
        if !any_enabled {
            self.stop_listener().await;
        }
    }

    pub(crate) async fn shutdown(&self) {
        self.stop_listener().await;
        let mut runtime = self.runtime.write().await;
        runtime.tokens.clear();
        runtime.sessions.clear();
        runtime.artifacts.clear();
        runtime.stats.clear();
    }

    async fn hydrate_persistent_token_if_ready(&self, profile_id: Uuid) {
        let needs_hydrate = {
            let config = self.config.read().await;
            let runtime = self.runtime.read().await;
            config
                .servers
                .get(&profile_id)
                .is_some_and(|e| e.enabled && e.persist_token)
                && !runtime.tokens.contains_key(&profile_id)
                && self.credentials.is_vault_unlocked()
        };
        if !needs_hydrate {
            return;
        }
        if let Ok(Some(token)) = self
            .credentials
            .get_stored_secret(profile_id, CredentialKind::ServerMcpToken)
            .await
        {
            self.runtime.write().await.tokens.insert(profile_id, token);
            let _ = self.ensure_listener_running(true).await;
        }
    }

    #[cfg(not(mobile))]
    async fn ensure_vault_ready_for_persistent_token(&self) -> AppResult<()> {
        if self.credentials.is_vault_unlocked() {
            return Ok(());
        }
        if !self.credentials.is_vault_initialized() {
            match self.credentials.initialize_with_platform_key().await {
                Ok(()) => return Ok(()),
                Err(_) => return Err(AppError::VaultLocked),
            }
        }
        if self.credentials.auto_unlock().await.unwrap_or(false) {
            return Ok(());
        }
        Err(AppError::VaultLocked)
    }

    #[cfg(not(mobile))]
    async fn resolve_or_create_token(
        &self,
        profile_id: Uuid,
        persist_token: bool,
    ) -> AppResult<Zeroizing<String>> {
        if persist_token {
            self.ensure_vault_ready_for_persistent_token().await?;
            if let Some(existing) = self
                .credentials
                .get_stored_secret(profile_id, CredentialKind::ServerMcpToken)
                .await?
            {
                return Ok(existing);
            }
            // Reuse existing in-memory token if switching from ephemeral -> persistent, else generate new.
            let candidate = {
                let runtime = self.runtime.read().await;
                runtime.tokens.get(&profile_id).cloned()
            };
            let token = match candidate {
                Some(existing) => existing,
                None => generate_server_mcp_token()?,
            };
            self.credentials
                .remember(profile_id, CredentialKind::ServerMcpToken, token.clone())
                .await?;
            Ok(token)
        } else {
            if self.credentials.is_vault_unlocked() {
                let _ = self
                    .credentials
                    .forget(profile_id, CredentialKind::ServerMcpToken)
                    .await;
            }
            let existing = {
                let runtime = self.runtime.read().await;
                runtime.tokens.get(&profile_id).cloned()
            };
            match existing {
                Some(token) => Ok(token),
                None => generate_server_mcp_token(),
            }
        }
    }

    async fn ensure_listener_running(&self, fallback_ephemeral: bool) -> AppResult<()> {
        #[cfg(mobile)]
        {
            let _ = fallback_ephemeral;
            Ok(())
        }
        #[cfg(not(mobile))]
        {
            {
                let runtime = self.runtime.read().await;
                if runtime.listener.is_some() {
                    return Ok(());
                }
            }
            let preferred_port = self.config.read().await.preferred_port;
            let handler: Arc<dyn ServerMcpHttpAuth> = Arc::new(self.clone());
            let handle =
                start_loopback_listener(preferred_port, fallback_ephemeral, handler).await?;
            self.runtime.write().await.listener = Some(handle);
            Ok(())
        }
    }

    async fn stop_listener(&self) {
        #[cfg(not(mobile))]
        {
            let handle = self.runtime.write().await.listener.take();
            if let Some(listener) = handle {
                listener.stop();
            }
        }
    }

    async fn active_session(&self, profile_id: Uuid) -> Option<SessionId> {
        if let Some(session_id) = self.ssh.active_session_for_profile(profile_id).await {
            return Some(session_id);
        }
        self.bastion.active_session_for_profile(profile_id).await
    }

    async fn is_profile_session_connected(&self, profile: &ServerProfile) -> bool {
        if matches!(profile.connection_route, ConnectionRoute::BaotaPanel { .. }) {
            return self
                .baota_sessions
                .active_session_for_profile(profile.id)
                .await
                .is_some()
                && self.baota_auth.get_cached(profile.id).await.is_some();
        }
        self.active_session(profile.id).await.is_some()
    }

    async fn baota_exec_lock(&self, profile_id: Uuid) -> Arc<Mutex<()>> {
        let mut runtime = self.runtime.write().await;
        Arc::clone(
            runtime
                .baota_locks
                .entry(profile_id)
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    async fn require_baota_context(
        &self,
        profile: &ServerProfile,
    ) -> Result<
        (
            ParsedBaotaUrl,
            crate::baota::CachedBaotaAuth,
            Option<String>,
        ),
        McpToolFailure,
    > {
        let ConnectionRoute::BaotaPanel {
            ref panel_url,
            ref tls_fingerprint,
            ..
        } = profile.connection_route
        else {
            return Err(McpToolFailure::from(AppError::InvalidProfile));
        };
        if self
            .baota_sessions
            .active_session_for_profile(profile.id)
            .await
            .is_none()
        {
            return Err(McpToolFailure::new(
                "SESSION_NOT_CONNECTED",
                "Baota server is not connected in Runory. Connect the Baota terminal session in Runory first; MCP never reconnects silently.",
            ));
        }
        let auth = self
            .baota_auth
            .get_cached(profile.id)
            .await
            .ok_or_else(|| McpToolFailure::from(AppError::BaotaAuthExpired))?;
        let parsed = parse_baota_panel_url(panel_url).map_err(McpToolFailure::from)?;
        let pin = self
            .baota_auth
            .effective_tls_pin(profile.id, tls_fingerprint.as_deref())
            .await;
        Ok((parsed, auth, pin))
    }

    async fn build_status(&self, profile: &ServerProfile) -> ServerMcpEndpointStatus {
        let supported = is_supported_route(&profile.connection_route);
        let platform_supported = cfg!(not(mobile));
        let session_connected = self.is_profile_session_connected(profile).await;

        let (enabled, persist_token, alias, capabilities, preferred_port) = {
            let config = self.config.read().await;
            let entry = config.servers.get(&profile.id);
            (
                entry.is_some_and(|e| e.enabled),
                entry.map(|e| e.persist_token).unwrap_or(true),
                entry.and_then(|e| e.alias.clone()),
                entry.map(|e| e.capabilities).unwrap_or_default(),
                config.preferred_port,
            )
        };

        let vault_initialized = self.credentials.is_vault_initialized();
        let vault_unlocked = self.credentials.is_vault_unlocked();

        let (has_token, listening_port, stats) = {
            let runtime = self.runtime.read().await;
            let has_token = runtime.tokens.contains_key(&profile.id);
            #[cfg(not(mobile))]
            let listening_port = runtime.listener.as_ref().map(|l| l.port);
            #[cfg(mobile)]
            let listening_port: Option<u16> = None;
            let stats = runtime.stats.get(&profile.id).copied().unwrap_or_default();
            (has_token, listening_port, stats)
        };

        let token_locked = enabled && persist_token && !has_token && !vault_unlocked;
        let endpoint = if enabled {
            listening_port.map(|port| endpoint_url(port, profile.id))
        } else {
            None
        };

        ServerMcpEndpointStatus {
            profile_id: profile.id,
            supported,
            platform_supported,
            enabled,
            persist_token,
            alias,
            capabilities,
            vault_initialized,
            vault_unlocked,
            has_token,
            token_locked,
            listener_running: listening_port.is_some(),
            preferred_port,
            listening_port,
            endpoint_url: endpoint,
            session_connected,
            total_requests: stats.total_requests,
            last_request_at_epoch_ms: stats.last_request_at_epoch_ms,
        }
    }

    async fn record_request_hit(&self, profile_id: Uuid) {
        let mut runtime = self.runtime.write().await;
        let stats = runtime.stats.entry(profile_id).or_default();
        stats.total_requests = stats.total_requests.saturating_add(1);
        stats.last_request_at_epoch_ms = Some(now_epoch_ms());
    }

    async fn artifact_store_for(&self, profile_id: Uuid) -> Arc<InMemoryArtifactStore> {
        let mut runtime = self.runtime.write().await;
        Arc::clone(
            runtime
                .artifacts
                .entry(profile_id)
                .or_insert_with(|| Arc::new(InMemoryArtifactStore::default())),
        )
    }

    async fn authorize_access(
        &self,
        profile: &ServerProfile,
        tool: NativeToolName,
        risk_level: RiskLevel,
        resource_impact: ResourceImpact,
    ) -> Result<(u64, String), McpToolFailure> {
        // Cloud organization policy must authorize AI execution before any remote access.
        self.cloud_policy
            .authorize(profile.id, CloudPolicyAction::AiExecute)
            .await
            .map_err(McpToolFailure::from)?;

        let evaluation = self
            .policy
            .evaluate(&PolicyEvaluationRequest {
                target: PolicyTarget {
                    server_id: profile.id,
                    group_id: profile.group_id,
                    environment: profile.environment.clone(),
                },
                tool,
                risk_level,
                resource_impact,
                target_count: 1,
                execution_strategy: PolicyExecutionStrategy::Sequential,
                source: PolicyInvocationSource::Mcp,
            })
            .await
            .map_err(McpToolFailure::from)?;

        if evaluation.decision == PolicyDecision::Deny {
            return Err(McpToolFailure::new(
                "MCP_POLICY_DENIED",
                format!(
                    "Policy denied external MCP read access: {}",
                    evaluation.reason
                ),
            ));
        }

        Ok((
            evaluation.policy_version,
            format!("{:?}", evaluation.decision).to_ascii_lowercase(),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_audit(
        &self,
        profile: &ServerProfile,
        run_id: Uuid,
        primitive: &str,
        action_digest_input: &str,
        risk_tier: &str,
        policy_version: u64,
        policy_decision: &str,
        exit_code: Option<u32>,
        duration_ms: u64,
        error_code: Option<&str>,
    ) {
        let record = AgentAuditRecord {
            audit_id: Uuid::new_v4(),
            timestamp_epoch_ms: now_epoch_ms(),
            run_id,
            target_profile_id: profile.id,
            environment: profile.environment.clone(),
            primitive: primitive.to_owned(),
            action_sha256: sha256_hex(action_digest_input.as_bytes()),
            risk_tier: risk_tier.to_owned(),
            policy_version,
            policy_decision: policy_decision.to_owned(),
            approval_outcome: None,
            exit_code,
            duration_ms,
            error_code: error_code.map(ToOwned::to_owned),
        };
        if let Err(error) = self.audit.record(record).await {
            tracing::warn!(
                profile_id = %profile.id,
                error_code = error.code(),
                "failed to persist external MCP audit record"
            );
        }
    }

    async fn require_connected_session(
        &self,
        profile_id: Uuid,
    ) -> Result<SessionId, McpToolFailure> {
        self.active_session(profile_id).await.ok_or_else(|| {
            McpToolFailure::new(
                "SESSION_NOT_CONNECTED",
                "Server is not connected in Runory. Connect the SSH session in Runory first; MCP never reconnects silently.",
            )
        })
    }
}

fn purge_profile_runtime_ephemeral(runtime: &mut ServerMcpRuntime, profile_id: Uuid) {
    runtime.artifacts.remove(&profile_id);
    runtime.baota_locks.remove(&profile_id);
    runtime
        .sessions
        .retain(|_, owner_profile_id| *owner_profile_id != profile_id);
}

fn truncate_utf8_preview(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n...[truncated, {} total bytes; inspect via server_inspect_artifact]",
        &text[..end],
        text.len()
    )
}

/// Checks if a shell command using `sudo` explicitly passes `-n` / `--non-interactive`.
fn has_noninteractive_sudo(command: &str) -> bool {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    for (idx, token) in tokens.iter().enumerate() {
        let base = token.rsplit('/').next().unwrap_or(token);
        if base == "sudo" {
            let mut found_noninteractive = false;
            for flag in tokens.iter().skip(idx + 1) {
                if !flag.starts_with('-') {
                    break;
                }
                if *flag == "-n"
                    || *flag == "--non-interactive"
                    || (flag.starts_with('-') && !flag.starts_with("--") && flag.contains('n'))
                {
                    found_noninteractive = true;
                    break;
                }
            }
            if !found_noninteractive {
                return false;
            }
        }
    }
    true
}

#[cfg(not(mobile))]
#[async_trait]
impl ServerMcpHttpAuth for ServerMcpService {
    async fn verify_bearer(&self, profile_id: Uuid, bearer_token: &str) -> bool {
        let enabled = {
            let config = self.config.read().await;
            config
                .servers
                .get(&profile_id)
                .is_some_and(|entry| entry.enabled)
        };
        if !enabled {
            return false;
        }
        let runtime = self.runtime.read().await;
        let Some(expected) = runtime.tokens.get(&profile_id) else {
            return false;
        };
        constant_time_token_eq(expected.as_str(), bearer_token)
    }

    async fn register_session(&self, profile_id: Uuid) -> Uuid {
        let session_id = Uuid::new_v4();
        let mut runtime = self.runtime.write().await;
        // Keep session map bounded in memory.
        if runtime.sessions.len() >= 256 {
            runtime.sessions.clear();
        }
        runtime.sessions.insert(session_id, profile_id);
        session_id
    }

    async fn resolve_session_scope(&self, profile_id: Uuid, header: Option<&str>) -> Option<Uuid> {
        let Some(raw) = header.map(str::trim).filter(|s| !s.is_empty()) else {
            // Allow stateless clients (or initial `initialize`) without a session header.
            return Some(profile_id);
        };
        let parsed = Uuid::parse_str(raw).ok()?;
        let runtime = self.runtime.read().await;
        match runtime.sessions.get(&parsed) {
            Some(owner) if *owner == profile_id => Some(parsed),
            _ => None,
        }
    }

    async fn close_session(&self, profile_id: Uuid, session_id: Uuid) {
        let mut runtime = self.runtime.write().await;
        let removed =
            matches!(runtime.sessions.get(&session_id), Some(owner) if *owner == profile_id);
        if removed {
            runtime.sessions.remove(&session_id);
            let still_has_sessions = runtime.sessions.values().any(|owner| *owner == profile_id);
            if !still_has_sessions {
                runtime.artifacts.remove(&profile_id);
            }
        }
    }
}

#[async_trait]
impl ServerMcpBackend for ServerMcpService {
    async fn capabilities(&self, profile_id: Uuid) -> ServerMcpCapabilities {
        self.config
            .read()
            .await
            .servers
            .get(&profile_id)
            .map(|entry| entry.capabilities)
            .unwrap_or_default()
    }

    async fn server_info(&self, profile_id: Uuid) -> Result<Value, McpToolFailure> {
        self.record_request_hit(profile_id).await;
        let started = Instant::now();
        let profile = self
            .profiles
            .get(profile_id)
            .await
            .map_err(McpToolFailure::from)?;
        let (policy_version, policy_decision) = self
            .authorize_access(
                &profile,
                NativeToolName::SystemInfo,
                RiskLevel::R0,
                ResourceImpact::Low,
            )
            .await?;
        let connected = self.is_profile_session_connected(&profile).await;
        let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        self.record_audit(
            &profile,
            profile_id,
            "mcp_server.resource.info",
            "runory://server/info",
            "l0_safe_read",
            policy_version,
            &policy_decision,
            Some(0),
            duration_ms,
            None,
        )
        .await;
        let (route_kind, panel_url) = match &profile.connection_route {
            ConnectionRoute::BaotaPanel { panel_url, .. } => ("baota", Some(panel_url.as_str())),
            ConnectionRoute::JumpHost { .. } => ("jump_host", None),
            ConnectionRoute::Bastion { .. } => ("bastion", None),
            ConnectionRoute::Direct => ("direct", None),
        };
        Ok(json!({
            "profileId": profile.id,
            "name": profile.name,
            "host": profile.host,
            "port": profile.port,
            "username": profile.username,
            "connectionRoute": route_kind,
            "panelUrl": panel_url,
            "environment": profile.environment,
            "osDistribution": profile.os_distribution.map(|d| d.display_label()),
            "sessionConnected": connected,
            "accessMode": "read-only"
        }))
    }

    async fn server_metrics(&self, profile_id: Uuid) -> Result<Value, McpToolFailure> {
        self.record_request_hit(profile_id).await;
        let started = Instant::now();
        let profile = self
            .profiles
            .get(profile_id)
            .await
            .map_err(McpToolFailure::from)?;
        let caps = self.capabilities(profile_id).await;
        if !caps.metrics {
            self.record_audit(
                &profile,
                profile_id,
                "mcp_server.resource.metrics",
                "runory://server/metrics",
                "l0_safe_read",
                0,
                "deny",
                None,
                0,
                Some("MCP_CAPABILITY_DISABLED"),
            )
            .await;
            return Err(McpToolFailure::new(
                "MCP_CAPABILITY_DISABLED",
                "Server metrics resource is disabled for this MCP endpoint.",
            ));
        }
        let (policy_version, policy_decision) = self
            .authorize_access(
                &profile,
                NativeToolName::SystemInfo,
                RiskLevel::R0,
                ResourceImpact::Low,
            )
            .await?;
        let outcome = if matches!(profile.connection_route, ConnectionRoute::BaotaPanel { .. }) {
            let (parsed, auth, pin) = self.require_baota_context(&profile).await?;
            let lock = self.baota_exec_lock(profile_id).await;
            let _serial = lock.lock().await;
            match run_baota_webssh_script(
                &parsed,
                &auth,
                pin.as_deref(),
                METRICS_SCRIPT,
                Duration::from_secs(15),
            )
            .await
            {
                Ok(exec) if exec.exit_code == 90 => Err(AppError::UnsupportedRemote),
                Ok(exec) if exec.exit_code == 0 => parse_dashboard(&exec.output),
                Ok(_) => Err(AppError::ExecFailed),
                Err(error) => Err(error),
            }
        } else {
            let session_id = self.require_connected_session(profile_id).await?;
            let transport = UnifiedSessionTransport::new(&self.ssh, Some(&self.bastion));
            DashboardService::overview_with_transport(&transport, session_id).await
        };
        let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

        match outcome {
            Ok(dashboard) => {
                self.record_audit(
                    &profile,
                    profile_id,
                    "mcp_server.resource.metrics",
                    "runory://server/metrics",
                    "l0_safe_read",
                    policy_version,
                    &policy_decision,
                    Some(0),
                    duration_ms,
                    None,
                )
                .await;
                serde_json::to_value(dashboard).map_err(|_| {
                    McpToolFailure::new("SERIALIZE_ERROR", "Failed to serialize server metrics")
                })
            }
            Err(error) => {
                self.record_audit(
                    &profile,
                    profile_id,
                    "mcp_server.resource.metrics",
                    "runory://server/metrics",
                    "l0_safe_read",
                    policy_version,
                    &policy_decision,
                    None,
                    duration_ms,
                    Some(error.code()),
                )
                .await;
                Err(McpToolFailure::from(error))
            }
        }
    }

    async fn exec_readonly(
        &self,
        profile_id: Uuid,
        session_scope: Uuid,
        command: &str,
        timeout_secs: Option<u64>,
    ) -> Result<Value, McpToolFailure> {
        self.record_request_hit(profile_id).await;
        let started = Instant::now();
        let profile = self
            .profiles
            .get(profile_id)
            .await
            .map_err(McpToolFailure::from)?;
        let caps = self.capabilities(profile_id).await;
        if !caps.exec_readonly {
            self.record_audit(
                &profile,
                session_scope,
                "mcp_server.exec_readonly",
                command,
                "l0_safe_read",
                0,
                "deny",
                None,
                0,
                Some("MCP_CAPABILITY_DISABLED"),
            )
            .await;
            return Err(McpToolFailure::new(
                "MCP_CAPABILITY_DISABLED",
                "Read-only command execution is disabled for this server's MCP endpoint.",
            ));
        }

        let classification = classify_shell_command(command);
        let risk_tier = classification.tier.as_str();

        // Fail-Closed: only AST-proven L0/L1 read-only commands are permitted.
        if !matches!(
            classification.tier,
            ShellRiskTier::L0SafeRead | ShellRiskTier::L1SensitiveRead
        ) {
            self.record_audit(
                &profile,
                session_scope,
                "mcp_server.exec_readonly",
                command,
                risk_tier,
                0,
                "deny",
                None,
                0,
                Some("MCP_READONLY_COMMAND_DENIED"),
            )
            .await;
            return Err(McpToolFailure::new(
                "MCP_READONLY_COMMAND_DENIED",
                format!(
                    "Command denied by Fail-Closed Shell AST classifier (tier={}, reason={}). Only provably read-only commands are allowed.",
                    classification.tier.as_str(),
                    classification.reason
                ),
            ));
        }

        if classification.uses_sudo {
            if !caps.allow_noninteractive_sudo {
                self.record_audit(
                    &profile,
                    session_scope,
                    "mcp_server.exec_readonly",
                    command,
                    risk_tier,
                    0,
                    "deny",
                    None,
                    0,
                    Some("MCP_SUDO_DISABLED"),
                )
                .await;
                return Err(McpToolFailure::new(
                    "MCP_SUDO_DISABLED",
                    "Non-interactive sudo is disabled for this server's MCP endpoint. Enable it in Runory MCP settings if needed.",
                ));
            }
            if !has_noninteractive_sudo(command) {
                self.record_audit(
                    &profile,
                    session_scope,
                    "mcp_server.exec_readonly",
                    command,
                    risk_tier,
                    0,
                    "deny",
                    None,
                    0,
                    Some("MCP_INTERACTIVE_SUDO_DENIED"),
                )
                .await;
                return Err(McpToolFailure::new(
                    "MCP_INTERACTIVE_SUDO_DENIED",
                    "Interactive sudo is not permitted over read-only MCP. Use non-interactive 'sudo -n ...' or run without sudo.",
                ));
            }
        }

        let policy_risk = match classification.tier {
            ShellRiskTier::L0SafeRead => RiskLevel::R0,
            _ => RiskLevel::R1,
        };
        let (policy_version, policy_decision) = self
            .authorize_access(
                &profile,
                NativeToolName::TerminalExecReadonly,
                policy_risk,
                ResourceImpact::Low,
            )
            .await?;

        let artifacts = self.artifact_store_for(profile_id).await;
        let max_timeout = caps
            .max_exec_timeout_secs
            .clamp(1, MAX_READONLY_EXEC_TIMEOUT_SECS);
        let effective_timeout = timeout_secs
            .unwrap_or(DEFAULT_READONLY_EXEC_TIMEOUT_SECS.min(max_timeout))
            .clamp(1, max_timeout);

        if matches!(profile.connection_route, ConnectionRoute::BaotaPanel { .. }) {
            let (parsed, auth, pin) = self.require_baota_context(&profile).await?;
            let lock = self.baota_exec_lock(profile_id).await;
            let _serial = lock.lock().await;
            let baota_result = run_baota_webssh_script(
                &parsed,
                &auth,
                pin.as_deref(),
                command,
                Duration::from_secs(effective_timeout),
            )
            .await;
            let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            return match baota_result {
                Ok(exec_out) => {
                    let (redacted, _) = redact_text(&exec_out.output);
                    let artifact = if redacted.len() > INLINE_OUTPUT_LIMIT_BYTES {
                        store_large_output(
                            artifacts.as_ref(),
                            profile_id,
                            Uuid::new_v4(),
                            "exec.run",
                            "Large Baota command output offloaded to ephemeral artifact",
                            &redacted,
                            now_epoch_ms(),
                        )
                        .ok()
                        .map(|stored| artifact_reference(&stored))
                    } else {
                        None
                    };
                    self.record_audit(
                        &profile,
                        session_scope,
                        "mcp_server.exec_readonly",
                        command,
                        risk_tier,
                        policy_version,
                        &policy_decision,
                        Some(exec_out.exit_code),
                        duration_ms,
                        None,
                    )
                    .await;
                    Ok(json!({
                        "exitCode": exec_out.exit_code,
                        "stdout": truncate_utf8_preview(&redacted, INLINE_OUTPUT_LIMIT_BYTES),
                        "stderr": "",
                        "durationMs": exec_out.duration_ms,
                        "riskTier": risk_tier,
                        "transport": "baota-webssh",
                        "artifact": artifact
                    }))
                }
                Err(error) => {
                    self.record_audit(
                        &profile,
                        session_scope,
                        "mcp_server.exec_readonly",
                        command,
                        risk_tier,
                        policy_version,
                        &policy_decision,
                        None,
                        duration_ms,
                        Some(error.code()),
                    )
                    .await;
                    Err(McpToolFailure::from(error))
                }
            };
        }

        let session_id = self.require_connected_session(profile_id).await?;
        let transport = UnifiedSessionTransport::new(&self.ssh, Some(&self.bastion));
        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let bounded_timeout = Some(effective_timeout);

        let result = exec_run(
            &transport,
            artifacts.as_ref(),
            profile_id,
            session_id,
            profile_id,
            command,
            bounded_timeout,
            cancel_rx,
        )
        .await;
        let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

        match result {
            Ok(exec_result) => {
                self.record_audit(
                    &profile,
                    session_scope,
                    "mcp_server.exec_readonly",
                    command,
                    risk_tier,
                    policy_version,
                    &policy_decision,
                    Some(exec_result.exit_code),
                    duration_ms,
                    None,
                )
                .await;
                Ok(json!({
                    "exitCode": exec_result.exit_code,
                    "stdout": exec_result.stdout_preview,
                    "stderr": exec_result.stderr_preview,
                    "durationMs": exec_result.duration_ms,
                    "riskTier": risk_tier,
                    "artifact": exec_result.artifact
                }))
            }
            Err(error) => {
                self.record_audit(
                    &profile,
                    session_scope,
                    "mcp_server.exec_readonly",
                    command,
                    risk_tier,
                    policy_version,
                    &policy_decision,
                    None,
                    duration_ms,
                    Some(error.code()),
                )
                .await;
                Err(McpToolFailure::from(error))
            }
        }
    }

    async fn read_file(
        &self,
        profile_id: Uuid,
        session_scope: Uuid,
        path: &str,
        start_line: Option<usize>,
        line_count: Option<usize>,
    ) -> Result<Value, McpToolFailure> {
        self.record_request_hit(profile_id).await;
        let started = Instant::now();
        let profile = self
            .profiles
            .get(profile_id)
            .await
            .map_err(McpToolFailure::from)?;
        if !self.capabilities(profile_id).await.read_file {
            self.record_audit(
                &profile,
                session_scope,
                "mcp_server.read_file",
                path,
                "l0_safe_read",
                0,
                "deny",
                None,
                0,
                Some("MCP_CAPABILITY_DISABLED"),
            )
            .await;
            return Err(McpToolFailure::new(
                "MCP_CAPABILITY_DISABLED",
                "File reading is disabled for this server's MCP endpoint.",
            ));
        }

        if is_blocked_secret_file(path) {
            self.record_audit(
                &profile,
                session_scope,
                "mcp_server.read_file",
                path,
                "l2_controlled_write",
                0,
                "deny",
                None,
                0,
                Some("MCP_SECRET_FILE_BLOCKED"),
            )
            .await;
            return Err(McpToolFailure::new(
                "MCP_SECRET_FILE_BLOCKED",
                "Reading private key or shadow credential files is blocked by Runory MCP security policy.",
            ));
        }

        let (policy_version, policy_decision) = self
            .authorize_access(
                &profile,
                NativeToolName::FileInspect,
                RiskLevel::R0,
                ResourceImpact::Low,
            )
            .await?;

        let artifacts = self.artifact_store_for(profile_id).await;

        if matches!(profile.connection_route, ConnectionRoute::BaotaPanel { .. }) {
            let (parsed, auth, pin) = self.require_baota_context(&profile).await?;
            let lock = self.baota_exec_lock(profile_id).await;
            let _serial = lock.lock().await;
            let script = build_baota_read_file_script(path);
            let exec_outcome = run_baota_webssh_script(
                &parsed,
                &auth,
                pin.as_deref(),
                &script,
                Duration::from_secs(30),
            )
            .await;
            let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            let parsed_file = exec_outcome
                .and_then(|out| parse_baota_read_file_output(out.exit_code, &out.output));
            return match parsed_file {
                Ok((resolved_path, raw)) => {
                    let sha256 = sha256_hex(raw.as_bytes());
                    let total_lines = raw.lines().count();
                    let total_bytes = raw.len();
                    let (redacted, _) = redact_text(&raw);
                    let artifact = if redacted.len() > INLINE_OUTPUT_LIMIT_BYTES {
                        store_large_output(
                            artifacts.as_ref(),
                            profile_id,
                            Uuid::new_v4(),
                            "fs.read",
                            &format!("File content for {resolved_path}"),
                            &redacted,
                            now_epoch_ms(),
                        )
                        .ok()
                        .map(|stored| artifact_reference(&stored))
                    } else {
                        None
                    };
                    let numbered = slice_lines_numbered(&redacted, start_line, line_count);
                    let (safe_numbered, _) = redact_text(&numbered);
                    self.record_audit(
                        &profile,
                        session_scope,
                        "mcp_server.read_file",
                        &resolved_path,
                        "l0_safe_read",
                        policy_version,
                        &policy_decision,
                        Some(0),
                        duration_ms,
                        None,
                    )
                    .await;
                    Ok(json!({
                        "resolvedPath": resolved_path,
                        "sha256": sha256,
                        "totalLines": total_lines,
                        "totalBytes": total_bytes,
                        "startLine": start_line.unwrap_or(1).max(1),
                        "content": safe_numbered,
                        "artifact": artifact
                    }))
                }
                Err(error) => {
                    self.record_audit(
                        &profile,
                        session_scope,
                        "mcp_server.read_file",
                        path,
                        "l0_safe_read",
                        policy_version,
                        &policy_decision,
                        None,
                        duration_ms,
                        Some(error.code()),
                    )
                    .await;
                    Err(McpToolFailure::from(error))
                }
            };
        }

        let session_id = self.require_connected_session(profile_id).await?;
        let transport = UnifiedSessionTransport::new(&self.ssh, Some(&self.bastion));

        let result = fs_read(
            &transport,
            artifacts.as_ref(),
            profile_id,
            session_id,
            profile_id,
            path,
        )
        .await;
        let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

        match result {
            Ok(read_result) => {
                // If an artifact holds the full redacted file and the caller requested a line slice,
                // slice from the full redacted content so deep lines are reachable.
                let full_redacted = if let Some(ref artifact_ref) = read_result.artifact {
                    artifacts
                        .get(artifact_ref.artifact_id)
                        .ok()
                        .flatten()
                        .map(|a| a.content)
                        .unwrap_or_else(|| read_result.content_preview.clone())
                } else {
                    read_result.content_preview.clone()
                };
                let numbered = slice_lines_numbered(&full_redacted, start_line, line_count);
                let (safe_numbered, _) = redact_text(&numbered);

                self.record_audit(
                    &profile,
                    session_scope,
                    "mcp_server.read_file",
                    &read_result.resolved_path,
                    "l0_safe_read",
                    policy_version,
                    &policy_decision,
                    Some(0),
                    duration_ms,
                    None,
                )
                .await;

                Ok(json!({
                    "resolvedPath": read_result.resolved_path,
                    "sha256": read_result.sha256,
                    "totalLines": read_result.total_lines,
                    "totalBytes": read_result.total_bytes,
                    "startLine": start_line.unwrap_or(1).max(1),
                    "content": safe_numbered,
                    "artifact": read_result.artifact
                }))
            }
            Err(error) => {
                self.record_audit(
                    &profile,
                    session_scope,
                    "mcp_server.read_file",
                    path,
                    "l0_safe_read",
                    policy_version,
                    &policy_decision,
                    None,
                    duration_ms,
                    Some(error.code()),
                )
                .await;
                Err(McpToolFailure::from(error))
            }
        }
    }

    async fn list_directory(&self, profile_id: Uuid, path: &str) -> Result<Value, McpToolFailure> {
        self.record_request_hit(profile_id).await;
        let started = Instant::now();
        let profile = self
            .profiles
            .get(profile_id)
            .await
            .map_err(McpToolFailure::from)?;
        if !self.capabilities(profile_id).await.list_directory {
            self.record_audit(
                &profile,
                profile_id,
                "mcp_server.list_directory",
                path,
                "l0_safe_read",
                0,
                "deny",
                None,
                0,
                Some("MCP_CAPABILITY_DISABLED"),
            )
            .await;
            return Err(McpToolFailure::new(
                "MCP_CAPABILITY_DISABLED",
                "Directory listing is disabled for this server's MCP endpoint.",
            ));
        }
        let (policy_version, policy_decision) = self
            .authorize_access(
                &profile,
                NativeToolName::FileInspect,
                RiskLevel::R0,
                ResourceImpact::Low,
            )
            .await?;

        if matches!(profile.connection_route, ConnectionRoute::BaotaPanel { .. }) {
            let (parsed, auth, pin) = self.require_baota_context(&profile).await?;
            let lock = self.baota_exec_lock(profile_id).await;
            let _serial = lock.lock().await;
            let script = build_baota_list_dir_script(path, MAX_LIST_DIR_ENTRIES);
            let exec_outcome = run_baota_webssh_script(
                &parsed,
                &auth,
                pin.as_deref(),
                &script,
                Duration::from_secs(20),
            )
            .await;
            let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            let parsed_dir = exec_outcome.and_then(|out| {
                parse_baota_list_dir_output(out.exit_code, &out.output, MAX_LIST_DIR_ENTRIES)
            });
            return match parsed_dir {
                Ok((resolved_dir, entries, truncated)) => {
                    self.record_audit(
                        &profile,
                        profile_id,
                        "mcp_server.list_directory",
                        &resolved_dir,
                        "l0_safe_read",
                        policy_version,
                        &policy_decision,
                        Some(0),
                        duration_ms,
                        None,
                    )
                    .await;
                    Ok(json!({
                        "path": resolved_dir,
                        "entryCount": entries.len(),
                        "truncated": truncated,
                        "entries": entries
                    }))
                }
                Err(error) => {
                    self.record_audit(
                        &profile,
                        profile_id,
                        "mcp_server.list_directory",
                        path,
                        "l0_safe_read",
                        policy_version,
                        &policy_decision,
                        None,
                        duration_ms,
                        Some(error.code()),
                    )
                    .await;
                    Err(McpToolFailure::from(error))
                }
            };
        }

        let session_id = self.require_connected_session(profile_id).await?;
        let transport = UnifiedSessionTransport::new(&self.ssh, Some(&self.bastion));
        let sftp = transport
            .sftp(session_id)
            .await
            .map_err(McpToolFailure::from)?;
        let listed = sftp.list_directory(path).await;
        let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

        match listed {
            Ok(mut dir) => {
                let truncated = dir.entries.len() > MAX_LIST_DIR_ENTRIES;
                dir.entries.truncate(MAX_LIST_DIR_ENTRIES);
                self.record_audit(
                    &profile,
                    profile_id,
                    "mcp_server.list_directory",
                    &dir.path,
                    "l0_safe_read",
                    policy_version,
                    &policy_decision,
                    Some(0),
                    duration_ms,
                    None,
                )
                .await;
                Ok(json!({
                    "path": dir.path,
                    "entryCount": dir.entries.len(),
                    "truncated": truncated,
                    "entries": dir.entries
                }))
            }
            Err(error) => {
                self.record_audit(
                    &profile,
                    profile_id,
                    "mcp_server.list_directory",
                    path,
                    "l0_safe_read",
                    policy_version,
                    &policy_decision,
                    None,
                    duration_ms,
                    Some(error.code()),
                )
                .await;
                Err(McpToolFailure::from(error))
            }
        }
    }

    async fn inspect_artifact(
        &self,
        profile_id: Uuid,
        artifact_id: Uuid,
        action: &str,
        query: Option<&str>,
        offset: Option<usize>,
        max_bytes: Option<usize>,
    ) -> Result<Value, McpToolFailure> {
        self.record_request_hit(profile_id).await;
        let artifacts = self.artifact_store_for(profile_id).await;
        // Enforce strict per-server isolation: only artifacts owned by this profile_id are visible.
        let stored = artifacts
            .get(artifact_id)
            .map_err(|e| McpToolFailure::new(e.code(), "Artifact lookup failed"))?
            .filter(|item| item.run_id == profile_id)
            .ok_or_else(|| {
                McpToolFailure::new(
                    "ARTIFACT_NOT_FOUND",
                    "Artifact was not found for this server",
                )
            })?;

        match action {
            "search" => {
                let q = query.unwrap_or("");
                let hits = artifact_search(artifacts.as_ref(), artifact_id, q)
                    .map_err(|e| McpToolFailure::new(e.code(), "Artifact search failed"))?;
                Ok(json!({
                    "artifactId": stored.id,
                    "totalBytes": stored.byte_len,
                    "hits": hits.into_iter().map(|h| json!({
                        "lineNumber": h.line_number,
                        "line": h.line
                    })).collect::<Vec<_>>()
                }))
            }
            "read" => {
                let slice = artifact_read(
                    artifacts.as_ref(),
                    artifact_id,
                    offset.unwrap_or(0),
                    max_bytes.unwrap_or(4096),
                )
                .map_err(|e| McpToolFailure::new(e.code(), "Artifact read failed"))?;
                Ok(json!({
                    "artifactId": stored.id,
                    "totalBytes": stored.byte_len,
                    "offset": offset.unwrap_or(0),
                    "content": slice
                }))
            }
            "tail" => {
                let slice =
                    artifact_tail(artifacts.as_ref(), artifact_id, max_bytes.unwrap_or(4096))
                        .map_err(|e| McpToolFailure::new(e.code(), "Artifact tail failed"))?;
                Ok(json!({
                    "artifactId": stored.id,
                    "totalBytes": stored.byte_len,
                    "content": slice
                }))
            }
            _ => Err(McpToolFailure::new(
                "INVALID_ARTIFACT_ACTION",
                "Action must be 'search', 'read', or 'tail'",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::PortableCredentialVault;
    use crate::domain::{AuthMethod, ConnectionRoute, CreateProfileRequest};
    use crate::groups::GroupRepository;
    use crate::profiles::ProfileRepository;
    use crate::storage::CatalogDatabase;

    #[test]
    fn detects_interactive_vs_noninteractive_sudo() {
        assert!(has_noninteractive_sudo("ps aux"));
        assert!(has_noninteractive_sudo("sudo -n ss -tulnp"));
        assert!(has_noninteractive_sudo("sudo --non-interactive nginx -t"));
        assert!(has_noninteractive_sudo("sudo -nu www-data ls /var/www"));
        assert!(!has_noninteractive_sudo("sudo ss -tulnp"));
        assert!(!has_noninteractive_sudo("sudo -u root cat /var/log/syslog"));
        assert!(!has_noninteractive_sudo("/usr/bin/sudo journalctl -n 20"));
    }

    async fn build_test_harness(
        dir: &tempfile::TempDir,
    ) -> (ServerMcpService, Uuid, AgentAuditService, CredentialService) {
        let vault = Arc::new(PortableCredentialVault::new(dir.path().join("test.vault")));
        let credentials = CredentialService::new(vault);
        credentials
            .unlock("test-master-password-123".to_owned())
            .await
            .expect("unlock vault");

        let db = CatalogDatabase::open(dir.path().join("runory.db")).expect("db");
        let profile_repo = ProfileRepository::new(db.clone());
        let group_repo = GroupRepository::new(db);
        let profiles = ProfileService::new(profile_repo, group_repo, Arc::new(Mutex::new(())));
        let profile = profiles
            .create(CreateProfileRequest {
                name: "prod-api".into(),
                host: "10.0.0.10".into(),
                port: 22,
                username: "ops".into(),
                group_id: None,
                auth_method: AuthMethod::Password,
                key_source: None,
                connection_route: ConnectionRoute::Direct,
            })
            .await
            .expect("create profile");

        let audit = AgentAuditService::at_path(dir.path().join("agent-audit.json"));
        let policy = AgentPolicyService::default();
        let cloud_policy =
            CloudPolicyService::at_path(dir.path().join("cloud-policy.json")).expect("cloud");
        let service = ServerMcpService::new(
            dir.path().join("server-mcp.json"),
            credentials.clone(),
            profiles,
            ServerSessionManager::default(),
            BastionSessionBridge::new(),
            BaotaAuthManager::default(),
            BaotaSessionManager::default(),
            policy,
            cloud_policy,
            audit.clone(),
        );
        (service, profile.id, audit, credentials)
    }

    #[tokio::test]
    async fn persists_fixed_vault_token_across_restart_and_enforces_readonly_guards() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (service, profile_id, audit, credentials) = build_test_harness(&dir).await;

        // 1. Enable with persistent fixed token stored in Vault, custom alias, and sudo-n enabled.
        let status = service
            .configure_server(ServerMcpConfigureRequest {
                profile_id,
                enabled: true,
                persist_token: true,
                alias: Some("Prod-Core".into()),
                capabilities: Some(ServerMcpCapabilities {
                    allow_noninteractive_sudo: true,
                    ..ServerMcpCapabilities::default()
                }),
            })
            .await
            .expect("enable");
        assert!(status.enabled);
        assert!(status.persist_token);
        assert_eq!(status.alias.as_deref(), Some("prod-core"));
        assert!(status.capabilities.allow_noninteractive_sudo);
        assert!(status.has_token);
        assert!(status.listener_running);
        assert!(status.endpoint_url.is_some());

        let revealed = service.reveal_token(profile_id).await.expect("reveal");
        assert!(revealed.token.starts_with("rnmcp_"));
        assert!(service.verify_bearer(profile_id, &revealed.token).await);

        // 2. Fail-Closed: mutating / unknown shell commands are denied and audited content-free.
        let write_err = service
            .exec_readonly(profile_id, Uuid::new_v4(), "rm -rf /tmp/test", None)
            .await
            .expect_err("write command must fail closed");
        assert_eq!(write_err.code, "MCP_READONLY_COMMAND_DENIED");

        // 3. Interactive sudo is denied even for read-only inner commands.
        let sudo_err = service
            .exec_readonly(profile_id, Uuid::new_v4(), "sudo ss -tulnp", None)
            .await
            .expect_err("interactive sudo must be denied");
        assert_eq!(sudo_err.code, "MCP_INTERACTIVE_SUDO_DENIED");

        // 4. Secret files are blocked before touching remote transport.
        let secret_err = service
            .read_file(
                profile_id,
                Uuid::new_v4(),
                "/root/.ssh/id_ed25519",
                None,
                None,
            )
            .await
            .expect_err("private key read must be blocked");
        assert_eq!(secret_err.code, "MCP_SECRET_FILE_BLOCKED");

        // 5. Valid read-only command on disconnected server returns SESSION_NOT_CONNECTED (no silent reconnect).
        let disconnected_err = service
            .exec_readonly(profile_id, Uuid::new_v4(), "ps aux", None)
            .await
            .expect_err("disconnected session must not silently reconnect");
        assert_eq!(disconnected_err.code, "SESSION_NOT_CONNECTED");

        // 5b. Disabling a capability blocks that tool immediately.
        let restricted = service
            .configure_server(ServerMcpConfigureRequest {
                profile_id,
                enabled: true,
                persist_token: true,
                alias: None,
                capabilities: Some(ServerMcpCapabilities {
                    exec_readonly: false,
                    ..ServerMcpCapabilities::default()
                }),
            })
            .await
            .expect("restrict");
        assert!(!restricted.capabilities.exec_readonly);
        let disabled_err = service
            .exec_readonly(profile_id, Uuid::new_v4(), "ps aux", None)
            .await
            .expect_err("disabled capability must be blocked");
        assert_eq!(disabled_err.code, "MCP_CAPABILITY_DISABLED");

        let records = audit.list(20).await.expect("audit list");
        assert!(records.len() >= 3);
        assert!(records
            .iter()
            .any(|r| r.error_code.as_deref() == Some("MCP_READONLY_COMMAND_DENIED")));

        // 6. Simulate app restart: new service instance loads the exact same Vault token.
        service.shutdown().await;
        let db = CatalogDatabase::open(dir.path().join("runory.db")).expect("db");
        let profiles = ProfileService::new(
            ProfileRepository::new(db.clone()),
            GroupRepository::new(db),
            Arc::new(Mutex::new(())),
        );
        let restarted = ServerMcpService::new(
            dir.path().join("server-mcp.json"),
            credentials,
            profiles,
            ServerSessionManager::default(),
            BastionSessionBridge::new(),
            BaotaAuthManager::default(),
            BaotaSessionManager::default(),
            AgentPolicyService::default(),
            CloudPolicyService::at_path(dir.path().join("cloud-policy.json")).expect("cloud"),
            audit,
        );
        restarted.load_and_start().await.expect("reload");
        assert!(restarted.verify_bearer(profile_id, &revealed.token).await);

        // 7. Rotate token immediately invalidates old token.
        let _ = restarted.rotate_token(profile_id).await.expect("rotate");
        let rotated = restarted.reveal_token(profile_id).await.expect("reveal 2");
        assert_ne!(rotated.token, revealed.token);
        assert!(!restarted.verify_bearer(profile_id, &revealed.token).await);
        assert!(restarted.verify_bearer(profile_id, &rotated.token).await);

        // 8. Cleanup stops listener and drops access.
        restarted.cleanup_profile(profile_id).await;
        assert!(!restarted.verify_bearer(profile_id, &rotated.token).await);
        restarted.shutdown().await;
    }
}
