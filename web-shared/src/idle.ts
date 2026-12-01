// Whether the person is using the page: idle after some minutes without a
// key, tap, scroll, mouse move or focus; back on the next one.

import { h, reducedMotion } from "./dom";

const INPUT = ["pointerdown", "keydown", "wheel", "touchstart", "focus"];
/** Mouse moves restart the timer at most this often. */
const MOVE_MS = 5000;
/** While in use, the engine hears so at most this often. */
const USE_MS = 60000;

export interface IdleOpts {
  minutes: number;
  /** The page went idle, or came back (`false`). */
  onIdle: (idle: boolean) => void;
  /** Input while in use, at most once a minute. */
  onUse: () => void;
}

export class IdleWatch {
  idle = false;
  private timer: number | undefined;
  private armedAt = 0;
  private usedAt = Date.now();

  constructor(private o: IdleOpts) {
    for (const ev of INPUT) addEventListener(ev, this.use, { capture: true, passive: true });
    addEventListener("pointermove", this.move, { capture: true, passive: true });
    document.addEventListener("visibilitychange", this.onVisible);
    this.arm();
  }

  private onVisible = () => {
    if (document.visibilityState === "visible") this.use();
  };

  private move = () => {
    if (Date.now() - this.armedAt > MOVE_MS) this.use();
  };

  private use = () => {
    if (document.hidden) return;
    const now = Date.now();
    this.arm();
    if (this.idle) {
      this.idle = false;
      this.usedAt = now;
      this.o.onIdle(false);
    } else if (now - this.usedAt > USE_MS) {
      this.usedAt = now;
      this.o.onUse();
    }
  };

  private arm() {
    clearTimeout(this.timer);
    this.armedAt = Date.now();
    this.timer = window.setTimeout(() => this.goIdle(), Math.max(1, this.o.minutes) * 60000);
  }

  private goIdle() {
    if (this.idle) return;
    this.idle = true;
    this.o.onIdle(true);
  }

  /** The owner changed `users.client_idle_minutes`. */
  setMinutes(m: number) {
    if (!(m > 0) || m === this.o.minutes) return;
    this.o.minutes = m;
    if (!this.idle) {
      clearTimeout(this.timer);
      const left = this.armedAt + m * 60000 - Date.now();
      this.timer = window.setTimeout(() => this.goIdle(), Math.max(0, left));
    }
  }

  /** Back to work, as if the person had pressed a key. */
  wake() {
    this.use();
  }

  stop() {
    clearTimeout(this.timer);
    for (const ev of INPUT) removeEventListener(ev, this.use, { capture: true });
    removeEventListener("pointermove", this.move, { capture: true });
    document.removeEventListener("visibilitychange", this.onVisible);
  }
}

export interface Veil {
  el: HTMLElement;
  show(on: boolean): void;
}

/** The calm dimmed layer of an idle page: what happened, and the way back. */
export function idleVeil(o: { icon: Element; title: string; text: string; action: string; actionIcon: Element; onBack: () => void }): Veil {
  const back = h("button.veil-back", { type: "button" }, o.actionIcon, h("span", o.action));
  back.addEventListener("click", o.onBack);
  const el = h(
    "div.idle-veil",
    { hidden: true, role: "dialog", "aria-modal": "false", "aria-live": "polite" },
    h("div.veil-card", h("span.veil-ic", o.icon), h("b.veil-title", o.title), h("span.veil-text", o.text), back),
  );
  el.addEventListener("click", (e) => {
    if (e.target === el) o.onBack();
  });
  return {
    el,
    show(on) {
      if (on === !el.hidden) return;
      if (on) {
        el.hidden = false;
        if (!reducedMotion()) el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 900, easing: "ease-out" });
        return;
      }
      if (reducedMotion()) {
        el.hidden = true;
        return;
      }
      el.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 180, easing: "ease-in" }).finished.then(
        () => (el.hidden = true),
        () => (el.hidden = true),
      );
    },
  };
}
