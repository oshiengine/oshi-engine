// Her: a monogram avatar with a gradient from her name, the presence line
// (online, typing, last seen) and her local time.

import { h } from "@shared/dom";
import { fmtShortDate, fmtTime, sameDay, t } from "@shared/i18n";
import { icon } from "./icons";
import type { Presence } from "./types";

function hash(s: string): number {
  let x = 2166136261;
  for (const c of s) x = Math.imul(x ^ c.codePointAt(0)!, 16777619);
  return x >>> 0;
}

/** A round monogram; the same name always gets the same two colours. */
export function monogram(name: string, cls = ""): HTMLElement {
  const n = hash(name || "?");
  const a = n % 360;
  const b = (a + 40 + ((n >> 9) % 60)) % 360;
  const letter = [...(name.trim() || "?")][0].toUpperCase();
  return h(`span.mono-av${cls ? `.${cls}` : ""}`, { style: { "--a1": `hsl(${a} 72% 62%)`, "--a2": `hsl(${b} 70% 48%)` }, "aria-hidden": "true" }, letter);
}

function validZone(tz: string | null | undefined): string | null {
  if (!tz) return null;
  try {
    new Intl.DateTimeFormat("en", { timeZone: tz });
    return tz;
  } catch {
    return null;
  }
}

function hourIn(tz: string, at: Date): number {
  return Number(new Intl.DateTimeFormat("en-GB", { hour: "2-digit", hourCycle: "h23", timeZone: tz }).format(at));
}

export type HerState = "online" | "typing" | "offline" | "unknown";

/** Presence and local time, drawn in the header (1:2) and the side card (16:9). */
export class Her {
  private online = false;
  private known = false;
  private lastSeen: number | null = null;
  private typing = false;
  private lines: { el: HTMLElement; dot: HTMLElement; text: HTMLElement }[] = [];
  private clocks: HTMLElement[] = [];
  private tz: string | null;
  private timer: number;

  constructor(
    readonly name: string,
    timezone: string | null,
  ) {
    this.tz = validZone(timezone);
    this.timer = window.setInterval(() => this.paint(), 20000);
  }

  /** "online" / "typing…" / "last seen …" with a dot. */
  presenceLine(): HTMLElement {
    const dot = h("i.pdot");
    const text = h("span");
    const el = h("span.presence", { "aria-live": "polite" }, dot, text);
    this.lines.push({ el, dot, text });
    this.paint();
    return el;
  }

  /** Her local time with a sun or moon; `onlyIfDifferent` hides it when it matches ours. */
  localTime(onlyIfDifferent = false): HTMLElement {
    const el = h("span.her-time", { title: t("chat-her-time") });
    el.dataset.diff = String(onlyIfDifferent);
    this.clocks.push(el);
    this.paint();
    return el;
  }

  setPresence(p: Presence | null) {
    this.known = Boolean(p);
    this.online = Boolean(p?.online);
    if (p && !p.online && p.since) this.lastSeen = Date.parse(p.since);
    this.paint();
  }

  /** From a `presence` event: going offline now sets the last seen time. */
  setOnline(on: boolean, at: number) {
    if (this.online && !on) this.lastSeen = at;
    this.online = on;
    this.known = true;
    this.paint();
  }

  setTyping(on: boolean) {
    if (this.typing === on) return;
    this.typing = on;
    this.paint();
  }

  state(): HerState {
    if (this.typing) return "typing";
    if (!this.known) return "unknown";
    return this.online ? "online" : "offline";
  }

  private lastSeenText(): string {
    if (this.lastSeen === null || !Number.isFinite(this.lastSeen)) return t("chat-offline");
    const now = Date.now();
    const time = fmtTime(this.lastSeen);
    if (now - this.lastSeen < 60000) return t("chat-last-seen-now");
    if (sameDay(this.lastSeen, now)) return t("chat-last-seen-today", { time });
    if (sameDay(this.lastSeen, now - 86400000)) return t("chat-last-seen-yesterday", { time });
    return t("chat-last-seen-date", { date: fmtShortDate(this.lastSeen) });
  }

  private paint() {
    const st = this.state();
    const text = st === "typing" ? t("chat-typing") : st === "online" ? t("chat-online") : this.lastSeenText();
    for (const l of this.lines) {
      if (l.el.dataset.state !== st) {
        l.el.dataset.state = st;
        l.el.classList.remove("swap");
        void l.el.offsetWidth;
        l.el.classList.add("swap");
      }
      l.text.textContent = text;
    }
    if (!this.tz) {
      for (const c of this.clocks) c.hidden = true;
      return;
    }
    const now = new Date();
    const hers = fmtTime(now, this.tz);
    const same = hers === fmtTime(now);
    const hr = hourIn(this.tz, now);
    const night = hr < 6 || hr >= 20;
    for (const c of this.clocks) {
      c.hidden = c.dataset.diff === "true" && same;
      if (c.dataset.night !== String(night) || !c.firstChild) {
        c.dataset.night = String(night);
        c.replaceChildren(icon(night ? "moon" : "sun"), h("span"));
      }
      (c.lastChild as HTMLElement).textContent = hers;
    }
  }

  stop() {
    clearInterval(this.timer);
  }
}
