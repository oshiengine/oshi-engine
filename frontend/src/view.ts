// What a view gets from the shell, and the shared view header.

import { type Child, h } from "@shared/dom";
import type { EngineEvent } from "@shared/types";
import { icon } from "./icons";

export interface ViewCtx {
  /** Hash segments after the view id: `#users/123` gives ["123"]. */
  params: string[];
  /** Runs when the view is left. */
  cleanup(fn: () => void): void;
  /** Event subscription, dropped when the view is left. */
  on(type: string, fn: (e: EngineEvent) => void): void;
  /** Interval, cleared when the view is left. */
  every(ms: number, fn: () => void): void;
  go(hash: string): void;
}

export interface ViewResult {
  el: HTMLElement;
  /** Same view, other params: update in place instead of a new render. */
  update?(params: string[]): void;
}

export type View = (ctx: ViewCtx) => Promise<HTMLElement | ViewResult>;

/** Header of a view: title on the left, actions on the right. */
export function viewHead(title: string, ic: string, ...actions: Child[]): HTMLElement {
  return h("header.vhead", icon(ic), h("h1", title), h("div.vhead-actions", ...actions));
}

/**
 * Tabs that pick which panel shows on portrait screens. On 16:9 every
 * panel is visible side by side and the tabs are hidden.
 */
export function panelTabs(root: HTMLElement, tabs: { id: string; label: string; icon: string }[], initial?: string): HTMLElement {
  const bar = h("div.ptabs", { role: "tablist" });
  const pick = (id: string) => {
    root.dataset.panel = id;
    for (const b of bar.children) b.setAttribute("aria-selected", String((b as HTMLElement).dataset.id === id));
    for (const p of root.querySelectorAll<HTMLElement>(":scope > .panel")) p.classList.toggle("off", p.dataset.id !== id);
  };
  for (const tb of tabs) {
    const b = h("button", { type: "button", role: "tab", "data-id": tb.id }, icon(tb.icon), h("span", tb.label));
    b.addEventListener("click", () => pick(tb.id));
    bar.append(b);
  }
  pick(initial ?? tabs[0].id);
  queueMicrotask(() => pick(root.dataset.panel ?? tabs[0].id));
  return bar;
}
