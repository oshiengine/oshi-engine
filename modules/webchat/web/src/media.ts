// Files from `GET /v1/media/{id}`. The route needs the key, which `<img>`
// cannot send, so each file is fetched once into a blob URL and kept.
// Photos open in a lightbox.

import { api } from "./api";
import { h, reducedMotion } from "./dom";
import { t } from "./i18n";
import { icon } from "./icons";

const cache = new Map<string, Promise<string>>();

export function mediaUrl(id: string): Promise<string> {
  let p = cache.get(id);
  if (!p) {
    p = api.blob(`/v1/media/${encodeURIComponent(id)}`).then((b) => URL.createObjectURL(b));
    // a failed fetch may work later
    p.catch(() => cache.delete(id));
    cache.set(id, p);
  }
  return p;
}

/** A local file already shown under this id after an upload. */
export function seedMedia(id: string, url: string) {
  cache.set(id, Promise.resolve(url));
}

export function forgetMedia() {
  for (const p of cache.values()) p.then((u) => URL.revokeObjectURL(u), () => undefined);
  cache.clear();
}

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
