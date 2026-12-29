import { Bot, Cable, Puzzle, Server, Settings } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Tooltip } from "../ui/tooltip";
import { UserMenu } from "./UserMenu";

export type PrimaryNavItem = "servers" | "sessions" | "tunnels" | "mcp" | "plugins";
export type PrimaryNavSelect = PrimaryNavItem | "settings";

export function PrimaryNavigationRail({
  active,
  onSelect,
  onOpenAccount,
  onOpenAuth,
  onOpenPricing,
  mobileOpen = false,
}: {
  mobileOpen?: boolean;
  active: PrimaryNavItem;
  onSelect: (item: PrimaryNavSelect) => void;
  onOpenAccount: () => void;
  onOpenAuth: () => void;
  onOpenPricing: () => void;
}) {
  const { t } = useTranslation();
  const items = [
    { id: "servers" as const, icon: Server, label: t("sidebar.servers") },
    { id: "tunnels" as const, icon: Cable, label: t("tunnels.nav") },
    { id: "mcp" as const, icon: Bot, label: t("serverMcp.nav") },
    { id: "plugins" as const, icon: Puzzle, label: t("plugins.nav") },
  ];
  return (
    <nav className={`primary-rail ${mobileOpen ? "mobile-open" : ""}`} aria-label={t("shell.primaryNavigation")}>
      <div className="rail-items">
        {items.map((item) => (
          <Tooltip key={item.id} content={item.label} side="right">
            <button
              type="button"
              className={active === item.id ? "active" : ""}
              onClick={() => onSelect(item.id)}
              aria-current={active === item.id ? "page" : undefined}
              aria-label={item.label}
            >
              <item.icon size={18} />
            </button>
          </Tooltip>
        ))}
      </div>
      <div className="rail-footer">
        <Tooltip content={t("sidebar.settings")} side="right">
          <button type="button" onClick={() => onSelect("settings")} aria-haspopup="dialog" aria-label={t("sidebar.settings")}>
            <Settings size={18} />
          </button>
        </Tooltip>
        <UserMenu
          onOpenAccount={onOpenAccount}
          onOpenAuth={onOpenAuth}
          onOpenSettings={() => onSelect("settings")}
          onOpenPricing={onOpenPricing}
        />
      </div>
    </nav>
  );
}
