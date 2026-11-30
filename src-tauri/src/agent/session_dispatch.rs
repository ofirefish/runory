//! Session-scoped dispatcher and policy gate for Agent V3 runs.
//!
//! Unifies Direct SSH, JumpHost, and Bastion transports via `UnifiedSessionTransport`,
//! enforces real POSIX Shell AST risk tiers through `AgentPolicyService` using the
//! server profile's authoritative `group_id` and `environment`, and records
//! content-free compliance audit entries for every executed command.

use async_trait::async_trait;
use tauri::{AppHandle, Manager};
use tokio::sync::watch;
use uuid::Uuid;

use super::audit::{now_epoch_ms, AgentAuditRecord, AgentAuditService};
use super::decision::{PreparedCommandProposal, PreparedToolCall};
use super::dispatch::{NativeReadDispatcher, ToolDispatcher, ToolOutcome};
use super::primitives::sha256_hex;
use super::shell_ast::{classify_shell_command, ShellRiskTier};
use super::{AgentCommandExecutionService, CommandOutcome};
use crate::agentic::ObservationCache;
use crate::connection::BastionSessionBridge;
use crate::domain::SessionId;
use crate::policy::{
    AgentPolicyService, PolicyDecision, PolicyEvaluationRequest, PolicyExecutionStrategy,
    PolicyInvocationSource, PolicyTarget,
};
use crate::profiles::ProfileService;
use crate::ssh::ServerSessionManager;
use crate::tools::{NativeToolExecutionService, NativeToolName, ResourceImpact, RiskLevel};

/// Resolves Tauri-managed services per dispatch so the controller can own
/// this type across async tasks.
pub struct SessionToolDispatcher {
    app: AppHandle,
    session_id: SessionId,
    target_id: Uuid,
    cancellation: watch::Receiver<bool>,
}

impl SessionToolDispatcher {
    pub fn new(
        app: AppHandle,
        session_id: SessionId,
        target_id: Uuid,
        cancellation: watch::Receiver<bool>,
    ) -> Self {
        Self {
            app,
            session_id,
            target_id,
            cancellation,
        }
    }
}

#[async_trait]
impl ToolDispatcher for SessionToolDispatcher {
    async fn execute_reads(&self, run_id: Uuid, calls: &[PreparedToolCall]) -> Vec<ToolOutcome> {
        let sessions = self.app.state::<ServerSessionManager>();
        let tools = self.app.state::<NativeToolExecutionService>();
        let cache = self.app.state::<ObservationCache>();
        let dispatcher = NativeReadDispatcher::new(
            &sessions,
            &tools,
            &cache,
            self.session_id,
            self.target_id,
            self.cancellation.clone(),
        );
        dispatcher.execute_reads(run_id, calls).await
    }

    async fn execute_command(
        &self,
        run_id: Uuid,
        command: &PreparedCommandProposal,
    ) -> CommandOutcome {
        let sessions = self.app.state::<ServerSessionManager>();
        let bastion = self.app.state::<BastionSessionBridge>();
        let outcome = AgentCommandExecutionService::with_bastion(&sessions, &bastion)
            .execute(
                self.session_id,
                self.target_id,
                command,
                self.cancellation.clone(),
            )
            .await;

        let classification = classify_shell_command(&command.command);
        let environment = self
            .app
            .state::<ProfileService>()
            .get(self.target_id)
            .await
            .ok()
            .and_then(|profile| profile.environment);
        let (policy_version, _) = self
            .app
            .state::<AgentPolicyService>()
            .command_approval_identity()
            .await;
        let audit_record = AgentAuditRecord {
            audit_id: Uuid::new_v4(),
            timestamp_epoch_ms: now_epoch_ms(),
            run_id,
            target_profile_id: self.target_id,
            environment,
            primitive: "exec.run".into(),
            action_sha256: sha256_hex(command.command.as_bytes()),
            risk_tier: classification.tier.as_str().into(),
            policy_version,
            policy_decision: if matches!(
                classification.tier,
                ShellRiskTier::L0SafeRead | ShellRiskTier::L1SensitiveRead
            ) {
                "auto_allow".into()
            } else {
                "approved".into()
            },
            approval_outcome: if matches!(
                classification.tier,
                ShellRiskTier::L0SafeRead | ShellRiskTier::L1SensitiveRead
            ) {
                None
            } else {
                Some("granted".into())
            },
            exit_code: outcome.exit_code,
            duration_ms: outcome.duration_ms,
            error_code: outcome.error_code.clone(),
        };
        if let Err(err) = self.app.state::<AgentAuditService>().record(audit_record).await {
            tracing::warn!(error_code = err.code(), "failed to write agent V3 audit entry");
        }
        outcome
    }
}

/// Policy gate backed by the live Tauri-managed policy service, Shell AST
/// risk engine, and authoritative `ServerProfile` metadata.
pub struct SessionPolicyGate {
    app: AppHandle,
    server_id: Uuid,
}

impl SessionPolicyGate {
    pub fn new(app: AppHandle, server_id: Uuid) -> Self {
        Self { app, server_id }
    }
}

#[async_trait]
impl super::gate::AuthorizationGate for SessionPolicyGate {
    async fn authorize(&self, call: &PreparedToolCall) -> super::gate::Authorization {
        let policy = self.app.state::<AgentPolicyService>();
        super::gate::PolicyAuthorizationGate::new(&policy, self.server_id)
            .authorize(call)
            .await
    }

    async fn authorize_command(
        &self,
        command: &PreparedCommandProposal,
    ) -> super::gate::CommandAuthorization {
        let classification = classify_shell_command(&command.command);
        if classification.tier == ShellRiskTier::L3DestructiveCritical {
            return super::gate::CommandAuthorization::Blocked {
                reason_code: "COMMAND_CRITICAL_BLOCKED".into(),
            };
        }

        let (group_id, environment) = match self.app.state::<ProfileService>().get(self.server_id).await
        {
            Ok(profile) => (profile.group_id, profile.environment),
            Err(_) => (None, None),
        };

        let (risk_level, resource_impact) = match classification.tier {
            ShellRiskTier::L0SafeRead => (RiskLevel::R0, ResourceImpact::Low),
            ShellRiskTier::L1SensitiveRead => (RiskLevel::R1, ResourceImpact::Medium),
            ShellRiskTier::L2ControlledWrite => (RiskLevel::R3, ResourceImpact::Medium),
            ShellRiskTier::L3DestructiveCritical => (RiskLevel::R4, ResourceImpact::HighIo),
        };

        let policy = self.app.state::<AgentPolicyService>();
        let eval = match policy
            .evaluate(&PolicyEvaluationRequest {
                target: PolicyTarget {
                    server_id: self.server_id,
                    group_id,
                    environment,
                },
                tool: NativeToolName::TerminalExecReadonly,
                risk_level,
                resource_impact,
                target_count: 1,
                execution_strategy: PolicyExecutionStrategy::Sequential,
                source: PolicyInvocationSource::NativeTool,
            })
            .await
        {
            Ok(eval) => eval,
            Err(_) => {
                return super::gate::CommandAuthorization::Blocked {
                    reason_code: super::gate::AGENT_POLICY_DENIED.into(),
                };
            }
        };

        match eval.decision {
            PolicyDecision::Deny => super::gate::CommandAuthorization::Blocked {
                reason_code: super::gate::AGENT_POLICY_DENIED.into(),
            },
            PolicyDecision::Allow
                if matches!(
                    classification.tier,
                    ShellRiskTier::L0SafeRead | ShellRiskTier::L1SensitiveRead
                ) =>
            {
                super::gate::CommandAuthorization::AutoAllow {
                    risk: classification.tier.as_str().into(),
                    policy_version: eval.policy_version,
                    policy_hash: eval.policy_hash,
                }
            }
            _ => super::gate::CommandAuthorization::RequireApproval {
                risk: classification.tier.as_str().into(),
                policy_version: eval.policy_version,
                policy_hash: eval.policy_hash,
            },
        }
    }
}

/// Resume-time policy snapshot matcher over the live policy engine.
pub struct SessionPolicyMatcher {
    app: AppHandle,
}

impl SessionPolicyMatcher {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

#[async_trait]
impl super::gate::PolicySnapshotMatcher for SessionPolicyMatcher {
    async fn matches(&self, policy_version: u64, policy_hash: &str) -> bool {
        let policy = self.app.state::<AgentPolicyService>();
        super::gate::LivePolicyMatcher::new(&policy)
            .matches(policy_version, policy_hash)
            .await
    }
}

/// Alias for the production controller wiring used by the Agent service.
pub type V2Controller = super::controller::AgentController<
    super::reasoner_planning::PlanningReasoner,
    SessionToolDispatcher,
>;
