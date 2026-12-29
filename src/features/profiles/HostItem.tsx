import { ArrowDown, ArrowUp, Bot, Cable, Info, MoreHorizontal, Server, SquarePen, SquareTerminal, Trash2 } from "lucide-react";
import { useEffect, useRef, useState, type MouseEvent, type PointerEventHandler } from "react";
import { cn } from "../../lib/utils";
import type { SessionState } from "../../types/session";
import type { OsDistribution } from "../../types/domain";
import { JumpHostIndicator } from "./JumpHostIndicator";
import { BaotaLogo, OsLogo } from "./OsLogo";

type Labels = { viewDetails: string; edit: string; delete: string; moveUp: string; moveDown: string; more: string; status: string; connect?: string; drag?: string };
const closeMenu = (event: MouseEvent<HTMLButtonElement>) => event.currentTarget.closest("details")?.removeAttribute("open");

function HostDefaultIcon({ state, statusLabel }: { state: SessionState; statusLabel: string }) {
  return <span className="host-default-icon" aria-label={statusLabel} title={statusLabel}>
    <Server size={15} strokeWidth={1.5} aria-hidden="true" />
    <i className={cn("host-os-status", `status-${state}`)} aria-hidden="true" />
  </span>;
}

export function HostItem({ name, address, labels, active = false, state = "idle", osDistribution, brand, summary, jumpHostLabel, onViewDetails, onConnect, onEdit, onDelete, onMoveUp, onMoveDown, moveUpDisabled, moveDownDisabled, onDragPointerDown, dragging = false, dragDisabled = false, onCreateTunnel, tunnelLabel, onOpenMcp, mcpLabel, mcpBadge, pluginActions }: { name: string; address: string; labels: Labels; active?: boolean; state?: SessionState; osDistribution?: OsDistribution; brand?: "baota"; summary?: string; jumpHostLabel?: string; onViewDetails: () => void; onConnect: () => void; onEdit: () => void; onDelete: () => void; onMoveUp?: () => void; onMoveDown?: () => void; moveUpDisabled?: boolean; moveDownDisabled?: boolean; onDragPointerDown?: PointerEventHandler<HTMLDivElement>; dragging?: boolean; dragDisabled?: boolean; onCreateTunnel?: () => void; tunnelLabel?: string; onOpenMcp?: () => void; mcpLabel?: string; mcpBadge?: { ready: boolean; title: string }; pluginActions?: { id: string; title: string; onSelect: () => void }[] }) {
  const menu = useRef<HTMLDetailsElement>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  useEffect(() => {
    if (!menuOpen) return;
    const closeOnOutsidePointer = (event: PointerEvent) => {
      if (!menu.current?.contains(event.target as Node)) menu.current?.removeAttribute("open");
    };
    document.addEventListener("pointerdown", closeOnOutsidePointer);
    return () => document.removeEventListener("pointerdown", closeOnOutsidePointer);
  }, [menuOpen]);
  return <div className={cn("host-item", active && "active", onDragPointerDown && !dragDisabled && "host-draggable", dragging && "host-dragging")}
    title={onDragPointerDown && !dragDisabled ? labels.drag : undefined}
    onDragStart={(event) => event.preventDefault()}
    onPointerDown={(event) => {
      if (dragDisabled || !(event.target instanceof Element) || event.target.closest("button:not(.host-select),details,a,input,select,textarea")) return;
      onDragPointerDown?.(event);
    }}>
    <button type="button" className="host-select" aria-pressed={active} onDoubleClick={onConnect} onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); onConnect(); } }}>{brand === "baota" ? <BaotaLogo state={state} statusLabel={labels.status} /> : osDistribution ? <OsLogo distribution={osDistribution} state={state} statusLabel={labels.status} /> : <HostDefaultIcon state={state} statusLabel={labels.status} />}<span className="host-copy"><span className="host-name-row"><span className="host-name" title={name}>{name}</span>{jumpHostLabel && <JumpHostIndicator label={jumpHostLabel} />}{mcpBadge && <span className={cn("inline-flex items-center gap-1 rounded-full border px-1.5 py-0.5 text-[10px] font-medium leading-none", mcpBadge.ready ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-500" : "border-amber-500/40 bg-amber-500/10 text-amber-500")} title={mcpBadge.title}><i className={cn("size-1.5 rounded-full", mcpBadge.ready ? "bg-emerald-500" : "bg-amber-500")} aria-hidden="true" />MCP</span>}</span><span className="host-address" title={address}>{address}</span></span></button>
    {summary && <div className="server-host-meta"><span className={cn("server-host-state", `status-${state}`)}>{labels.status}</span><span className="server-host-auth">{summary}</span>{labels.connect && <button type="button" className="server-host-connect" aria-label={`${labels.connect}: ${name}`} title={labels.connect} onClick={onConnect}><SquareTerminal size={15} aria-hidden="true" /></button>}</div>}
    <details ref={menu} className="item-menu host-menu" onToggle={(event) => setMenuOpen(event.currentTarget.open)}><summary aria-label={labels.more} title={labels.more}><MoreHorizontal size={16} /></summary><div className="item-menu-popover" role="menu">
      <button type="button" role="menuitem" onClick={(event) => { closeMenu(event); onViewDetails(); }}><Info size={14} />{labels.viewDetails}</button>
      <button type="button" role="menuitem" onClick={(event) => { closeMenu(event); onEdit(); }}><SquarePen size={14} />{labels.edit}</button>
      {onCreateTunnel && <button type="button" role="menuitem" onClick={(event) => { closeMenu(event); onCreateTunnel(); }}><Cable size={14} aria-hidden="true" />{tunnelLabel}</button>}
      {onOpenMcp && <button type="button" role="menuitem" onClick={(event) => { closeMenu(event); onOpenMcp(); }}><Bot size={14} aria-hidden="true" />{mcpLabel}</button>}
      {pluginActions?.map((action) => (
        <button
          key={action.id}
          type="button"
          role="menuitem"
          onClick={(event) => {
            closeMenu(event);
            action.onSelect();
          }}
        >
          {action.title}
        </button>
      ))}
      {onMoveUp && <button type="button" role="menuitem" disabled={moveUpDisabled} onClick={(event) => { closeMenu(event); onMoveUp(); }}><ArrowUp size={14} />{labels.moveUp}</button>}
      {onMoveDown && <button type="button" role="menuitem" disabled={moveDownDisabled} onClick={(event) => { closeMenu(event); onMoveDown(); }}><ArrowDown size={14} />{labels.moveDown}</button>}
      <button type="button" role="menuitem" className="danger" onClick={(event) => { closeMenu(event); onDelete(); }}><Trash2 size={14} />{labels.delete}</button>
    </div></details>
  </div>;
}
