import { Channel, invoke } from "@tauri-apps/api/core";
import type { ConnectResponse, TerminalEvent } from "../../types/session";

export type PrepareBaotaResponse =
  | { status: "ready" }
  | { status: "untrustedTls"; fingerprint: string }
  | {
      status: "changedTls";
      expectedFingerprint: string;
      actualFingerprint: string;
    };

export const prepareBaotaConnection = (profileId: string) =>
  invoke<PrepareBaotaResponse>("prepare_baota_connection", {
    request: { profileId },
  });

export const trustBaotaTlsCertificate = (
  profileId: string,
  fingerprint: string,
  remember: boolean,
) =>
  invoke<void>("trust_baota_tls_certificate", {
    request: { profileId, fingerprint, remember },
  });

export const connectBaotaProfile = (
  profileId: string,
  cols: number,
  rows: number,
  onEvent: (event: TerminalEvent) => void,
) => {
  const channel = new Channel<TerminalEvent>();
  channel.onmessage = onEvent;
  return invoke<ConnectResponse>("connect_baota_profile", {
    request: { profileId, cols, rows },
    onEvent: channel,
  });
};

export const cancelBaotaAuth = (profileId: string) =>
  invoke<void>("cancel_baota_auth", {
    request: { profileId },
  });

export const saveBaotaPanelPassword = (
  profileId: string,
  password: string | null,
) =>
  invoke<void>("save_baota_panel_password", {
    request: { profileId, password },
  });

export const showBaotaPanelWebview = (
  profileId: string,
  bounds: { x: number; y: number; width: number; height: number },
) =>
  invoke<void>("baota_panel_webview_show", {
    request: { profileId, ...bounds },
  });

export const hideBaotaPanelWebview = (profileId: string | null = null) =>
  invoke<void>("baota_panel_webview_hide", {
    request: { profileId },
  });

export const closeBaotaPanelWebview = (profileId: string) =>
  invoke<void>("baota_panel_webview_close", {
    request: { profileId },
  });

export const saveJumpServerWebPassword = (
  profileId: string,
  password: string | null,
) =>
  invoke<void>("save_jumpserver_web_password", {
    request: { profileId, password },
  });

export const showJumpServerLunaWebview = (
  profileId: string,
  bounds: { x: number; y: number; width: number; height: number },
) =>
  invoke<void>("jumpserver_luna_webview_show", {
    request: { profileId, ...bounds },
  });

export const hideJumpServerLunaWebview = (profileId: string | null = null) =>
  invoke<void>("jumpserver_luna_webview_hide", {
    request: { profileId },
  });

export const closeJumpServerLunaWebview = (profileId: string) =>
  invoke<void>("jumpserver_luna_webview_close", {
    request: { profileId },
  });
