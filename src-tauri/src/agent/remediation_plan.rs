//! Agent V3 Ordered Remediation Plan / ChangeSet engine.
//!
//! Organizes multi-step containment, remediation, hardening, and verification
//! actions in strict dependency order with:
//! - Deterministic `plan_hash` bound to `(run_id, target_id, session_id, policy_version, policy_hash, steps)`
//! - Optional step toggles (re-hashes plan & bumps version)
//! - Whole-plan or single-step approval execution
//! - Rejection with user feedback for re-planning
//! - Real SFTP snapshot rollback for `FsPatch`/`FsWrite` and honest
//!   `non_reversible` labeling for irreversible shell commands
//! - Strictly ephemeral in-memory lifecycle (purged on session close/exit);
//!   only content-free metadata is written to `AgentAuditService`.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::artifact::ArtifactStore;
use super::audit::{now_epoch_ms, AgentAuditRecord, AgentAuditService};
use super::elevation::exec_elevated;
use super::gate::PolicySnapshotMatcher;
use super::primitives::{exec_run, fs_patch, fs_write, sha256_hex};
use super::shell_ast::{classify_shell_command, ShellRiskTier};
use super::transport::SessionTransport;
use super::verify::{verify_wait, VerifyWaitRequest};
use crate::domain::{AppError, AppResult, SessionId};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemediationPhase {
    Containment = 0,
    Remediation = 1,
    Hardening = 2,
    Verification = 3,
}

impl RemediationPhase {
    fn rank(self) -> u8 {
        match self {
            Self::Containment => 0,
            Self::Remediation => 1,
            Self::Hardening => 2,
            Self::Verification => 3,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemediationStepKind {
    ExecCommand {
        command: String,
        #[serde(default)]
        requires_elevation: bool,
        #[serde(default)]
        rollback_command: Option<String>,
    },
    FsPatch {
        path: String,
        expected_sha256: String,
        find_text: String,
        replace_text: String,
        #[serde(default)]
        unified_diff: String,
    },
    FsWrite {
        path: String,
        expected_sha256: Option<String>,
        content: String,
        #[serde(default)]
        unified_diff: String,
    },
    VerifyWait {
        request: VerifyWaitRequest,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemediationStepStatus {
    Pending,
    Skipped,
    Running,
    Succeeded,
    Failed,
    RolledBack,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemediationStepDraft {
    pub phase: RemediationPhase,
    pub title: String,
    pub reason: String,
    pub kind: RemediationStepKind,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemediationStep {
    pub id: Uuid,
    pub order: usize,
    pub phase: RemediationPhase,
    pub title: String,
    pub reason: String,
    pub kind: RemediationStepKind,
    pub risk_tier: String,
    pub optional: bool,
    pub selected: bool,
    /// Honest reversibility flag: `true` only when a real snapshot or explicit
    /// rollback command exists.
    pub reversible: bool,
    pub status: RemediationStepStatus,
    pub output_preview: Option<String>,
    pub error_code: Option<String>,
    /// In-memory pre-mutation file snapshot for truthful rollback. Never serialized.
    #[serde(skip)]
    pub rollback_snapshot: Option<String>,
    #[serde(skip)]
    pub rollback_path: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemediationPlanState {
    AwaitingApproval,
    Executing,
    Completed,
    PartiallyCompleted,
    Failed,
    RolledBack,
    Rejected,
    Invalidated,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemediationPlan {
    pub id: Uuid,
    pub run_id: Uuid,
    pub version: u64,
    pub plan_hash: String,
    pub target_id: Uuid,
    pub session_id: SessionId,
    pub policy_version: u64,
    pub policy_hash: String,
    pub title: String,
    pub summary: String,
    pub steps: Vec<RemediationStep>,
    pub state: RemediationPlanState,
    pub rejection_feedback: Option<String>,
    pub created_at_epoch_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PlanApprovalMode {
    All,
    SingleStep { step_id: Uuid },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRollbackReport {
    pub plan: RemediationPlan,
    pub rolled_back_step_ids: Vec<Uuid>,
    pub non_reversible_step_ids: Vec<Uuid>,
    pub failed_rollback_step_ids: Vec<Uuid>,
}

/// Ephemeral in-memory store for Agent V3 Remediation Plans.
/// Purged on session close, new conversation, or app exit.
#[derive(Default)]
pub struct RemediationPlanService {
    plans: Mutex<HashMap<Uuid, RemediationPlan>>,
}

impl RemediationPlanService {
    pub fn draft_plan(
        &self,
        run_id: Uuid,
        target_id: Uuid,
        session_id: SessionId,
        policy_version: u64,
        policy_hash: String,
        title: String,
        summary: String,
        drafts: Vec<RemediationStepDraft>,
    ) -> AppResult<RemediationPlan> {
        if title.trim().is_empty() || drafts.is_empty() {
            return Err(AppError::InvalidOperation);
        }

        let mut indexed: Vec<(usize, RemediationStepDraft)> =
            drafts.into_iter().enumerate().collect();
        // Enforce deterministic phase ordering: Containment -> Remediation -> Hardening -> Verification
        indexed.sort_by_key(|(idx, step)| (step.phase.rank(), *idx));

        let mut steps = Vec::with_capacity(indexed.len());
        for (order, (_, draft)) in indexed.into_iter().enumerate() {
            let (risk_tier, reversible) = validate_and_classify_step(&draft.kind)?;
            steps.push(RemediationStep {
                id: Uuid::new_v4(),
                order,
                phase: draft.phase,
                title: draft.title,
                reason: draft.reason,
                kind: draft.kind,
                risk_tier: risk_tier.as_str().to_owned(),
                optional: draft.optional,
                selected: true,
                reversible,
                status: RemediationStepStatus::Pending,
                output_preview: None,
                error_code: None,
                rollback_snapshot: None,
                rollback_path: None,
            });
        }

        let mut plan = RemediationPlan {
            id: Uuid::new_v4(),
            run_id,
            version: 1,
            plan_hash: String::new(),
            target_id,
            session_id,
            policy_version,
            policy_hash,
            title: title.trim().to_owned(),
            summary: summary.trim().to_owned(),
            steps,
            state: RemediationPlanState::AwaitingApproval,
            rejection_feedback: None,
            created_at_epoch_ms: now_epoch_ms(),
        };
        plan.plan_hash = compute_plan_hash(&plan);

        self.plans
            .lock()
            .map_err(|_| AppError::Storage)?
            .insert(plan.id, plan.clone());
        Ok(plan)
    }

    pub fn get(&self, plan_id: Uuid) -> AppResult<RemediationPlan> {
        self.plans
            .lock()
            .map_err(|_| AppError::Storage)?
            .get(&plan_id)
            .cloned()
            .ok_or(AppError::InvalidOperation)
    }

    pub fn list_for_run(&self, run_id: Uuid) -> AppResult<Vec<RemediationPlan>> {
        let guard = self.plans.lock().map_err(|_| AppError::Storage)?;
        let mut items: Vec<RemediationPlan> = guard
            .values()
            .filter(|plan| plan.run_id == run_id)
            .cloned()
            .collect();
        items.sort_by_key(|p| p.created_at_epoch_ms);
        Ok(items)
    }

    pub fn toggle_optional_step(
        &self,
        plan_id: Uuid,
        step_id: Uuid,
        selected: bool,
    ) -> AppResult<RemediationPlan> {
        let mut guard = self.plans.lock().map_err(|_| AppError::Storage)?;
        let plan = guard.get_mut(&plan_id).ok_or(AppError::InvalidOperation)?;
        if plan.state != RemediationPlanState::AwaitingApproval {
            return Err(AppError::InvalidOperation);
        }
        let step = plan
            .steps
            .iter_mut()
            .find(|s| s.id == step_id)
            .ok_or(AppError::InvalidOperation)?;
        if !step.optional {
            return Err(AppError::InvalidOperation);
        }
        step.selected = selected;
        step.status = if selected {
            RemediationStepStatus::Pending
        } else {
            RemediationStepStatus::Skipped
        };
        plan.version = plan.version.saturating_add(1);
        plan.plan_hash = compute_plan_hash(plan);
        Ok(plan.clone())
    }

    pub async fn reject_with_feedback(
        &self,
        plan_id: Uuid,
        feedback: Option<String>,
        audit: Option<&AgentAuditService>,
    ) -> AppResult<RemediationPlan> {
        let snapshot = {
            let mut guard = self.plans.lock().map_err(|_| AppError::Storage)?;
            let plan = guard.get_mut(&plan_id).ok_or(AppError::InvalidOperation)?;
            if !matches!(
                plan.state,
                RemediationPlanState::AwaitingApproval | RemediationPlanState::PartiallyCompleted
            ) {
                return Err(AppError::InvalidOperation);
            }
            plan.state = RemediationPlanState::Rejected;
            plan.rejection_feedback = feedback
                .map(|f| f.trim().to_owned())
                .filter(|f| !f.is_empty());
            plan.clone()
        };

        if let Some(audit) = audit {
            let _ = audit
                .record(AgentAuditRecord {
                    audit_id: Uuid::new_v4(),
                    timestamp_epoch_ms: now_epoch_ms(),
                    run_id: snapshot.run_id,
                    target_profile_id: snapshot.target_id,
                    environment: None,
                    primitive: "remediation_plan.reject".into(),
                    action_sha256: snapshot.plan_hash.clone(),
                    risk_tier: "L2".into(),
                    policy_version: snapshot.policy_version,
                    policy_decision: "rejected".into(),
                    approval_outcome: Some("rejected".into()),
                    exit_code: None,
                    duration_ms: 0,
                    error_code: None,
                })
                .await;
        }
        Ok(snapshot)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn execute_plan(
        &self,
        plan_id: Uuid,
        expected_version: u64,
        expected_plan_hash: &str,
        mode: PlanApprovalMode,
        transport: &dyn SessionTransport,
        artifacts: &dyn ArtifactStore,
        policy_matcher: &dyn PolicySnapshotMatcher,
        audit: Option<&AgentAuditService>,
        transient_sudo_password: Option<Zeroizing<String>>,
        cancellation: watch::Receiver<bool>,
    ) -> AppResult<RemediationPlan> {
        let mut plan = self.get(plan_id)?;
        if !matches!(
            plan.state,
            RemediationPlanState::AwaitingApproval | RemediationPlanState::PartiallyCompleted
        ) {
            return Err(AppError::InvalidOperation);
        }

        // Strict approval binding validation: version, hash, target, session, policy.
        let policy_matches = policy_matcher
            .matches(plan.policy_version, &plan.policy_hash)
            .await;
        let current_target = transport.profile_id(plan.session_id).await.ok();
        let hash_matches = plan.plan_hash == expected_plan_hash && plan.version == expected_version;
        let target_matches = current_target == Some(plan.target_id);
        if !policy_matches || !hash_matches || !target_matches {
            plan.state = RemediationPlanState::Invalidated;
            self.save_plan(&plan)?;
            if let Some(audit) = audit {
                let _ = audit
                    .record(AgentAuditRecord {
                        audit_id: Uuid::new_v4(),
                        timestamp_epoch_ms: now_epoch_ms(),
                        run_id: plan.run_id,
                        target_profile_id: plan.target_id,
                        environment: None,
                        primitive: "remediation_plan.execute".into(),
                        action_sha256: plan.plan_hash.clone(),
                        risk_tier: "L2".into(),
                        policy_version: plan.policy_version,
                        policy_decision: "invalidated".into(),
                        approval_outcome: Some("invalidated".into()),
                        exit_code: None,
                        duration_ms: 0,
                        error_code: Some("APPROVAL_INVALIDATED".into()),
                    })
                    .await;
            }
            return Err(AppError::InvalidOperation);
        }

        plan.state = RemediationPlanState::Executing;
        self.save_plan(&plan)?;

        let mut any_failed = false;
        let target_step_id = match mode {
            PlanApprovalMode::All => None,
            PlanApprovalMode::SingleStep { step_id } => Some(step_id),
        };

        for step in &mut plan.steps {
            if !step.selected {
                step.status = RemediationStepStatus::Skipped;
                continue;
            }
            if step.status == RemediationStepStatus::Succeeded {
                continue;
            }
            if let Some(only_id) = target_step_id {
                if step.id != only_id {
                    continue;
                }
            }
            if *cancellation.borrow() {
                any_failed = true;
                step.status = RemediationStepStatus::Failed;
                step.error_code = Some("CANCELLED".into());
                break;
            }

            step.status = RemediationStepStatus::Running;
            let step_result = execute_single_step(
                step,
                plan.run_id,
                plan.session_id,
                plan.target_id,
                transport,
                artifacts,
                transient_sudo_password.as_ref().map(|p| Zeroizing::new((**p).clone())),
                cancellation.clone(),
            )
            .await;

            match step_result {
                Ok((preview, exit_code, duration_ms)) => {
                    step.status = RemediationStepStatus::Succeeded;
                    step.output_preview = Some(preview);
                    step.error_code = None;
                    if let Some(audit) = audit {
                        let _ = audit
                            .record(AgentAuditRecord {
                                audit_id: Uuid::new_v4(),
                                timestamp_epoch_ms: now_epoch_ms(),
                                run_id: plan.run_id,
                                target_profile_id: plan.target_id,
                                environment: None,
                                primitive: format!("remediation_step.{}", step_kind_name(&step.kind)),
                                action_sha256: plan.plan_hash.clone(),
                                risk_tier: step.risk_tier.clone(),
                                policy_version: plan.policy_version,
                                policy_decision: "approved".into(),
                                approval_outcome: Some("approved".into()),
                                exit_code,
                                duration_ms,
                                error_code: None,
                            })
                            .await;
                    }
                }
                Err((code, preview, exit_code)) => {
                    any_failed = true;
                    step.status = RemediationStepStatus::Failed;
                    step.error_code = Some(code.clone());
                    step.output_preview = preview;
                    if let Some(audit) = audit {
                        let _ = audit
                            .record(AgentAuditRecord {
                                audit_id: Uuid::new_v4(),
                                timestamp_epoch_ms: now_epoch_ms(),
                                run_id: plan.run_id,
                                target_profile_id: plan.target_id,
                                environment: None,
                                primitive: format!("remediation_step.{}", step_kind_name(&step.kind)),
                                action_sha256: plan.plan_hash.clone(),
                                risk_tier: step.risk_tier.clone(),
                                policy_version: plan.policy_version,
                                policy_decision: "approved".into(),
                                approval_outcome: Some("approved".into()),
                                exit_code,
                                duration_ms: 0,
                                error_code: Some(code),
                            })
                            .await;
                    }
                    break;
                }
            }
        }

        drop(transient_sudo_password);

        let all_selected_done = plan
            .steps
            .iter()
            .filter(|s| s.selected)
            .all(|s| s.status == RemediationStepStatus::Succeeded);

        plan.state = if any_failed {
            RemediationPlanState::Failed
        } else if all_selected_done {
            RemediationPlanState::Completed
        } else {
            RemediationPlanState::PartiallyCompleted
        };
        self.save_plan(&plan)?;
        Ok(plan)
    }

    pub(crate) async fn rollback_plan(
        &self,
        plan_id: Uuid,
        transport: &dyn SessionTransport,
        audit: Option<&AgentAuditService>,
        cancellation: watch::Receiver<bool>,
    ) -> AppResult<PlanRollbackReport> {
        let mut plan = self.get(plan_id)?;
        let mut rolled_back_step_ids = Vec::new();
        let mut non_reversible_step_ids = Vec::new();
        let mut failed_rollback_step_ids = Vec::new();

        // Roll back succeeded steps in reverse execution order.
        for step in plan.steps.iter_mut().rev() {
            if step.status != RemediationStepStatus::Succeeded {
                continue;
            }
            if !step.reversible {
                non_reversible_step_ids.push(step.id);
                continue;
            }
            match &step.kind {
                RemediationStepKind::FsPatch { .. } | RemediationStepKind::FsWrite { .. } => {
                    if let (Some(path), Some(snapshot)) =
                        (step.rollback_path.clone(), step.rollback_snapshot.clone())
                    {
                        match fs_write(
                            transport,
                            plan.session_id,
                            plan.target_id,
                            &path,
                            None,
                            &snapshot,
                        )
                        .await
                        {
                            Ok(_) => {
                                step.status = RemediationStepStatus::RolledBack;
                                rolled_back_step_ids.push(step.id);
                            }
                            Err(_) => {
                                failed_rollback_step_ids.push(step.id);
                            }
                        }
                    } else {
                        non_reversible_step_ids.push(step.id);
                    }
                }
                RemediationStepKind::ExecCommand {
                    rollback_command: Some(cmd),
                    ..
                } => {
                    let artifacts = super::artifact::InMemoryArtifactStore::default();
                    match exec_run(
                        transport,
                        &artifacts,
                        plan.run_id,
                        plan.session_id,
                        plan.target_id,
                        cmd,
                        Some(60),
                        cancellation.clone(),
                    )
                    .await
                    {
                        Ok(res) if res.exit_code == 0 => {
                            step.status = RemediationStepStatus::RolledBack;
                            rolled_back_step_ids.push(step.id);
                        }
                        _ => {
                            failed_rollback_step_ids.push(step.id);
                        }
                    }
                }
                RemediationStepKind::ExecCommand {
                    rollback_command: None,
                    ..
                } => {
                    non_reversible_step_ids.push(step.id);
                }
                RemediationStepKind::VerifyWait { .. } => {
                    // Read-only verification step requires no state rollback.
                }
            }
        }

        if !rolled_back_step_ids.is_empty() && failed_rollback_step_ids.is_empty() {
            plan.state = RemediationPlanState::RolledBack;
        }
        self.save_plan(&plan)?;

        if let Some(audit) = audit {
            let _ = audit
                .record(AgentAuditRecord {
                    audit_id: Uuid::new_v4(),
                    timestamp_epoch_ms: now_epoch_ms(),
                    run_id: plan.run_id,
                    target_profile_id: plan.target_id,
                    environment: None,
                    primitive: "remediation_plan.rollback".into(),
                    action_sha256: plan.plan_hash.clone(),
                    risk_tier: "L2".into(),
                    policy_version: plan.policy_version,
                    policy_decision: "approved".into(),
                    approval_outcome: Some(if failed_rollback_step_ids.is_empty() {
                        "rolled_back".into()
                    } else {
                        "rollback_partial_failure".into()
                    }),
                    exit_code: None,
                    duration_ms: 0,
                    error_code: if failed_rollback_step_ids.is_empty() {
                        None
                    } else {
                        Some("ROLLBACK_PARTIAL_FAILURE".into())
                    },
                })
                .await;
        }

        Ok(PlanRollbackReport {
            plan,
            rolled_back_step_ids,
            non_reversible_step_ids,
            failed_rollback_step_ids,
        })
    }

    pub fn purge_run(&self, run_id: Uuid) {
        if let Ok(mut guard) = self.plans.lock() {
            guard.retain(|_, plan| plan.run_id != run_id);
        }
    }

    pub fn purge_all(&self) {
        if let Ok(mut guard) = self.plans.lock() {
            guard.clear();
        }
    }

    fn save_plan(&self, plan: &RemediationPlan) -> AppResult<()> {
        self.plans
            .lock()
            .map_err(|_| AppError::Storage)?
            .insert(plan.id, plan.clone());
        Ok(())
    }
}

fn validate_and_classify_step(kind: &RemediationStepKind) -> AppResult<(ShellRiskTier, bool)> {
    match kind {
        RemediationStepKind::ExecCommand {
            command,
            rollback_command,
            ..
        } => {
            let trimmed = command.trim();
            if trimmed.is_empty() {
                return Err(AppError::InvalidOperation);
            }
            let classification = classify_shell_command(trimmed);
            if classification.tier == ShellRiskTier::L3DestructiveCritical {
                return Err(AppError::InvalidOperation);
            }
            let reversible = if let Some(rb) = rollback_command.as_deref() {
                let rb_trimmed = rb.trim();
                if rb_trimmed.is_empty() {
                    false
                } else {
                    let rb_class = classify_shell_command(rb_trimmed);
                    if rb_class.tier == ShellRiskTier::L3DestructiveCritical {
                        return Err(AppError::InvalidOperation);
                    }
                    true
                }
            } else {
                false
            };
            Ok((classification.tier, reversible))
        }
        RemediationStepKind::FsPatch { path, find_text, .. } => {
            if path.trim().is_empty() || find_text.is_empty() {
                return Err(AppError::InvalidOperation);
            }
            Ok((ShellRiskTier::L2ControlledWrite, true))
        }
        RemediationStepKind::FsWrite { path, .. } => {
            if path.trim().is_empty() {
                return Err(AppError::InvalidOperation);
            }
            Ok((ShellRiskTier::L2ControlledWrite, true))
        }
        RemediationStepKind::VerifyWait { request } => {
            let classification = classify_shell_command(&request.command);
            if !matches!(
                classification.tier,
                ShellRiskTier::L0SafeRead | ShellRiskTier::L1SensitiveRead
            ) {
                return Err(AppError::InvalidOperation);
            }
            Ok((classification.tier, true))
        }
    }
}

fn compute_plan_hash(plan: &RemediationPlan) -> String {
    let mut canonical = format!(
        "run={};target={};session={};pv={};ph={};v={};",
        plan.run_id,
        plan.target_id,
        plan.session_id,
        plan.policy_version,
        plan.policy_hash,
        plan.version
    );
    for step in &plan.steps {
        let kind_json = serde_json::to_string(&step.kind).unwrap_or_default();
        canonical.push_str(&format!(
            "step={}:{}:{}:{}:{};",
            step.order, step.id, step.selected, step.risk_tier, kind_json
        ));
    }
    sha256_hex(canonical.as_bytes())
}

fn step_kind_name(kind: &RemediationStepKind) -> &'static str {
    match kind {
        RemediationStepKind::ExecCommand { .. } => "exec_command",
        RemediationStepKind::FsPatch { .. } => "fs_patch",
        RemediationStepKind::FsWrite { .. } => "fs_write",
        RemediationStepKind::VerifyWait { .. } => "verify_wait",
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_single_step(
    step: &mut RemediationStep,
    run_id: Uuid,
    session_id: SessionId,
    target_id: Uuid,
    transport: &dyn SessionTransport,
    artifacts: &dyn ArtifactStore,
    transient_sudo_password: Option<Zeroizing<String>>,
    cancellation: watch::Receiver<bool>,
) -> Result<(String, Option<u32>, u64), (String, Option<String>, Option<u32>)> {
    match &step.kind {
        RemediationStepKind::ExecCommand {
            command,
            requires_elevation,
            ..
        } => {
            if *requires_elevation {
                let res = exec_elevated(
                    transport,
                    artifacts,
                    run_id,
                    session_id,
                    target_id,
                    command,
                    transient_sudo_password,
                    Some(60),
                    cancellation,
                )
                .await
                .map_err(|e| (e.code().to_owned(), None, None))?;
                let preview = combine_preview(&res.stdout_preview, &res.stderr_preview);
                if res.exit_code == 0 {
                    Ok((preview, Some(res.exit_code), res.duration_ms))
                } else {
                    Err(("COMMAND_FAILED".into(), Some(preview), Some(res.exit_code)))
                }
            } else {
                let res = exec_run(
                    transport,
                    artifacts,
                    run_id,
                    session_id,
                    target_id,
                    command,
                    Some(60),
                    cancellation,
                )
                .await
                .map_err(|e| (e.code().to_owned(), None, None))?;
                let preview = combine_preview(&res.stdout_preview, &res.stderr_preview);
                if res.exit_code == 0 {
                    Ok((preview, Some(res.exit_code), res.duration_ms))
                } else {
                    Err(("COMMAND_FAILED".into(), Some(preview), Some(res.exit_code)))
                }
            }
        }
        RemediationStepKind::FsPatch {
            path,
            expected_sha256,
            find_text,
            replace_text,
            ..
        } => {
            let started = std::time::Instant::now();
            let res = fs_patch(
                transport,
                session_id,
                target_id,
                path,
                Some(expected_sha256.as_str()),
                find_text,
                replace_text,
            )
            .await
            .map_err(|e| (e.code().to_owned(), None, None))?;
            step.rollback_snapshot = Some(res.rollback_snapshot);
            step.rollback_path = Some(res.resolved_path.clone());
            let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            Ok((res.unified_diff, Some(0), duration_ms))
        }
        RemediationStepKind::FsWrite {
            path,
            expected_sha256,
            content,
            ..
        } => {
            let started = std::time::Instant::now();
            let res = fs_write(
                transport,
                session_id,
                target_id,
                path,
                expected_sha256.as_deref(),
                content,
            )
            .await
            .map_err(|e| (e.code().to_owned(), None, None))?;
            step.rollback_snapshot = Some(res.rollback_snapshot);
            step.rollback_path = Some(res.resolved_path.clone());
            let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            Ok((res.unified_diff, Some(0), duration_ms))
        }
        RemediationStepKind::VerifyWait { request } => {
            let res = verify_wait(transport, session_id, target_id, request, cancellation)
                .await
                .map_err(|e| (e.code().to_owned(), None, None))?;
            let preview = combine_preview(&res.last_stdout_preview, &res.last_stderr_preview);
            if res.verified {
                Ok((preview, Some(res.last_exit_code), res.elapsed_ms))
            } else {
                Err((
                    "VERIFICATION_FAILED".into(),
                    Some(res.failure_reason.unwrap_or(preview)),
                    Some(res.last_exit_code),
                ))
            }
        }
    }
}

fn combine_preview(stdout: &str, stderr: &str) -> String {
    if stderr.is_empty() {
        stdout.to_owned()
    } else if stdout.is_empty() {
        stderr.to_owned()
    } else {
        format!("{stdout}\n--- stderr ---\n{stderr}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::artifact::InMemoryArtifactStore;
    use crate::agent::gate::FixedPolicyMatcher;
    use crate::agent::transport::{SessionTransport, TransportCapabilities};
    use crate::agent::verify::VerifyCondition;
    use crate::ssh::{RemoteCommand, RemoteExecResult, SftpChannel};
    use std::sync::Arc;

    struct FakeExecTransport {
        profile_id: Uuid,
        fail_on: Option<String>,
        executed: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl SessionTransport for FakeExecTransport {
        async fn capabilities(&self, _session_id: SessionId) -> AppResult<TransportCapabilities> {
            Ok(TransportCapabilities {
                supports_exec_channel: true,
                supports_sftp: false,
                supports_pty_fallback: true,
                max_concurrent_exec: 4,
            })
        }

        async fn profile_id(&self, _session_id: SessionId) -> AppResult<Uuid> {
            Ok(self.profile_id)
        }

        async fn exec_cancellable(
            &self,
            _session_id: SessionId,
            _command: RemoteCommand,
            _cancellation: watch::Receiver<bool>,
        ) -> AppResult<RemoteExecResult> {
            let call_num = {
                let mut guard = self.executed.lock().expect("lock");
                guard.push("exec".into());
                guard.len()
            };
            if self.fail_on.as_deref() == Some("always") && call_num > 0 {
                return Ok(RemoteExecResult {
                    stdout: String::new(),
                    stderr: "simulated failure".into(),
                    exit_code: 1,
                });
            }
            Ok(RemoteExecResult {
                stdout: "ok".into(),
                stderr: String::new(),
                exit_code: 0,
            })
        }

        async fn sftp(&self, _session_id: SessionId) -> AppResult<Arc<SftpChannel>> {
            Err(AppError::InvalidOperation)
        }
    }

    #[test]
    fn draft_orders_by_phase_and_blocks_l3_destructive_steps() {
        let svc = RemediationPlanService::default();
        let target = Uuid::new_v4();
        let session = Uuid::new_v4();

        // L3 destructive command must be rejected at draft time.
        let err = svc
            .draft_plan(
                Uuid::new_v4(),
                target,
                session,
                1,
                "ph1".into(),
                "Bad plan".into(),
                "Should fail".into(),
                vec![RemediationStepDraft {
                    phase: RemediationPhase::Remediation,
                    title: "Wipe".into(),
                    reason: "Bad".into(),
                    kind: RemediationStepKind::ExecCommand {
                        command: "rm -rf /".into(),
                        requires_elevation: false,
                        rollback_command: None,
                    },
                    optional: false,
                }],
            )
            .expect_err("L3 step must be blocked");
        assert!(matches!(err, AppError::InvalidOperation));

        // Out-of-order phases must be sorted: Containment -> Remediation -> Hardening -> Verification.
        let plan = svc
            .draft_plan(
                Uuid::new_v4(),
                target,
                session,
                1,
                "ph1".into(),
                "Miner eradication".into(),
                "Remove xmrig and verify".into(),
                vec![
                    RemediationStepDraft {
                        phase: RemediationPhase::Verification,
                        title: "Verify clean".into(),
                        reason: "Anti-resurrection".into(),
                        kind: RemediationStepKind::VerifyWait {
                            request: VerifyWaitRequest {
                                command: "ps -ef".into(),
                                delay_secs: 0,
                                poll_interval_secs: 1,
                                max_attempts: 1,
                                condition: VerifyCondition::OutputNotContains("xmrig".into()),
                            },
                        },
                        optional: false,
                    },
                    RemediationStepDraft {
                        phase: RemediationPhase::Hardening,
                        title: "Rotate SSH".into(),
                        reason: "Optional hardening".into(),
                        kind: RemediationStepKind::ExecCommand {
                            command: "systemctl reload sshd".into(),
                            requires_elevation: false,
                            rollback_command: None,
                        },
                        optional: true,
                    },
                    RemediationStepDraft {
                        phase: RemediationPhase::Containment,
                        title: "Kill miner".into(),
                        reason: "Stop CPU drain".into(),
                        kind: RemediationStepKind::ExecCommand {
                            command: "kill -9 4242".into(),
                            requires_elevation: false,
                            rollback_command: None,
                        },
                        optional: false,
                    },
                ],
            )
            .expect("valid plan");

        assert_eq!(plan.steps[0].phase, RemediationPhase::Containment);
        assert!(!plan.steps[0].reversible);
        assert_eq!(plan.steps[1].phase, RemediationPhase::Hardening);
        assert!(plan.steps[1].optional);
        assert_eq!(plan.steps[2].phase, RemediationPhase::Verification);
        assert!(plan.steps[2].reversible);

        // Toggling optional step updates version and plan_hash; required step cannot be toggled.
        let old_hash = plan.plan_hash.clone();
        assert!(svc
            .toggle_optional_step(plan.id, plan.steps[0].id, false)
            .is_err());
        let updated = svc
            .toggle_optional_step(plan.id, plan.steps[1].id, false)
            .expect("toggle optional");
        assert_eq!(updated.version, 2);
        assert_ne!(updated.plan_hash, old_hash);
        assert!(!updated.steps[1].selected);
        assert_eq!(updated.steps[1].status, RemediationStepStatus::Skipped);
    }

    #[tokio::test]
    async fn execution_invalidates_on_stale_policy_and_supports_single_step_and_rollback() {
        let svc = RemediationPlanService::default();
        let target = Uuid::new_v4();
        let session = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let plan = svc
            .draft_plan(
                run_id,
                target,
                session,
                1,
                "ph1".into(),
                "Fix service".into(),
                "Restart and verify".into(),
                vec![
                    RemediationStepDraft {
                        phase: RemediationPhase::Remediation,
                        title: "Restart nginx".into(),
                        reason: "Recover worker".into(),
                        kind: RemediationStepKind::ExecCommand {
                            command: "systemctl restart nginx".into(),
                            requires_elevation: false,
                            rollback_command: None,
                        },
                        optional: false,
                    },
                    RemediationStepDraft {
                        phase: RemediationPhase::Verification,
                        title: "Verify nginx".into(),
                        reason: "Check status".into(),
                        kind: RemediationStepKind::VerifyWait {
                            request: VerifyWaitRequest {
                                command: "systemctl is-active nginx".into(),
                                delay_secs: 0,
                                poll_interval_secs: 1,
                                max_attempts: 1,
                                condition: VerifyCondition::ExitCodeZero,
                            },
                        },
                        optional: false,
                    },
                ],
            )
            .expect("plan");

        let transport = FakeExecTransport {
            profile_id: target,
            fail_on: None,
            executed: Mutex::new(Vec::new()),
        };
        let artifacts = InMemoryArtifactStore::default();
        let (_tx, rx) = watch::channel(false);

        // Single-step execution leaves plan PartiallyCompleted.
        let matcher = FixedPolicyMatcher { matches: true };
        let step0_id = plan.steps[0].id;
        let partial = svc
            .execute_plan(
                plan.id,
                plan.version,
                &plan.plan_hash,
                PlanApprovalMode::SingleStep { step_id: step0_id },
                &transport,
                &artifacts,
                &matcher,
                None,
                None,
                rx.clone(),
            )
            .await
            .expect("single step execute");
        assert_eq!(partial.state, RemediationPlanState::PartiallyCompleted);
        assert_eq!(partial.steps[0].status, RemediationStepStatus::Succeeded);
        assert_eq!(partial.steps[1].status, RemediationStepStatus::Pending);

        // Rollback honestly reports non-reversible shell step instead of faking success.
        let report = svc
            .rollback_plan(plan.id, &transport, None, rx.clone())
            .await
            .expect("rollback report");
        assert!(report.rolled_back_step_ids.is_empty());
        assert_eq!(report.non_reversible_step_ids, vec![step0_id]);

        // Policy drift invalidates the plan.
        let drifted_matcher = FixedPolicyMatcher { matches: false };
        let err = svc
            .execute_plan(
                plan.id,
                partial.version,
                &partial.plan_hash,
                PlanApprovalMode::All,
                &transport,
                &artifacts,
                &drifted_matcher,
                None,
                None,
                rx,
            )
            .await
            .expect_err("policy drift must invalidate plan");
        assert!(matches!(err, AppError::InvalidOperation));
        assert_eq!(
            svc.get(plan.id).expect("plan").state,
            RemediationPlanState::Invalidated
        );

        // Ephemeral purge removes all plans for the run.
        svc.purge_run(run_id);
        assert!(svc.list_for_run(run_id).expect("list").is_empty());
    }
}
