// Her week: the blocks the owner sets, drawn over a week of plans next
// to a list of the blocks, presets to start from and a form for one block
// with a small preview of where it lands.

import { api } from "@shared/api";
import { type Child, debounce, expand, fill, flash, h, input, reducedMotion, wide } from "@shared/dom";
import { fmtDay, fmtShortDate, fmtTime, has, t } from "@shared/i18n";
import { act, badge, btn, chip, confirmButton, empty, errorLine, segmented, toggle } from "../components/controls";
import { bar } from "../components/meters";
import { everySecond } from "../components/time";
import { planLegend } from "../components/timeline";
import { undoable } from "../components/undo";
import { icon } from "../icons";

export interface WeekBlock {
  id: string;
  title: string;
  kind: string;
  shape: "fixed" | "classes" | "flexible";
  days: string[];
  every_weeks: number;
  week_of: string | null;
  nth: number;
  from: string | null;
  until: string | null;
  date: string | null;
  skip_dates: string[];
  start: string;
  end: string;
  commute_before: number;
  commute_after: number;
  place: string | null;
  commute_from_place: boolean;
  phone: number;
  window: "short" | "normal" | "long";
  break_label: string;
  prompt: string;
  scene: string | null;
  jitter_minutes: number;
  skip_chance: number;
  on_holidays: boolean;
  enabled: boolean;
  of: string | null;
}

interface Source {
  kind: "fixed" | "activity" | "generated";
  id?: string;
  from?: string;
}

interface PBlock {
  start: string;
  end: string;
  activity: string;
  label: string;
  availability: number;
  planned?: { id: string; title: string; event?: boolean } | null;
  fixed?: { id: string; title: string; travel?: boolean } | null;
  source: Source;
}

interface BlockOn {
  id: string;
  start: string;
  end: string;
  skipped: boolean;
  holiday: boolean;
  lost_to: string[];
}

interface Preview {
  from: string;
  today: string;
  timezone: string;
  custom: boolean;
  blocks: WeekBlock[];
  days: { date: string; blocks: PBlock[]; week: BlockOn[] }[];
}

interface WeekState {
  blocks: WeekBlock[];
  custom: boolean;
  locked: string | null;
}

interface Saved extends WeekState {
  locked_ignored: string[];
  added: string[];
  notes: string[];
}

interface Preset {
  id: string;
  name: string;
  blocks: WeekBlock[];
}

const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const KINDS = ["work", "study", "exercise", "social", "hobby", "free", "chores", "errand", "outing", "meal", "sleep"];

// ---- dates and times -----------------------------------------------------------

function addDays(day: string, n: number): string {
  const d = new Date(`${day}T12:00:00Z`);
  d.setUTCDate(d.getUTCDate() + n);
  return d.toISOString().slice(0, 10);
}

function weekdayOf(day: string): string {
  return WEEKDAYS[(new Date(`${day}T12:00:00Z`).getUTCDay() + 6) % 7];
}

function mondayOf(day: string): string {
  return addDays(day, -WEEKDAYS.indexOf(weekdayOf(day)));
}

/** A date for labels, read the same in every time zone. */
function noon(day: string): string {
  return `${day}T12:00:00Z`;
}

function ms(iso: string): number {
  return new Date(iso).getTime();
}

/** "HH:MM" of an instant in `tz`, for time inputs. */
function hhmm(iso: string, tz: string): string {
  return new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: tz }).format(new Date(iso));
}

function minutesOf(hm: string): number {
  const [a, b] = hm.split(":").map(Number);
  return (a || 0) * 60 + (b || 0);
}

function crosses(b: WeekBlock): boolean {
  return minutesOf(b.end) <= minutesOf(b.start);
}

function dayName(d: string): string {
  return has(`ui-opt-${d}`) ? t(`ui-opt-${d}`) : d;
}

/** Days, times and the repeat rule in one short line. */
export function ruleText(b: WeekBlock): string {
  const parts: string[] = [];
  if (b.date) parts.push(t("ui-week-one-day-of", { date: fmtShortDate(noon(b.date)) }));
  else parts.push(WEEKDAYS.filter((d) => b.days.includes(d)).map(dayName).join(" "));
  parts.push(`${b.start}–${b.end}`);
  if (!b.date) {
    if (b.every_weeks > 1) parts.push(t("ui-week-every-weeks", { n: b.every_weeks }));
    if (b.nth) parts.push(t(b.nth < 0 ? "ui-week-nth-last" : `ui-week-nth-${b.nth}`));
    if (b.from || b.until) parts.push(t("ui-week-range", { from: b.from ? fmtShortDate(noon(b.from)) : "…", until: b.until ? fmtShortDate(noon(b.until)) : "…" }));
  }
  return parts.filter(Boolean).join(" · ");
}

function blank(): WeekBlock {
  return {
    id: "",
    title: "",
    kind: "work",
    shape: "fixed",
    days: ["Mon", "Tue", "Wed", "Thu", "Fri"],
    every_weeks: 1,
    week_of: null,
    nth: 0,
    from: null,
    until: null,
    date: null,
    skip_dates: [],
    start: "09:00",
    end: "17:00",
    commute_before: 0,
    commute_after: 0,
    place: null,
    commute_from_place: false,
    phone: 0.3,
    window: "normal",
    break_label: "",
    prompt: "",
    scene: null,
    jitter_minutes: 0,
    skip_chance: 0,
    on_holidays: false,
    enabled: true,
    of: null,
  };
}

function copy<T>(v: T): T {
  return JSON.parse(JSON.stringify(v));
}

// ---- the week grid ---------------------------------------------------------------

interface GridOpts {
  mini?: boolean;
  /** Block id that stands out; the rest is dimmed. */
  focus?: string;
  selected?: string | null;
  /** Day shown on portrait screens. */
  day?: string;
  onBlock?: (id: string) => void;
  onGenerated?: (b: PBlock, date: string) => void;
  onActivity?: (b: PBlock, date: string) => void;
}

interface Run {
  key: string;
  src: Source;
  start: string;
  end: string;
  title: string;
  kind: string;
  first: PBlock;
}

/** Stretches in a row that come from the same block or activity. */
function runsOf(blocks: PBlock[], titles: Map<string, WeekBlock>): Run[] {
  const out: Run[] = [];
  for (const b of blocks) {
    if (b.source.kind === "generated") continue;
    const key = `${b.source.kind}:${b.source.id}`;
    const last = out[out.length - 1];
    if (last && last.key === key && last.end === b.start) {
      last.end = b.end;
      continue;
    }
    const wb = b.source.id ? titles.get(b.source.id) : undefined;
    out.push({
      key,
      src: b.source,
      start: b.start,
      end: b.end,
      title: b.planned?.title ?? wb?.title ?? b.fixed?.title ?? b.label,
      kind: b.source.kind === "fixed" ? (wb?.kind ?? b.activity) : b.activity,
      first: b,
    });
  }
  return out;
}

export function weekGrid(p: Preview, o: GridOpts = {}): HTMLElement {
  const tz = p.timezone;
  const byId = new Map(p.blocks.map((b) => [b.id, b]));
  const reports = p.days.flatMap((d) => d.week.map((r) => ({ ...r, date: d.date })));
  const nowMarks: { el: HTMLElement; d0: number; d1: number }[] = [];
  const days = p.days.map((d) => {
    const d0 = ms(d.blocks[0]?.start ?? noon(d.date));
    const d1 = ms(d.blocks[d.blocks.length - 1]?.end ?? noon(d.date));
    const len = Math.max(1, d1 - d0);
    const pos = (s: number, e: number) => {
      const a = Math.max(0, (s - d0) / len);
      const b = Math.min(1, (e - d0) / len);
      return { "--t": String(a), "--h": String(Math.max(0, b - a)) };
    };
    const col = h("div.wk-col");
    for (const b of d.blocks) {
      const src = b.source.kind;
      const cls = src === "fixed" ? "fx" : src === "activity" ? "pl" : "gen";
      const dim = o.focus && !(src === "fixed" && b.source.id === o.focus);
      const cell = h(`div.wk-b.act-${b.activity}.${cls}${dim ? ".dim" : ""}`, {
        style: { ...pos(ms(b.start), ms(b.end)), "--av": String(b.availability) },
        title: `${fmtTime(b.start, tz)}–${fmtTime(b.end, tz)}  ${b.label}`,
      });
      if (!o.mini && src === "generated" && o.onGenerated) {
        cell.classList.add("pick");
        cell.addEventListener("click", () => o.onGenerated?.(b, d.date));
      }
      col.append(cell);
    }
    for (const r of runsOf(d.blocks, byId)) {
      const isFixed = r.src.kind === "fixed";
      if (o.mini && !(isFixed && r.src.id === o.focus)) continue;
      const sel = isFixed && r.src.id === o.selected;
      const el = h(
        `${o.mini ? "div" : "button"}.wk-run.act-${r.kind}.${isFixed ? "fx" : "pl"}${sel ? ".picked" : ""}`,
        {
          type: o.mini ? undefined : "button",
          style: pos(ms(r.start), ms(r.end)),
          title: `${fmtTime(r.start, tz)}–${fmtTime(r.end, tz)}  ${r.title}`,
          "data-id": isFixed ? r.src.id : undefined,
        },
        o.mini ? null : h("span.wk-rl", icon(isFixed ? r.kind : r.first.planned?.event ? "star" : "flag"), h("span", r.title)),
      );
      if (!o.mini) {
        el.addEventListener("click", () => {
          if (isFixed && r.src.id) o.onBlock?.(r.src.id);
          else o.onActivity?.(r.first, d.date);
        });
      }
      col.append(el);
    }
    // where blocks were skipped, off for a holiday, or gave way
    for (const r of reports) {
      if (o.focus && r.id !== o.focus) continue;
      if (!(r.skipped || r.holiday || r.lost_to.length)) continue;
      const s = Math.max(ms(r.start), d0);
      const e = Math.min(ms(r.end), d1);
      if (e <= s) continue;
      const kind = r.skipped ? "skip" : r.holiday ? "hol" : "lost";
      const title = byId.get(r.id)?.title ?? r.id;
      const why = r.skipped
        ? t("ui-week-skipped")
        : r.holiday
          ? t("ui-week-holiday")
          : t("ui-week-lost", { other: r.lost_to.map((x) => byId.get(x)?.title ?? x).join(", ") });
      const g = h(
        `${o.mini ? "div" : "button"}.wk-ghost.${kind}${r.id === o.selected ? ".picked" : ""}`,
        { type: o.mini ? undefined : "button", style: pos(s, e), title: `${title}: ${why}` },
        o.mini ? null : h("span.wk-gl", icon(kind === "skip" ? "skip" : kind === "hol" ? "star" : "alert"), h("span", title)),
      );
      if (!o.mini) g.addEventListener("click", () => o.onBlock?.(r.id));
      col.append(g);
    }
    const isToday = d.date === p.today;
    if (isToday) {
      const mark = h("div.wk-now");
      col.append(mark);
      nowMarks.push({ el: mark, d0, d1 });
    }
    return h(
      `div.wk-day${isToday ? ".today" : ""}${o.day === d.date ? ".picked" : ""}`,
      { "data-date": d.date },
      h("div.wk-dh", h("b", dayName(weekdayOf(d.date))), h("span", o.mini ? "" : fmtShortDate(noon(d.date)))),
      col,
    );
  });
  const hours = o.mini
    ? null
    : h(
        "div.wk-hours",
        h("div.wk-dh"),
        h(
          "div.wk-hcol",
          ...[0, 3, 6, 9, 12, 15, 18, 21].map((hr) => h("span", { style: { "--t": String(hr / 24) } }, `${String(hr).padStart(2, "0")}`)),
        ),
      );
  const grid = h(`div.wk-grid${o.mini ? ".mini" : ""}`, hours, ...days);
  if (nowMarks.length) {
    everySecond(grid, (n) => {
      for (const m of nowMarks) {
        const f = (n - m.d0) / Math.max(1, m.d1 - m.d0);
        m.el.hidden = f < 0 || f > 1;
        m.el.style.setProperty("--t", String(f));
      }
    });
  }
  return grid;
}

// ---- the editor ------------------------------------------------------------------

export interface WeekEditor {
  el: HTMLElement;
  /** `[]` the list, `[id]` one block, `["new"]` the presets, `["at", date, HH:MM]` a stretch of that day. */
  show(params: string[]): void;
  reload(): Promise<void>;
}

type Side =
  | { kind: "list" }
  | { kind: "presets" }
  | { kind: "form"; draft: WeekBlock; isNew: boolean; oneDayOf?: string }
  | { kind: "gen"; block: PBlock; date: string }
  | { kind: "act"; block: PBlock; date: string };

export async function weekEditor(opts: {
  writable: boolean;
  /** After a save, so the rest of the view can follow. */
  onSaved: () => void;
  /** Keeps the hash in step with what is open. */
  onPath: (params: string[]) => void;
}): Promise<WeekEditor> {
  const [state0, presets, places, scenes] = await Promise.all([
    api.get<WeekState>("/v1/character/week"),
    api.get<{ presets: Preset[] }>("/v1/character/presets").then((r) => r.presets).catch(() => [] as Preset[]),
    api.get<{ id: string; name: string; user?: string | null; role?: string | null }[]>("/v1/places").catch(() => []),
    api.get<{ id: string; name: string }[]>("/v1/scenes").catch(() => []),
  ]);
  let state = state0;
  let preview: Preview | null = null;
  let weekFrom = "";
  let day = "";
  let side: Side = { kind: "list" };
  let notes: string[] = [];
  let flashIds: string[] = [];
  const herPlaces = places.filter((p) => !p.user);
  const editable = () => opts.writable && !state.locked;

  // ---- grid card ------------------------------------------------------------
  const gridHost = h("div.wk-gridhost");
  const pills = h("div.wk-pills");
  const date = input({ type: "date" });
  const thisWeek = h("button.btn.quiet", { type: "button", title: t("ui-week-this-week") }, icon("calendar"), h("span", t("ui-week-this-week")));
  const loadWeek = async (from?: string) => {
    gridHost.dataset.state = "busy";
    try {
      const want = from ? mondayOf(from) : undefined;
      let p = await api.get<Preview>(`/v1/character/week/preview?days=7${want ? `&date=${want}` : ""}`);
      // without a date the engine starts today; the grid starts on Monday
      if (!want && p.from !== mondayOf(p.today)) p = await api.get<Preview>(`/v1/character/week/preview?days=7&date=${mondayOf(p.today)}`);
      preview = p;
      weekFrom = preview.from;
      if (!day || day < weekFrom || day > addDays(weekFrom, 6)) {
        day = preview.today >= weekFrom && preview.today <= addDays(weekFrom, 6) ? preview.today : weekFrom;
      }
      date.value = weekFrom;
      thisWeek.hidden = weekFrom === mondayOf(preview.today);
      paintGrid();
    } catch (e) {
      fill(gridHost, errorLine(e));
    } finally {
      delete gridHost.dataset.state;
    }
  };
  const selectedId = () => (side.kind === "form" && !side.isNew ? side.draft.id : null);
  const paintGrid = () => {
    if (!preview) return;
    const p = preview;
    fill(
      gridHost,
      weekGrid(p, {
        selected: selectedId(),
        day,
        onBlock: (id) => openBlock(id),
        onGenerated: (b, d) => setSide({ kind: "gen", block: b, date: d }),
        onActivity: (b, d) => setSide({ kind: "act", block: b, date: d }),
      }),
    );
    fill(
      pills,
      ...p.days.map((d) => {
        const b = h(
          `button.wk-pill${d.date === day ? ".picked" : ""}${d.date === p.today ? ".today" : ""}`,
          { type: "button", "aria-pressed": String(d.date === day) },
          h("b", dayName(weekdayOf(d.date))),
          h("span", new Date(noon(d.date)).getUTCDate()),
        );
        b.addEventListener("click", () => {
          day = d.date;
          paintGrid();
        });
        return b;
      }),
    );
    for (const id of flashIds) {
      for (const el of gridHost.querySelectorAll<HTMLElement>(`.wk-run[data-id="${CSS.escape(id)}"]`)) flash(el, "pop");
    }
    flashIds = [];
  };
  date.addEventListener("change", () => date.value && loadWeek(date.value));
  thisWeek.addEventListener("click", () => loadWeek(preview?.today));
  const prev = btn(null, "left", () => loadWeek(addDays(weekFrom, -7)), { title: t("ui-week-prev") });
  const next = btn(null, "right", () => loadWeek(addDays(weekFrom, 7)), { title: t("ui-week-next") });
  const gridCard = h(
    "section.card.wk-card",
    h("header.card-h", icon("calendar"), h("h2", t("ui-week-title")), h("div.card-actions", planLegend())),
    h("div.day-nav", prev, h("span.lead", icon("calendar"), date), next, thisWeek),
    pills,
    gridHost,
  );

  // ---- side card ------------------------------------------------------------
  const sideBody = h("div.wk-side-body");
  const sideHead = h("header.card-h");
  const sideCard = h("section.card.wk-side.scroll", sideHead, sideBody);

  const setSide = (s: Side, push = true) => {
    side = s;
    paintSide();
    paintGrid();
    if (push) {
      if (s.kind === "form" && !s.isNew) opts.onPath([s.draft.id]);
      else if (s.kind === "presets" || (s.kind === "form" && s.isNew)) opts.onPath(["new"]);
      else opts.onPath([]);
    }
    sideCard.scrollTop = 0;
    // portrait: the card sits under the grid
    if (s.kind !== "list" && !wide()) sideCard.scrollIntoView({ block: "start", behavior: reducedMotion() ? "auto" : "smooth" });
  };

  const openBlock = (id: string) => {
    const b = state.blocks.find((x) => x.id === id);
    if (b) setSide({ kind: "form", draft: copy(b), isNew: false });
  };

  const applySaved = async (r: Saved, focus: string[]) => {
    state = { blocks: r.blocks, custom: r.custom, locked: r.locked };
    notes = [...r.notes, ...(r.locked_ignored.length ? [t("ui-from-env")] : [])];
    flashIds = focus;
    side = { kind: "list" };
    opts.onPath([]);
    paintSide();
    await loadWeek(weekFrom);
    opts.onSaved();
  };

  const headFor = (title: string, ic: string, back: boolean, ...actions: Child[]) => {
    fill(
      sideHead,
      back ? btn(null, "left", () => setSide({ kind: "list" }), { kind: "quiet", title: t("ui-back") }) : icon(ic),
      h("h2", title),
      h("div.card-actions", state.locked ? badge(t("ui-from-env"), "warn", "lock", state.locked) : null, ...actions),
    );
  };

  const listRow = (b: WeekBlock, child: boolean): HTMLElement => {
    const row = h(
      `div.wk-row${b.enabled ? "" : ".off"}${child ? ".child" : ""}`,
      { tabindex: "0", role: "button", "data-id": b.id },
      h(`span.wk-ic.act-${b.kind}`, icon(b.date ? "calendar" : b.kind)),
      h("div.wk-rmain", h("b", b.title), h("span.muted", ruleText(b))),
    );
    const open = () => openBlock(b.id);
    row.addEventListener("click", open);
    row.addEventListener("keydown", (e) => (e as KeyboardEvent).key === "Enter" && open());
    if (editable()) {
      const sw = toggle(b.enabled, async (on) => {
        const r = await api.put<Saved>(`/v1/character/week/blocks/${encodeURIComponent(b.id)}`, { ...b, enabled: on });
        await applySaved(r, [b.id]);
      }, { label: t("ui-week-enabled") });
      sw.addEventListener("click", (e) => e.stopPropagation());
      const del = btn(null, "trash", (e) => {
        e.stopPropagation();
        removeRow(row, b.id);
      }, { kind: "quiet", title: t("ui-remove") });
      row.append(sw, del);
    }
    return row;
  };

  const removeRow = (row: HTMLElement, id: string) => {
    undoable(row, {
      label: t("ui-week-removed"),
      commit: async (o) => {
        const r = await api.del<Saved>(`/v1/character/week/blocks/${encodeURIComponent(id)}`, o);
        state = { blocks: r.blocks, custom: r.custom, locked: r.locked };
      },
      onCommitted: async () => {
        await loadWeek(weekFrom);
        paintSide();
        opts.onSaved();
      },
    });
  };

  const paintList = () => {
    const add = editable()
      ? btn(null, "plus", () => setSide({ kind: "presets" }), { kind: "primary", title: t("ui-week-add"), attrs: { class: "fab" } })
      : null;
    headFor(t("ui-week-blocks"), "loop", false, h("span.count", String(state.blocks.length)), add);
    const roots = state.blocks.filter((b) => !b.of || !state.blocks.some((o) => o.id === b.of));
    const rows: HTMLElement[] = [];
    for (const b of roots) {
      rows.push(listRow(b, false));
      for (const c of state.blocks.filter((x) => x.of === b.id)) rows.push(listRow(c, true));
    }
    const noteEl = notes.length ? h("div.ac-note", icon("info"), h("span", notes.join(" "))) : null;
    const occ = state.custom ? null : h("div.wk-occ", icon("info"), h("span", t("ui-week-from-occupation")));
    const reset =
      state.custom && editable()
        ? h(
            "div.row-end",
            confirmButton(t("ui-week-reset"), "undo", async () => {
              const r = await api.del<Saved>("/v1/character/week");
              await applySaved({ ...r, added: [], notes: [], locked_ignored: r.locked_ignored ?? [] }, []);
            }),
          )
        : null;
    fill(sideBody, occ, noteEl, rows.length ? h("div.wk-list", ...rows) : empty(t("ui-week-none"), "loop"), reset);
    notes = [];
    for (const id of flashIds) {
      const r = sideBody.querySelector<HTMLElement>(`.wk-row[data-id="${CSS.escape(id)}"]`);
      if (r) flash(r, "restored");
    }
  };

  const paintPresets = () => {
    headFor(t("ui-week-start-from"), "plus", true);
    const today = preview?.today ?? weekFrom;
    const tiles = presets.map((p) => {
      const first = p.blocks[0];
      const name = has(`engine-preset-${p.id.replace(/_/g, "-")}`) ? t(`engine-preset-${p.id.replace(/_/g, "-")}`) : p.name;
      const tile = h(
        "button.wk-preset",
        { type: "button" },
        h(`span.wk-ic.act-${first.kind}`, icon(first.kind)),
        h("b", name),
        h("span.muted", p.blocks.length > 1 ? t("ui-week-adds-blocks", { n: p.blocks.length }) : ruleText(first)),
      );
      tile.addEventListener("click", () => {
        if (p.blocks.length === 1) {
          const draft = copy(first);
          draft.id = "";
          return setSide({ kind: "form", draft, isNew: true });
        }
        act(tile, async () => {
          const r = await api.post<Saved>("/v1/character/week/blocks", { preset: p.id });
          await applySaved(r, r.added);
        }, sideBody);
      });
      return tile;
    });
    const emptyTile = h("button.wk-preset.blank", { type: "button" }, h("span.wk-ic", icon("plus")), h("b", t("ui-week-empty-block")), h("span.muted", " "));
    emptyTile.addEventListener("click", () => {
      const draft = blank();
      draft.days = [weekdayOf(day || today)];
      setSide({ kind: "form", draft, isNew: true });
    });
    fill(sideBody, h("div.wk-presets", ...tiles, emptyTile));
  };

  const paintGenerated = (b: PBlock, d: string) => {
    const tz = preview?.timezone ?? "UTC";
    headFor(t("ui-week-gen-title"), "spark", true);
    const from = b.source.from ?? "free";
    const make = editable()
      ? btn(t("ui-week-make-fixed"), "pin", () => {
          const draft = blank();
          draft.title = b.label;
          draft.kind = KINDS.includes(b.activity) ? b.activity : "free";
          draft.days = [weekdayOf(d)];
          draft.start = hhmm(b.start, tz);
          draft.end = hhmm(b.end, tz);
          draft.phone = Math.round(b.availability * 100) / 100;
          setSide({ kind: "form", draft, isNew: true });
        }, { kind: "primary" })
      : null;
    fill(
      sideBody,
      h(
        `div.wk-gen.act-${b.activity}`,
        h("span.wk-ic", icon(b.activity)),
        h("div.wk-rmain", h("b", b.label), h("span.muted", `${fmtDay(noon(d))} · ${fmtTime(b.start, tz)}–${fmtTime(b.end, tz)}`)),
      ),
      h("div.wk-why", icon("info"), h("span", t(`ui-week-gen-${from}`))),
      h("div.wk-av", icon("message"), bar(b.availability, { label: `${Math.round(b.availability * 100)}%` })),
      h("div.row-end", make),
    );
  };

  const paintActivity = (b: PBlock, d: string) => {
    const tz = preview?.timezone ?? "UTC";
    const ev = !!b.planned?.event;
    headFor(t(ev ? "ui-ev-one" : "ui-week-activity-title"), ev ? "star" : "flag", true);
    fill(
      sideBody,
      h(
        "div.wk-gen.act-social",
        h("span.wk-ic", icon(ev ? "star" : "flag")),
        h("div.wk-rmain", h("b", b.planned?.title ?? b.label), h("span.muted", `${fmtDay(noon(d))} · ${fmtTime(b.start, tz)}`)),
      ),
      h("div.row-end", h("a.btn.primary", { href: `#activities/day/${d}` }, icon("flag"), h("span", t("ui-week-open-activity")), icon("right"))),
    );
  };

  const paintSide = () => {
    sideCard.dataset.side = side.kind;
    if (side.kind === "list") paintList();
    else if (side.kind === "presets") paintPresets();
    else if (side.kind === "gen") paintGenerated(side.block, side.date);
    else if (side.kind === "act") paintActivity(side.block, side.date);
    else paintForm(side.draft, side.isNew, side.oneDayOf);
  };

  // ---- the block form ---------------------------------------------------------
  const paintForm = (draft: WeekBlock, isNew: boolean, oneDayOf?: string) => {
    const ro = !editable();
    const saved = isNew ? null : state.blocks.find((b) => b.id === draft.id);
    const previewHost = h("div.wk-mini");
    const changed = () => {
      kindIc.className = `wk-ic big act-${draft.kind}`;
      fill(kindIc, icon(draft.date ? "calendar" : draft.kind));
      kindLabel.textContent = t(`ui-activity-${draft.kind}`);
      paintTime();
      paintRepeat();
      breakRow.hidden = draft.shape !== "fixed";
      fromTrip.hidden = !draft.place;
      phoneVal.textContent = `${Math.round(draft.phone * 100)}%`;
      skipVal.textContent = `${Math.round(draft.skip_chance * 100)}%`;
      saveBtn.disabled = ro || (saved !== undefined && saved !== null && JSON.stringify(saved) === JSON.stringify(draft));
      schedulePreview();
    };

    // title, kind, on/off
    const title = input({ type: "text", value: draft.title, placeholder: t("ui-week-title-ph"), maxlength: "80", class: "af-title", disabled: ro });
    title.addEventListener("input", () => {
      draft.title = title.value;
      changed();
    });
    const kindIc = h(`span.wk-ic.big.act-${draft.kind}`, icon(draft.kind));
    const kindLabel = h("span.af-kind-l");
    const kinds = segmented(KINDS.map((k) => ({ value: k, icon: k, title: t(`ui-activity-${k}`) })), draft.kind, (k) => {
      draft.kind = k;
      changed();
    }, { cls: "af-kinds", disabled: ro });
    const enabled = toggle(draft.enabled, async (on) => {
      draft.enabled = on;
      changed();
    }, { label: t("ui-week-enabled"), disabled: ro });

    // repeat
    const repeatHost = h("div.wk-repeat");
    let mode: "weekly" | "weeks" | "monthly" | "once" = draft.date ? "once" : draft.nth ? "monthly" : draft.every_weeks > 1 ? "weeks" : "weekly";
    const modeSeg = segmented(
      [
        { value: "weekly", icon: "loop", label: t("ui-week-r-weekly") },
        { value: "weeks", icon: "refresh", label: t("ui-week-r-weeks") },
        { value: "monthly", icon: "calendar", label: t("ui-week-r-monthly") },
        { value: "once", icon: "pin", label: t("ui-week-r-once") },
      ] as { value: typeof mode; icon: string; label: string }[],
      mode,
      (m) => {
        mode = m;
        draft.every_weeks = m === "weeks" ? Math.max(2, draft.every_weeks) : 1;
        draft.week_of = m === "weeks" ? (draft.week_of ?? weekFrom) : null;
        draft.nth = m === "monthly" ? draft.nth || 1 : 0;
        draft.date = m === "once" ? (draft.date ?? day ?? weekFrom) : null;
        if (m === "once" && draft.date) draft.days = [weekdayOf(draft.date)];
        changed();
      },
      { cls: "wk-modes", disabled: ro || Boolean(oneDayOf) },
    );
    const paintRepeat = () => {
      const pickDays =
        mode === "once"
          ? null
          : h(
              "div.wk-days",
              ...WEEKDAYS.map((d) => {
                const on = draft.days.includes(d);
                const b = h("button.chip.pickable", { type: "button", "aria-pressed": String(on), disabled: ro }, h("span", dayName(d)));
                b.addEventListener("click", () => {
                  draft.days = on ? draft.days.filter((x) => x !== d) : WEEKDAYS.filter((x) => x === d || draft.days.includes(x));
                  changed();
                });
                return b;
              }),
            );
      let extra: HTMLElement | null = null;
      if (mode === "weeks") {
        const n = input({ type: "number", min: "2", max: "12", value: String(draft.every_weeks), class: "ac-num", disabled: ro });
        n.addEventListener("change", () => {
          draft.every_weeks = Math.min(12, Math.max(2, Number(n.value) || 2));
          changed();
        });
        const anchor = input({ type: "date", value: draft.week_of ?? weekFrom, disabled: ro });
        anchor.addEventListener("change", () => {
          draft.week_of = anchor.value || null;
          changed();
        });
        extra = h("div.af-row", h("span.muted", t("ui-week-every")), n, h("span.muted", t("ui-week-weeks")), anchor);
      } else if (mode === "monthly") {
        const sel = h("select", { disabled: ro }, ...[1, 2, 3, 4, 5, -1].map((v) => h("option", { value: String(v), selected: draft.nth === v }, t(v < 0 ? "ui-week-nth-last" : `ui-week-nth-${v}`)))) as HTMLSelectElement;
        sel.addEventListener("change", () => {
          draft.nth = Number(sel.value);
          changed();
        });
        extra = h("div.af-row", icon("calendar"), sel);
      } else if (mode === "once") {
        const d = input({ type: "date", value: draft.date ?? "", disabled: ro });
        d.addEventListener("change", () => {
          if (!d.value) return flash(d, "shake");
          draft.date = d.value;
          draft.days = [weekdayOf(d.value)];
          changed();
        });
        extra = h("div.af-row", h("span.lead", icon("calendar"), d));
      }
      // a date range for repeating blocks
      let range: HTMLElement | null = null;
      if (mode !== "once") {
        const f = input({ type: "date", value: draft.from ?? "", disabled: ro });
        const u = input({ type: "date", value: draft.until ?? "", disabled: ro });
        const upd = () => {
          draft.from = f.value || null;
          draft.until = u.value || null;
          changed();
        };
        f.addEventListener("change", upd);
        u.addEventListener("change", upd);
        const clear = btn(null, "x", () => {
          draft.from = draft.until = null;
          changed();
        }, { kind: "quiet", title: t("ui-clear"), attrs: { disabled: ro } });
        clear.hidden = !draft.from && !draft.until;
        range = h("div.af-row.wk-range", h("span.muted", t("ui-week-between")), f, icon("right"), u, clear);
      }
      fill(repeatHost, pickDays, extra, range);
    };

    // time
    const start = input({ type: "time", value: draft.start, disabled: ro });
    const end = input({ type: "time", value: draft.end, disabled: ro });
    const nextDay = badge(t("ui-week-next-day"), "info", "moon");
    const cells = Array.from({ length: 24 }, (_, i) => h("i", { title: `${i}:00`, "data-h": String(i) }));
    const strip = h("span.hours", ...cells);
    const paintTime = () => {
      const a = Math.floor(minutesOf(draft.start) / 60);
      const b = Math.ceil(minutesOf(draft.end) / 60);
      cells.forEach((c, i) => c.classList.toggle("on", a < b ? i >= a && i < b : i >= a || i < b));
      strip.className = `hours act-${draft.kind}`;
      nextDay.hidden = !crosses(draft);
    };
    start.addEventListener("change", () => {
      if (!start.value) return flash(start, "shake");
      draft.start = start.value;
      changed();
    });
    end.addEventListener("change", () => {
      if (!end.value) return flash(end, "shake");
      draft.end = end.value;
      changed();
    });

    // shape
    const shape = segmented(
      [
        { value: "fixed", icon: "part", label: t("ui-week-shape-fixed") },
        { value: "classes", icon: "study", label: t("ui-week-shape-classes") },
        { value: "flexible", icon: "sliders", label: t("ui-week-shape-flexible") },
      ] as { value: WeekBlock["shape"]; icon: string; label: string }[],
      draft.shape,
      (v) => {
        draft.shape = v;
        changed();
      },
      { disabled: ro },
    );
    const breakIn = input({ type: "text", value: draft.break_label, placeholder: t("ui-week-break-ph"), maxlength: "80", disabled: ro });
    breakIn.addEventListener("input", () => {
      draft.break_label = breakIn.value;
      changed();
    });
    const breakRow = h("div.af-row", icon("meal"), h("span.muted", t("ui-week-break")), breakIn);

    // commute and place
    const num = (v: number, max: number, set: (n: number) => void) => {
      const n = input({ type: "number", min: "0", max: String(max), value: String(v), class: "ac-num", disabled: ro });
      n.addEventListener("change", () => {
        set(Math.min(max, Math.max(0, Math.round(Number(n.value) || 0))));
        changed();
      });
      return n;
    };
    const before = num(draft.commute_before, 240, (n) => (draft.commute_before = n));
    const after = num(draft.commute_after, 240, (n) => (draft.commute_after = n));
    const placeSel = h(
      "select",
      { disabled: ro },
      h("option", { value: "" }, t("ui-week-no-place")),
      ...herPlaces.map((p) => h("option", { value: p.id, selected: draft.place === p.id }, p.name)),
    ) as HTMLSelectElement;
    placeSel.addEventListener("change", () => {
      draft.place = placeSel.value || null;
      if (!draft.place) draft.commute_from_place = false;
      changed();
    });
    const fromTripSw = toggle(draft.commute_from_place, async (on) => {
      draft.commute_from_place = on;
      before.disabled = after.disabled = ro || on;
      changed();
    }, { label: t("ui-week-from-trip"), disabled: ro });
    before.disabled = after.disabled = ro || draft.commute_from_place;
    const fromTrip = h("label.wk-inline", icon("route"), h("span", t("ui-week-from-trip")), fromTripSw);

    // phone and windows
    const phone = input({ type: "range", min: "0", max: "1", step: "0.05", value: String(draft.phone), disabled: ro });
    const phoneVal = h("span.wk-val");
    phone.addEventListener("input", () => {
      draft.phone = Number(phone.value);
      changed();
    });
    const windowSeg = segmented(
      (["short", "normal", "long"] as const).map((w) => ({ value: w, label: t(`ui-week-window-${w}`) })),
      draft.window,
      (w) => {
        draft.window = w;
        changed();
      },
      { disabled: ro },
    );

    // prompt and scene
    const prompt = h("textarea.wk-prompt", { rows: "3", maxlength: "1000", placeholder: t("ui-week-prompt-ph"), disabled: ro }) as HTMLTextAreaElement;
    prompt.value = draft.prompt;
    prompt.addEventListener("input", () => {
      draft.prompt = prompt.value;
      changed();
    });
    const sceneSel = h(
      "select",
      { disabled: ro },
      h("option", { value: "" }, t("ui-week-scene-auto")),
      ...scenes.map((s) => h("option", { value: s.id, selected: draft.scene === s.id }, s.name)),
    ) as HTMLSelectElement;
    if (draft.scene && !scenes.some((s) => s.id === draft.scene)) sceneSel.append(h("option", { value: draft.scene, selected: true }, draft.scene));
    sceneSel.addEventListener("change", () => {
      draft.scene = sceneSel.value || null;
      changed();
    });

    // a little randomness
    const jitter = num(draft.jitter_minutes, 60, (n) => (draft.jitter_minutes = n));
    const skip = input({ type: "range", min: "0", max: "0.5", step: "0.01", value: String(draft.skip_chance), disabled: ro });
    const skipVal = h("span.wk-val");
    skip.addEventListener("input", () => {
      draft.skip_chance = Number(skip.value);
      changed();
    });
    const holidays = toggle(draft.on_holidays, async (on) => {
      draft.on_holidays = on;
      changed();
    }, { label: t("ui-week-holidays"), disabled: ro });

    // days it does not happen
    const skipHost = h("span.chips");
    const paintSkips = () => {
      const add = input({ type: "date", disabled: ro, class: "chip-in" });
      add.addEventListener("change", () => {
        if (add.value && !draft.skip_dates.includes(add.value)) {
          draft.skip_dates = [...draft.skip_dates, add.value].sort();
          paintSkips();
          changed();
        }
      });
      fill(
        skipHost,
        ...draft.skip_dates.map((d) =>
          chip(fmtShortDate(noon(d)), {
            icon: "skip",
            onRemove: ro
              ? undefined
              : () => {
                  draft.skip_dates = draft.skip_dates.filter((x) => x !== d);
                  paintSkips();
                  changed();
                },
          }),
        ),
        add,
      );
    };
    paintSkips();

    // where it lands, as the form is filled in
    let previewSeq = 0;
    const schedulePreview = debounce(async () => {
      const seq = ++previewSeq;
      const blocks = state.blocks.map((b) => (!isNew && b.id === draft.id ? draft : b));
      let index = blocks.findIndex((b) => b === draft);
      if (isNew) {
        blocks.push(draft);
        index = blocks.length - 1;
      }
      if (oneDayOf) {
        const i = blocks.findIndex((b) => b.id === oneDayOf);
        if (i >= 0 && draft.date) blocks[i] = { ...blocks[i], skip_dates: [...new Set([...blocks[i].skip_dates, draft.date])] };
      }
      const from = draft.date && (draft.date < weekFrom || draft.date > addDays(weekFrom, 6)) ? mondayOf(draft.date) : weekFrom;
      previewHost.dataset.state = "busy";
      try {
        const p = await api.post<Preview>("/v1/character/week/preview", { blocks, date: from, days: 7 });
        if (seq !== previewSeq) return;
        const focus = p.blocks[index]?.id;
        fill(previewHost, h("div.wk-mini-h", icon("eye"), h("span", t("ui-week-lands")), h("span.muted", `${fmtShortDate(noon(p.from))} – ${fmtShortDate(noon(addDays(p.from, 6)))}`)), weekGrid(p, { mini: true, focus }));
      } catch (e) {
        if (seq !== previewSeq) return;
        fill(previewHost, errorLine(e));
      } finally {
        if (seq === previewSeq) delete previewHost.dataset.state;
      }
    }, 250);

    // actions
    const errHost = h("div.wk-err");
    const saveBtn = btn(isNew ? t("ui-week-add-it") : oneDayOf ? t("ui-week-one-day-save") : t("ui-week-save"), isNew ? "plus" : "save", () => {
      if (!draft.title.trim()) {
        flash(title, "shake");
        title.focus();
        return;
      }
      act(saveBtn, async () => {
        let r: Saved;
        if (oneDayOf && draft.date) {
          const blocks = state.blocks.map((b) => (b.id === oneDayOf ? { ...b, skip_dates: [...new Set([...b.skip_dates, draft.date as string])].sort() } : b));
          r = await api.put<Saved>("/v1/character/week", { blocks: [...blocks, draft] });
          await applySaved(r, [r.blocks[r.blocks.length - 1]?.id ?? ""]);
        } else if (isNew) {
          r = await api.post<Saved>("/v1/character/week/blocks", { block: draft });
          await applySaved(r, r.added);
        } else {
          r = await api.put<Saved>(`/v1/character/week/blocks/${encodeURIComponent(draft.id)}`, draft);
          await applySaved(r, [draft.id]);
        }
      }, errHost);
    }, { kind: "primary" });

    const extraActions: Child[] = [];
    if (!isNew && !ro && !draft.date) {
      const when = input({ type: "date", value: draft.days.includes(weekdayOf(day)) ? day : weekFrom });
      const go = btn(null, "right", () => {
        if (!when.value) return flash(when, "shake");
        const one = copy(draft);
        one.id = "";
        one.date = when.value;
        one.days = [weekdayOf(when.value)];
        one.every_weeks = 1;
        one.week_of = null;
        one.nth = 0;
        one.from = one.until = null;
        one.skip_dates = [];
        one.of = draft.id;
        setSide({ kind: "form", draft: one, isNew: true, oneDayOf: draft.id });
      }, { kind: "quiet", title: t("ui-week-one-day") });
      extraActions.push(h("span.wk-oneday", icon("calendar"), h("span", t("ui-week-one-day")), when, go));
    }
    if (!isNew && !ro) {
      extraActions.push(
        btn(t("ui-remove"), "trash", () => {
          const id = draft.id;
          setSide({ kind: "list" });
          const row = sideBody.querySelector<HTMLElement>(`.wk-row[data-id="${CSS.escape(id)}"]`);
          if (row) removeRow(row, id);
        }, { kind: "quiet" }),
      );
    }

    const heading = isNew ? t("ui-week-add") : draft.title || t("ui-week-blocks");
    headFor(heading, "loop", true, enabled);
    const ofBlock = draft.of ? state.blocks.find((b) => b.id === draft.of) : undefined;
    fill(
      sideBody,
      h(
        "div.wkf",
        h("div.af-row", kindIc, title),
        ofBlock ? h("div.wk-occ", icon("calendar"), h("span", t("ui-week-of", { title: ofBlock.title }))) : null,
        h("div.af-row", kinds, kindLabel),
        h("div.wk-sec", h("span.wk-sl", icon("loop"), t("ui-week-repeat")), modeSeg, repeatHost),
        h("div.wk-sec", h("span.wk-sl", icon("clock"), t("ui-week-time")), h("div.af-row", h("span.lead", icon("clock"), start), icon("right"), h("span.lead", icon("clock"), end), nextDay), strip),
        h("div.wk-sec", h("span.wk-sl", icon("part"), t("ui-week-shape")), shape, breakRow),
        h(
          "div.wk-sec",
          h("span.wk-sl", icon("commute"), t("ui-week-commute")),
          h("div.af-row", h("span.lead", icon("pin"), placeSel), fromTrip),
          h("div.af-row", icon("right"), before, h("span.muted", `${t("ui-act-minutes")} ${t("ui-week-there")}`), icon("left"), after, h("span.muted", `${t("ui-act-minutes")} ${t("ui-week-back")}`)),
        ),
        h(
          "div.wk-sec",
          h("span.wk-sl", icon("message"), t("ui-week-phone")),
          h("div.af-row", phone, phoneVal),
          h("div.af-row", icon("hourglass"), h("span.muted", t("ui-week-windows")), windowSeg),
        ),
        h("div.wk-sec", h("span.wk-sl", icon("chat"), t("ui-week-prompt")), prompt),
        h("div.wk-sec", h("span.wk-sl", icon("novel"), t("ui-week-scene")), h("span.lead", icon("novel"), sceneSel)),
        h(
          "div.wk-sec",
          h("span.wk-sl", icon("sliders"), t("ui-week-jitter")),
          h("div.af-row", h("span.muted", "±"), jitter, h("span.muted", t("ui-act-minutes")), icon("skip"), h("span.muted", t("ui-week-skips")), skip, skipVal),
          h("label.wk-inline", icon("star"), h("span", t("ui-week-holidays")), holidays),
          mode === "once" ? null : h("div.af-row", icon("skip"), h("span.muted", t("ui-week-not-on")), skipHost),
        ),
        previewHost,
        h("div.row-end.wk-actions", ...extraActions, h("span.grow"), errHost, saveBtn),
      ),
    );
    changed();
    if (isNew) {
      expand(sideBody.firstElementChild as HTMLElement);
      title.focus();
    }
  };

  const el = h("div.wk", gridCard, sideCard);
  await loadWeek();
  paintSide();

  const show = (params: string[]) => {
    const [a, b, c] = params;
    if (!a) {
      if (side.kind !== "list") setSide({ kind: "list" }, false);
    } else if (a === "new") {
      if (side.kind !== "presets" && !(side.kind === "form" && side.isNew)) setSide({ kind: "presets" }, false);
    } else if (a === "at" && b && preview) {
      // a stretch of a day picked elsewhere: open what made it
      const go = async () => {
        if (b < weekFrom || b > addDays(weekFrom, 6)) await loadWeek(b);
        day = b;
        const d = preview?.days.find((x) => x.date === b);
        const tz = preview?.timezone ?? "UTC";
        const blk = d?.blocks.find((x) => hhmm(x.start, tz) <= (c ?? "") && (c ?? "") < hhmm(x.end, tz)) ?? d?.blocks.find((x) => hhmm(x.start, tz) === c);
        if (!blk) return paintGrid();
        if (blk.source.kind === "fixed" && blk.source.id) openBlock(blk.source.id);
        else if (blk.source.kind === "activity") setSide({ kind: "act", block: blk, date: b });
        else setSide({ kind: "gen", block: blk, date: b });
      };
      go();
    } else if (!(side.kind === "form" && side.draft.id === a)) {
      if (state.blocks.some((x) => x.id === a)) openBlock(a);
    }
  };

  return {
    el,
    show,
    reload: async () => {
      state = await api.get<WeekState>("/v1/character/week");
      if (side.kind === "list") paintSide();
      await loadWeek(weekFrom);
    },
  };
}

/** Shown in the profile: how many blocks, and the way to the editor. */
export function weekSummary(w: WeekState, open: () => void): HTMLElement {
  const b = btn(t("ui-week-edit"), "loop", open, { kind: "primary" });
  return h(
    "div.wk-summary",
    h("div.wk-sum-l", ...w.blocks.slice(0, 6).map((x) => h(`span.wk-ic.act-${x.kind}`, { title: `${x.title}: ${ruleText(x)}` }, icon(x.kind)))),
    h("span.muted", w.custom ? t("ui-week-count", { n: w.blocks.length }) : t("ui-week-from-occupation")),
    b,
  );
}
