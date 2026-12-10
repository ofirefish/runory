import { create } from "zustand";
import type { WorkflowPlanDto, WorkflowRunDto, WorkflowStepStatusDto } from "../types/plugin";
import {
  pluginWorkflowCancel,
  pluginWorkflowExecute,
  pluginWorkflowPlan,
} from "../../../lib/tauri/plugins";
import { appErrorCode } from "../../../lib/app-error";

export type LiveWorkflowEvent =
  | { type: "started"; runId: string; workflowId: string }
  | { type: "stepStarted"; runId: string; stepId: string }
  | { type: "stepOutput"; runId: string; stepId: string; stdoutPreview?: string | null }
  | { type: "stepCompleted"; runId: string; stepId: string; state: string }
  | { type: "completed"; runId: string; state: string };

type WorkflowRunStore = {
  plan: WorkflowPlanDto | null;
  run: WorkflowRunDto | null;
  activeRunId: string | null;
  steps: WorkflowStepStatusDto[];
  busy: boolean;
  cancelling: boolean;
  /** Stable error code key: planFailed / executeFailed / PLUGIN_* / UNKNOWN */
  error: string | null;
  planWorkflow: (args: {
    pluginId: string;
    workflowId: string;
    hostId?: string;
    sessionId?: string;
    inputs?: Record<string, unknown>;
  }) => Promise<WorkflowPlanDto>;
  executePlan: (planId: string) => Promise<WorkflowRunDto>;
  cancelRun: (runId: string) => Promise<void>;
  applyLiveEvent: (event: LiveWorkflowEvent) => void;
  reset: () => void;
};

let activeGeneration = 0;

export const useWorkflowRunStore = create<WorkflowRunStore>((set) => ({
  plan: null,
  run: null,
  activeRunId: null,
  steps: [],
  busy: false,
  cancelling: false,
  error: null,
  planWorkflow: async (args) => {
    const gen = ++activeGeneration;
    set({ busy: true, error: null, run: null, activeRunId: null, steps: [] });
    try {
      const plan = await pluginWorkflowPlan({
        pluginId: args.pluginId,
        workflowId: args.workflowId,
        hostId: args.hostId,
        sessionId: args.sessionId,
        inputs: args.inputs ?? {},
      });
      if (gen !== activeGeneration) return plan;
      set({ plan, busy: false });
      return plan;
    } catch (error) {
      if (gen === activeGeneration) {
        const code = appErrorCode(error);
        set({
          busy: false,
          error: code === "UNKNOWN" ? "planFailed" : code,
        });
      }
      throw error;
    }
  },
  executePlan: async (planId) => {
    const gen = ++activeGeneration;
    set((state) => ({
      busy: true,
      cancelling: false,
      error: null,
      run: null,
      activeRunId: null,
      steps: (state.plan?.steps ?? []).map((s) => ({
        stepId: s.stepId,
        actionId: s.actionId,
        state: "pending",
        summary: s.plan.summary,
      })),
    }));
    try {
      const run = await pluginWorkflowExecute(planId);
      if (gen !== activeGeneration) return run;
      set({
        plan: null,
        run,
        activeRunId: null,
        steps: run.steps ?? [],
        busy: false,
        cancelling: false,
      });
      return run;
    } catch (error) {
      if (gen === activeGeneration) {
        const code = appErrorCode(error);
        set({
          // The plan was consumed server-side on execute; clear it so UI prompts re-plan.
          plan: null,
          activeRunId: null,
          busy: false,
          cancelling: false,
          error: code === "UNKNOWN" ? "executeFailed" : code,
        });
      }
      throw error;
    }
  },
  cancelRun: async (runId) => {
    set({ cancelling: true });
    try {
      await pluginWorkflowCancel(runId);
    } finally {
      set({ cancelling: false });
    }
  },
  applyLiveEvent: (event) => {
    set((state) => {
      if (!state.busy && state.activeRunId !== event.runId) {
        return state;
      }
      if (event.type === "started") {
        return { activeRunId: event.runId };
      }
      if (event.type === "stepStarted") {
        const exists = state.steps.some((s) => s.stepId === event.stepId);
        const steps = exists
          ? state.steps.map((s) =>
              s.stepId === event.stepId ? { ...s, state: "running" } : s,
            )
          : [
              ...state.steps,
              { stepId: event.stepId, actionId: "", state: "running" },
            ];
        return { activeRunId: event.runId, steps };
      }
      if (event.type === "stepOutput") {
        const steps = state.steps.map((s) =>
          s.stepId === event.stepId
            ? { ...s, stdout: event.stdoutPreview ?? s.stdout }
            : s,
        );
        return { activeRunId: event.runId, steps };
      }
      if (event.type === "stepCompleted") {
        const steps = state.steps.map((s) =>
          s.stepId === event.stepId ? { ...s, state: event.state } : s,
        );
        return { activeRunId: event.runId, steps };
      }
      if (event.type === "completed") {
        return { activeRunId: null };
      }
      return state;
    });
  },
  reset: () => {
    activeGeneration += 1;
    set({
      plan: null,
      run: null,
      activeRunId: null,
      steps: [],
      busy: false,
      cancelling: false,
      error: null,
    });
  },
}));
