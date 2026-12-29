import {
  Check,
  Copy,
  Eye,
  EyeOff,
  KeyRound,
  Lock,
  Plug,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  Terminal,
  Wifi,
  WifiOff,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "../../components/ui/button";
import { DialogShell } from "../../components/ui/dialog-shell";
import { Input } from "../../components/ui/input";
import { Switch } from "../../components/ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../../components/ui/tabs";
import { appErrorCode } from "../../lib/app-error";
import {
  buildAgentClientSnippet,
  configureServerMcp,
  getServerMcpStatus,
  maskMcpToken,
  revealServerMcpToken,
  rotateServerMcpToken,
  serverMcpSlug,
  updateServerMcpPort,
} from "../../lib/tauri/server-mcp";
import type { ServerProfile } from "../../types/domain";
import type {
  ExternalMcpAgentId,
  ServerMcpCapabilities,
  ServerMcpEndpointStatus,
  ServerMcpTokenReveal,
} from "../../types/server-mcp";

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

export function ServerMcpDialog({
  profile,
  onClose,
  onConnect,
  onUpdated,
}: {
  profile: ServerProfile;
  onClose: () => void;
  onConnect?: () => void;
  onUpdated?: () => void;
}) {
  const { t } = useTranslation();
  const [status, setStatus] = useState<ServerMcpEndpointStatus | null>(null);
  const [reveal, setReveal] = useState<ServerMcpTokenReveal | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [showToken, setShowToken] = useState(false);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [portInput, setPortInput] = useState("");
  const [portDirty, setPortDirty] = useState(false);
  const [aliasInput, setAliasInput] = useState("");
  const [aliasDirty, setAliasDirty] = useState(false);
  const [timeoutInput, setTimeoutInput] = useState("30");
  const [timeoutDirty, setTimeoutDirty] = useState(false);
  const [selectedAgent, setSelectedAgent] = useState<ExternalMcpAgentId>("codex");
  const [codexUseEnv, setCodexUseEnv] = useState(false);

  const syncFields = (next: ServerMcpEndpointStatus) => {
    setPortInput(String(next.preferredPort));
    setPortDirty(false);
    setAliasInput(next.alias ?? "");
    setAliasDirty(false);
    setTimeoutInput(String(next.capabilities.maxExecTimeoutSecs));
    setTimeoutDirty(false);
  };

  const loadStatus = useCallback(async () => {
    setErrorText(null);
    try {
      const next = await getServerMcpStatus(profile.id);
      setStatus(next);
      syncFields(next);
      if (next.enabled && next.hasToken) {
        try {
          const revealed = await revealServerMcpToken(profile.id);
          setReveal(revealed);
        } catch {
          setReveal(null);
        }
      } else {
        setReveal(null);
      }
    } catch (error) {
      setErrorText(errorMessage(t, error));
    } finally {
      setLoading(false);
    }
  }, [profile.id, t]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  const copyText = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      toast.success(t("serverMcp.copied"));
      window.setTimeout(() => {
        setCopiedKey((current) => (current === key ? null : current));
      }, 1800);
    } catch {
      toast.error(t("serverMcp.copyFailed"));
    }
  };

  const applyConfig = async (
    enabled: boolean,
    persistToken: boolean,
    options?: { alias?: string; capabilities?: ServerMcpCapabilities },
  ) => {
    setBusy(true);
    setErrorText(null);
    try {
      const next = await configureServerMcp({
        profileId: profile.id,
        enabled,
        persistToken,
        alias: options?.alias,
        capabilities: options?.capabilities,
      });
      setStatus(next);
      syncFields(next);
      if (next.enabled && next.hasToken) {
        const revealed = await revealServerMcpToken(profile.id);
        setReveal(revealed);
      } else {
        setReveal(null);
        setShowToken(false);
      }
      onUpdated?.();
    } catch (error) {
      setErrorText(errorMessage(t, error));
    } finally {
      setBusy(false);
    }
  };

  const updateCapability = (patch: Partial<ServerMcpCapabilities>) => {
    if (!status) return;
    void applyConfig(status.enabled, status.persistToken, {
      capabilities: { ...status.capabilities, ...patch },
    });
  };

  const handleAliasSave = () => {
    if (!status) return;
    const trimmed = aliasInput.trim().toLowerCase();
    if (trimmed.length > 0 && !/^[a-z0-9][a-z0-9_-]{0,39}$/.test(trimmed)) {
      setErrorText(t("serverMcp.aliasInvalid"));
      return;
    }
    void applyConfig(status.enabled, status.persistToken, { alias: trimmed });
  };

  const handleTimeoutSave = () => {
    if (!status) return;
    const parsed = Number(timeoutInput.trim());
    if (!Number.isInteger(parsed) || parsed < 5 || parsed > 120) {
      setErrorText(t("serverMcp.timeoutInvalid"));
      return;
    }
    updateCapability({ maxExecTimeoutSecs: parsed });
  };

  const handleRotate = async () => {
    setBusy(true);
    setErrorText(null);
    try {
      const next = await rotateServerMcpToken(profile.id);
      setStatus(next);
      if (next.enabled && next.hasToken) {
        const revealed = await revealServerMcpToken(profile.id);
        setReveal(revealed);
      }
      onUpdated?.();
      toast.success(t("serverMcp.tokenRotated"));
    } catch (error) {
      setErrorText(errorMessage(t, error));
    } finally {
      setBusy(false);
    }
  };

  const handlePortSave = async () => {
    const parsed = Number(portInput.trim());
    if (!Number.isInteger(parsed) || parsed < 1024 || parsed > 65535) {
      setErrorText(t("errors.MCP_SERVER_PORT_INVALID"));
      return;
    }
    setBusy(true);
    setErrorText(null);
    try {
      await updateServerMcpPort(parsed);
      await loadStatus();
      onUpdated?.();
      toast.success(t("serverMcp.portUpdated"));
    } catch (error) {
      setErrorText(errorMessage(t, error));
    } finally {
      setBusy(false);
    }
  };

  const effectiveUrl = reveal?.endpointUrl ?? status?.endpointUrl ?? "";
  const effectiveToken = reveal?.token ?? "";
  const displayedToken = showToken ? effectiveToken : maskMcpToken(effectiveToken);
  const effectiveSlug = serverMcpSlug(profile.name, profile.id, status?.alias);

  const displaySnippet = useMemo(
    () =>
      effectiveUrl && effectiveToken
        ? buildAgentClientSnippet(selectedAgent, {
            name: profile.name,
            profileId: profile.id,
            alias: status?.alias,
            endpointUrl: effectiveUrl,
            token: displayedToken,
          })
        : null,
    [displayedToken, effectiveToken, effectiveUrl, profile.id, profile.name, selectedAgent, status?.alias],
  );

  const copySnippet = useMemo(
    () =>
      effectiveUrl && effectiveToken
        ? buildAgentClientSnippet(selectedAgent, {
            name: profile.name,
            profileId: profile.id,
            alias: status?.alias,
            endpointUrl: effectiveUrl,
            token: effectiveToken,
          })
        : null,
    [effectiveToken, effectiveUrl, profile.id, profile.name, selectedAgent, status?.alias],
  );

  const controlsDisabled =
    busy || loading || !status || !status.supported || !status.platformSupported;

  return (
    <DialogShell
      title={t("serverMcp.dialogTitle", { name: profile.name })}
      onClose={onClose}
      size="wide"
      contentClassName="space-y-4"
    >
      <p className="text-sm text-[hsl(var(--muted))]">{t("serverMcp.description")}</p>

      {loading ? (
        <p className="py-6 text-center text-sm text-[hsl(var(--muted))]" role="status">
          {t("common.loading")}
        </p>
      ) : status ? (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border bg-[hsl(var(--elevated))] px-3.5 py-2.5 text-sm">
            <div className="flex items-center gap-2">
              {status.sessionConnected ? (
                <Wifi size={15} className="text-emerald-500" aria-hidden="true" />
              ) : (
                <WifiOff size={15} className="text-amber-500" aria-hidden="true" />
              )}
              <span className="font-medium">
                {status.sessionConnected
                  ? t("serverMcp.sessionConnected")
                  : t("serverMcp.sessionDisconnected")}
              </span>
            </div>
            <div className="flex items-center gap-2">
              <span className="inline-flex items-center gap-1 rounded-full border px-2 py-0.5 font-mono text-xs text-[hsl(var(--muted))]">
                {effectiveSlug}
              </span>
              <span className="inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-xs text-[hsl(var(--muted))]">
                <ShieldCheck size={12} aria-hidden="true" />
                {t("serverMcp.readOnlyBadge")}
              </span>
              {!status.sessionConnected && onConnect && (
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  onClick={() => {
                    onClose();
                    onConnect();
                  }}
                >
                  <Plug size={13} aria-hidden="true" />
                  {t("terminal.connect")}
                </Button>
              )}
            </div>
          </div>

          {!status.platformSupported && (
            <p className="rounded-lg border border-amber-500/40 bg-amber-500/10 px-3.5 py-2.5 text-sm">
              {t("errors.MCP_SERVER_UNSUPPORTED_PLATFORM")}
            </p>
          )}

          {status.platformSupported && !status.supported && (
            <p className="rounded-lg border border-amber-500/40 bg-amber-500/10 px-3.5 py-2.5 text-sm">
              {t("errors.MCP_SERVER_UNSUPPORTED_ROUTE")}
            </p>
          )}

          {errorText && (
            <p
              role="alert"
              className="rounded-lg border border-red-500/40 bg-red-500/10 px-3.5 py-2.5 text-sm text-red-500"
            >
              {errorText}
            </p>
          )}

          <div className="space-y-3 rounded-lg border p-3.5">
            <Switch
              label={t("serverMcp.enableLabel")}
              checked={status.enabled}
              disabled={controlsDisabled}
              onCheckedChange={(checked) => void applyConfig(checked, status.persistToken)}
            />
            <p className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.enableHint")}</p>

            <div className="border-t pt-3">
              <Switch
                label={t("serverMcp.persistTokenLabel")}
                checked={status.persistToken}
                disabled={controlsDisabled}
                onCheckedChange={(checked) => void applyConfig(status.enabled, checked)}
              />
              <p className="mt-1 text-xs text-[hsl(var(--muted))]">
                {t("serverMcp.persistTokenHint")}
              </p>
            </div>
          </div>

          {status.tokenLocked && (
            <div className="flex flex-col gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3.5 py-3 text-sm">
              <div className="flex items-center gap-2 font-medium">
                <Lock size={15} aria-hidden="true" />
                <span>{t("serverMcp.vaultLockedTitle")}</span>
              </div>
              <p className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.vaultLockedHint")}</p>
              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  disabled={busy}
                  onClick={() => void applyConfig(true, false)}
                >
                  {t("serverMcp.useSessionToken")}
                </Button>
              </div>
            </div>
          )}

          {status.enabled && effectiveUrl && effectiveToken && displaySnippet && copySnippet && (
            <div className="space-y-3">
              <div className="space-y-2 rounded-lg border p-3.5">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-medium text-[hsl(var(--muted))]">
                    {t("serverMcp.endpointLabel")}
                  </span>
                  <span className="text-xs text-[hsl(var(--muted))]">
                    {t("serverMcp.requestCount", { count: status.totalRequests })}
                  </span>
                </div>
                <div className="flex items-center gap-2">
                  <code className="min-w-0 flex-1 truncate rounded bg-[hsl(var(--elevated))] px-2.5 py-1.5 font-mono text-xs">
                    {effectiveUrl}
                  </code>
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    aria-label={t("serverMcp.copyEndpoint")}
                    onClick={() => void copyText("endpoint", effectiveUrl)}
                  >
                    {copiedKey === "endpoint" ? <Check size={14} /> : <Copy size={14} />}
                    {t("common.copy")}
                  </Button>
                </div>

                <div className="flex items-center justify-between gap-2 pt-2">
                  <span className="flex items-center gap-1.5 text-xs font-medium text-[hsl(var(--muted))]">
                    <KeyRound size={12} aria-hidden="true" />
                    {t("serverMcp.tokenLabel")}
                  </span>
                  <div className="flex items-center gap-1.5">
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      aria-label={t(showToken ? "serverMcp.hideToken" : "serverMcp.showToken")}
                      onClick={() => setShowToken((value) => !value)}
                    >
                      {showToken ? <EyeOff size={14} /> : <Eye size={14} />}
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => void handleRotate()}
                    >
                      <RefreshCw size={13} aria-hidden="true" />
                      {t("serverMcp.rotateToken")}
                    </Button>
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <code className="min-w-0 flex-1 truncate rounded bg-[hsl(var(--elevated))] px-2.5 py-1.5 font-mono text-xs">
                    {displayedToken}
                  </code>
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    aria-label={t("serverMcp.copyToken")}
                    onClick={() => void copyText("token", effectiveToken)}
                  >
                    {copiedKey === "token" ? <Check size={14} /> : <Copy size={14} />}
                    {t("common.copy")}
                  </Button>
                </div>
              </div>

              <div className="space-y-3 rounded-lg border p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-xs font-medium">{t("serverMcp.clientPresetsTitle")}</span>
                  <span className="font-mono text-xs text-[hsl(var(--muted))]">
                    {displaySnippet.configPath}
                  </span>
                </div>
                <Tabs
                  value={selectedAgent}
                  onValueChange={(value) => setSelectedAgent(value as ExternalMcpAgentId)}
                >
                  <TabsList className="flex-wrap h-auto gap-1">
                    {AGENTS.map((agent) => (
                      <TabsTrigger key={agent.id} value={agent.id} className="text-xs">
                        {t(agent.labelKey)}
                      </TabsTrigger>
                    ))}
                  </TabsList>

                  {AGENTS.map((agent) => (
                    <TabsContent key={agent.id} value={agent.id} className="space-y-3">
                      {agent.id === "codex" && (
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex items-center gap-1.5">
                            <Button
                              type="button"
                              size="sm"
                              variant={!codexUseEnv ? "default" : "secondary"}
                              onClick={() => setCodexUseEnv(false)}
                            >
                              {t("serverMcp.tabCodex")}
                            </Button>
                            <Button
                              type="button"
                              size="sm"
                              variant={codexUseEnv ? "default" : "secondary"}
                              onClick={() => setCodexUseEnv(true)}
                            >
                              {t("serverMcp.tabCodexEnv")}
                            </Button>
                          </div>
                          <Button
                            type="button"
                            size="sm"
                            variant="secondary"
                            onClick={() =>
                              void copyText(
                                "agent-config",
                                codexUseEnv && copySnippet.envConfigContent
                                  ? copySnippet.envConfigContent
                                  : copySnippet.configContent,
                              )
                            }
                          >
                            {copiedKey === "agent-config" ? <Check size={14} /> : <Copy size={14} />}
                            {t("serverMcp.copyConfig")}
                          </Button>
                        </div>
                      )}

                      {agent.id !== "codex" && displaySnippet.cliCommand && copySnippet.cliCommand && (
                        <div className="space-y-1.5">
                          <div className="flex items-center justify-between gap-2">
                            <span className="text-xs text-[hsl(var(--muted))]">
                              {t("serverMcp.cliCommandHint")}
                            </span>
                            <Button
                              type="button"
                              size="sm"
                              variant="secondary"
                              onClick={() => void copyText("agent-cli", copySnippet.cliCommand!)}
                            >
                              {copiedKey === "agent-cli" ? <Check size={14} /> : <Copy size={14} />}
                              {t("serverMcp.copyCli")}
                            </Button>
                          </div>
                          <pre className="overflow-x-auto rounded-lg border bg-[hsl(var(--elevated))] p-2.5 font-mono text-xs leading-relaxed">
                            {displaySnippet.cliCommand}
                          </pre>
                        </div>
                      )}

                      <div className="space-y-1.5">
                        {agent.id !== "codex" && (
                          <div className="flex items-center justify-between gap-2">
                            <span className="text-xs text-[hsl(var(--muted))]">
                              {t("serverMcp.configFileHint", { path: displaySnippet.configPath })}
                            </span>
                            <Button
                              type="button"
                              size="sm"
                              variant="secondary"
                              onClick={() => void copyText("agent-config", copySnippet.configContent)}
                            >
                              {copiedKey === "agent-config" ? <Check size={14} /> : <Copy size={14} />}
                              {t("serverMcp.copyConfig")}
                            </Button>
                          </div>
                        )}
                        {agent.id === "codex" && (
                          <p className="text-xs text-[hsl(var(--muted))]">
                            {codexUseEnv && displaySnippet.envVarName
                              ? t("serverMcp.codexEnvHint", { envVar: displaySnippet.envVarName })
                              : t("serverMcp.codexDirectHint")}
                          </p>
                        )}
                        <pre className="overflow-x-auto rounded-lg border bg-[hsl(var(--elevated))] p-3 font-mono text-xs leading-relaxed">
                          {agent.id === "codex" && codexUseEnv && displaySnippet.envConfigContent
                            ? displaySnippet.envConfigContent
                            : displaySnippet.configContent}
                        </pre>
                      </div>
                    </TabsContent>
                  ))}
                </Tabs>
              </div>
            </div>
          )}

          {status.platformSupported && status.supported && (
            <div className="space-y-3 rounded-lg border p-3.5">
              <div className="flex items-center gap-1.5 text-xs font-medium">
                <SlidersHorizontal size={13} aria-hidden="true" />
                <span>{t("serverMcp.customizationTitle")}</span>
              </div>

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <div className="text-xs font-medium">{t("serverMcp.aliasLabel")}</div>
                  <div className="flex items-center gap-2">
                    <Input
                      value={aliasInput}
                      disabled={busy}
                      placeholder={serverMcpSlug(profile.name, profile.id)}
                      aria-label={t("serverMcp.aliasLabel")}
                      className="h-8 font-mono text-xs"
                      onChange={(event) => {
                        setAliasInput(event.target.value);
                        setAliasDirty(true);
                      }}
                    />
                    <Button
                      type="button"
                      size="sm"
                      variant="secondary"
                      disabled={busy || !aliasDirty}
                      onClick={handleAliasSave}
                    >
                      {t("common.save")}
                    </Button>
                  </div>
                  <p className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.aliasHint")}</p>
                </div>

                <div className="space-y-1.5">
                  <div className="text-xs font-medium">{t("serverMcp.timeoutLabel")}</div>
                  <div className="flex items-center gap-2">
                    <Input
                      type="number"
                      min={5}
                      max={120}
                      value={timeoutInput}
                      disabled={busy}
                      aria-label={t("serverMcp.timeoutLabel")}
                      className="h-8 w-24 font-mono text-xs"
                      onChange={(event) => {
                        setTimeoutInput(event.target.value);
                        setTimeoutDirty(true);
                      }}
                    />
                    <Button
                      type="button"
                      size="sm"
                      variant="secondary"
                      disabled={busy || !timeoutDirty}
                      onClick={handleTimeoutSave}
                    >
                      {t("common.save")}
                    </Button>
                  </div>
                  <p className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.timeoutHint")}</p>
                </div>
              </div>

              <div className="grid gap-2.5 border-t pt-3 sm:grid-cols-2">
                <Switch
                  label={t("serverMcp.cap.execReadonly")}
                  checked={status.capabilities.execReadonly}
                  disabled={controlsDisabled}
                  onCheckedChange={(checked) => updateCapability({ execReadonly: checked })}
                />
                <Switch
                  label={t("serverMcp.cap.readFile")}
                  checked={status.capabilities.readFile}
                  disabled={controlsDisabled}
                  onCheckedChange={(checked) => updateCapability({ readFile: checked })}
                />
                <Switch
                  label={t("serverMcp.cap.listDirectory")}
                  checked={status.capabilities.listDirectory}
                  disabled={controlsDisabled}
                  onCheckedChange={(checked) => updateCapability({ listDirectory: checked })}
                />
                <Switch
                  label={t("serverMcp.cap.metrics")}
                  checked={status.capabilities.metrics}
                  disabled={controlsDisabled}
                  onCheckedChange={(checked) => updateCapability({ metrics: checked })}
                />
                <div className="sm:col-span-2">
                  <Switch
                    label={t("serverMcp.cap.noninteractiveSudo")}
                    checked={status.capabilities.allowNoninteractiveSudo}
                    disabled={controlsDisabled || !status.capabilities.execReadonly}
                    onCheckedChange={(checked) =>
                      updateCapability({ allowNoninteractiveSudo: checked })
                    }
                  />
                  <p className="mt-1 text-xs text-[hsl(var(--muted))]">
                    {t("serverMcp.cap.noninteractiveSudoHint")}
                  </p>
                </div>
              </div>

              <div className="flex flex-wrap items-center justify-between gap-3 border-t pt-3">
                <div className="min-w-0">
                  <div className="text-xs font-medium">{t("serverMcp.portLabel")}</div>
                  <p className="text-xs text-[hsl(var(--muted))]">{t("serverMcp.portHint")}</p>
                </div>
                <div className="flex items-center gap-2">
                  <Input
                    type="number"
                    min={1024}
                    max={65535}
                    value={portInput}
                    disabled={busy}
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
                    disabled={busy || !portDirty}
                    onClick={() => void handlePortSave()}
                  >
                    {t("common.save")}
                  </Button>
                </div>
              </div>
              {status.listeningPort !== null &&
                status.listeningPort !== status.preferredPort && (
                  <p className="text-xs text-amber-500">
                    {t("serverMcp.portFallbackNotice", {
                      preferred: status.preferredPort,
                      actual: status.listeningPort,
                    })}
                  </p>
                )}
            </div>
          )}

          <div className="rounded-lg border bg-[hsl(var(--elevated))] px-3.5 py-2.5 text-xs text-[hsl(var(--muted))]">
            <div className="mb-1 flex items-center gap-1.5 font-medium text-[hsl(var(--foreground))]">
              <Terminal size={13} aria-hidden="true" />
              <span>{t("serverMcp.securityTitle")}</span>
            </div>
            <p>{t("serverMcp.securityDescription")}</p>
          </div>
        </>
      ) : null}
    </DialogShell>
  );
}
