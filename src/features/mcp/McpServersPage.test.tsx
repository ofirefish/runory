// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "../../i18n";
import { useCatalogStore } from "../../stores/catalog-store";
import { useSessionStore } from "../../stores/session-store";
import type { ServerProfile } from "../../types/domain";
import type { ServerMcpEndpointStatus } from "../../types/server-mcp";
import { McpServersPage } from "./McpServersPage";

const mocks = vi.hoisted(() => ({
  listServerMcp: vi.fn(),
  configureServerMcp: vi.fn(),
  revealServerMcpToken: vi.fn(),
  updateServerMcpPort: vi.fn(),
}));

vi.mock("../../lib/tauri/server-mcp", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/tauri/server-mcp")>();
  return {
    ...actual,
    listServerMcp: mocks.listServerMcp,
    configureServerMcp: mocks.configureServerMcp,
    revealServerMcpToken: mocks.revealServerMcpToken,
    updateServerMcpPort: mocks.updateServerMcpPort,
  };
});

const PROFILES: ServerProfile[] = [
  {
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
  },
  {
    id: "223e4567-e89b-12d3-a456-426614174000",
    name: "staging-db",
    host: "10.0.0.20",
    port: 22,
    username: "ops",
    groupId: null,
    authMethod: "password",
    keySource: null,
    connectionRoute: { type: "direct" },
    sortOrder: 1,
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:00Z",
    lastConnectedAt: null,
  },
];

const STATUSES: ServerMcpEndpointStatus[] = [
  {
    profileId: PROFILES[0].id,
    supported: true,
    platformSupported: true,
    enabled: true,
    persistToken: true,
    alias: "prod-core",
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
    hasToken: true,
    tokenLocked: false,
    listenerRunning: true,
    preferredPort: 38471,
    listeningPort: 38471,
    endpointUrl: `http://127.0.0.1:38471/mcp/servers/${PROFILES[0].id}`,
    sessionConnected: true,
    totalRequests: 7,
    lastRequestAtEpochMs: null,
  },
  {
    profileId: PROFILES[1].id,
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
    listenerRunning: true,
    preferredPort: 38471,
    listeningPort: 38471,
    endpointUrl: null,
    sessionConnected: false,
    totalRequests: 0,
    lastRequestAtEpochMs: null,
  },
];

let container: HTMLDivElement;
let root: Root;

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("McpServersPage", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    await i18n.changeLanguage("en-US");
    useCatalogStore.setState({ profiles: PROFILES, groups: [] });
    useSessionStore.setState({ tabs: [], activeTabId: null });
    mocks.listServerMcp.mockResolvedValue(STATUSES);
    mocks.revealServerMcpToken.mockResolvedValue({
      profileId: PROFILES[0].id,
      endpointUrl: STATUSES[0].endpointUrl!,
      token: "rnmcp_batch_secret_token_1234567890",
      persistToken: true,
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
    vi.unstubAllGlobals();
  });

  it("renders global MCP overview, aliases, and batch export for enabled servers", async () => {
    await act(async () => {
      root.render(<McpServersPage onConnectProfile={vi.fn()} />);
    });
    await flush();

    expect(container.textContent).toContain("127.0.0.1:38471");
    expect(container.textContent).toContain("prod-core");
    expect(container.textContent).toContain("staging-db");

    const exportButton = Array.from(container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes(i18n.t("serverMcp.batchExportAction")),
    );
    expect(exportButton).toBeTruthy();

    await act(async () => {
      exportButton?.click();
    });
    await flush();

    const modalText = document.body.textContent ?? "";
    expect(modalText).toContain("[mcp_servers.prod-core]");
    expect(modalText).not.toContain("rnmcp_batch_secret_token_1234567890");
  });
});
