// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "../../i18n";
import { useAppUpdateStore } from "../../stores/app-update-store";
import { AppUpdatePanel } from "./AppUpdatePanel";

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  vi.clearAllMocks();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  await i18n.changeLanguage("zh-CN");
  useAppUpdateStore.setState({
    phase: "up-to-date",
    configured: true,
    currentVersion: "0.2.4",
    update: null,
    downloadedBytes: 0,
    totalBytes: null,
    errorCode: null,
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => {
    root.unmount();
  });
  container.remove();
});

describe("AppUpdatePanel", () => {
  it("shows only the retry button when an update check fails", async () => {
    useAppUpdateStore.setState({
      phase: "error",
      configured: true,
      currentVersion: "0.2.4",
      update: null,
      errorCode: "UPDATE_CHECK_FAILED",
    });

    await act(async () => {
      root.render(<AppUpdatePanel />);
    });

    const buttons = Array.from(container.querySelectorAll("button")).map((button) =>
      button.textContent?.trim(),
    );
    expect(buttons).toEqual([i18n.t("settings.update.retry")]);
  });

  it("shows the check button when up to date", async () => {
    await act(async () => {
      root.render(<AppUpdatePanel />);
    });

    const buttons = Array.from(container.querySelectorAll("button")).map((button) =>
      button.textContent?.trim(),
    );
    expect(buttons).toEqual([i18n.t("settings.update.check")]);
  });
});
