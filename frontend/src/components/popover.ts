// Floating panel next to the button that opened it. On portrait screens
// it becomes a sheet that slides up from the bottom.

import { h, wide } from "@shared/dom";
import { popup } from "@shared/popup";

export function openPopover(anchor: HTMLElement, content: HTMLElement, opts: { cls?: string } = {}) {
  popup(anchor, () => {
    const el = h(`div.pop${opts.cls ? `.${opts.cls}` : ""}`, { role: "dialog" }, content);
    const scrim = h("div.pop-scrim");
    document.body.append(scrim, el);
    const place = () => {
      const r = anchor.getBoundingClientRect();
      const pr = el.getBoundingClientRect();
      if (!wide()) {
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
    // keep it on screen when its content grows
    const ro = new ResizeObserver(place);
    ro.observe(el);
    addEventListener("resize", place);
    return {
      el,
      remove: () => {
        ro.disconnect();
        el.remove();
        scrim.remove();
        removeEventListener("resize", place);
      },
    };
  });
}
