import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AgentAuditRecordV3,
  AgentEventEnvelope,
  AgentHistoryDetail,
  AgentV2FleetTargetBinding,
  AgentV2FleetPlanDraftRequest,
  AgentV2FleetPromptDraftRequest,
  AgentV2FleetTargetRequest,
  AgentV2ResumableRun,
  AgentV2StartResponse,
  ElevationProbeResult,
  FleetRunV2,
  FleetApprovalV2,
  FleetEventEnvelopeV2,
  FleetInvestigationView,
  FleetChangeSetDraftRequest,
  FleetChangeSetReview,
  FleetMultiChangeSet,
  PlanApprovalMode,
  PlanRollbackReport,
  RemediationPlan,
} from "../../types/agent-v2";

export const listAgentHistory = (targetId: string | null) =>
  invoke<AgentV2ResumableRun[]>("agent_v2_history_list", { targetId });

export const getAgentHistory = (runId: string) =>
  invoke<AgentHistoryDetail>("agent_v2_history_get", { runId });

export const startAgentV2Run = (sessionId: string, goal: string) =>
  invoke<AgentV2StartResponse>("agent_v2_run_start", { request: { sessionId, goal } });

export type AgentRunSubscription = {
  unsubscribe: () => void;
};

export const subscribeAgentV2Run = async (
  runId: string,
  afterSeq: number,
  onEvent: (event: AgentEventEnvelope) => void,
): Promise<AgentRunSubscription> => {
  let active = true;
  const onEventChannel = new Channel<AgentEventEnvelope>();
  onEventChannel.onmessage = (envelope) => {
    if (!active) return;
    onEvent(envelope);
  };
  await invoke<void>("agent_v2_run_subscribe", {
    request: { runId, afterSeq },
    onEvent: onEventChannel,
  });
  return {
    unsubscribe: () => {
      active = false;
      onEventChannel.onmessage = () => {};
    },
  };
};

export const approveAgentV2Run = (runId: string, approvalId: string) =>
  invoke<void>("agent_v2_run_approve", { request: { runId, approvalId } });

export const rejectAgentV2Run = (runId: string, approvalId: string) =>
  invoke<void>("agent_v2_run_reject", { request: { runId, approvalId } });

export const replyAgentV2Run = (runId: string, text: string) =>
  invoke<void>("agent_v2_run_reply", { request: { runId, text } });

export const retryAgentV2Run = (runId: string) =>
  invoke<void>("agent_v2_run_retry", { request: { runId } });

export const cancelAgentV2Run = (runId: string) =>
  invoke<void>("agent_v2_run_cancel", { runId });

export const pauseAgentV2Run = (runId: string) =>
  invoke<void>("agent_v2_run_pause", { request: { runId } });

export const resumeAgentV2Run = (runId: string) =>
  invoke<void>("agent_v2_run_resume", { request: { runId } });

export const listResumableAgentV2Runs = () =>
  invoke<AgentV2ResumableRun[]>("agent_v2_list_resumable_runs");

export const bindResumableAgentV2Run = (runId: string, sessionId: string) =>
  invoke<void>("agent_v2_bind_resumable_run", { runId, sessionId });

export const validateAgentV2FleetTargets = (targets: AgentV2FleetTargetRequest[]) =>
  invoke<AgentV2FleetTargetBinding[]>("agent_v2_fleet_validate_targets", { request: { targets } });

export const draftAgentV2FleetPlan = (request: AgentV2FleetPlanDraftRequest) =>
  invoke<FleetRunV2>("agent_v2_fleet_plan_draft", { request });

export const draftAgentV2FleetPrompt = (request: AgentV2FleetPromptDraftRequest) =>
  invoke<FleetRunV2>("agent_v2_fleet_prompt_draft", { request });

export const getAgentV2FleetPlan = (fleetRunId: string) =>
  invoke<FleetRunV2>("agent_v2_fleet_plan_get", { fleetRunId });

export const getAgentV2FleetInvestigation = (fleetRunId: string) =>
  invoke<FleetInvestigationView>("agent_v2_fleet_investigation_get", { fleetRunId });

export const getLatestAgentV2FleetChangeSet = (fleetRunId: string) =>
  invoke<FleetChangeSetReview | null>("agent_v2_fleet_changeset_latest", { fleetRunId });

export const draftAgentV2FleetChangeSet = (request: FleetChangeSetDraftRequest) =>
  invoke<FleetChangeSetReview>("agent_v2_fleet_changeset_draft", { request });

export const approveAgentV2FleetChangeSet = (
  fleetRunId: string,
  fleetRunVersion: number,
  executionId: string,
  executionVersion: number,
) =>
  invoke<FleetMultiChangeSet>("agent_v2_fleet_changeset_approve", {
    request: { fleetRunId, fleetRunVersion, executionId, executionVersion },
  });

export const executeAgentV2FleetChangeSet = (
  fleetRunId: string,
  fleetRunVersion: number,
  executionId: string,
  executionVersion: number,
) =>
  invoke<FleetMultiChangeSet>("agent_v2_fleet_changeset_execute", {
    request: { fleetRunId, fleetRunVersion, executionId, executionVersion },
  });

export const rollbackAgentV2FleetChangeSet = (
  fleetRunId: string,
  fleetRunVersion: number,
  executionId: string,
  executionVersion: number,
) =>
  invoke<FleetMultiChangeSet>("agent_v2_fleet_changeset_rollback", {
    request: { fleetRunId, fleetRunVersion, executionId, executionVersion },
  });

export const listAgentV2FleetPlans = () =>
  invoke<FleetRunV2[]>("agent_v2_fleet_plan_list");

export const requestAgentV2FleetApproval = (fleetRunId: string, version: number) =>
  invoke<FleetApprovalV2>("agent_v2_fleet_plan_request_approval", {
    request: { fleetRunId, version },
  });

export const approveAgentV2FleetPlan = (fleetRunId: string, approvalId: string) =>
  invoke<FleetApprovalV2>("agent_v2_fleet_plan_approve", {
    request: { fleetRunId, approvalId },
  });

export const rejectAgentV2FleetPlan = (fleetRunId: string, approvalId: string) =>
  invoke<FleetApprovalV2>("agent_v2_fleet_plan_reject", {
    request: { fleetRunId, approvalId },
  });

export const getAgentV2FleetEvents = (fleetRunId: string, afterSeq = 0) =>
  invoke<FleetEventEnvelopeV2[]>("agent_v2_fleet_events_after", { fleetRunId, afterSeq });

export const startAgentV2FleetPlan = (
  fleetRunId: string,
  approvalId: string,
  capacity: number,
) =>
  invoke<string[]>("agent_v2_fleet_plan_start", {
    request: { fleetRunId, approvalId, capacity },
  });

export const pauseAgentV2FleetPlan = (fleetRunId: string) =>
  invoke<string[]>("agent_v2_fleet_plan_pause", { fleetRunId });

export const continueAgentV2FleetPlan = (fleetRunId: string, approvalId: string) =>
  invoke<string[]>("agent_v2_fleet_plan_continue", { request: { fleetRunId, approvalId } });

export const cancelAgentV2FleetPlan = (fleetRunId: string) =>
  invoke<string[]>("agent_v2_fleet_plan_cancel", { fleetRunId });

export const purgeAgentV3Session = (runId: string | null) =>
  invoke<void>("agent_v3_session_purge", { runId });

export const listAgentV3Audit = (limit = 100) =>
  invoke<AgentAuditRecordV3[]>("agent_v3_audit_list", { limit });

export const clearAgentV3Audit = () =>
  invoke<void>("agent_v3_audit_clear");

export const probeAgentV3Elevation = (sessionId: string) =>
  invoke<ElevationProbeResult>("agent_v3_elevation_probe", { sessionId });

export const getAgentV3RemediationPlan = (planId: string) =>
  invoke<RemediationPlan>("agent_v3_remediation_plan_get", { planId });

export const listAgentV3RemediationPlans = (runId: string) =>
  invoke<RemediationPlan[]>("agent_v3_remediation_plan_list", { runId });

export const toggleAgentV3RemediationPlanStep = (
  planId: string,
  stepId: string,
  selected: boolean,
) =>
  invoke<RemediationPlan>("agent_v3_remediation_plan_toggle_step", {
    request: { planId, stepId, selected },
  });

export const approveAgentV3RemediationPlan = (
  planId: string,
  version: number,
  planHash: string,
  mode: PlanApprovalMode,
  sudoPassword?: string | null,
) =>
  invoke<RemediationPlan>("agent_v3_remediation_plan_approve", {
    request: { planId, version, planHash, mode, sudoPassword: sudoPassword ?? null },
  });

export const rejectAgentV3RemediationPlan = (
  planId: string,
  feedback?: string | null,
) =>
  invoke<RemediationPlan>("agent_v3_remediation_plan_reject", {
    request: { planId, feedback: feedback ?? null },
  });

export const rollbackAgentV3RemediationPlan = (planId: string) =>
  invoke<PlanRollbackReport>("agent_v3_remediation_plan_rollback", { planId });
