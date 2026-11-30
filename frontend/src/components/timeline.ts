// Her day drawn as a bar (proportional) and as an agenda (one row per block).

import { h } from "@shared/dom";
import { fmtHour, fmtTime, t } from "@shared/i18n";
import { icon } from "../icons";
import { meterRow } from "./meters";
import { everySecond, now } from "./time";

export interface Block {
  activity: string;
  availability: number;
  start: string;
  end: string;
  label: string;
}

export interface Plan {
  blocks: Block[];
  date: string;
  timezone: string;
}

function span(plan: Plan): [number, number] {
  const b = plan.blocks;
  if (!b.length) return [0, 1];
  return [new Date(b[0].start).getTime(), new Date(b[b.length - 1].end).getTime()];
}

function hourOf(ms: number, tz: string): number {
  return Number(new Intl.DateTimeFormat("en", { hour: "numeric", hourCycle: "h23", timeZone: tz }).format(ms));
}

/** Proportional bar of the day with hour ticks and a now marker. */
export function timeline(plan: Plan, opts: { compact?: boolean; onPick?: (b: Block) => void } = {}): HTMLElement {
  const [d0, d1] = span(plan);
  const len = Math.max(1, d1 - d0);
  const frac = (iso: string | number) => (new Date(iso).getTime() - d0) / len;
  const track = h("div.tl-track");
  const blocks = plan.blocks.map((b) => {
    const s = frac(b.start);
    const d = frac(b.end) - s;
    const el = h(
      `div.tl-b.act-${b.activity}`,
      {
        style: { "--s": String(s), "--d": String(d), "--av": String(b.availability) },
        title: `${fmtTime(b.start, plan.timezone)}–${fmtTime(b.end, plan.timezone)}  ${b.label}  · ${t("ui-availability")} ${Math.round(b.availability * 100)}%`,
        tabindex: opts.onPick ? "0" : undefined,
      },
      icon(b.activity),
      opts.compact ? null : h("span.tl-l", b.label),
    );
    if (opts.onPick) el.addEventListener("click", () => opts.onPick?.(b));
    track.append(el);
    return { el, s: new Date(b.start).getTime(), e: new Date(b.end).getTime() };
  });
  const ticks = h("div.tl-ticks");
  for (let ms = d0; ms <= d1; ms += 3600000) {
    const hr = hourOf(ms, plan.timezone);
    if (hr % 3 === 0) ticks.append(h(`span${hr % 6 ? ".odd" : ""}`, { style: { "--s": String(frac(ms)) } }, fmtHour(ms, plan.timezone)));
  }
  const marker = h("div.tl-now", h("span", ""));
  const el = h(`div.tl${opts.compact ? ".compact" : ""}`, h("div.tl-area", track, marker), ticks);
  everySecond(el, (n) => {
    const f = (n - d0) / len;
    const inside = f >= 0 && f <= 1;
    marker.hidden = !inside;
    if (inside) {
      marker.style.setProperty("--s", String(f));
      (marker.firstChild as HTMLElement).textContent = fmtTime(n, plan.timezone);
    }
    for (const b of blocks) b.el.classList.toggle("cur", n >= b.s && n < b.e);
  });
  return el;
}

/** One row per block: time, icon, label, availability. The current one is marked. */
export function agenda(plan: Plan): HTMLElement {
  const rows = plan.blocks.map((b) => {
    const el = h(
      `div.ag-row.act-${b.activity}`,
      { style: { "--av": String(b.availability) } },
      h("span.ag-time", fmtTime(b.start, plan.timezone)),
      h("span.ag-ic", icon(b.activity)),
      h("span.ag-l", h("b", t(`ui-activity-${b.activity}`)), h("span", b.label)),
      meterRow("", b.availability, "ag-av"),
    );
    return { el, s: new Date(b.start).getTime(), e: new Date(b.end).getTime() };
  });
  const el = h("div.agenda", ...rows.map((r) => r.el));
  everySecond(el, (n) => {
    for (const r of rows) {
      r.el.classList.toggle("cur", n >= r.s && n < r.e);
      r.el.classList.toggle("past", n >= r.e);
    }
  });
  return el;
}

/** Block running at `at` (defaults to now). */
export function blockAt(plan: Plan, at = now()): Block | undefined {
  return plan.blocks.find((b) => at >= new Date(b.start).getTime() && at < new Date(b.end).getTime());
}
