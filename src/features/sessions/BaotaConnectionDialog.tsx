import { AlertTriangle, Loader2, ShieldAlert, ShieldCheck } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "../../components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../../components/ui/dialog";
import { appErrorCode } from "../../lib/app-error";
import {
  cancelBaotaAuth,
  prepareBaotaConnection,
  trustBaotaTlsCertificate,
} from "../../lib/tauri/baota";
import type { ServerProfile } from "../../types/domain";
import { BaotaIcon } from "../profiles/OsLogo";

type Stage =
  | { kind: "preparing" }
  | { kind: "untrustedTls"; fingerprint: string }
  | { kind: "changedTls"; expectedFingerprint: string; actualFingerprint: string }
  | { kind: "connecting" }
  | { kind: "error"; code: string };

export function BaotaConnectionDialog({
  profile,
  mode,
  onClose,
  onConnect,
}: {
  profile: ServerProfile;
  mode: "connect" | "reconnect";
  onClose: () => void;
  onConnect: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const [stage, setStage] = useState<Stage>({ kind: "preparing" });
  const [submittingTrust, setSubmittingTrust] = useState(false);
  const mountedRef = useRef(true);
  const runIdRef = useRef(0);
  const onCloseRef = useRef(onClose);
  const onConnectRef = useRef(onConnect);
  onCloseRef.current = onClose;
  onConnectRef.current = onConnect;

  const startFlow = useCallback(async () => {
    const runId = ++runIdRef.current;
    setStage({ kind: "preparing" });
    try {
      const prepared = await prepareBaotaConnection(profile.id);
      if (!mountedRef.current || runIdRef.current !== runId) return;
      if (prepared.status === "untrustedTls") {
        setStage({ kind: "untrustedTls", fingerprint: prepared.fingerprint });
        return;
      }
      if (prepared.status === "changedTls") {
        setStage({
          kind: "changedTls",
          expectedFingerprint: prepared.expectedFingerprint,
          actualFingerprint: prepared.actualFingerprint,
        });
        return;
      }
      setStage({ kind: "connecting" });
      await onConnectRef.current();
      if (!mountedRef.current || runIdRef.current !== runId) return;
      onCloseRef.current();
    } catch (error) {
      if (!mountedRef.current || runIdRef.current !== runId) return;
      const code = appErrorCode(error);
      if (code === "BAOTA_AUTH_CANCELLED") {
        onCloseRef.current();
        return;
      }
      setStage({ kind: "error", code });
    }
  }, [profile.id]);

  useEffect(() => {
    mountedRef.current = true;
    void startFlow();
    return () => {
      mountedRef.current = false;
    };
  }, [startFlow]);

  const handleCancel = () => {
    runIdRef.current += 1;
    void cancelBaotaAuth(profile.id).catch(() => undefined);
    onClose();
  };

  const handleTrust = async (fingerprint: string, remember: boolean) => {
    setSubmittingTrust(true);
    try {
      await trustBaotaTlsCertificate(profile.id, fingerprint, remember);
      if (!mountedRef.current) return;
      await startFlow();
    } catch (error) {
      if (!mountedRef.current) return;
      setStage({ kind: "error", code: appErrorCode(error) });
    } finally {
      if (mountedRef.current) setSubmittingTrust(false);
    }
  };

  const panelUrl =
    profile.connectionRoute.type === "baotaPanel"
      ? profile.connectionRoute.panelUrl
      : `${profile.host}:${profile.port}`;

  const errorMessage =
    stage.kind === "error"
      ? t(`baota.errors.${stage.code}`, { defaultValue: t("baota.errors.DEFAULT") })
      : "";

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) handleCancel();
      }}
    >
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <BaotaIcon size={18} className="text-[#20a53a]" />
            <span>
              {t(mode === "reconnect" ? "baota.reconnectTitle" : "baota.dialogTitle", {
                name: profile.name,
              })}
            </span>
          </DialogTitle>
        </DialogHeader>

        <div className="space-y-4 py-2">
          <p className="truncate font-mono text-xs text-[hsl(var(--muted))]" title={panelUrl}>
            {panelUrl}
          </p>

          {(stage.kind === "preparing" || stage.kind === "connecting") && (
            <div className="flex items-start gap-3 rounded-lg border border-[hsl(var(--border-soft))] bg-[hsl(var(--elevated)/.35)] p-4">
              <Loader2 size={18} className="mt-0.5 shrink-0 animate-spin text-blue-500" aria-hidden="true" />
              <div className="space-y-1">
                <p className="text-sm font-medium">
                  {t(stage.kind === "preparing" ? "baota.waitingLoginTitle" : "baota.connectingTerminalTitle")}
                </p>
                <p className="text-xs leading-relaxed text-[hsl(var(--muted))]">
                  {t(stage.kind === "preparing" ? "baota.waitingLoginHint" : "baota.connectingTerminalHint")}
                </p>
              </div>
            </div>
          )}

          {stage.kind === "untrustedTls" && (
            <div className="space-y-3 rounded-lg border border-amber-500/40 bg-amber-500/5 p-4">
              <div className="flex items-start gap-2.5">
                <ShieldAlert size={18} className="mt-0.5 shrink-0 text-amber-500" aria-hidden="true" />
                <div className="space-y-1">
                  <p className="text-sm font-medium">{t("baota.tlsUntrustedTitle")}</p>
                  <p className="text-xs leading-relaxed text-[hsl(var(--muted))]">
                    {t("baota.tlsUntrustedDescription")}
                  </p>
                </div>
              </div>
              <div className="rounded bg-[hsl(var(--background))] p-2.5 font-mono text-xs break-all">
                {stage.fingerprint}
              </div>
            </div>
          )}

          {stage.kind === "changedTls" && (
            <div className="space-y-3 rounded-lg border border-red-500/40 bg-red-500/5 p-4">
              <div className="flex items-start gap-2.5">
                <AlertTriangle size={18} className="mt-0.5 shrink-0 text-red-500" aria-hidden="true" />
                <div className="space-y-1">
                  <p className="text-sm font-medium text-red-500">{t("baota.tlsChangedTitle")}</p>
                  <p className="text-xs leading-relaxed text-[hsl(var(--muted))]">
                    {t("baota.tlsChangedDescription")}
                  </p>
                </div>
              </div>
              <div className="space-y-1.5 rounded bg-[hsl(var(--background))] p-2.5 font-mono text-xs break-all">
                <div>{t("baota.tlsExpectedLabel")}: {stage.expectedFingerprint}</div>
                <div>{t("baota.tlsActualLabel")}: {stage.actualFingerprint}</div>
              </div>
            </div>
          )}

          {stage.kind === "error" && (
            <div role="alert" className="flex items-start gap-2.5 rounded-lg border border-red-500/40 bg-red-500/5 p-4 text-sm text-red-500">
              <AlertTriangle size={18} className="mt-0.5 shrink-0" aria-hidden="true" />
              <span>{errorMessage}</span>
            </div>
          )}
        </div>

        <DialogFooter>
          <Button type="button" variant="secondary" onClick={handleCancel} disabled={submittingTrust}>
            {t("common.cancel")}
          </Button>
          {stage.kind === "untrustedTls" && (
            <>
              <Button
                type="button"
                variant="secondary"
                disabled={submittingTrust}
                onClick={() => void handleTrust(stage.fingerprint, false)}
              >
                {t("baota.trustOnce")}
              </Button>
              <Button
                type="button"
                disabled={submittingTrust}
                onClick={() => void handleTrust(stage.fingerprint, true)}
              >
                <ShieldCheck size={15} aria-hidden="true" />
                {t("baota.trustRemember")}
              </Button>
            </>
          )}
          {stage.kind === "error" && (
            <Button type="button" onClick={() => void startFlow()}>
              {t("baota.retry")}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
