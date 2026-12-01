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
  /** Part of one of her activities, which takes the plan's place here. */
  planned?: { id: string; title: string; step: number | null; travel: boolean; scene?: string; away: boolean; event?: boolean } | null;
  /** Part of a block of her week; blocks with neither were filled in. */
  fixed?: { id: string; title: string; travel?: boolean } | null;
}

/** Where a block comes from, as a class: her week, filled in, or an activity. */
function srcClass(b: Block): string {
  return b.planned ? ".pl" : b.fixed ? ".fx" : ".gen";
}

/** Swatches for the three kinds of blocks. */
export function planLegend(): HTMLElement {
  return h(
    "div.wk-legend",
    h("span.wk-sw.fx", h("i"), t("ui-week-legend-fixed")),
    h("span.wk-sw.gen", h("i"), t("ui-week-legend-generated")),
    h("span.wk-sw.pl", h("i"), t("ui-week-legend-activity")),
  );
}

/** Runs of blocks that belong to the same activity: id, title, start, end. */
function activityRuns(plan: Plan): { id: string; title: string; start: string; end: string; event: boolean }[] {
  const out: { id: string; title: string; start: string; end: string; event: boolean }[] = [];
  for (const b of plan.blocks) {
    const p = b.planned;
    if (!p) continue;
    const last = out[out.length - 1];
    if (last && last.id === p.id && last.end === b.start) last.end = b.end;
    else out.push({ id: p.id, title: p.title, start: b.start, end: b.end, event: !!p.event });
  }
  return out;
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
export function timeline(plan: Plan, opts: { compact?: boolean; onPick?: (b: Block) => void; actHref?: string } = {}): HTMLElement {
  const [d0, d1] = span(plan);
  const len = Math.max(1, d1 - d0);
  const frac = (iso: string | number) => (new Date(iso).getTime() - d0) / len;
  const track = h("div.tl-track");
  const blocks = plan.blocks.map((b) => {
    const s = frac(b.start);
    const d = frac(b.end) - s;
    const el = h(
      `div.tl-b.act-${b.activity}${srcClass(b)}`,
      {
        style: { "--s": String(s), "--d": String(d), "--av": String(b.availability) },
        title: `${fmtTime(b.start, plan.timezone)}–${fmtTime(b.end, plan.timezone)}  ${b.label}${b.fixed ? ` (${b.fixed.title})` : ""}  · ${t("ui-availability")} ${Math.round(b.availability * 100)}%`,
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
  // her activities as brackets over the blocks they replace
  const runs = activityRuns(plan);
  const lane = runs.length
    ? h(
        "div.tl-acts",
        ...runs.map((r) =>
          h(
            `${opts.actHref ? "a" : "span"}.tl-act${r.event ? ".ev" : ""}`,
            {
              href: opts.actHref,
              style: { "--s": String(frac(r.start)), "--d": String(frac(r.end) - frac(r.start)) },
              title: `${fmtTime(r.start, plan.timezone)}–${fmtTime(r.end, plan.timezone)}  ${r.title}${r.event ? ` · ${t("ui-ev-one")}` : ""}`,
            },
            icon(r.event ? "star" : "flag"),
            h("span", r.title),
          ),
        ),
      )
    : null;
  const el = h(`div.tl${opts.compact ? ".compact" : ""}${lane ? ".has-acts" : ""}`, lane, h("div.tl-area", track, marker), ticks);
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

/**
 * One row per block: time, icon, label, availability. The current one is
 * marked. Blocks of an activity sit under a heading row with its title.
 */
export function agenda(plan: Plan, opts: { actHref?: string; onPick?: (b: Block) => void } = {}): HTMLElement {
  const runs = activityRuns(plan);
  const items: HTMLElement[] = [];
  const rows = plan.blocks.map((b) => {
    const run = b.planned ? runs.find((r) => r.id === b.planned?.id && r.start === b.start) : undefined;
    if (run)
      items.push(
        h(
          `${opts.actHref ? "a" : "div"}.ag-act${run.event ? ".ev" : ""}`,
          { href: opts.actHref, title: run.event ? t("ui-ev-one") : undefined },
          icon(run.event ? "star" : "flag"),
          h("b", run.title),
          h("span.muted", `${fmtTime(run.start, plan.timezone)}–${fmtTime(run.end, plan.timezone)}`),
        ),
      );
    const el = h(
      `div.ag-row.act-${b.activity}${srcClass(b)}${opts.onPick && !b.planned ? ".pick" : ""}`,
      { style: { "--av": String(b.availability) }, tabindex: opts.onPick && !b.planned ? "0" : undefined },
      h("span.ag-time", fmtTime(b.start, plan.timezone)),
      h("span.ag-ic", icon(b.activity)),
      h("span.ag-l", h("b", b.fixed && !b.fixed.travel ? b.fixed.title : t(`ui-activity-${b.activity}`)), h("span", b.label)),
      meterRow("", b.availability, "ag-av"),
    );
    if (opts.onPick && !b.planned) {
      el.addEventListener("click", () => opts.onPick?.(b));
      el.addEventListener("keydown", (e) => (e as KeyboardEvent).key === "Enter" && opts.onPick?.(b));
    }
    items.push(el);
    return { el, s: new Date(b.start).getTime(), e: new Date(b.end).getTime() };
  });
  const el = h("div.agenda", ...items);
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
