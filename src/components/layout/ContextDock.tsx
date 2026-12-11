import { FolderClosed, LayoutDashboard, PanelRightOpen, Rocket, ServerCog, SquareTerminal } from "lucide-react";
import { lazy, Suspense, useState, type ComponentType, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { BaotaIcon } from "../../features/profiles/OsLogo";
import { useContextPanelStore } from "../context-panel/context-panel-store";
import type { WorkspaceView } from "./workspace-view";
import { PluginWorkspaceSection } from "../../features/plugins/workspace/PluginWorkspaceSection";

const BaotaWebView = lazy(() => import("../../features/sessions/BaotaWebView").then((module) => ({ default: module.BaotaWebView })));
const FilesView = lazy(() => import("../../features/files/FilesView").then((module) => ({ default: module.FilesView })));
const DashboardView = lazy(() => import("../../features/dashboard/DashboardView").then((module) => ({ default: module.DashboardView })));
const OperationsView = lazy(() => import("../../features/operations/OperationsView").then((module) => ({ default: module.OperationsView })));
const DeploymentView = lazy(() => import("../../features/deployment/DeploymentView").then((module) => ({ default: module.DeploymentView })));

function DockViewFallback() {
  const { t } = useTranslation();
  return <p className="p-4 text-[hsl(var(--muted))]" role="status">{t("common.loading")}</p>;
}

export function ContextDock({ view, terminalContent, sessionId, profileId, active, onViewChange, terminalOnly = false }: {
  view: WorkspaceView;
  terminalContent: (toolbarHost: HTMLDivElement | null) => ReactNode;
  sessionId: string | null;
  profileId: string;
  active: boolean;
  onViewChange: (view: WorkspaceView) => void;
  terminalOnly?: boolean;
}) {
  const { t } = useTranslation();
  const [terminalToolbarHost, setTerminalToolbarHost] = useState<HTMLDivElement | null>(null);
  const panelVisible = useContextPanelStore((store) => store.visible);
  /** Keep the collapsed Context Panel reachable in the fixed tab-strip actions. */
  const showContextPanel = () => useContextPanelStore.getState().setVisible(true);
  const allTabs: { id: WorkspaceView; icon: ComponentType<{ size?: number }>; label: string }[] = [
    { id: "terminal", icon: SquareTerminal, label: t("terminal.title") },
    { id: "baota", icon: BaotaIcon, label: t("baota.tabTitle") },
    { id: "files", icon: FolderClosed, label: t("files.title") },
    { id: "dashboard", icon: LayoutDashboard, label: t("dashboard.title") },
    { id: "operations", icon: ServerCog, label: t("operations.title") },
    { id: "deployment", icon: Rocket, label: t("deployment.title") },
  ];
  const tabs = terminalOnly
    ? allTabs.filter((tab) => tab.id === "terminal" || tab.id === "baota")
    : allTabs.filter((tab) => tab.id !== "baota");
  const effectiveView: WorkspaceView = terminalOnly
    ? (view === "baota" ? "baota" : "terminal")
    : (view === "baota" ? "terminal" : view);
  return <section className="context-dock context-dock-top" aria-label={t("dock.title")}>
    <header className="dock-tabs"><div className="dock-view-tabs">{tabs.map((tab) => <button key={tab.id} type="button" className={effectiveView === tab.id ? "active" : ""} onClick={() => onViewChange(tab.id)} aria-current={effectiveView === tab.id ? "page" : undefined}><tab.icon size={14} />{tab.label}</button>)}</div>
      <div className="dock-actions">
        {!panelVisible && <button type="button" className="dock-panel-restore" aria-label={t("contextPanel.show")} title={t("contextPanel.show")} onClick={showContextPanel}><PanelRightOpen size={16} /></button>}
        <div ref={setTerminalToolbarHost} hidden={!active || effectiveView !== "terminal"} />
      </div>
    </header>
    <div className="dock-content relative">
      {/* Never use display:none on the terminal host — xterm must keep a measurable box. */}
      <div className={effectiveView === "terminal" ? "flex h-full min-h-0 flex-col" : "pointer-events-none absolute inset-0 -z-10 invisible"} aria-hidden={effectiveView !== "terminal"}>
        <div className="min-h-0 flex-1">{terminalContent(terminalToolbarHost)}</div>
        {effectiveView === "terminal" && active && !terminalOnly ? (
          <div className="max-h-48 shrink-0 overflow-auto bg-[hsl(var(--surface))] px-3 pb-2">
            <PluginWorkspaceSection
              category="terminal"
              titleKey="plugins.workspace.section.terminal"
              hostId={profileId}
              sessionId={sessionId}
            />
          </div>
        ) : null}
      </div>
      {terminalOnly && effectiveView === "baota" && (
        <Suspense fallback={<DockViewFallback />}>
          <BaotaWebView profileId={profileId} active={active && effectiveView === "baota"} />
        </Suspense>
      )}
      {!terminalOnly && <Suspense fallback={<DockViewFallback />}>
        {effectiveView === "files" && <FilesView sessionId={sessionId} profileId={profileId} active={active && effectiveView === "files"} />}
        {effectiveView === "dashboard" && <DashboardView sessionId={sessionId} active={active && effectiveView === "dashboard"} />}
        {effectiveView === "operations" && <OperationsView sessionId={sessionId} active={active && effectiveView === "operations"} />}
        {effectiveView === "deployment" && <DeploymentView sessionId={sessionId} profileId={profileId} />}
      </Suspense>}
    </div>
  </section>;
}
