import { Bot, Maximize2, Minimize2, PanelRightClose, PanelRightOpen } from "lucide-react";
import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { ServerProfile } from "../../types/domain";
import type { SessionState } from "../../types/session";
import { ContextPanelTabs, type ContextTab } from "./ContextPanelTabs";
import { InspectorPanel } from "./inspector/InspectorPanel";
import { useContextPanelStore } from "./context-panel-store";

const AgentPanel = lazy(() => import("./agent/AgentPanel").then((module) => ({ default: module.AgentPanel })));

const MIN_WIDTH = 360;
const MAX_WIDTH = 600;
const DEFAULT_WIDTH = 420;
const WIDTH_KEY = "runory.contextPanelWidth";

function loadWidth(): number {
  try {
    const stored = Number(localStorage.getItem(WIDTH_KEY));
    if (Number.isFinite(stored) && stored > 0) return Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, stored));
  } catch { /* ignore */ }
  return DEFAULT_WIDTH;
}

/**
 * Right Context Panel: [Inspector] [Agent].
 *
 * Switching tabs never touches the server workspace: no terminal change,
 * no session change, no reconnection. Panel visibility / width / active tab
 * persist to localStorage. UI preferences only — never LLM context or secrets.
 */
export function ContextPanel({ profile, jumpProfile, sessionId, state, connected, onNewTerminal, onDisconnect, onEdit, onOpenMcp, onResize, onSelectServer }: {
  profile: ServerProfile | null;
  jumpProfile: ServerProfile | null;
  sessionId: string | null;
  state: SessionState;
  connected: boolean;
  onNewTerminal: () => void;
  onDisconnect: () => void;
  onEdit: () => void;
  onOpenMcp?: () => void;
  /** Fired continuously during width drag so Main Workspace (xterm) can fit. */
  onResize: () => void;
  onSelectServer: () => void;
}) {
  const { t } = useTranslation();
  const open = useContextPanelStore((store) => store.visible);
  const tab = useContextPanelStore((store) => store.activeTab);
  const focusMode = useContextPanelStore((store) => store.focusMode);
  const setOpen = useContextPanelStore((store) => store.setVisible);
  const setTab = useContextPanelStore((store) => store.setActiveTab);
  const toggleFocusMode = useContextPanelStore((store) => store.toggleFocusMode);
  const [width, setWidth] = useState(loadWidth);
  const [agentRunning, setAgentRunning] = useState(false);
  const [agentMounted, setAgentMounted] = useState(() => tab === "agent");

  useEffect(() => {
    if (tab === "agent") setAgentMounted(true);
  }, [tab]);

  /**
   * Agent running dot on the [Agent] tab. The AgentPanel signals active
   * runs through a tiny custom event (UI preference only — the panel
   * must not reach into the Agent orchestration layer).
   */
  useEffect(() => {
    const onRun = () => setAgentRunning(true);
    const onDone = () => setAgentRunning(false);
    window.addEventListener("runory:agent-run", onRun);
    window.addEventListener("runory:agent-done", onDone);
    return () => {
      window.removeEventListener("runory:agent-run", onRun);
      window.removeEventListener("runory:agent-done", onDone);
    };
  }, []);

  const saveWidth = (value: number) => {
    try { localStorage.setItem(WIDTH_KEY, String(value)); } catch { /* ignore */ }
  };

  const toggleOpen = () => {
    setOpen(!open);
    // Width / collapse changes cascade to xterm fit.
    window.setTimeout(() => onResize(), 0);
  };
  const openAgent = () => {
    setTab("agent");
    if (!open) setOpen(true);
  };
  const tabChanged = (next: ContextTab) => {
    setTab(next);
    window.setTimeout(() => onResize(), 0);
  };
  const beginResize = (event: React.PointerEvent<HTMLDivElement>) => {
    const startX = event.clientX;
    const startWidth = width;
    let finalWidth = startWidth;
    const move = (moveEvent: PointerEvent) => {
      finalWidth = Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, startWidth + startX - moveEvent.clientX));
      setWidth(finalWidth);
      onResize();
    };
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stop);
      saveWidth(finalWidth);
      onResize();
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop, { once: true });
  };

  const handleToggleFocus = () => {
    toggleFocusMode();
    window.setTimeout(() => onResize(), 0);
  };

  return open ? (
    <>
      <div className="context-panel-backdrop" aria-hidden onClick={toggleOpen} />
      <aside className={`context-panel${focusMode ? " focus-workspace" : ""}`} style={focusMode ? undefined : { width, flexBasis: width }} aria-label={t("contextPanel.title")}>
        {!focusMode && <div className="inspector-resize-handle" role="separator" aria-label={t("shell.resizeInspector")} aria-orientation="vertical" onPointerDown={beginResize} />}
        <div className="context-panel-header-wrap">
          <ContextPanelTabs active={tab} onChange={tabChanged} running={agentRunning} />
          <div className="context-panel-header-actions">
            {tab === "agent" && (
              <button
                type="button"
                className="context-panel-toggle"
                aria-label={t(focusMode ? "contextPanel.exitFocus" : "contextPanel.enterFocus")}
                title={t(focusMode ? "contextPanel.exitFocus" : "contextPanel.enterFocus")}
                onClick={handleToggleFocus}
              >
                {focusMode ? <Minimize2 size={15} /> : <Maximize2 size={15} />}
              </button>
            )}
            <button type="button" className="context-panel-toggle" aria-label={t("contextPanel.hide")} title={t("contextPanel.hide")} onClick={toggleOpen}><PanelRightClose size={16} /></button>
          </div>
        </div>
        <div className="context-panel-content" id="context-panel-content">
          <div className="context-panel-pane" hidden={tab !== "inspector"}>
            <InspectorPanel profile={profile} jumpProfile={jumpProfile} state={state} connected={connected} onNewTerminal={onNewTerminal} onDisconnect={onDisconnect} onEdit={onEdit} onOpenMcp={onOpenMcp} />
          </div>
          {agentMounted && (
            <div className="context-panel-pane" hidden={tab !== "agent"}>
              <Suspense fallback={<p className="p-4 text-[hsl(var(--muted))]" role="status">{t("common.loading")}</p>}>
                <AgentPanel profile={profile} sessionId={sessionId} state={state} connected={connected} onNewTerminal={onNewTerminal} onSelectServer={onSelectServer} />
              </Suspense>
            </div>
          )}
        </div>
      </aside>
    </>
  ) : (
    <aside className="context-panel-collapsed" aria-label={t("contextPanel.title")}>
      <button type="button" className="collapsed-tab" aria-label={t("agent.title")} title={t("agent.title")} onClick={openAgent}><Bot size={16} /></button>
      <button type="button" className="collapsed-tab" aria-label={t("inspector.show")} title={t("inspector.show")} onClick={toggleOpen}><PanelRightOpen size={16} /></button>
    </aside>
  );
}
