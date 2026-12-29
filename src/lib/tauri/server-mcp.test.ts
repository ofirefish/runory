import { describe, expect, it } from "vitest";
import {
  buildAgentClientSnippet,
  buildBatchAgentConfig,
  buildCodexTomlDirectSnippet,
  buildCodexTomlEnvSnippet,
  buildStreamableHttpJsonSnippet,
  maskMcpToken,
  serverMcpEnvVarName,
  serverMcpSlug,
} from "./server-mcp";

describe("server-mcp config snippet helpers", () => {
  const profileId = "123e4567-e89b-12d3-a456-426614174000";
  const endpointUrl = `http://127.0.0.1:38471/mcp/servers/${profileId}`;
  const token = "rnmcp_abcdefghijklmnopqrstuvwxyz0123456789";

  it("builds stable ASCII slugs, supports custom alias, and falls back for non-ASCII names", () => {
    expect(serverMcpSlug("Prod API #1", profileId)).toBe("runory-prod-api-1");
    expect(serverMcpSlug("Prod API #1", profileId, "prod-core")).toBe("prod-core");
    expect(serverMcpSlug("生产主库", profileId)).toBe("runory-123e4567");
    expect(serverMcpEnvVarName("Prod API #1", profileId)).toBe("RUNORY_PROD_API_1_TOKEN");
    expect(serverMcpEnvVarName("Prod API #1", profileId, "prod-core")).toBe("PROD_CORE_TOKEN");
  });

  it("masks tokens without leaking middle entropy", () => {
    const masked = maskMcpToken(token);
    expect(masked.startsWith("rnmcp_ab")).toBe(true);
    expect(masked.endsWith("6789")).toBe(true);
    expect(masked).not.toContain("ghijklmn");
  });

  it("generates Codex, Claude Code, Cursor, Gemini CLI, and OpenCode Streamable HTTP configs", () => {
    const target = {
      name: "Prod API",
      profileId,
      alias: "prod-api",
      endpointUrl,
      token,
    };

    const codex = buildAgentClientSnippet("codex", target);
    expect(codex.configContent).toContain("[mcp_servers.prod-api]");
    expect(codex.envConfigContent).toContain('bearer_token_env_var = "PROD_API_TOKEN"');

    const claude = buildAgentClientSnippet("claude-code", target);
    expect(claude.cliCommand).toContain("claude mcp add --transport http prod-api");
    expect(JSON.parse(claude.configContent).mcpServers["prod-api"].type).toBe("http");

    const cursor = buildAgentClientSnippet("cursor", target);
    expect(cursor.configPath).toBe(".cursor/mcp.json");
    expect(JSON.parse(cursor.configContent).mcpServers["prod-api"].url).toBe(endpointUrl);

    const gemini = buildAgentClientSnippet("gemini-cli", target);
    expect(gemini.cliCommand).toContain("gemini mcp add --transport http");
    expect(JSON.parse(gemini.configContent).mcpServers["prod-api"].httpUrl).toBe(endpointUrl);

    const opencode = buildAgentClientSnippet("opencode", target);
    expect(opencode.cliCommand).toContain("opencode mcp add prod-api");
    const parsedOpenCode = JSON.parse(opencode.configContent);
    expect(parsedOpenCode.mcp.servers["prod-api"].type).toBe("remote");
    expect(parsedOpenCode.mcp.servers["prod-api"].enabled).toBe(true);

    // Keep legacy direct helpers covered.
    expect(buildCodexTomlDirectSnippet("Prod API", profileId, endpointUrl, token)).toContain(
      "[mcp_servers.runory-prod-api]",
    );
    expect(buildCodexTomlEnvSnippet("Prod API", profileId, endpointUrl).envVar).toBe(
      "RUNORY_PROD_API_TOKEN",
    );
    expect(buildStreamableHttpJsonSnippet("Prod API", profileId, endpointUrl, token)).toContain(
      "runory-prod-api",
    );
  });

  it("generates combined multi-server batch configs for all supported agents", () => {
    const targets = [
      {
        name: "API 1",
        profileId,
        alias: "api-1",
        endpointUrl,
        token,
      },
      {
        name: "DB 1",
        profileId: "223e4567-e89b-12d3-a456-426614174000",
        alias: "db-1",
        endpointUrl: "http://127.0.0.1:38471/mcp/servers/223e4567-e89b-12d3-a456-426614174000",
        token: "rnmcp_second_token_1234567890",
      },
    ];

    const codexBatch = buildBatchAgentConfig("codex", targets);
    expect(codexBatch).toContain("[mcp_servers.api-1]");
    expect(codexBatch).toContain("[mcp_servers.db-1]");

    const geminiBatch = JSON.parse(buildBatchAgentConfig("gemini-cli", targets));
    expect(Object.keys(geminiBatch.mcpServers)).toEqual(["api-1", "db-1"]);
    expect(geminiBatch.mcpServers["db-1"].httpUrl).toContain("223e4567");

    const openCodeBatch = JSON.parse(buildBatchAgentConfig("opencode", targets));
    expect(Object.keys(openCodeBatch.mcp.servers)).toEqual(["api-1", "db-1"]);
  });
});
