// Activities: what she is doing now and has planned, with changes in
// place, a form for a new one, and her days as she lived them.

import { api, qs } from "@shared/api";
import { expand, fill, flash, h, input } from "@shared/dom";
import { fmtDay, fmtTime, t } from "@shared/i18n";
import { type Act, activityCard, activityForm } from "../components/activity";
import { act, btn, card, empty, errorLine, formToggle } from "../components/controls";
import { setServerNow } from "../components/time";
import { icon } from "../icons";
import { can } from "../session";
import { type ViewCtx, type ViewResult, panelTabs, viewHead } from "../view";

interface Entry {
  start: string;
  end: string;
  source: "plan" | "activity";
  kind: string;
  label: string;
  activity?: Act;
}

interface Roll {
  date: string;
  at: string;
  chance: number;
  draw: number;
  plan: boolean;
  capped: boolean;
  done: boolean;
}

interface EventList {
  now: string;
  events: Act[];
  roll: Roll;
  enabled: boolean;
  per_week: number;
  max_per_week: number;
}

/**
 * Today's roll as a bar: the filled part is the chance, the mark is where
 * the day's draw fell once she decided. A mark inside the fill is a yes.
 */
function rollBar(r: Roll, tz: string, enabled: boolean): HTMLElement {
  const pct = Math.round(r.chance * 100);
  const text = !enabled
    ? t("ui-ev-roll-off")
    : !r.done
      ? t("ui-ev-roll-later", { time: fmtTime(r.at, tz) })
      : r.plan
        ? t("ui-ev-roll-yes")
        : r.capped
          ? t("ui-ev-roll-capped")
          : t("ui-ev-roll-no");
  const mark = r.done && enabled ? h(`span.ev-draw${r.plan ? ".hit" : ""}`, { style: { "--s": String(Math.min(1, r.draw)) } }) : null;
  return h(
    `div.ev-roll${enabled ? "" : ".off"}${r.done ? ".done" : ""}`,
    h("div.ev-roll-l", icon(r.done && r.plan ? "check" : r.done ? "x" : "clock"), h("span", text)),
    h(
      "div.ev-dice",
      { title: t("ui-ev-chance", { pct }) },
      h("span.ev-fill", { style: { "--s": String(enabled ? r.chance : 0) } }),
      mark,
      h("span.ev-pct", `${pct}%`),
    ),
  );
}

function isoDay(d: Date): string {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

function shiftDay(day: string, n: number): string {
  const d = new Date(`${day}T12:00:00`);
  d.setDate(d.getDate() + n);
  return isoDay(d);
}

export async function activities(ctx: ViewCtx): Promise<ViewResult> {
  const writable = can("character:write");
  const [profile, placeList, sceneList] = await Promise.all([
    api.get<{ timezone: string }>("/v1/character/profile"),
    api.get<{ name: string; user?: string | null; role?: string | null }[]>("/v1/places").catch(() => []),
    api.get<{ name: string; kind?: string }[]>("/v1/scenes").catch(() => []),
  ]);
  const tz = profile.timezone;
  const placeNames = [
    ...placeList.filter((p) => !p.user).map((p) => (p.role === "home" ? "home" : p.name)),
    ...sceneList.filter((s) => s.kind !== "her_home").map((s) => s.name),
  ].filter((n, i, all) => all.indexOf(n) === i);

  // ---- now and planned ------------------------------------------------------
  const curHost = h("div.acts-cur");
  const planHost = h("div.acts-list");
  const count = h("span.count");
  const cards = new Map<string, HTMLElement>();
  const loadOpen = async (flashId?: string) => {
    const r = await api.get<{ now: string; current: Act | null; activities: Act[] }>("/v1/activities");
    setServerNow(r.now);
    cards.clear();
    const mk = (a: Act) => {
      const c = activityCard(a, tz, { writable, onChanged: () => loadHistory(), onDeleted: () => loadOpen() });
      cards.set(a.id, c);
      return c;
    };
    fill(curHost, r.current ? mk(r.current) : empty(t("ui-act-none-now"), "free"));
    const planned = r.activities.filter((a) => a.status === "planned");
    count.textContent = String(planned.length);
    fill(planHost, planned.length ? planned.map(mk) : empty(t("ui-act-none-planned"), "calendar"));
    const c = flashId ? cards.get(flashId) : undefined;
    if (c) {
      c.scrollIntoView({ block: "nearest", behavior: "smooth" });
      flash(c, "pop");
    }
  };

  const formHost = h("div.acts-form");
  formHost.hidden = true;
  const notesHost = h("div.ac-note");
  let addBtn: HTMLElement | null = null;
  if (writable) {
    const form = activityForm(tz, placeNames, async (a, notes) => {
      formHost.hidden = true;
      fill(notesHost, ...(notes.length ? [icon("info"), h("span", notes.join(" "))] : []));
      if (notes.length) expand(notesHost);
      await loadOpen(a.id);
      loadHistory();
    });
    fill(formHost, form);
    addBtn = formToggle(formHost, form.querySelector("input") as HTMLElement, t("ui-act-new"));
  }

  // ---- her own events ----------------------------------------------------------
  const rollHost = h("div.ev-roll-host");
  const evNote = h("div.ac-note");
  const loadRoll = async () => {
    const r = await api.get<EventList>("/v1/character/events");
    fill(rollHost, rollBar(r.roll, tz, r.enabled));
  };
  const planBtn: HTMLButtonElement | null = writable
    ? btn(t("ui-ev-plan-now"), "spark", (): Promise<boolean> =>
        act(planBtn as HTMLButtonElement, async () => {
          const r = await api.post<{ event: Act | null; dropped: string | null; notes: string[] }>("/v1/character/events", {});
          if (r.event) {
            const [d, at] = [fmtDay(r.event.start), fmtTime(r.event.start, tz)];
            fill(evNote, icon("check"), h("span", [t("ui-ev-planned", { title: r.event.title, day: d, time: at }), ...r.notes].join(" ")));
            await loadOpen(r.event.id);
          } else {
            fill(evNote, icon("alert"), h("span", t("ui-ev-dropped", { why: r.dropped ?? "" })));
            flash(evNote, "shake");
          }
          expand(evNote);
        }, evNote),
      { kind: "primary", title: t("ui-ev-plan-now-hint") })
    : null;

  // ---- history ----------------------------------------------------------------
  const histHost = h("div.acts-hist");
  const date = input({ type: "date" });
  const today = h("button.btn.quiet", { type: "button", title: t("ui-today") }, icon("calendar"), h("span", t("ui-today")));
  let todayIso = "";
  let shownDay = "";
  const loadHistory = async (day?: string) => {
    const want = day ?? (shownDay || undefined);
    histHost.dataset.state = "busy";
    try {
      const r = await api.get<{ date: string; now: string; entries: Entry[] }>(`/v1/activities/history${qs({ date: want })}`);
      if (!want) todayIso = r.date;
      if (!todayIso) todayIso = r.date;
      shownDay = r.date;
      date.value = r.date;
      today.hidden = r.date === todayIso;
      const nowMs = new Date(r.now).getTime();
      const rows = r.entries
        .filter((e) => new Date(e.start).getTime() <= nowMs || e.source === "activity")
        .map((e) => {
          if (e.activity) {
            const a = e.activity;
            return h(
              `div.hist-act.st-${a.status}`,
              h("span.hist-t", fmtTime(e.start, tz)),
              activityCard(a, tz, { writable: false, compact: true }),
            );
          }
          const past = new Date(e.end).getTime() <= nowMs;
          return h(
            `div.hist-row.act-${e.kind}${past ? "" : ".cur"}`,
            h("span.hist-t", fmtTime(e.start, tz)),
            h("span.ag-ic", icon(e.kind)),
            h("span.hist-l", e.label),
            h("span.muted.hist-e", past ? fmtTime(e.end, tz) : t("ui-act-now")),
          );
        });
      fill(histHost, rows.length ? rows : empty(t("ui-act-history-empty"), "calendar"));
    } catch (e) {
      fill(histHost, errorLine(e));
    } finally {
      delete histHost.dataset.state;
    }
  };
  date.addEventListener("change", () => date.value && loadHistory(date.value));
  today.addEventListener("click", () => loadHistory(todayIso));
  const prev = btn(null, "left", () => loadHistory(shiftDay(date.value, -1)), { title: t("ui-prev-day") });
  const next = btn(null, "right", () => loadHistory(shiftDay(date.value, 1)), { title: t("ui-next-day") });

  await Promise.all([loadOpen(), loadRoll().catch((e) => fill(rollHost, errorLine(e))), loadHistory(ctx.params[0] === "day" ? ctx.params[1] : undefined)]);

  ctx.on("activity_changed", async (ev) => {
    await loadOpen(String(ev.id ?? ""));
    loadRoll().catch(() => undefined);
    if (!shownDay || shownDay === todayIso) loadHistory();
  });
  // A running one moves from "planned" to "now" on its own clock.
  ctx.every(30000, () => loadOpen());

  const panels = h(
    "div.panels.acts-grid",
    h(
      "div.panel.stack",
      { "data-id": "now" },
      card(t("ui-act-now-title"), { icon: "play", cls: "acts-now" }, curHost),
      card(t("ui-ev-title"), { icon: "star", cls: "acts-ev", actions: [planBtn] }, rollHost, evNote),
      card(t("ui-act-planned"), { icon: "calendar", cls: "scroll acts-planned", actions: [count, addBtn] }, notesHost, formHost, planHost),
    ),
    h(
      "div.panel",
      { "data-id": "history" },
      card(t("ui-act-history"), { icon: "clock", cls: "scroll fill" }, h("div.day-nav", prev, h("span.lead", icon("calendar"), date), next, today), histHost),
    ),
  );
  const tabs = panelTabs(
    panels,
    [
      { id: "now", label: t("ui-act-now-title"), icon: "play" },
      { id: "history", label: t("ui-act-history"), icon: "clock" },
    ],
    ctx.params[0] === "day" ? "history" : "now",
  );
  return { el: h("div.view.activities", viewHead(t("ui-nav-activities"), "flag"), tabs, panels), update: () => undefined };
}
