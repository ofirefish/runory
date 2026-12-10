import "server-only";

import { createHash, timingSafeEqual } from "node:crypto";
import { createSupabaseAdminClient } from "@/lib/supabase/admin";
import { createSupabaseServerClient } from "@/lib/supabase/server";
import { getAdminContext } from "@/lib/data/admin";

export type MarketplacePluginDto = {
  id: string;
  publisherId: string;
  name: string;
  description: string | null;
  category: string | null;
  latestVersion: string;
  apiVersion: string;
  verified: boolean;
};

export type MarketplaceVersionDto = {
  pluginId: string;
  version: string;
  apiVersion: string;
  minRunoryVersion: string | null;
  packageSha256: string;
  downloadUrl: string;
  status: string;
  changelog: string | null;
  permissions: string[];
};

export type MarketplacePublisherKeyDto = {
  publisherId: string;
  keyId: string;
  algorithm: string;
  publicKey: string;
  status: string;
};

export type MarketplaceRevocationDto = {
  kind: string;
  targetId: string;
  version: string | null;
  reason: string | null;
};

export type PublishPluginInput = {
  pluginId: string;
  publisherId: string;
  name: string;
  description?: string | null;
  category?: string | null;
  version: string;
  apiVersion?: string;
  minRunoryVersion?: string | null;
  changelog?: string | null;
  permissions?: string[];
  verified?: boolean;
  packageBytes: Uint8Array;
};

const MAX_PACKAGE_BYTES = 50 * 1024 * 1024;
const MAX_PUBLISH_BODY_BYTES = 4 * 1024 * 1024;

type PluginRow = {
  id: string;
  publisher_id: string;
  name: string;
  description: string | null;
  category: string | null;
  latest_version: string;
  api_version: string;
  verified: boolean;
  updated_at?: string;
};

export type MarketplacePluginAdminDto = MarketplacePluginDto & {
  updatedAt: string | null;
};

function toAdminPluginDto(row: PluginRow): MarketplacePluginAdminDto {
  return {
    ...toPluginDto(row),
    updatedAt: row.updated_at ?? null,
  };
}

type VersionRow = {
  plugin_id: string;
  version: string;
  api_version: string;
  min_runory_version: string | null;
  package_sha256: string;
  storage_path: string;
  status: string;
  changelog: string | null;
  permissions: unknown;
  published_at?: string;
};

function permissionsOf(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is string => typeof item === "string");
}

function toPluginDto(row: PluginRow): MarketplacePluginDto {
  return {
    id: row.id,
    publisherId: row.publisher_id,
    name: row.name,
    description: row.description,
    category: row.category,
    latestVersion: row.latest_version,
    apiVersion: row.api_version,
    verified: row.verified,
  };
}

function toVersionDto(row: VersionRow): MarketplaceVersionDto {
  return {
    pluginId: row.plugin_id,
    version: row.version,
    apiVersion: row.api_version,
    minRunoryVersion: row.min_runory_version,
    packageSha256: row.package_sha256,
    downloadUrl: `/api/v1/plugins/${encodeURIComponent(row.plugin_id)}/versions/${encodeURIComponent(row.version)}/download`,
    status: row.status,
    changelog: row.changelog,
    permissions: permissionsOf(row.permissions),
  };
}

function sha256Hex(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function storagePathFor(pluginId: string, version: string): string {
  return `${pluginId}/${version}/plugin.runory-plugin`;
}

export async function listMarketplacePlugins(): Promise<MarketplacePluginDto[] | null> {
  const supabase = await createSupabaseServerClient();
  if (!supabase) return null;
  const { data, error } = await supabase
    .from("marketplace_plugins")
    .select("id,publisher_id,name,description,category,latest_version,api_version,verified")
    .order("name");
  if (error) return null;
  return (data as PluginRow[]).map(toPluginDto);
}

export async function getMarketplacePlugin(pluginId: string): Promise<MarketplacePluginDto | null | undefined> {
  const supabase = await createSupabaseServerClient();
  if (!supabase) return undefined;
  const { data, error } = await supabase
    .from("marketplace_plugins")
    .select("id,publisher_id,name,description,category,latest_version,api_version,verified")
    .eq("id", pluginId)
    .maybeSingle();
  if (error) return undefined;
  if (!data) return null;
  return toPluginDto(data as PluginRow);
}

export async function listMarketplaceVersions(pluginId: string): Promise<MarketplaceVersionDto[] | null> {
  const supabase = await createSupabaseServerClient();
  if (!supabase) return null;
  const { data, error } = await supabase
    .from("marketplace_plugin_versions")
    .select(
      "plugin_id,version,api_version,min_runory_version,package_sha256,storage_path,status,changelog,permissions",
    )
    .eq("plugin_id", pluginId)
    .eq("status", "published")
    .order("version");
  if (error) return null;
  return (data as VersionRow[]).map(toVersionDto);
}

export async function getMarketplaceVersion(
  pluginId: string,
  version: string,
): Promise<MarketplaceVersionDto | null | undefined> {
  const versions = await listMarketplaceVersions(pluginId);
  if (versions === null) return undefined;
  return versions.find((item) => item.version === version) ?? null;
}

export function safeDecodePathParam(raw: string): string | null {
  try {
    return decodeURIComponent(raw);
  } catch {
    return null;
  }
}

export async function listPublisherKeys(publisherId: string): Promise<MarketplacePublisherKeyDto[] | null> {
  const supabase = await createSupabaseServerClient();
  if (!supabase) return null;
  const { data, error } = await supabase
    .from("marketplace_publisher_keys")
    .select("publisher_id,key_id,algorithm,public_key,status")
    .eq("publisher_id", publisherId)
    .in("status", ["active", "revoked"])
    .order("key_id");
  if (error) return null;
  return (data ?? []).map((row) => ({
    publisherId: row.publisher_id,
    keyId: row.key_id,
    algorithm: row.algorithm,
    publicKey: row.public_key,
    status: row.status,
  }));
}

export async function getPublisher(publisherId: string) {
  return {
    id: publisherId,
    name: publisherId,
    verified: publisherId === "runory",
  };
}

export async function listRevocations(): Promise<MarketplaceRevocationDto[] | null> {
  const supabase = await createSupabaseServerClient();
  if (!supabase) return null;
  const { data, error } = await supabase
    .from("marketplace_revocations")
    .select("kind,target_id,version,reason");
  if (error) return null;
  return (data ?? []).map((row) => ({
    kind: row.kind,
    targetId: row.target_id,
    version: row.version ? row.version : null,
    reason: row.reason,
  }));
}

export async function resolvePackageDownload(
  pluginId: string,
  version: string | null,
): Promise<{ signedUrl: string; sha256: string } | null | undefined> {
  const admin = createSupabaseAdminClient();
  if (!admin) return undefined;

  let row: VersionRow | null = null;
  if (version) {
    const { data, error } = await admin
      .from("marketplace_plugin_versions")
      .select(
        "plugin_id,version,api_version,min_runory_version,package_sha256,storage_path,status,changelog,permissions",
      )
      .eq("plugin_id", pluginId)
      .eq("version", version)
      .eq("status", "published")
      .maybeSingle();
    if (error) return undefined;
    row = (data as VersionRow | null) ?? null;
  } else {
    const { data: plugin, error: pluginError } = await admin
      .from("marketplace_plugins")
      .select("latest_version")
      .eq("id", pluginId)
      .maybeSingle();
    if (pluginError) return undefined;
    if (!plugin) return null;
    const { data, error } = await admin
      .from("marketplace_plugin_versions")
      .select(
        "plugin_id,version,api_version,min_runory_version,package_sha256,storage_path,status,changelog,permissions",
      )
      .eq("plugin_id", pluginId)
      .eq("version", plugin.latest_version)
      .eq("status", "published")
      .maybeSingle();
    if (error) return undefined;
    row = (data as VersionRow | null) ?? null;
  }

  if (!row) return null;
  const { data: signed, error: signError } = await admin.storage
    .from("plugin-packages")
    .createSignedUrl(row.storage_path, 3600);
  if (signError || !signed?.signedUrl) return undefined;
  return { signedUrl: signed.signedUrl, sha256: row.package_sha256 };
}

function constantTimeEquals(a: string, b: string): boolean {
  const bufA = Buffer.from(a, "utf8");
  const bufB = Buffer.from(b, "utf8");
  if (bufA.length !== bufB.length) return false;
  return timingSafeEqual(bufA, bufB);
}

const PLUGIN_ID_RE = /^[a-z0-9][a-z0-9.-]{2,127}$/;
const SEMVER_RE = /^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
const PUBLISHER_ID_RE = /^[a-z0-9][a-z0-9._-]{1,63}$/;

function isValidPluginId(id: string): boolean {
  return PLUGIN_ID_RE.test(id) && !id.includes("..") && !id.endsWith(".") && !id.endsWith("-");
}

function isValidVersion(version: string): boolean {
  return version.length <= 64 && SEMVER_RE.test(version) && !version.includes("..");
}

export async function assertMarketplaceAdminWrite(
  request: Request,
): Promise<{ ok: true; actorId: string } | { ok: false; status: number; error: string }> {
  const token = process.env.MARKETPLACE_ADMIN_TOKEN?.trim();
  const header = request.headers.get("x-runory-marketplace-token")?.trim();
  if (token && header && constantTimeEquals(header, token)) {
    return { ok: true, actorId: "marketplace-token" };
  }

  const context = await getAdminContext();
  if (context.status === "signedOut") return { ok: false, status: 401, error: "unauthorized" };
  if (context.status === "forbidden") return { ok: false, status: 403, error: "forbidden" };
  if (context.status !== "ok") return { ok: false, status: 503, error: "unavailable" };
  if (context.role !== "owner") return { ok: false, status: 403, error: "forbidden" };
  return { ok: true, actorId: context.actorId };
}

export async function publishMarketplacePlugin(
  input: PublishPluginInput,
  actorId: string,
): Promise<
  | { ok: true; pluginId: string; version: string; packageSha256: string; downloadUrl: string }
  | { ok: false; status: number; error: string }
> {
  const admin = createSupabaseAdminClient();
  if (!admin) return { ok: false, status: 503, error: "unavailable" };

  const pluginId = input.pluginId.trim();
  const version = input.version.trim();
  const publisherId = input.publisherId.trim();
  const name = input.name.trim();
  if (
    !pluginId ||
    !version ||
    !publisherId ||
    !name ||
    !isValidPluginId(pluginId) ||
    !isValidVersion(version) ||
    !PUBLISHER_ID_RE.test(publisherId)
  ) {
    return { ok: false, status: 400, error: "invalid" };
  }
  if (input.packageBytes.byteLength === 0) {
    return { ok: false, status: 400, error: "invalid" };
  }
  if (input.packageBytes.byteLength > MAX_PACKAGE_BYTES) {
    return { ok: false, status: 413, error: "too_large" };
  }
  if (input.packageBytes.byteLength > MAX_PUBLISH_BODY_BYTES) {
    return { ok: false, status: 413, error: "too_large_for_serverless" };
  }

  const { data: existing } = await admin
    .from("marketplace_plugin_versions")
    .select("plugin_id")
    .eq("plugin_id", pluginId)
    .eq("version", version)
    .maybeSingle();
  if (existing) return { ok: false, status: 409, error: "version_immutable" };

  const packageSha256 = sha256Hex(input.packageBytes);
  const path = storagePathFor(pluginId, version);
  const { error: uploadError } = await admin.storage.from("plugin-packages").upload(path, input.packageBytes, {
    contentType: "application/octet-stream",
    upsert: false,
  });
  if (uploadError) return { ok: false, status: 500, error: "storage" };

  const apiVersion = (input.apiVersion ?? "1").trim() || "1";
  const permissions = input.permissions ?? [];

  // Upsert parent plugin row BEFORE inserting child version row to satisfy FK constraint.
  const { error: pluginError } = await admin.from("marketplace_plugins").upsert(
    {
      id: pluginId,
      publisher_id: publisherId,
      name,
      description: input.description ?? null,
      category: input.category ?? null,
      latest_version: version,
      api_version: apiVersion,
      verified: Boolean(input.verified),
      updated_at: new Date().toISOString(),
    },
    { onConflict: "id" },
  );
  if (pluginError) {
    await admin.storage.from("plugin-packages").remove([path]);
    return { ok: false, status: 500, error: "db" };
  }

  const { error: versionError } = await admin.from("marketplace_plugin_versions").insert({
    plugin_id: pluginId,
    version,
    api_version: apiVersion,
    min_runory_version: input.minRunoryVersion ?? null,
    package_sha256: packageSha256,
    storage_path: path,
    status: "published",
    changelog: input.changelog ?? null,
    permissions,
  });
  if (versionError) {
    await admin.storage.from("plugin-packages").remove([path]);
    return { ok: false, status: 500, error: "db" };
  }

  if (actorId !== "marketplace-token") {
    await admin.from("platform_admin_audit").insert({
      actor_id: actorId,
      action: "marketplace.publish",
    });
  }

  return {
    ok: true,
    pluginId,
    version,
    packageSha256,
    downloadUrl: `/api/v1/plugins/${encodeURIComponent(pluginId)}/versions/${encodeURIComponent(version)}/download`,
  };
}

export async function upsertPublisherKey(input: {
  publisherId: string;
  keyId: string;
  publicKey: string;
  algorithm?: string;
  status?: string;
}): Promise<{ ok: true } | { ok: false; status: number; error: string }> {
  const admin = createSupabaseAdminClient();
  if (!admin) return { ok: false, status: 503, error: "unavailable" };
  const publisherId = input.publisherId.trim();
  const keyId = input.keyId.trim();
  const publicKey = input.publicKey.trim();
  const algorithm = input.algorithm?.trim() || "ed25519";
  const status = input.status?.trim() || "active";
  if (
    !publisherId ||
    !keyId ||
    !publicKey ||
    !PUBLISHER_ID_RE.test(publisherId) ||
    algorithm !== "ed25519" ||
    (status !== "active" && status !== "revoked")
  ) {
    return { ok: false, status: 400, error: "invalid" };
  }
  const { error } = await admin.from("marketplace_publisher_keys").upsert(
    {
      publisher_id: publisherId,
      key_id: keyId,
      algorithm,
      public_key: publicKey,
      status,
    },
    { onConflict: "publisher_id,key_id" },
  );
  if (error) return { ok: false, status: 500, error: "db" };
  return { ok: true };
}

export async function insertRevocation(input: {
  kind: string;
  targetId: string;
  version?: string | null;
  reason?: string | null;
}): Promise<{ ok: true } | { ok: false; status: number; error: string }> {
  const admin = createSupabaseAdminClient();
  if (!admin) return { ok: false, status: 503, error: "unavailable" };
  const kind = input.kind.trim();
  const targetId = input.targetId.trim();
  const version = input.version?.trim() ?? "";
  if (
    !targetId ||
    (kind !== "plugin" && kind !== "plugin_version" && kind !== "publisher_key") ||
    (kind === "plugin_version" && !version)
  ) {
    return { ok: false, status: 400, error: "invalid" };
  }
  const { error } = await admin.from("marketplace_revocations").upsert(
    {
      kind,
      target_id: targetId,
      version,
      reason: input.reason ?? null,
    },
    { onConflict: "kind,target_id,version" },
  );
  if (error) return { ok: false, status: 500, error: "db" };

  // Propagate revocation status to version / key tables so downloads stop immediately.
  if (kind === "plugin_version") {
    await admin
      .from("marketplace_plugin_versions")
      .update({ status: "revoked" })
      .eq("plugin_id", targetId)
      .eq("version", version);
  } else if (kind === "plugin") {
    await admin
      .from("marketplace_plugin_versions")
      .update({ status: "revoked" })
      .eq("plugin_id", targetId);
  } else if (kind === "publisher_key" && targetId.includes("#")) {
    const [publisherId, keyId] = targetId.split("#", 2);
    if (publisherId && keyId) {
      await admin
        .from("marketplace_publisher_keys")
        .update({ status: "revoked" })
        .eq("publisher_id", publisherId)
        .eq("key_id", keyId);
    }
  }
  return { ok: true };
}

export async function listAdminMarketplacePlugins() {
  const context = await getAdminContext();
  if (context.status !== "ok") return { status: context.status } as const;
  const { data, error } = await context.admin
    .from("marketplace_plugins")
    .select("id,publisher_id,name,description,category,latest_version,api_version,verified,updated_at")
    .order("name");
  if (error) return { status: "unavailable" } as const;
  await context.admin.from("platform_admin_audit").insert({
    actor_id: context.actorId,
    action: "marketplace.list",
  });
  return {
    status: "ok" as const,
    role: context.role,
    plugins: (data as PluginRow[]).map(toAdminPluginDto),
  };
}

export async function getAdminMarketplacePlugin(pluginId: string) {
  const context = await getAdminContext();
  if (context.status !== "ok") return { status: context.status } as const;
  const { data: plugin, error: pluginError } = await context.admin
    .from("marketplace_plugins")
    .select("id,publisher_id,name,description,category,latest_version,api_version,verified,updated_at")
    .eq("id", pluginId)
    .maybeSingle();
  if (pluginError) return { status: "unavailable" } as const;
  if (!plugin) return { status: "missing" } as const;

  const { data: versions, error: versionError } = await context.admin
    .from("marketplace_plugin_versions")
    .select(
      "plugin_id,version,api_version,min_runory_version,package_sha256,storage_path,status,changelog,permissions,published_at",
    )
    .eq("plugin_id", pluginId)
    .order("published_at", { ascending: false });
  if (versionError) return { status: "unavailable" } as const;

  await context.admin.from("platform_admin_audit").insert({
    actor_id: context.actorId,
    action: "marketplace.read",
  });

  return {
    status: "ok" as const,
    role: context.role,
    plugin: toAdminPluginDto(plugin as PluginRow),
    versions: ((versions ?? []) as Array<VersionRow & { published_at?: string }>).map((row) => ({
      ...toVersionDto(row),
      publishedAt: row.published_at ?? null,
      packageSha256: row.package_sha256,
    })),
  };
}
