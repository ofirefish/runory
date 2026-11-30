import { Check, Play, RotateCcw, ShieldAlert, X } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { PlanApprovalMode, PlanRollbackReport, RemediationPlan } from "../../../types/agent-v2";

export function RemediationPlanCard({
  plan,
  busy,
  onToggleStep,
  onApprove,
  onReject,
  onRollback,
  rollbackReport,
}: {
  plan: RemediationPlan;
  busy?: boolean;
  onToggleStep: (stepId: string, selected: boolean) => void;
  onApprove: (mode: PlanApprovalMode, sudoPassword?: string) => void;
  onReject: (feedback?: string) => void;
  onRollback: () => void;
  rollbackReport?: PlanRollbackReport | null;
}) {
  const { t } = useTranslation();
  const [sudoPassword, setSudoPassword] = useState("");
  const [feedback, setFeedback] = useState("");
  const [rejectOpen, setRejectOpen] = useState(false);

  const needsElevation = plan.steps.some(
    (step) => step.selected && step.kind.kind === "exec_command" && step.kind.requiresElevation,
  );
  const canApprove = plan.state === "awaiting_approval" || plan.state === "partially_completed";
  const canRollback =
    (plan.state === "completed" || plan.state === "partially_completed" || plan.state === "failed") &&
    plan.steps.some((step) => step.status === "succeeded");

  const submitApprove = (mode: PlanApprovalMode) => {
    const transient = sudoPassword;
    setSudoPassword("");
    onApprove(mode, transient || undefined);
  };

  return (
    <section className="remediation-plan-card" aria-label={t("contextPanel.remediation.title")}>
      <div className="remediation-plan-header">
        <div>
          <strong>{plan.title}</strong>
          {plan.summary && <p className="text-xs text-[hsl(var(--muted))]">{plan.summary}</p>}
        </div>
        <span className="agent-approval-risk">
          {t(`contextPanel.remediation.state.${plan.state}`, { defaultValue: plan.state })}
        </span>
      </div>

      <div className="remediation-plan-steps">
        {plan.steps.map((step) => (
          <div key={step.id} className="remediation-step-row">
            <div className="remediation-step-meta">
              {step.optional && plan.state === "awaiting_approval" && (
                <input
                  type="checkbox"
                  checked={step.selected}
                  disabled={busy}
                  aria-label={t("contextPanel.remediation.toggleOptional", { title: step.title })}
                  onChange={(event) => onToggleStep(step.id, event.target.checked)}
                />
              )}
              <span className="font-mono text-[11px] opacity-75">
                #{step.order + 1} · {t(`contextPanel.remediation.phase.${step.phase}`, { defaultValue: step.phase })}
              </span>
              <strong>{step.title}</strong>
              <span className="agent-command-mutability">{step.riskTier}</span>
              <span className="agent-command-mutability">
                {t(step.reversible ? "contextPanel.remediation.reversible" : "contextPanel.remediation.nonReversible")}
              </span>
              <span className="ml-auto text-[11px] opacity-75">
                {t(`contextPanel.remediation.stepStatus.${step.status}`, { defaultValue: step.status })}
              </span>
            </div>

            {step.reason && <p className="text-xs text-[hsl(var(--muted))]">{step.reason}</p>}

            {step.kind.kind === "exec_command" && (
              <pre className="remediation-diff"><code>$ {step.kind.command}</code></pre>
            )}
            {(step.kind.kind === "fs_patch" || step.kind.kind === "fs_write") && (
              <pre className="remediation-diff"><code>{step.kind.unifiedDiff || step.kind.path}</code></pre>
            )}
            {step.kind.kind === "verify_wait" && (
              <pre className="remediation-diff"><code>$ {step.kind.request.command}</code></pre>
            )}

            {canApprove && step.selected && step.status === "pending" && (
              <div className="remediation-plan-actions">
                <button
                  type="button"
                  className="plan-btn"
                  disabled={busy}
                  onClick={() => submitApprove({ mode: "single_step", stepId: step.id })}
                >
                  <Play size={12} aria-hidden />
                  {t("contextPanel.remediation.runSingleStep")}
                </button>
              </div>
            )}
          </div>
        ))}
      </div>

      {canApprove && needsElevation && (
        <label className="flex flex-col gap-1 text-xs">
          <span className="inline-flex items-center gap-1">
            <ShieldAlert size={13} aria-hidden />
            {t("contextPanel.remediation.sudoPasswordLabel")}
          </span>
          <input
            type="password"
            autoComplete="off"
            value={sudoPassword}
            disabled={busy}
            placeholder={t("contextPanel.remediation.sudoPasswordPlaceholder")}
            onChange={(event) => setSudoPassword(event.target.value)}
            className="rounded border border-[hsl(var(--border))] bg-[hsl(var(--bg))] px-2 py-1 text-xs"
          />
        </label>
      )}

      {canApprove && rejectOpen && (
        <div className="flex flex-col gap-2">
          <textarea
            rows={2}
            value={feedback}
            disabled={busy}
            placeholder={t("contextPanel.remediation.rejectFeedbackPlaceholder")}
            onChange={(event) => setFeedback(event.target.value)}
            className="rounded border border-[hsl(var(--border))] bg-[hsl(var(--bg))] px-2 py-1 text-xs"
          />
          <div className="remediation-plan-actions">
            <button
              type="button"
              className="plan-btn"
              disabled={busy}
              onClick={() => {
                onReject(feedback.trim() || undefined);
                setFeedback("");
                setRejectOpen(false);
              }}
            >
              {t("contextPanel.remediation.confirmReject")}
            </button>
            <button type="button" className="plan-btn" disabled={busy} onClick={() => setRejectOpen(false)}>
              {t("common.cancel")}
            </button>
          </div>
        </div>
      )}

      <div className="remediation-plan-actions">
        {canApprove && (
          <>
            <button
              type="button"
              className="plan-btn plan-btn-primary"
              disabled={busy}
              onClick={() => submitApprove({ mode: "all" })}
            >
              <Check size={13} aria-hidden />
              {t("contextPanel.remediation.approveAll")}
            </button>
            <button
              type="button"
              className="plan-btn"
              disabled={busy}
              onClick={() => setRejectOpen((value) => !value)}
            >
              <X size={13} aria-hidden />
              {t("contextPanel.remediation.rejectPlan")}
            </button>
          </>
        )}
        {canRollback && (
          <button type="button" className="plan-btn" disabled={busy} onClick={onRollback}>
            <RotateCcw size={13} aria-hidden />
            {t("contextPanel.remediation.rollback")}
          </button>
        )}
      </div>

      {rollbackReport && (
        <p className="text-xs text-[hsl(var(--muted))]" role="status">
          {t("contextPanel.remediation.rollbackSummary", {
            rolledBack: rollbackReport.rolledBackStepIds.length,
            nonReversible: rollbackReport.nonReversibleStepIds.length,
            failed: rollbackReport.failedRollbackStepIds.length,
          })}
        </p>
      )}
    </section>
  );
}
