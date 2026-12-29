// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "../../i18n";
import type { ServerProfile } from "../../types/domain";
import type { ServerMcpEndpointStatus } from "../../types/server-mcp";
import { ServerMcpDialog } from "./ServerMcpDialog";

const mocks = vi.hoisted(() => ({
  getServerMcpStatus: vi.fn(),
  configureServerMcp: vi.fn(),
  rotateServerMcpToken: vi.fn(),
  revealServerMcpToken: vi.fn(),
  updateServerMcpPort: vi.fn(),
}));

vi.mock("../../lib/tauri/server-mcp", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/tauri/server-mcp")>();
  return {
    ...actual,
    getServerMcpStatus: mocks.getServerMcpStatus,
    configureServerMcp: mocks.configureServerMcp,
    rotateServerMcpToken: mocks.rotateServerMcpToken,
    revealServerMcpToken: mocks.revealServerMcpToken,
    updateServerMcpPort: mocks.updateServerMcpPort,
  };
});

const PROFILE: ServerProfile = {
  id: "123e4567-e89b-12d3-a456-426614174000",
  name: "prod-api",
  host: "10.0.0.10",
  port: 22,
  username: "ops",
  groupId: null,
  authMethod: "privateKey",
  keySource: null,
  connectionRoute: { type: "direct" },
  sortOrder: 0,
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
  lastConnectedAt: null,
};

function makeStatus(overrides: Partial<ServerMcpEndpointStatus> = {}): ServerMcpEndpointStatus {
  return {
    profileId: PROFILE.id,
    supported: true,
    platformSupported: true,
    enabled: false,
    persistToken: true,
    alias: null,
    capabilities: {
      execReadonly: true,
      readFile: true,
      listDirectory: true,
      metrics: true,
      allowNoninteractiveSudo: false,
      maxExecTimeoutSecs: 30,
    },
    vaultInitialized: true,
    vaultUnlocked: true,
    hasToken: false,
    tokenLocked: false,
    listenerRunning: false,
    preferredPort: 38471,
    listeningPort: null,
    endpointUrl: null,
    sessionConnected: true,
    totalRequests: 0,
    lastRequestAtEpochMs: null,
    ...overrides,
  };
}

let container: HTMLDivElement;
let root: Root;

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("ServerMcpDialog", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    await i18n.changeLanguage("en-US");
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

  it("enables per-server read-only MCP and shows masked token + Codex config", async () => {
    const endpointUrl = `http://127.0.0.1:38471/mcp/servers/${PROFILE.id}`;
    const secretToken = "rnmcp_super_secret_token_value_1234567890";

    mocks.getServerMcpStatus.mockResolvedValueOnce(makeStatus());
    mocks.configureServerMcp.mockResolvedValueOnce(
      makeStatus({
        enabled: true,
        hasToken: true,
        listenerRunning: true,
        listeningPort: 38471,
        endpointUrl,
      }),
    );
    mocks.revealServerMcpToken.mockResolvedValueOnce({
      profileId: PROFILE.id,
      endpointUrl,
      token: secretToken,
      persistToken: true,
    });

    await act(async () => {
      root.render(<ServerMcpDialog profile={PROFILE} onClose={vi.fn()} />);
    });
    await flush();

    const switches = document.body.querySelectorAll<HTMLButtonElement>("[role='switch']");
    expect(switches.length).toBeGreaterThanOrEqual(2);

    await act(async () => {
      switches[0].click();
    });
    await flush();

    expect(mocks.configureServerMcp).toHaveBeenCalledWith({
      profileId: PROFILE.id,
      enabled: true,
      persistToken: true,
    });

    const dialogText = document.body.textContent ?? "";
    expect(dialogText).toContain(endpointUrl);
    expect(dialogText).not.toContain(secretToken);
    expect(dialogText).toContain("[mcp_servers.runory-prod-api]");
  });

  it("offers session-only token fallback when Vault is locked", async () => {
    const endpointUrl = `http://127.0.0.1:38471/mcp/servers/${PROFILE.id}`;
    mocks.getServerMcpStatus.mockResolvedValueOnce(
      makeStatus({
        enabled: true,
        persistToken: true,
        vaultUnlocked: false,
        hasToken: false,
        tokenLocked: true,
      }),
    );
    mocks.configureServerMcp.mockResolvedValueOnce(
      makeStatus({
        enabled: true,
        persistToken: false,
        vaultUnlocked: false,
        hasToken: true,
        tokenLocked: false,
        listenerRunning: true,
        listeningPort: 38471,
        endpointUrl,
      }),
    );
    mocks.revealServerMcpToken.mockResolvedValueOnce({
      profileId: PROFILE.id,
      endpointUrl,
      token: "rnmcp_ephemeral_token_1234567890",
      persistToken: false,
    });

    await act(async () => {
      root.render(<ServerMcpDialog profile={PROFILE} onClose={vi.fn()} />);
    });
    await flush();

    const fallbackButton = Array.from(document.body.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes(i18n.t("serverMcp.useSessionToken")),
    );
    expect(fallbackButton).toBeTruthy();

    await act(async () => {
      fallbackButton?.click();
    });
    await flush();

    expect(mocks.configureServerMcp).toHaveBeenCalledWith({
      profileId: PROFILE.id,
      enabled: true,
      persistToken: false,
    });
  });
});
