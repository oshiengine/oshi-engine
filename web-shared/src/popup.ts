// One floating panel at a time: a popover, menu or sheet opened by a
// button. Escape, a press outside it or a second tap on the button closes it.

let current: { anchor: HTMLElement; close: () => void } | null = null;

export function closePopup() {
  current?.close();
}

/**
 * Opens the panel `mount` builds for `anchor` and closes any other. When
 * this anchor's panel is already open, the tap only closes it. `mount`
 * puts the panel on the page and returns it with what takes it away.
 */
export function popup(anchor: HTMLElement, mount: () => { el: HTMLElement; remove: () => void }) {
  if (current?.anchor === anchor) return current.close();
  current?.close();
  const { el, remove } = mount();
  anchor.setAttribute("aria-expanded", "true");
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") close();
  };
  const onDown = (e: PointerEvent) => {
    if (!el.contains(e.target as Node) && !anchor.contains(e.target as Node)) close();
  };
  const close = () => {
    removeEventListener("keydown", onKey);
    removeEventListener("pointerdown", onDown, true);
    anchor.setAttribute("aria-expanded", "false");
    if (current?.close === close) current = null;
    remove();
  };
  addEventListener("keydown", onKey);
  addEventListener("pointerdown", onDown, true);
  current = { anchor, close };
}
