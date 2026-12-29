import {
  Bot,
  Check,
  Copy,
  KeyRound,
  Lock,
  Plug,
  RefreshCw,
  Search,
  Server,
  ShieldCheck,
  SlidersHorizontal,
  Wifi,
  WifiOff,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "../../components/ui/button";
import { DialogShell } from "../../components/ui/dialog-shell";
import { Input } from "../../components/ui/input";
import { SelectControl } from "../../components/ui/select-control";
import { Switch } from "../../components/ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../../components/ui/tabs";
import { appErrorCode } from "../../lib/app-error";
import {
  buildBatchAgentConfig,
  configureServerMcp,
  listServerMcp,
  maskMcpToken,
  revealServerMcpToken,
  serverMcpSlug,
  updateServerMcpPort,
  type ServerMcpClientTarget,
} from "../../lib/tauri/server-mcp";
import { useCatalogStore } from "../../stores/catalog-store";
import { useSessionStore } from "../../stores/session-store";
import type { ServerProfile } from "../../types/domain";
import type { ExternalMcpAgentId, ServerMcpEndpointStatus } from "../../types/server-mcp";
import { ServerMcpDialog } from "../profiles/ServerMcpDialog";

type FilterMode = "all" | "enabled" | "disabled" | "ready";

const AGENTS: { id: ExternalMcpAgentId; labelKey: string }[] = [
  { id: "codex", labelKey: "serverMcp.agent.codex" },
  { id: "claude-code", labelKey: "serverMcp.agent.claudeCode" },
  { id: "cursor", labelKey: "serverMcp.agent.cursor" },
  { id: "gemini-cli", labelKey: "serverMcp.agent.geminiCli" },
  { id: "opencode", labelKey: "serverMcp.agent.opencode" },
];

function errorMessage(t: (key: string) => string, error: unknown): string {
  const code = appErrorCode(error);
  const specific = `errors.${code}`;
  const translated = t(specific);
  return translated !== specific ? translated : t("errors.UNKNOWN");
}

export function McpServersPage({
  onConnectProfile,
}: {
  onConnectProfile: (profileId: string) => void;
}) {
  const { t } = useTranslation();
  const profiles = useCatalogStore((store) => store.profiles);
  const sessionTabs = useSessionStore((store) => store.tabs);
  const [statuses, setStatuses] = useState<ServerMcpEndpointStatus[]>([]);
  const [loading, setLoading] = useState(true);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<FilterMode>("all");
  const [selectedProfile, setSelectedProfile] = useState<ServerProfile | null>(null);
  const [portInput, setPortInput] = useState("38471");
  const [portDirty, setPortDirty] = useState(false);
  const [portBusy, setPortBusy] = useState(false);

  // Batch export dialog state
  const [batchOpen, setBatchOpen] = useState(false);
  const [batchLoading, setBatchLoading] = useState(false);
  const [batchAgent, setBatchAgent] = useState<ExternalMcpAgentId>("codex");
  const [batchTargets, setBatchTargets] = useState<ServerMcpClientTarget[]>([]);
  const [batchCopied, setBatchCopied] = useState(false);

  const refresh = useCallback(async () => {
    setErrorText(null);
    try {
      const items = await listServerMcp();
      setStatuses(items);
      if (items.length > 0) {
        setPortInput(String(items[0].preferredPort));
        setPortDirty(false);
      }
    } catch (error) {
      setErrorText(errorMessage(t, error));
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    void refresh();
  }, [refresh, profiles.length, sessionTabs.length]);

  const statusByProfile = useMemo(() => {
    const map = new Map<string, ServerMcpEndpointStatus>();
    for (const item of statuses) map.set(item.profileId, item);
    return map;
  }, [statuses]);

  const rows = useMemo(() => {
    return profiles
      .map((profile) => {
        const status = statusByProfile.get(profile.id);
        const connected =
          status?.sessionConnected ??
          sessionTabs.some((tab) => tab.profileId === profile.id && tab.state === "connected");
        const slug = serverMcpSlug(profile.name, profile.id, status?.alias);
        return { profile, status, connected, slug };
      })
      .filter(({ profile, status, connected, slug }) => {
        if (filter === "enabled" && !status?.enabled) return false;
        if (filter === "disabled" && status?.enabled) return false;
        if (filter === "ready" && !(status?.enabled && connected && !status.tokenLocked)) {
          return false;
        }
        const q = query.trim().toLowerCase();
        if (!q) return true;
        const address =
          profile.connectionRoute.type === "baotaPanel"
            ? profile.connectionRoute.panelUrl
            : `${profile.username}@${profile.host}:${profile.port}`;
        return `${profile.name} ${address} ${slug}`
          .toLowerCase()
          .includes(q);
      });
  }, [filter, profiles, query, sessionTabs, statusByProfile]);

  const enabledStatuses = statuses.filter((item) => item.enabled);
  const readyCount = statuses.filter(
    (item) => item.enabled && item.sessionConnected && !item.tokenLocked,
  ).length;
  const totalRequests = statuses.reduce((acc, item) => acc + item.totalRequests, 0);
  const listeningPort = statuses.find((item) => item.listeningPort !== null)?.listeningPort ?? null;

  const toggleServer = async (profile: ServerProfile, enabled: boolean) => {
    const current = statusByProfile.get(profile.id);
    setBusyId(profile.id);
    setErrorText(null);
    try {
      await configureServerMcp({
        profileId: profile.id,
        enabled,
        persistToken: current?.persistToken ?? true,
      });
      await refresh();
    } catch (error) {
      setErrorText(errorMessage(t, error));
    } finally {
      setBusyId(null);
    }
  };

  const handlePortSave = async () => {
    const parsed = Number(portInput.trim());
    if (!Number.isInteger(parsed) || parsed < 1024 || parsed > 65535) {
      setErrorText(t("errors.MCP_SERVER_PORT_INVALID"));
      return;
    }
    setPortBusy(true);
    setErrorText(null);
    try {
      await updateServerMcpPort(parsed);
      await refresh();
      toast.success(t("serverMcp.portUpdated"));
    } catch (error) {
      setErrorText(errorMessage(t, error));
    } finally {
      setPortBusy(false);
    }
  };

  const openBatchExport = async () => {
    setBatchOpen(true);
    setBatchLoading(true);
    setBatchCopied(false);
    try {
      const revealedTargets: ServerMcpClientTarget[] = [];
      for (const status of enabledStatuses) {
        if (!status.hasToken) continue;
        const profile = profiles.find((p) => p.id === status.profileId);
        if (!profile) continue;
        try {
          const revealed = await revealServerMcpToken(status.profileId);
          revealedTargets.push({
            name: profile.name,
            profileId: profile.id,
            alias: status.alias,
            endpointUrl: revealed.endpointUrl,
            token: revealed.token,
          });
        } catch {
          // Skip locked/unavailable tokens cleanly.
        }
      }
      setBatchTargets(revealedTargets);
    } finally {
      setBatchLoading(false);
    }
  };

  const batchPreview = useMemo(
    () =>
      buildBatchAgentConfig(
        batchAgent,
        batchTargets.map((item) => ({ ...item, token: maskMcpToken(item.token) })),
      ),
    [batchAgent, batchTargets],
  );
  const batchCopyText = useMemo(
    () => buildBatchAgentConfig(batchAgent, batchTargets),
    [batchAgent, batchTargets],
  );

  const copyBatch = async () => {
    if (!batchCopyText) return;
    try {
      await navigator.clipboard.writeText(batchCopyText);
      setBatchCopied(true);
      toast.success(t("serverMcp.copied"));
      window.setTimeout(() => setBatchCopied(false), 1800);
    } catch {
      toast.error(t("serverMcp.copyFailed"));
    }
  };

  return (
    <main
      className="flex min-w-0 flex-1 flex-col overflow-hidden bg-[hsl(var(--background))]"
      aria-label={t("serverMcp.pageTitle")}
    >
      <header className="flex flex-wrap items-center justify-between gap-3 border-b px-6 py-4">
        <div className="flex items-center gap-3">
          <span className="flex size-9 items-center justify-center rounded-lg border bg-[hsl(var(--surface))]">
            <Bot size={18} aria-hidden="true" />
          </span>
          <div>
            <h1 className="text-base font-semibold">{t("serverMcp.pageTitle")}</h1>
            <p className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.pageSubtitle")}</p>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <span className="inline-flex items-center gap-1.5 rounded-full border bg-[hsl(var(--surface))] px-2.5 py-1 text-xs text-[hsl(var(--muted))]">
            <ShieldCheck size={13} aria-hidden="true" />
            {t("serverMcp.localReadOnlyScope")}
          </span>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={enabledStatuses.length === 0}
            onClick={() => void openBatchExport()}
          >
            <Copy size={14} aria-hidden="true" />
            {t("serverMcp.batchExportAction")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => void refresh()}
            aria-label={t("files.refresh")}
          >
            <RefreshCw size={14} aria-hidden="true" />
          </Button>
        </div>
      </header>

      <div className="flex-1 space-y-4 overflow-y-auto px-6 py-5">
        <section className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
          <div className="rounded-lg border bg-[hsl(var(--surface))] p-3.5">
            <div className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.statListener")}</div>
            <div className="mt-1 flex items-center gap-2 font-mono text-sm font-semibold">
              <span
                className={`size-2 rounded-full ${listeningPort ? "bg-emerald-500" : "bg-slate-400"}`}
                aria-hidden="true"
              />
              {listeningPort ? `127.0.0.1:${listeningPort}` : t("serverMcp.listenerIdle")}
            </div>
          </div>

          <div className="rounded-lg border bg-[hsl(var(--surface))] p-3.5">
            <div className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.statEnabled")}</div>
            <div className="mt-1 text-lg font-semibold">
              {enabledStatuses.length}
              <span className="ml-1 text-xs font-normal text-[hsl(var(--muted))]">
                / {profiles.length}
              </span>
            </div>
          </div>

          <div className="rounded-lg border bg-[hsl(var(--surface))] p-3.5">
            <div className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.statReady")}</div>
            <div className="mt-1 text-lg font-semibold text-emerald-500">{readyCount}</div>
          </div>

          <div className="rounded-lg border bg-[hsl(var(--surface))] p-3.5">
            <div className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.statRequests")}</div>
            <div className="mt-1 text-lg font-semibold">{totalRequests}</div>
          </div>
        </section>

        <section className="flex flex-wrap items-center justify-between gap-3 rounded-lg border bg-[hsl(var(--surface))] px-4 py-3">
          <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
            <div className="relative min-w-[200px] flex-1 sm:max-w-xs">
              <Search
                size={14}
                className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-[hsl(var(--muted))]"
                aria-hidden="true"
              />
              <Input
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder={t("serverMcp.searchPlaceholder")}
                aria-label={t("serverMcp.searchPlaceholder")}
                className="h-8 pl-8 text-xs"
              />
            </div>
            <SelectControl<FilterMode>
              label={t("serverMcp.filterLabel")}
              value={filter}
              onValueChange={setFilter}
              options={[
                { value: "all", label: t("serverMcp.filter.all") },
                { value: "enabled", label: t("serverMcp.filter.enabled") },
                { value: "ready", label: t("serverMcp.filter.ready") },
                { value: "disabled", label: t("serverMcp.filter.disabled") },
              ]}
            />
          </div>

          <div className="flex items-center gap-2">
            <span className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.portLabel")}</span>
            <Input
              type="number"
              min={1024}
              max={65535}
              value={portInput}
              disabled={portBusy}
              aria-label={t("serverMcp.portLabel")}
              className="h-8 w-24 font-mono text-xs"
              onChange={(event) => {
                setPortInput(event.target.value);
                setPortDirty(true);
              }}
            />
            <Button
              type="button"
              size="sm"
              variant="secondary"
              disabled={portBusy || !portDirty}
              onClick={() => void handlePortSave()}
            >
              {t("common.save")}
            </Button>
          </div>
        </section>

        {errorText && (
          <p
            role="alert"
            className="rounded-lg border border-red-500/40 bg-red-500/10 px-4 py-2.5 text-sm text-red-500"
          >
            {errorText}
          </p>
        )}

        {loading ? (
          <p className="py-10 text-center text-sm text-[hsl(var(--muted))]" role="status">
            {t("common.loading")}
          </p>
        ) : rows.length === 0 ? (
          <div className="flex flex-col items-center justify-center gap-2 rounded-lg border bg-[hsl(var(--surface))] py-12 text-center">
            <Server size={24} className="text-[hsl(var(--muted))]" aria-hidden="true" />
            <h2 className="text-sm font-medium">{t("serverMcp.emptyTitle")}</h2>
            <p className="max-w-md text-xs text-[hsl(var(--muted))]">{t("serverMcp.emptyHint")}</p>
          </div>
        ) : (
          <div className="divide-y rounded-lg border bg-[hsl(var(--surface))]">
            {rows.map(({ profile, status, connected, slug }) => {
              const supported = status?.supported ?? true;
              const enabled = status?.enabled ?? false;
              const rowBusy = busyId === profile.id;
              return (
                <div
                  key={profile.id}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
                >
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-medium text-sm">{profile.name}</span>
                      <span className="rounded border bg-[hsl(var(--elevated))] px-1.5 py-0.5 font-mono text-[11px] text-[hsl(var(--muted))]">
                        {slug}
                      </span>
                      {connected ? (
                        <span className="inline-flex items-center gap-1 text-xs text-emerald-500">
                          <Wifi size={12} aria-hidden="true" />
                          {t("status.connected")}
                        </span>
                      ) : (
                        <span className="inline-flex items-center gap-1 text-xs text-[hsl(var(--muted))]">
                          <WifiOff size={12} aria-hidden="true" />
                          {t("status.disconnected")}
                        </span>
                      )}
                      {status?.tokenLocked && (
                        <span className="inline-flex items-center gap-1 text-xs text-amber-500">
                          <Lock size={12} aria-hidden="true" />
                          {t("serverMcp.vaultLockedTitle")}
                        </span>
                      )}
                    </div>
                    <div className="flex flex-wrap items-center gap-3 text-xs text-[hsl(var(--muted))]">
                      <span className="font-mono">
                        {profile.connectionRoute.type === "baotaPanel"
                          ? profile.connectionRoute.panelUrl
                          : `${profile.username}@${profile.host}:${profile.port}`}
                      </span>
                      {profile.connectionRoute.type === "baotaPanel" && (
                        <span className="rounded border px-1.5 py-0.5 text-[10px]">
                          {t("profile.routeBaota")}
                        </span>
                      )}
                      {enabled && status && (
                        <>
                          <span className="inline-flex items-center gap-1">
                            <KeyRound size={11} aria-hidden="true" />
                            {t(
                              status.persistToken
                                ? "serverMcp.tokenModePersistent"
                                : "serverMcp.tokenModeSession",
                            )}
                          </span>
                          <span>{t("serverMcp.requestCount", { count: status.totalRequests })}</span>
                        </>
                      )}
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    {!connected && (
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        onClick={() => onConnectProfile(profile.id)}
                      >
                        <Plug size={13} aria-hidden="true" />
                        {t("terminal.connect")}
                      </Button>
                    )}
                    <Button
                      type="button"
                      size="sm"
                      variant="secondary"
                      disabled={!supported}
                      onClick={() => setSelectedProfile(profile)}
                    >
                      <SlidersHorizontal size={13} aria-hidden="true" />
                      {t("serverMcp.configureAction")}
                    </Button>
                    <Switch
                      checked={enabled}
                      disabled={rowBusy || !supported || !(status?.platformSupported ?? true)}
                      aria-label={t("serverMcp.toggleForServer", { name: profile.name })}
                      onCheckedChange={(checked) => void toggleServer(profile, checked)}
                    />
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      <footer className="flex items-center gap-2 border-t px-6 py-2.5 text-xs text-[hsl(var(--muted))]">
        <ShieldCheck size={13} aria-hidden="true" />
        <span>{t("serverMcp.securityDescription")}</span>
      </footer>

      {selectedProfile && (
        <ServerMcpDialog
          profile={selectedProfile}
          onClose={() => {
            setSelectedProfile(null);
            void refresh();
          }}
          onConnect={() => onConnectProfile(selectedProfile.id)}
          onUpdated={() => void refresh()}
        />
      )}

      {batchOpen && (
        <DialogShell
          title={t("serverMcp.batchExportTitle")}
          onClose={() => setBatchOpen(false)}
          size="wide"
          contentClassName="space-y-4"
        >
          <p className="text-sm text-[hsl(var(--muted))]">{t("serverMcp.batchExportHint")}</p>
          {batchLoading ? (
            <p className="py-6 text-center text-sm text-[hsl(var(--muted))]" role="status">
              {t("common.loading")}
            </p>
          ) : batchTargets.length === 0 ? (
            <p className="rounded-lg border bg-[hsl(var(--elevated))] px-3.5 py-3 text-sm text-[hsl(var(--muted))]">
              {t("serverMcp.batchExportEmpty")}
            </p>
          ) : (
            <Tabs
              value={batchAgent}
              onValueChange={(value) => setBatchAgent(value as ExternalMcpAgentId)}
            >
              <TabsList className="flex-wrap h-auto gap-1">
                {AGENTS.map((agent) => (
                  <TabsTrigger key={agent.id} value={agent.id} className="text-xs">
                    {t(agent.labelKey)}
                  </TabsTrigger>
                ))}
              </TabsList>
              {AGENTS.map((agent) => (
                <TabsContent key={agent.id} value={agent.id} className="space-y-2">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-xs text-[hsl(var(--muted))]">
                      {t("serverMcp.batchExportCount", { count: batchTargets.length })}
                    </span>
                    <Button type="button" size="sm" variant="secondary" onClick={() => void copyBatch()}>
                      {batchCopied ? <Check size={14} /> : <Copy size={14} />}
                      {t("serverMcp.copyConfig")}
                    </Button>
                  </div>
                  <pre className="max-h-96 overflow-auto rounded-lg border bg-[hsl(var(--elevated))] p-3 font-mono text-xs leading-relaxed">
                    {batchPreview}
                  </pre>
                </TabsContent>
              ))}
            </Tabs>
          )}
        </DialogShell>
      )}
    </main>
  );
}
