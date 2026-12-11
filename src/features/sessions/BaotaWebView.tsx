import { Loader2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { appErrorCode } from "../../lib/app-error";
import { hideBaotaPanelWebview, showBaotaPanelWebview } from "../../lib/tauri/baota";
import { BaotaIcon } from "../profiles/OsLogo";

const OVERLAY_SELECTOR =
  '[role="dialog"], [role="alertdialog"], [role="menu"], [data-radix-popper-content-wrapper]';

function isElementVisible(el: Element): boolean {
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return false;
  const style = window.getComputedStyle(el);
  return style.display !== "none" && style.visibility !== "hidden" && style.opacity !== "0";
}

function hasBlockingOverlay(): boolean {
  const candidates = document.body.querySelectorAll(OVERLAY_SELECTOR);
  for (const el of candidates) {
    if (isElementVisible(el)) return true;
  }
  return false;
}

export function BaotaWebView({
  profileId,
  active,
}: {
  profileId: string;
  active: boolean;
}) {
  const { t } = useTranslation();
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [ready, setReady] = useState(false);

  const syncBounds = useCallback(() => {
    if (!active || hasBlockingOverlay()) {
      void hideBaotaPanelWebview(profileId).catch(() => undefined);
      return;
    }
    const el = hostRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    if (rect.width < 2 || rect.height < 2) {
      void hideBaotaPanelWebview(profileId).catch(() => undefined);
      return;
    }
    void showBaotaPanelWebview(profileId, {
      x: Math.round(rect.left),
      y: Math.round(rect.top),
      width: Math.round(rect.width),
      height: Math.round(rect.height),
    })
      .then(() => {
        setErrorCode(null);
        setReady(true);
      })
      .catch((error) => {
        setErrorCode(appErrorCode(error));
      });
  }, [active, profileId]);

  useEffect(() => {
    if (!active) {
      void hideBaotaPanelWebview(profileId).catch(() => undefined);
      return;
    }

    syncBounds();
    const rafId = window.requestAnimationFrame(syncBounds);

    const resizeObserver = new ResizeObserver(() => {
      syncBounds();
    });
    if (hostRef.current) {
      resizeObserver.observe(hostRef.current);
    }

    const mutationObserver = new MutationObserver(() => {
      syncBounds();
    });
    mutationObserver.observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["role", "data-state", "open"],
    });

    window.addEventListener("resize", syncBounds);

    return () => {
      window.cancelAnimationFrame(rafId);
      resizeObserver.disconnect();
      mutationObserver.disconnect();
      window.removeEventListener("resize", syncBounds);
      void hideBaotaPanelWebview(profileId).catch(() => undefined);
    };
  }, [active, profileId, syncBounds]);

  return (
    <div
      ref={hostRef}
      className="flex h-full w-full flex-col items-center justify-center bg-[hsl(var(--background))] text-[hsl(var(--muted))]"
      aria-label={t("baota.webPanelTitle")}
    >
      {errorCode ? (
        <div className="max-w-md space-y-2 px-6 text-center">
          <BaotaIcon size={24} className="mx-auto text-[#20a53a]" />
          <p className="text-sm text-red-500">
            {t(`baota.errors.${errorCode}`, { defaultValue: t("baota.errors.DEFAULT") })}
          </p>
        </div>
      ) : !ready ? (
        <div className="flex items-center gap-2 text-sm">
          <Loader2 size={16} className="animate-spin" aria-hidden="true" />
          <span>{t("baota.loadingWebPanel")}</span>
        </div>
      ) : null}
    </div>
  );
}
