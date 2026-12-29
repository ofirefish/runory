import { invoke } from "@tauri-apps/api/core";
import type {
  ExternalMcpAgentId,
  ServerMcpConfigureRequest,
  ServerMcpEndpointStatus,
  ServerMcpTokenReveal,
} from "../../types/server-mcp";

export const listServerMcp = () =>
  invoke<ServerMcpEndpointStatus[]>("server_mcp_list");

export const getServerMcpStatus = (profileId: string) =>
  invoke<ServerMcpEndpointStatus>("server_mcp_status", {
    request: { profileId },
  });

export const configureServerMcp = (request: ServerMcpConfigureRequest) =>
  invoke<ServerMcpEndpointStatus>("server_mcp_configure", { request });

export const rotateServerMcpToken = (profileId: string) =>
  invoke<ServerMcpEndpointStatus>("server_mcp_rotate_token", {
    request: { profileId },
  });

export const revealServerMcpToken = (profileId: string) =>
  invoke<ServerMcpTokenReveal>("server_mcp_reveal_token", {
    request: { profileId },
  });

export const updateServerMcpPort = (port: number) =>
  invoke<number>("server_mcp_update_port", { request: { port } });

export interface ServerMcpClientTarget {
  name: string;
  profileId: string;
  alias?: string | null;
  endpointUrl: string;
  token: string;
}

export interface AgentClientSnippet {
  agent: ExternalMcpAgentId;
  configPath: string;
  cliCommand?: string;
  configContent: string;
  envVarName?: string;
  envConfigContent?: string;
}

/** Builds a safe, TOML/JSON/CLI-friendly MCP server key from a custom alias or profile name. */
export function serverMcpSlug(
  name: string,
  profileId: string,
  customAlias?: string | null,
): string {
  const alias = customAlias?.trim().toLowerCase();
  if (alias && /^[a-z0-9][a-z0-9_-]{0,39}$/.test(alias)) {
    return alias;
  }
  const normalized = name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 32);
  if (normalized.length > 0) return `runory-${normalized}`;
  return `runory-${profileId.slice(0, 8).toLowerCase()}`;
}

export function serverMcpEnvVarName(
  name: string,
  profileId: string,
  customAlias?: string | null,
): string {
  const slug = serverMcpSlug(name, profileId, customAlias)
    .toUpperCase()
    .replace(/[^A-Z0-9]+/g, "_");
  return `${slug}_TOKEN`;
}

export function maskMcpToken(token: string): string {
  if (token.length <= 12) return "••••••••";
  return `${token.slice(0, 8)}••••••••${token.slice(-4)}`;
}

/** Codex `~/.codex/config.toml` snippet using inline Authorization header. */
export function buildCodexTomlDirectSnippet(
  name: string,
  profileId: string,
  endpointUrl: string,
  token: string,
  customAlias?: string | null,
): string {
  const slug = serverMcpSlug(name, profileId, customAlias);
  return [
    `[mcp_servers.${slug}]`,
    `url = ${JSON.stringify(endpointUrl)}`,
    `http_headers = { Authorization = ${JSON.stringify(`Bearer ${token}`)} }`,
  ].join("\n");
}

/** Codex `~/.codex/config.toml` snippet referencing a local environment variable. */
export function buildCodexTomlEnvSnippet(
  name: string,
  profileId: string,
  endpointUrl: string,
  customAlias?: string | null,
): { envVar: string; toml: string } {
  const slug = serverMcpSlug(name, profileId, customAlias);
  const envVar = serverMcpEnvVarName(name, profileId, customAlias);
  const toml = [
    `[mcp_servers.${slug}]`,
    `url = ${JSON.stringify(endpointUrl)}`,
    `bearer_token_env_var = ${JSON.stringify(envVar)}`,
  ].join("\n");
  return { envVar, toml };
}

/** Generic Streamable HTTP JSON snippet (Claude Code `.mcp.json` / Cursor `.cursor/mcp.json`). */
export function buildStreamableHttpJsonSnippet(
  name: string,
  profileId: string,
  endpointUrl: string,
  token: string,
  customAlias?: string | null,
  includeType = true,
): string {
  const slug = serverMcpSlug(name, profileId, customAlias);
  const entry: Record<string, unknown> = includeType
    ? {
        type: "http",
        url: endpointUrl,
        headers: { Authorization: `Bearer ${token}` },
      }
    : {
        url: endpointUrl,
        headers: { Authorization: `Bearer ${token}` },
      };
  return JSON.stringify({ mcpServers: { [slug]: entry } }, null, 2);
}

/** Generates tailored, copy-ready Streamable HTTP configs & CLI install commands for each Agent. */
export function buildAgentClientSnippet(
  agent: ExternalMcpAgentId,
  target: ServerMcpClientTarget,
): AgentClientSnippet {
  const slug = serverMcpSlug(target.name, target.profileId, target.alias);
  switch (agent) {
    case "codex": {
      const env = buildCodexTomlEnvSnippet(
        target.name,
        target.profileId,
        target.endpointUrl,
        target.alias,
      );
      return {
        agent,
        configPath: "~/.codex/config.toml",
        configContent: buildCodexTomlDirectSnippet(
          target.name,
          target.profileId,
          target.endpointUrl,
          target.token,
          target.alias,
        ),
        envVarName: env.envVar,
        envConfigContent: env.toml,
      };
    }
    case "claude-code":
      return {
        agent,
        configPath: ".mcp.json",
        cliCommand: `claude mcp add --transport http ${slug} ${JSON.stringify(target.endpointUrl)} --header ${JSON.stringify(`Authorization: Bearer ${target.token}`)}`,
        configContent: buildStreamableHttpJsonSnippet(
          target.name,
          target.profileId,
          target.endpointUrl,
          target.token,
          target.alias,
          true,
        ),
      };
    case "cursor":
      return {
        agent,
        configPath: ".cursor/mcp.json",
        configContent: buildStreamableHttpJsonSnippet(
          target.name,
          target.profileId,
          target.endpointUrl,
          target.token,
          target.alias,
          false,
        ),
      };
    case "gemini-cli":
      return {
        agent,
        configPath: "~/.gemini/settings.json",
        cliCommand: `gemini mcp add --transport http --scope user --header ${JSON.stringify(`Authorization: Bearer ${target.token}`)} ${slug} ${JSON.stringify(target.endpointUrl)}`,
        configContent: JSON.stringify(
          {
            mcpServers: {
              [slug]: {
                httpUrl: target.endpointUrl,
                headers: {
                  Authorization: `Bearer ${target.token}`,
                },
              },
            },
          },
          null,
          2,
        ),
      };
    case "opencode":
      return {
        agent,
        configPath: "opencode.json",
        cliCommand: `opencode mcp add ${slug} --url ${JSON.stringify(target.endpointUrl)} --header ${JSON.stringify(`Authorization=Bearer ${target.token}`)}`,
        configContent: JSON.stringify(
          {
            $schema: "https://opencode.ai/config.json",
            mcp: {
              servers: {
                [slug]: {
                  type: "remote",
                  url: target.endpointUrl,
                  headers: {
                    Authorization: `Bearer ${target.token}`,
                  },
                  enabled: true,
                },
              },
            },
          },
          null,
          2,
        ),
      };
  }
}

/** Builds a combined multi-server config snippet for copying all enabled servers at once. */
export function buildBatchAgentConfig(
  agent: ExternalMcpAgentId,
  targets: ServerMcpClientTarget[],
): string {
  if (targets.length === 0) return "";
  if (agent === "codex") {
    return targets
      .map((t) =>
        buildCodexTomlDirectSnippet(t.name, t.profileId, t.endpointUrl, t.token, t.alias),
      )
      .join("\n\n");
  }
  if (agent === "opencode") {
    const servers: Record<string, unknown> = {};
    for (const target of targets) {
      const slug = serverMcpSlug(target.name, target.profileId, target.alias);
      servers[slug] = {
        type: "remote",
        url: target.endpointUrl,
        headers: { Authorization: `Bearer ${target.token}` },
        enabled: true,
      };
    }
    return JSON.stringify(
      { $schema: "https://opencode.ai/config.json", mcp: { servers } },
      null,
      2,
    );
  }
  const mcpServers: Record<string, unknown> = {};
  for (const target of targets) {
    const slug = serverMcpSlug(target.name, target.profileId, target.alias);
    if (agent === "gemini-cli") {
      mcpServers[slug] = {
        httpUrl: target.endpointUrl,
        headers: { Authorization: `Bearer ${target.token}` },
      };
    } else if (agent === "claude-code") {
      mcpServers[slug] = {
        type: "http",
        url: target.endpointUrl,
        headers: { Authorization: `Bearer ${target.token}` },
      };
    } else {
      mcpServers[slug] = {
        url: target.endpointUrl,
        headers: { Authorization: `Bearer ${target.token}` },
      };
    }
  }
  return JSON.stringify({ mcpServers }, null, 2);
}
