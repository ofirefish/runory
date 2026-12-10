// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "../../i18n";
import * as baota from "../../lib/tauri/baota";
import type { ServerProfile } from "../../types/domain";
import { BaotaConnectionDialog } from "./BaotaConnectionDialog";

vi.mock("../../lib/tauri/baota", () => ({
  prepareBaotaConnection: vi.fn(),
  trustBaotaTlsCertificate: vi.fn().mockResolvedValue(undefined),
  cancelBaotaAuth: vi.fn().mockResolvedValue(undefined),
}));

const profile: ServerProfile = {
  id: "baota-host-1",
  name: "Baota Prod",
  host: "192.0.2.50",
  port: 14031,
  username: "admin",
  authMethod: "password",
  connectionRoute: {
    type: "baotaPanel",
    panelUrl: "https://192.0.2.50:14031/entry",
    panelUsername: "admin",
  },
  groupId: null,
  sortOrder: 0,
  createdAt: "",
  updatedAt: "",
};

let root: Root;
let container: HTMLDivElement;
const onClose = vi.fn();
const onConnect = vi.fn<() => Promise<void>>();

beforeEach(async () => {
  vi.clearAllMocks();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  await i18n.changeLanguage("en-US");
  onConnect.mockResolvedValue(undefined);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => {
    root.unmount();
  });
  container.remove();
  vi.unstubAllGlobals();
});

describe("BaotaConnectionDialog", () => {
  it("connects and closes automatically when prepare returns ready", async () => {
    vi.mocked(baota.prepareBaotaConnection).mockResolvedValue({ status: "ready" });
    await act(async () => {
      root.render(
        <BaotaConnectionDialog
          profile={profile}
          mode="connect"
          onClose={onClose}
          onConnect={onConnect}
        />,
      );
    });
    expect(baota.prepareBaotaConnection).toHaveBeenCalledWith(profile.id);
    expect(onConnect).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("prompts for self-signed HTTPS fingerprint confirmation and continues after trust", async () => {
    vi.mocked(baota.prepareBaotaConnection)
      .mockResolvedValueOnce({ status: "untrustedTls", fingerprint: "SHA256:abcd1234" })
      .mockResolvedValueOnce({ status: "ready" });

    await act(async () => {
      root.render(
        <BaotaConnectionDialog
          profile={profile}
          mode="connect"
          onClose={onClose}
          onConnect={onConnect}
        />,
      );
    });

    expect(document.body.textContent).toContain("SHA256:abcd1234");
    const trustBtn = [...document.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes(i18n.t("baota.trustRemember")),
    );
    expect(trustBtn).toBeTruthy();

    await act(async () => {
      trustBtn!.click();
    });

    expect(baota.trustBaotaTlsCertificate).toHaveBeenCalledWith(
      profile.id,
      "SHA256:abcd1234",
      true,
    );
    expect(onConnect).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("blocks connection when HTTPS certificate fingerprint changed", async () => {
    vi.mocked(baota.prepareBaotaConnection).mockResolvedValue({
      status: "changedTls",
      expectedFingerprint: "SHA256:old",
      actualFingerprint: "SHA256:new",
    });

    await act(async () => {
      root.render(
        <BaotaConnectionDialog
          profile={profile}
          mode="connect"
          onClose={onClose}
          onConnect={onConnect}
        />,
      );
    });

    expect(document.body.textContent).toContain("SHA256:old");
    expect(document.body.textContent).toContain("SHA256:new");
    expect(onConnect).not.toHaveBeenCalled();
  });
});
