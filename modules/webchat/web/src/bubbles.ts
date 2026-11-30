// One message in the conversation: a bubble with text, photos and voice
// notes, or a sticker on its own. Your bubbles carry a state icon:
// sending, sent, seen, or failed with a retry button in place.

import { h } from "@shared/dom";
import { fmtTime, t } from "@shared/i18n";
import { mediaUrl } from "@shared/media";
import type { Attachment, StoredMessage } from "@shared/types";
import { stickerUrl } from "./ext";
import { icon } from "./icons";
import { lightbox } from "./media";

export type SendState = "sending" | "sent" | "seen" | "failed" | "refused";

export interface Item {
  key: string;
  id: string | null;
  mine: boolean;
  at: number;
  text: string;
  atts: Attachment[];
  state?: SendState;
  /** Local blob URLs for files of an optimistic bubble, by attachment index. */
  local?: string[];
  el?: HTMLElement;
  retry?: () => void;
}

/**
 * Stored text holds one marker line per attachment (`[photo: …]`,
 * `[sticker 😂]`): first for yours, last for hers. The bubble shows the
 * files themselves, so those lines go.
 */
function stripMarkers(content: string, n: number, mine: boolean): string {
  const lines = content.split("\n");
  for (let i = 0; i < n && lines.length; i++) {
    const at = mine ? 0 : lines.length - 1;
    if (!lines[at].trimStart().startsWith("[")) break;
    lines.splice(at, 1);
  }
  return lines.join("\n").trim();
}

export function fromStored(m: StoredMessage): Item {
  const mine = m.role === "user";
  const atts = m.meta?.attachments ?? [];
  return {
    key: m.id,
    id: m.id,
    mine,
    at: Date.parse(m.created_at),
    text: stripMarkers(m.content, atts.length, mine),
    atts,
    state: mine ? "sent" : undefined,
  };
}

const URL_RE = /(https?:\/\/[^\s<>"']+[^\s<>"'.,;:!?)\]])/g;

/** Plain text with web links made clickable. */
function textNodes(text: string): (string | HTMLElement)[] {
  const out: (string | HTMLElement)[] = [];
  let last = 0;
  for (const m of text.matchAll(URL_RE)) {
    const i = m.index ?? 0;
    if (i > last) out.push(text.slice(last, i));
    out.push(h("a", { href: m[0], target: "_blank", rel: "noopener noreferrer" }, m[0]));
    last = i + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

function photo(a: Attachment, local: string | undefined): HTMLElement {
  const img = h("img", { alt: a.description ?? "", draggable: "false" }) as HTMLImageElement;
  const el = h("button.photo", { type: "button", "data-state": "loading", "aria-label": t("chat-photo") }, img, icon("photo", "ph"));
  img.addEventListener("load", () => {
    el.dataset.state = "ready";
    if (img.naturalWidth && img.naturalHeight) el.style.aspectRatio = `${img.naturalWidth} / ${img.naturalHeight}`;
  });
  img.addEventListener("error", () => (el.dataset.state = "error"));
  const src = local ? Promise.resolve(local) : a.media_id ? mediaUrl(a.media_id) : Promise.reject(new Error("no file"));
  src.then(
    (u) => (img.src = u),
    () => (el.dataset.state = "error"),
  );
  el.addEventListener("click", (e) => {
    e.stopPropagation();
    if (img.src && el.dataset.state === "ready") lightbox(img.src, el);
  });
  return el;
}

function seconds(a: Attachment): number | null {
  const m = /(\d+(?:\.\d+)?)\s*s\b/.exec(a.description ?? "");
  return m ? Number(m[1]) : null;
}

export function fmtDuration(s: number): string {
  const n = Math.max(0, Math.round(s));
  return `${Math.floor(n / 60)}:${String(n % 60).padStart(2, "0")}`;
}

let playing: HTMLAudioElement | null = null;

/** Play button, a bar that fills while it plays, and the length. */
function voice(a: Attachment, local: string | undefined): HTMLElement {
  const len = seconds(a);
  const play = h("button.vplay", { type: "button", "aria-label": t("chat-play") }, icon("play"));
  const fill = h("i.vfill");
  const time = h("span.vtime", len !== null ? fmtDuration(len) : "0:00");
  const el = h("div.voice", { "data-state": "idle" }, play, h("span.vbar", fill), time);
  let audio: HTMLAudioElement | null = null;
  const total = () => (audio && Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : (len ?? 0));
  const paint = () => {
    const p = audio && total() ? Math.min(1, audio.currentTime / total()) : 0;
    fill.style.width = `${p * 100}%`;
    time.textContent = fmtDuration(audio && !audio.paused ? audio.currentTime : total());
  };
  const setIcon = (on: boolean) => {
    el.dataset.state = on ? "playing" : "idle";
    play.replaceChildren(icon(on ? "pause" : "play"));
    play.setAttribute("aria-label", on ? t("chat-pause") : t("chat-play"));
  };
  play.addEventListener("click", async (e) => {
    e.stopPropagation();
    if (audio && !audio.paused) return audio.pause();
    if (!audio) {
      el.dataset.state = "loading";
      try {
        const src = local ?? (a.media_id ? await mediaUrl(a.media_id) : null);
        if (!src) throw new Error("no file");
        audio = new Audio(src);
      } catch {
        el.dataset.state = "error";
        return;
      }
      audio.addEventListener("timeupdate", paint);
      audio.addEventListener("loadedmetadata", paint);
      audio.addEventListener("play", () => setIcon(true));
      audio.addEventListener("pause", () => {
        setIcon(false);
        paint();
      });
      audio.addEventListener("ended", () => {
        audio!.currentTime = 0;
        setIcon(false);
        paint();
      });
    }
    if (playing && playing !== audio) playing.pause();
    playing = audio;
    audio.play().catch(() => (el.dataset.state = "error"));
  });
  return el;
}

function sticker(a: Attachment): HTMLElement {
  const emoji = a.name ?? "";
  const url = emoji ? stickerUrl(emoji) : null;
  return url ? h("img.sticker", { src: url, alt: emoji, title: emoji, draggable: "false" }) : h("span.sticker.emoji", { title: emoji }, emoji || "?");
}

const STATE_ICON: Record<SendState, string> = { sending: "clock", sent: "check", seen: "checks", failed: "alert", refused: "alert" };

function stateIcon(st: SendState | undefined): HTMLElement | null {
  if (!st) return null;
  return h("span.st", { "data-st": st, title: t(`chat-state-${st}`) }, icon(STATE_ICON[st]));
}

/** Your bubbles end with the state icon; the time sits beside the bubble. */
function meta(item: Item): HTMLElement | null {
  return item.mine ? h("span.meta", stateIcon(item.state)) : null;
}

function timeEl(item: Item): HTMLElement {
  return h("time.ts", { datetime: new Date(item.at).toISOString() }, fmtTime(item.at));
}

/** Builds the element for an item and keeps it on `item.el`. */
export function render(item: Item): HTMLElement {
  const stickers = item.atts.filter((a) => a.kind === "sticker");
  const files = item.atts.filter((a) => a.kind !== "sticker");
  const onlySticker = !item.text && files.length === 0 && stickers.length > 0;
  const body: HTMLElement[] = [];
  if (onlySticker) {
    body.push(h("div.sticker-msg", ...stickers.map(sticker), meta(item)));
  } else {
    const parts: (HTMLElement | null)[] = [];
    item.atts.forEach((a, i) => {
      const local = item.local?.[i];
      if (a.kind === "image") parts.push(photo(a, local));
      else if (a.kind === "audio") {
        parts.push(voice(a, local));
        if (a.transcript) parts.push(h("p.transcript", a.transcript));
      } else if (a.kind === "sticker") parts.push(sticker(a));
      else parts.push(h("span.file", icon("part"), a.name ?? a.kind));
    });
    const textEl = item.text ? h("p.text", ...textNodes(item.text)) : null;
    const media = files.some((a) => a.kind === "image");
    // text alone (or one voice note) keeps the state icon on its last line
    const lone = item.atts.length === 0 || (item.atts.length === 1 && item.atts[0].kind === "audio" && !item.text && !item.atts[0].transcript);
    body.push(h(`div.bubble${media ? ".has-photo" : ""}${item.text ? "" : ".no-text"}${lone ? "" : ".col"}`, ...parts, textEl, meta(item)));
  }
  const retry = item.state === "failed" && item.retry ? retryButton(item) : null;
  const when = timeEl(item);
  const el = item.mine
    ? h("div.msg.me", { "data-key": item.key, "data-st": item.state ?? "" }, when, retry, ...body)
    : h("div.msg.her", { "data-key": item.key }, ...body, when);
  el.addEventListener("click", (e) => {
    if ((e.target as HTMLElement).closest("a,button")) return;
    el.classList.toggle("show-time");
  });
  item.el = el;
  return el;
}

function retryButton(item: Item): HTMLElement {
  const b = h("button.retry", { type: "button", title: t("chat-retry"), "aria-label": t("chat-retry") }, icon("retry"));
  b.addEventListener("click", (e) => {
    e.stopPropagation();
    item.retry?.();
  });
  return b;
}

/** Updates the state icon (and the retry button) in place. */
export function setState(item: Item, st: SendState) {
  item.state = st;
  const el = item.el;
  if (!el) return;
  el.dataset.st = st;
  const old = el.querySelector(".st");
  const next = stateIcon(st);
  if (old && next) {
    old.replaceWith(next);
    next.classList.add("pop");
  }
  el.querySelector(".retry")?.remove();
  if (st === "failed" && item.retry) el.querySelector(".ts")?.after(retryButton(item));
}
