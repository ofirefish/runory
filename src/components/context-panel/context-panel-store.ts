import { create } from "zustand";

/**
 * Right Context Panel UI preferences (Inspector / Agent). Local state only —
 * no LLM context, no credentials, no orchestration.
 */
type ContextPanelStore = {
  visible: boolean;
  collapsed: boolean;
  focusMode: boolean;
  activeTab: "inspector" | "agent";
  pendingPrompt: string | null;
  setVisible: (visible: boolean) => void;
  setCollapsed: (collapsed: boolean) => void;
  toggleFocusMode: () => void;
  setActiveTab: (tab: "inspector" | "agent") => void;
  askAgent: (prompt: string) => void;
  consumePendingPrompt: () => string | null;
};

const VISIBLE_KEY = "runory.contextPanelVisible";
const TAB_KEY = "runory.contextTab";

function read(key: string, fallback: string): string {
  try { return localStorage.getItem(key) ?? fallback; } catch { return fallback; }
}

export const useContextPanelStore = create<ContextPanelStore>((set, get) => ({
  visible: read(VISIBLE_KEY, "true") === "true",
  collapsed: false,
  focusMode: false,
  activeTab: read(TAB_KEY, "inspector") === "agent" ? "agent" : "inspector",
  pendingPrompt: null,
  setVisible: (visible) => {
    try { localStorage.setItem(VISIBLE_KEY, String(visible)); } catch { /* ignore */ }
    set({ visible });
  },
  setCollapsed: (collapsed) => set({ collapsed }),
  toggleFocusMode: () => set((state) => ({ focusMode: !state.focusMode })),
  setActiveTab: (tab) => {
    try { localStorage.setItem(TAB_KEY, tab); } catch { /* ignore */ }
    set({ activeTab: tab });
  },
  askAgent: (prompt) => {
    const trimmed = prompt.trim();
    if (!trimmed) return;
    try {
      localStorage.setItem(VISIBLE_KEY, "true");
      localStorage.setItem(TAB_KEY, "agent");
    } catch { /* ignore */ }
    set({ visible: true, activeTab: "agent", pendingPrompt: trimmed });
  },
  consumePendingPrompt: () => {
    const current = get().pendingPrompt;
    if (current !== null) set({ pendingPrompt: null });
    return current;
  },
}));