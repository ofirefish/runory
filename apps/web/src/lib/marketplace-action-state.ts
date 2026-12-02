export type MarketplacePublishState = {
  code:
    | "idle"
    | "created"
    | "package_required"
    | "too_large_for_serverless"
    | "version_immutable"
    | "invalid"
    | "forbidden"
    | "unavailable"
    | "storage"
    | "db"
    | "error";
  pluginId?: string;
  version?: string;
};

export const initialMarketplacePublishState: MarketplacePublishState = { code: "idle" };
