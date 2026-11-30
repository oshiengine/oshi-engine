// Photos open in a lightbox. The files come from `@shared/media`.

import { h, reducedMotion } from "@shared/dom";
import { t } from "@shared/i18n";
import { icon } from "./icons";

let open: (() => void) | null = null;

/** Full-screen photo; it grows out of the thumbnail it was opened from. */
export function lightbox(src: string, from?: HTMLElement) {
  open?.();
  const img = h("img", { src, alt: "" }) as HTMLImageElement;
  const close = h("button.lb-close", { type: "button", title: t("chat-close"), "aria-label": t("chat-close") }, icon("x"));
  const el = h("div.lightbox", { role: "dialog", "aria-modal": "true" }, img, close);
  const r = from?.getBoundingClientRect();
  const animate = !reducedMotion();
  if (r && animate) {
    // start where the thumbnail is
    const cx = r.left + r.width / 2 - innerWidth / 2;
    const cy = r.top + r.height / 2 - innerHeight / 2;
    const s = Math.max(0.1, r.width / Math.min(innerWidth * 0.92, 1600));
    img.style.transform = `translate(${cx}px, ${cy}px) scale(${s})`;
  }
  document.body.append(el);
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      el.classList.add("on");
      img.style.transform = "";
    }),
  );
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") done();
  };
  const done = () => {
    open = null;
    removeEventListener("keydown", onKey);
    el.classList.remove("on");
    if (!animate) return el.remove();
    setTimeout(() => el.remove(), 200);
  };
  open = done;
  el.addEventListener("click", done);
  addEventListener("keydown", onKey);
  close.focus();
}
