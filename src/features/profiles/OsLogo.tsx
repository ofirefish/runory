import type { CSSProperties } from "react";
import type { OsDistribution } from "../../types/domain";
import type { SessionState } from "../../types/session";
import { cn } from "../../lib/utils";
import { baotaLogo, osLogoDictionary, type LogoDefinition } from "./os-logo-data";

function HostBrandLogo({ logo, state, statusLabel, plain = false }: { logo: LogoDefinition; state: SessionState; statusLabel: string; plain?: boolean }) {
  const title = `${logo.label} · ${statusLabel}`;
  return <span className={cn("host-os-logo", plain && "plain")} style={{ "--os-logo-color": logo.color } as CSSProperties} aria-label={title} title={title}>
    <span className="host-os-glyph" style={{ "--os-logo-mask": `url("${logo.asset}")` } as CSSProperties} aria-hidden="true" />
    {!plain && <i className={cn("host-os-status", `status-${state}`)} aria-hidden="true" />}
  </span>;
}

export function OsLogo({ distribution, state, statusLabel, plain = false }: { distribution: OsDistribution; state: SessionState; statusLabel: string; plain?: boolean }) {
  const logo = osLogoDictionary[distribution] ?? osLogoDictionary.linux;
  return <HostBrandLogo logo={logo} state={state} statusLabel={statusLabel} plain={plain} />;
}

export function BaotaLogo({ state, statusLabel, plain = false }: { state: SessionState; statusLabel: string; plain?: boolean }) {
  return <HostBrandLogo logo={baotaLogo} state={state} statusLabel={statusLabel} plain={plain} />;
}

export function BaotaIcon({ size = 16, className }: { size?: number; className?: string }) {
  return <span
    className={cn("inline-block shrink-0", className)}
    style={{
      width: size,
      height: size,
      backgroundColor: "currentColor",
      WebkitMask: `url("${baotaLogo.asset}") center/contain no-repeat`,
      mask: `url("${baotaLogo.asset}") center/contain no-repeat`,
    }}
    aria-hidden="true"
  />;
}
