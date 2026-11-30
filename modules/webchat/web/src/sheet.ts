// Menus: a popover next to its button on 16:9, a bottom sheet in thumb
// reach on 1:2. One open at a time; Escape, a tap outside or the scrim
// closes it.

import { h, reducedMotion, wide } from "./dom";
import { t } from "./i18n";
import { icon } from "./icons";

let current: { anchor: HTMLElement | null; close: () => void } | null = null;

export function closeMenus() {
  current?.close();
}

function track(anchor: HTMLElement | null, el: HTMLElement, close: () => void) {
  anchor?.setAttribute("aria-expanded", "true");
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") done();
  };
  const onDown = (e: PointerEvent) => {
    if (!el.contains(e.target as Node) && !anchor?.contains(e.target as Node)) done();
  };
  const done = () => {
    removeEventListener("keydown", onKey);
    removeEventListener("pointerdown", onDown, true);
    anchor?.setAttribute("aria-expanded", "false");
    if (current?.close === done) current = null;
    close();
  };
  addEventListener("keydown", onKey);
  addEventListener("pointerdown", onDown, true);
  current = { anchor, close: done };
}

function remove(el: HTMLElement) {
  el.classList.remove("on");
  if (reducedMotion()) return el.remove();
  setTimeout(() => el.remove(), 200);
}

/** Opens `content` by its anchor; a second tap on the anchor closes it. */
export function menu(anchor: HTMLElement, content: HTMLElement, cls = "") {
  if (current && current.anchor === anchor) return current.close();
  current?.close();
  if (wide()) {
    const el = h(`div.popover${cls ? `.${cls}` : ""}`, { role: "dialog" }, content);
    document.body.append(el);
    const r = anchor.getBoundingClientRect();
    // open towards the larger free side
    if (r.top > innerHeight / 2) el.style.bottom = `${innerHeight - r.top + 8}px`;
    else el.style.top = `${r.bottom + 8}px`;
    if (r.left < innerWidth / 2) el.style.left = `${Math.max(8, r.left)}px`;
    else el.style.right = `${Math.max(8, innerWidth - r.right)}px`;
    requestAnimationFrame(() => el.classList.add("on"));
    track(anchor, el, () => remove(el));
    return;
  }
  const close = h("button.sheet-close", { type: "button", "aria-label": t("chat-close") }, icon("down"));
  const panel = h(`div.sheet${cls ? `.${cls}` : ""}`, { role: "dialog", "aria-modal": "true" }, h("div.sheet-h", h("i.grip"), close), h("div.sheet-body", content));
  const scrim = h("div.scrim");
  const host = h("div.sheet-host", scrim, panel);
  document.body.append(host);
  requestAnimationFrame(() => host.classList.add("on"));
  track(anchor, host, () => remove(host));
  close.addEventListener("click", () => current?.close());
  scrim.addEventListener("click", () => current?.close());
}
