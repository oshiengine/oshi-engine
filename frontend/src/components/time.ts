// Live countdowns and relative times, all driven by one ticker.

import { h } from "@shared/dom";
import { fmtClock, fmtDateTime, fmtRelative } from "@shared/i18n";

type Tick = (now: number) => boolean | void;
const ticks = new Set<{ el: Element; fn: Tick }>();
let timer: number | undefined;

/** Server clock minus the browser clock, in ms. */
let skew = 0;
export function setServerNow(iso: string) {
  const s = new Date(iso).getTime();
  if (!Number.isNaN(s)) skew = s - Date.now();
}
export function now(): number {
  return Date.now() + skew;
}

function run() {
  const n = now();
  for (const t of ticks) {
    if (!t.el.isConnected || t.fn(n) === false) ticks.delete(t);
  }
  if (!ticks.size) {
    clearInterval(timer);
    timer = undefined;
  }
}

/** Calls `fn` every second while `el` is in the document. Return false to stop. */
export function everySecond(el: Element, fn: Tick) {
  ticks.add({ el, fn });
  if (timer === undefined) timer = window.setInterval(run, 1000);
  // first paint once the element is attached
  queueMicrotask(() => fn(now()));
}

/**
 * Counts down to `until`. `total` (ms) draws a shrinking bar when given.
 * `onDone` runs once when the time is up.
 */
export function countdown(until: string | number | Date, opts: { total?: number; onDone?: () => void; cls?: string } = {}): HTMLElement {
  const end = new Date(until).getTime();
  const text = h("span.cd-t");
  const el = h(`span.cd${opts.cls ? `.${opts.cls}` : ""}`, { title: fmtDateTime(until) }, text);
  let bar: HTMLElement | null = null;
  if (opts.total) {
    bar = h("span.cd-bar", h("i"));
    el.append(bar);
  }
  let done = false;
  everySecond(el, (n) => {
    const left = end - n;
    text.textContent = fmtClock(left);
    if (bar) (bar.firstChild as HTMLElement).style.width = `${Math.max(0, Math.min(1, left / (opts.total ?? 1))) * 100}%`;
    el.dataset.soon = String(left < 60000);
    if (left <= 0 && !done) {
      done = true;
      el.dataset.over = "1";
      opts.onDone?.();
      return false;
    }
  });
  return el;
}

/** "3 min ago", kept fresh. Hover shows the exact time. */
export function ago(iso: string | null | undefined, tz?: string): HTMLElement {
  const el = h("time.ago", { datetime: iso ?? "", title: iso ? fmtDateTime(iso, tz) : "" });
  if (!iso) {
    el.textContent = "–";
    return el;
  }
  everySecond(el, (n) => {
    el.textContent = fmtRelative(iso, n);
  });
  return el;
}
