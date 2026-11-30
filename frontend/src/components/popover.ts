// Floating panel next to the button that opened it. On portrait screens
// it becomes a sheet that slides up from the bottom.

import { h } from "../dom";

let current: { el: HTMLElement; anchor: HTMLElement; close: () => void } | null = null;

export function closePopover() {
  current?.close();
}

export function openPopover(anchor: HTMLElement, content: HTMLElement, opts: { cls?: string } = {}) {
  if (current?.anchor === anchor) {
    current.close();
    return;
  }
  current?.close();
  const el = h(`div.pop${opts.cls ? `.${opts.cls}` : ""}`, { role: "dialog" }, content);
  const scrim = h("div.pop-scrim");
  document.body.append(scrim, el);
  const place = () => {
    const r = anchor.getBoundingClientRect();
    const pr = el.getBoundingClientRect();
    const wide = matchMedia("(min-aspect-ratio: 1/1)").matches;
    if (!wide) {
      el.style.left = el.style.top = "";
      return;
    }
    // right of a rail button, or below a toolbar button
    let left = r.right + 8;
    let top = r.top;
    if (left + pr.width > innerWidth - 8) {
      left = Math.max(8, r.right - pr.width);
      top = r.bottom + 6;
    }
    top = Math.min(top, innerHeight - pr.height - 8);
    el.style.left = `${Math.max(8, left)}px`;
    el.style.top = `${Math.max(8, top)}px`;
  };
  place();
  anchor.setAttribute("aria-expanded", "true");
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") close();
  };
  const onDown = (e: PointerEvent) => {
    if (!el.contains(e.target as Node) && !anchor.contains(e.target as Node)) close();
  };
  const close = () => {
    ro.disconnect();
    el.remove();
    scrim.remove();
    anchor.setAttribute("aria-expanded", "false");
    removeEventListener("keydown", onKey);
    removeEventListener("pointerdown", onDown, true);
    removeEventListener("resize", place);
    if (current?.el === el) current = null;
  };
  // keep it on screen when its content grows
  const ro = new ResizeObserver(place);
  ro.observe(el);
  addEventListener("keydown", onKey);
  addEventListener("pointerdown", onDown, true);
  addEventListener("resize", place);
  current = { el, anchor, close };
}
