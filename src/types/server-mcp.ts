export interface ServerMcpCapabilities {
  execReadonly: boolean;
  readFile: boolean;
  listDirectory: boolean;
  metrics: boolean;
  allowNoninteractiveSudo: boolean;
  maxExecTimeoutSecs: number;
}

export interface ServerMcpEndpointStatus {
  profileId: string;
  supported: boolean;
  platformSupported: boolean;
  enabled: boolean;
  persistToken: boolean;
  alias: string | null;
  capabilities: ServerMcpCapabilities;
  vaultInitialized: boolean;
  vaultUnlocked: boolean;
  hasToken: boolean;
  tokenLocked: boolean;
  listenerRunning: boolean;
  preferredPort: number;
  listeningPort: number | null;
  endpointUrl: string | null;
  sessionConnected: boolean;
  totalRequests: number;
  lastRequestAtEpochMs: number | null;
}

export interface ServerMcpConfigureRequest {
  profileId: string;
  enabled: boolean;
  persistToken: boolean;
  alias?: string;
  capabilities?: ServerMcpCapabilities;
}

export interface ServerMcpTokenReveal {
  profileId: string;
  endpointUrl: string;
  token: string;
  persistToken: boolean;
}

export type ExternalMcpAgentId =
  | "codex"
  | "claude-code"
  | "cursor"
  | "gemini-cli"
  | "opencode";
