// One of her activities: its parts as a bar that fills as time passes, the
// card with its changes, and the form to plan a new one.

import { api } from "@shared/api";
import { type Child, collapse, expand, fill, flash, h, input } from "@shared/dom";
import { fmtDay, fmtTime, t } from "@shared/i18n";
import { closePopup } from "@shared/popup";
import { icon } from "../icons";
import { act, badge, btn, chip, confirmButton, errorLine, segmented } from "./controls";
import { openPopover } from "./popover";
import { countdown, everySecond, now } from "./time";

export interface ActPart {
  start: string;
  end: string;
  label: string;
  kind: string;
  step: number | null;
  travel: string | null;
  availability: number;
}

export interface ActStep {
  title: string;
  kind: string;
  start: string;
  end: string;
  travel?: string | null;
}

export type GuestStatus = "pending" | "invited" | "yes" | "no" | "maybe" | "no_answer" | "unsent";

export interface Guest {
  contact_id: string;
  user_id?: string | null;
  name: string;
  status: GuestStatus;
  invited_at?: string | null;
  platform?: string | null;
  answered_at?: string | null;
}

/** What one of her own events has on top of its activity. */
export interface EventInfo {
  kind: string;
  note: string;
  origin: "roll" | "owner";
  outcome?: string | null;
  guests: Guest[];
}

export interface Act {
  id: string;
  title: string;
  kind: string;
  start: string;
  end: string;
  status: "planned" | "running" | "done" | "cancelled";
  steps: ActStep[];
  place?: { id?: string; name: string; scene?: string; home: boolean } | null;
  with: { user_id?: string | null; contact_id?: string; name: string }[];
  decided_by: { by: "her" | "caught" | "admin" | "event"; user_id?: string; chat_id?: string; platform?: string };
  moved_from?: string | null;
  ended_early: boolean;
  summary: string;
  parts: ActPart[];
  current_part: number | null;
  event?: EventInfo | null;
}

/** An answer to an invite: its icon and badge colour. */
export const GUEST: Record<GuestStatus, { icon: string; kind: string }> = {
  pending: { icon: "hourglass", kind: "muted" },
  invited: { icon: "send", kind: "info" },
  yes: { icon: "check", kind: "ok" },
  no: { icon: "x", kind: "bad" },
  maybe: { icon: "dot", kind: "warn" },
  no_answer: { icon: "offline", kind: "muted" },
  unsent: { icon: "offline", kind: "muted" },
};

/** Who she invited, one chip each with their answer. */
export function guestChips(a: Act, onPick?: (g: Guest, el: HTMLElement) => void): HTMLElement | null {
  const list = a.event?.guests ?? [];
  if (!list.length) return null;
  return h(
    "div.ev-guests",
    ...list.map((g) => {
      const look = GUEST[g.status] ?? GUEST.pending;
      const el = h(
        `${onPick ? "button" : "span"}.ev-guest.${look.kind}`,
        {
          type: onPick ? "button" : undefined,
          title: `${g.name}: ${t(`ui-ev-guest-${g.status.replace("_", "-")}`)}${g.platform ? ` · ${g.platform}` : ""}`,
          "data-contact": g.contact_id,
        },
        icon(g.user_id ? "user" : "heart"),
        h("span", g.name),
        h("span.ev-ans", icon(look.icon), h("span", t(`ui-ev-guest-${g.status.replace("_", "-")}`))),
      );
      if (onPick) el.addEventListener("click", () => onPick(g, el));
      return el;
    }),
  );
}

/** Kinds she can pick, with the usual minutes (same as her tool). */
export const KINDS: [string, number][] = [
  ["meal", 60],
  ["social", 120],
  ["outing", 120],
  ["exercise", 45],
  ["hobby", 90],
  ["errand", 40],
  ["chores", 30],
  ["free", 60],
  ["work", 120],
  ["study", 90],
];

const MODE_ICON: Record<string, string> = { walk: "walk", bike: "bike", motorbike: "motorbike", car: "car", transit: "transit", taxi: "taxi" };
const BY_ICON: Record<string, string> = { her: "heart", caught: "spark", admin: "user", event: "star" };
const ms = (iso: string) => new Date(iso).getTime();

function partIcon(p: ActPart): string {
  if (p.travel) return MODE_ICON[p.travel] ?? "route";
  return p.step === null ? "free" : p.kind;
}

/** When she is there: after the trip there, before the trip back. */
export function stayOf(a: Act): [string, string] {
  const first = a.steps[0];
  const last = a.steps[a.steps.length - 1];
  const from = first?.travel ? first.end : a.start;
  const to = last?.travel && a.steps.length > 1 ? last.start : a.end;
  return [from, to];
}

/**
 * The parts side by side, as long as they last. The part running now is
 * outlined, the time gone is filled and a marker shows now.
 */
export function partsBar(a: Act, tz: string, opts: { onPick?: (p: ActPart, el: HTMLElement) => void; labels?: boolean } = {}): HTMLElement {
  const a0 = ms(a.start);
  const len = Math.max(1, ms(a.end) - a0);
  const frac = (iso: string) => (ms(iso) - a0) / len;
  const segs = a.parts.map((p) => {
    const el = h(
      `div.ap-seg.act-${p.step === null ? "free" : p.kind}${p.step === null ? ".gap" : ""}${p.travel ? ".trip" : ""}`,
      {
        style: { "--s": String(frac(p.start)), "--d": String(frac(p.end) - frac(p.start)) },
        title: `${fmtTime(p.start, tz)}–${fmtTime(p.end, tz)}  ${p.label}`,
        tabindex: opts.onPick && p.step !== null ? "0" : undefined,
      },
      icon(partIcon(p)),
      opts.labels ? h("span.ap-l", p.label) : null,
    );
    if (opts.onPick && p.step !== null) {
      el.addEventListener("click", () => opts.onPick?.(p, el));
      el.addEventListener("keydown", (e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          opts.onPick?.(p, el);
        }
      });
    }
    return { el, s: ms(p.start), e: ms(p.end) };
  });
  const done = h("div.ap-done");
  const marker = h("div.ap-now");
  const el = h(`div.ap-bar${a.status === "cancelled" ? ".off" : ""}`, h("div.ap-track", ...segs.map((s) => s.el), done), marker);
  everySecond(el, (n) => {
    const f = Math.max(0, Math.min(1, (n - a0) / len));
    done.style.width = `${f * 100}%`;
    marker.hidden = a.status === "cancelled" || f <= 0 || f >= 1;
    marker.style.setProperty("--s", String(f));
    for (const s of segs) {
      s.el.classList.toggle("cur", n >= s.s && n < s.e && a.status !== "cancelled");
      s.el.classList.toggle("past", n >= s.e);
    }
  });
  return el;
}

/** The line under the bar: the part now and what is left, or when it starts. */
function liveLine(a: Act, tz: string): HTMLElement {
  const el = h("div.ap-live");
  let shown = "";
  everySecond(el, (n) => {
    const p = a.parts.find((x) => n >= ms(x.start) && n < ms(x.end));
    const key = a.status === "cancelled" ? "x" : n < ms(a.start) ? "before" : p ? `${a.parts.indexOf(p)}` : "over";
    if (key === shown) return;
    shown = key;
    if (key === "x") return fill(el, badge(t("ui-act-status-cancelled"), "muted", "x"));
    if (key === "over") return fill(el, badge(a.ended_early ? t("ui-act-stopped-at", { time: fmtTime(a.end, tz) }) : t("ui-act-done-at", { time: fmtTime(a.end, tz) }), "ok", "check"));
    if (key === "before") {
      const [stay] = stayOf(a);
      const leave = a.steps[0]?.travel ? h("span.muted", icon(MODE_ICON[a.steps[0].travel] ?? "route"), t("ui-act-leaves-at", { time: fmtTime(a.start, tz) })) : null;
      return fill(el, h("span.ap-cur", icon("clock"), h("b", t("ui-act-starts-in")), countdown(a.start)), leave, h("span.grow"), h("span.muted", t("ui-act-there-at", { time: fmtTime(stay, tz) })));
    }
    const nextPart = a.parts[a.parts.indexOf(p!) + 1];
    fill(
      el,
      h("span.ap-cur", icon(partIcon(p!)), h("b", p!.label), countdown(p!.end, { total: ms(p!.end) - ms(p!.start) })),
      nextPart ? h("span.ap-next.muted", icon("right"), nextPart.label) : null,
      h("span.grow"),
      ms(p!.end) >= ms(a.end) ? null : h("span.ap-left", { title: t("ui-act-ends-at", { time: fmtTime(a.end, tz) }) }, icon("flag"), countdown(a.end)),
    );
  });
  return el;
}

/** Small popover over a part: a new length, or skip it. */
function partPopover(a: Act, p: ActPart, anchor: HTMLElement, onChanged: (a: Act, note: string) => void) {
  const mins = Math.round((ms(p.end) - ms(p.start)) / 60000);
  const field = input({ type: "number", min: "1", max: "720", value: String(mins), class: "ac-num" });
  const host = h("div.ap-pop");
  const save = btn(t("ui-save"), "check", () =>
    act(save, async () => {
      const r = await api.patch<{ activity: Act; notes: string[] }>(`/v1/activities/${a.id}`, { step: p.step, minutes: Number(field.value) });
      closePopup();
      onChanged(r.activity, r.notes.join(" "));
    }, host),
  { kind: "primary" });
  const skip = btn(t("ui-act-skip"), "skip", () =>
    act(skip, async () => {
      const r = await api.patch<{ activity: Act; notes: string[] }>(`/v1/activities/${a.id}`, { step: p.step, cancel: true });
      closePopup();
      onChanged(r.activity, r.notes.join(" "));
    }, host),
  { kind: "danger" });
  fill(host, h("div.ap-pop-h", icon(partIcon(p)), h("b", p.label)), h("label.ap-mins", icon("hourglass"), field, h("span.muted", t("ui-act-minutes"))), h("div.row-end", skip, save));
  openPopover(anchor, host, { cls: "ap-popover" });
  field.focus();
  field.select();
}

/** Small popover over a guest: set their answer by hand. */
function guestPopover(a: Act, g: Guest, anchor: HTMLElement, onChanged: (a: Act, note: string) => void) {
  const host = h("div.ap-pop");
  const choices: GuestStatus[] = ["yes", "maybe", "no"];
  const seg: HTMLElement = segmented(
    choices.map((c) => ({ value: c, icon: GUEST[c].icon, label: t(`ui-ev-guest-${c}`) })),
    g.status,
    (v): Promise<boolean> =>
      act(seg, async () => {
        const r = await api.patch<{ event: Act; notes: string[] }>(`/v1/character/events/${a.id}`, { answers: [{ contact_id: g.contact_id, status: v }] });
        closePopup();
        onChanged(r.event, "");
      }, host),
  );
  fill(host, h("div.ap-pop-h", icon(g.user_id ? "user" : "heart"), h("b", g.name)), h("div.muted", t("ui-ev-set-answer")), seg);
  openPopover(anchor, host, { cls: "ap-popover" });
}

/** Local `YYYY-MM-DDTHH:MM` of `iso` in `tz`, for a datetime-local field. */
function localInput(iso: string, tz: string): string {
  const parts = new Intl.DateTimeFormat("en-CA", { timeZone: tz, year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).formatToParts(new Date(iso));
  const g = (k: string) => parts.find((x) => x.type === k)?.value ?? "00";
  return `${g("year")}-${g("month")}-${g("day")}T${g("hour")}:${g("minute")}`;
}

/** Epoch ms of a datetime-local value read in `tz`. */
function fromLocalInput(v: string, tz: string): number {
  const guess = new Date(`${v}:00Z`).getTime();
  const shown = new Date(`${localInput(new Date(guess).toISOString(), tz)}:00Z`).getTime();
  return guess - (shown - guess);
}

/** What the engine reads from a datetime-local value: its own clock text. */
function whenText(v: string): string {
  return v.replace("T", " ");
}

/**
 * One activity: what, when, where and with whom, its parts, and the
 * changes that still make sense (move, length, call off or stop).
 */
export function activityCard(
  a0: Act,
  tz: string,
  opts: { writable: boolean; compact?: boolean; onChanged?: (a: Act) => void; onDeleted?: (a: Act) => void } = { writable: false },
): HTMLElement {
  const root = h("article.ac");
  const note = h("div.ac-note");
  let a = a0;
  const changed = (next: Act, text: string) => {
    a = next;
    paint();
    flash(root, "pop");
    if (text) {
      fill(note, icon("check"), h("span", text));
      expand(note);
    }
    opts.onChanged?.(next);
  };
  const paint = () => {
    root.className = `ac act-${a.kind} st-${a.status}${opts.compact ? " compact" : ""}`;
    root.dataset.id = a.id;
    const [stay, stayEnd] = stayOf(a);
    const open = opts.writable && (a.status === "planned" || a.status === "running");
    const meta: Child[] = [
      h("span.ac-when", icon("clock"), `${fmtDay(a.start)} ${fmtTime(a.start, tz)}–${fmtTime(a.end, tz)}`),
      a.place ? chip(a.place.name, { icon: a.place.home ? "chores" : "pin", title: a.place.scene ? t("ui-act-scene", { scene: a.place.scene }) : undefined }) : null,
      // An event lists its guests with their answers below instead.
      ...(a.event ? [] : a.with).map((w) =>
        w.user_id ? h("a.chip.ac-with", { href: `#users/${w.user_id}` }, icon("user"), h("span", w.name)) : chip(w.name, { icon: "heart" }),
      ),
      a.event
        ? h("span.ac-by.ev-kind", { title: t("ui-act-by-event") }, icon("star"), h("span", t(`ui-ev-kind-${a.event.kind}`)))
        : h("span.ac-by", { title: t(`ui-act-by-${a.decided_by.by}`) }, icon(BY_ICON[a.decided_by.by] ?? "user"), a.decided_by.platform ? h("span", a.decided_by.platform) : null),
      a.moved_from ? h("span.ac-moved.muted", { title: t("ui-act-moved-from") }, icon("undo"), h("s", fmtTime(a.moved_from, tz))) : null,
    ];
    const actions: Child[] = [];
    const ev = a.event;
    if (open && a.status === "planned") {
      const when = input({ type: "datetime-local", value: localInput(stay, tz), class: "ac-at", title: t("ui-act-move") });
      when.addEventListener("change", () => {
        if (!when.value) return;
        root.dataset.state = "busy";
        api
          .patch<{ activity: Act; notes: string[] }>(`/v1/activities/${a.id}`, { at: whenText(when.value) })
          .then((r) => changed(r.activity, r.notes.join(" ")))
          .catch((e) => {
            when.value = localInput(stay, tz);
            flash(when, "shake");
            fill(note, errorLine(e));
          })
          .finally(() => delete root.dataset.state);
      });
      actions.push(h("label.ac-field", icon("calendar"), when));
    }
    if (open) {
      const mins = Math.round((ms(stayEnd) - ms(stay)) / 60000);
      const len = input({ type: "number", min: "1", max: "720", value: String(mins), class: "ac-num", title: t("ui-act-length") });
      len.addEventListener("change", () => {
        root.dataset.state = "busy";
        api
          .patch<{ activity: Act; notes: string[] }>(`/v1/activities/${a.id}`, { minutes: Number(len.value) })
          .then((r) => changed(r.activity, r.notes.join(" ")))
          .catch((e) => {
            len.value = String(mins);
            flash(len, "shake");
            fill(note, errorLine(e));
          })
          .finally(() => delete root.dataset.state);
      });
      actions.push(h("label.ac-field", icon("hourglass"), len, h("span.muted", t("ui-act-minutes"))));
      actions.push(
        h("span.grow"),
        confirmButton(a.status === "running" ? t("ui-act-stop") : t("ui-act-cancel"), a.status === "running" ? "stop" : "x", async () => {
          const r = await api.del<{ activity: Act; notes: string[] }>(`/v1/activities/${a.id}`);
          changed(r.activity, r.notes.join(" "));
        }),
      );
    }
    if (ev && opts.writable) {
      if (!open) actions.push(h("span.grow"));
      actions.push(
        confirmButton(t("ui-ev-delete"), "trash", async () => {
          await api.del(`/v1/character/events/${a.id}`);
          await collapse(root);
          root.remove();
          opts.onDeleted?.(a);
        }),
      );
    }
    const pick = ev && opts.writable && a.status === "planned" ? (g: Guest, el: HTMLElement) => guestPopover(a, g, el, changed) : undefined;
    const evRows: Child[] = ev
      ? [
          ev.note ? h("div.ev-note", icon("info"), h("span", ev.note)) : null,
          guestChips(a, pick),
          ev.outcome ? h("blockquote.ev-outcome", { title: t("ui-ev-outcome") }, icon("heart"), h("span", ev.outcome)) : null,
        ]
      : [];
    fill(
      root,
      h(
        "header.ac-h",
        h("span.act-ic", icon(a.kind)),
        h("div.ac-title", h("b", a.summary), h("div.ac-meta", ...meta)),
        badge(t(`ui-act-status-${a.status}`), a.status === "running" ? "accent" : a.status === "planned" ? "info" : "muted"),
      ),
      partsBar(a, tz, { labels: !opts.compact, onPick: open ? (p, el) => partPopover(a, p, el, changed) : undefined }),
      liveLine(a, tz),
      ...evRows,
      opts.compact || !actions.length ? null : h("div.ac-actions", ...actions),
      note,
    );
  };
  paint();
  return root;
}

/**
 * The form for a new activity. While it is filled in, a preview bar shows
 * the parts it will have; the engine adds the trips for a known place.
 */
export function activityForm(tz: string, placeNames: string[], onCreated: (a: Act, notes: string[]) => void): HTMLElement {
  const title = input({ type: "text", placeholder: t("ui-act-title-ph"), maxlength: "80", class: "af-title" });
  let kind = "meal";
  const minutes = input({ type: "number", min: "1", max: "720", value: "60", class: "ac-num" });
  let minutesTouched = false;
  minutes.addEventListener("input", () => (minutesTouched = true));
  const kinds = segmented(
    KINDS.map(([k]) => ({ value: k, icon: k, title: t(`ui-activity-${k}`) })),
    kind,
    (k) => {
      kind = k;
      if (!minutesTouched) minutes.value = String(KINDS.find(([x]) => x === k)?.[1] ?? 60);
      kindLabel.textContent = t(`ui-activity-${k}`);
      preview();
    },
    { cls: "af-kinds" },
  );
  const kindLabel = h("span.af-kind-l", t("ui-activity-meal"));
  let later = false;
  const at = input({ type: "datetime-local", value: localInput(new Date(now() + 3600000).toISOString(), tz) });
  at.hidden = true;
  const whenSeg = segmented(
    [
      { value: false, icon: "play", label: t("ui-act-now") },
      { value: true, icon: "calendar", label: t("ui-act-later") },
    ],
    false,
    (v) => {
      later = v;
      at.hidden = !v;
      preview();
    },
  );
  const listId = `af-places-${Math.random().toString(36).slice(2)}`;
  const place = input({ type: "text", placeholder: t("ui-act-place-ph"), list: listId });
  const datalist = h("datalist", { id: listId }, ...placeNames.map((n) => h("option", { value: n })));
  const steps = h("div.af-steps");
  const addStep = (title = "", mins = 15) => {
    const st = input({ type: "text", value: title, placeholder: t("ui-act-step-ph") });
    const sm = input({ type: "number", min: "1", max: "720", value: String(mins), class: "ac-num" });
    const rowEl = h("div.af-step", icon("dot"), st, sm, h("span.muted", t("ui-act-minutes")));
    rowEl.append(btn(null, "x", () => (rowEl.remove(), preview()), { kind: "quiet", title: t("ui-remove") }));
    st.addEventListener("input", preview);
    sm.addEventListener("input", preview);
    steps.append(rowEl);
    expand(rowEl);
    st.focus();
  };
  const stepList = () =>
    [...steps.querySelectorAll(".af-step")]
      .map((r) => {
        const [st, sm] = r.querySelectorAll("input");
        return { title: (st as HTMLInputElement).value.trim(), minutes: Math.max(1, Number((sm as HTMLInputElement).value) || 1) };
      })
      .filter((s) => s.title);
  const previewHost = h("div.af-preview");
  const preview = () => {
    const start = later && at.value ? fromLocalInput(at.value, tz) : now();
    const stay = Math.max(1, Number(minutes.value) || 1);
    const list = stepList();
    const parts: ActPart[] = [];
    let s = start;
    for (const st of list.length ? list : [{ title: title.value.trim() || t(`ui-activity-${kind}`), minutes: stay }]) {
      parts.push({ start: new Date(s).toISOString(), end: new Date(s + st.minutes * 60000).toISOString(), label: st.title, kind, step: parts.length, travel: null, availability: 0 });
      s += st.minutes * 60000;
    }
    const end = Math.max(s, start + stay * 60000);
    if (end > s) parts.push({ start: new Date(s).toISOString(), end: new Date(end).toISOString(), label: t("ui-act-free"), kind: "free", step: null, travel: null, availability: 0 });
    const fake: Act = {
      id: "",
      title: title.value,
      kind,
      start: new Date(start).toISOString(),
      end: new Date(end).toISOString(),
      status: "planned",
      steps: [],
      with: [],
      decided_by: { by: "admin" },
      ended_early: false,
      summary: "",
      parts,
      current_part: null,
    };
    const trip = place.value.trim() ? h("span.af-trip.muted", icon("route"), t("ui-act-trip-added")) : null;
    fill(previewHost, partsBar(fake, tz, { labels: true }), h("div.af-prev-l", h("span.muted", `${fmtTime(start, tz)}–${fmtTime(end, tz)}`), trip));
  };
  title.addEventListener("input", preview);
  minutes.addEventListener("input", preview);
  at.addEventListener("input", preview);
  place.addEventListener("input", preview);
  const errHost = h("div");
  const create = btn(t("ui-act-create"), "plus", () => {
    if (!title.value.trim()) return flash(title, "shake");
    act(create, async () => {
      const r = await api.post<{ activity: Act; notes: string[] }>("/v1/activities", {
        title: title.value.trim(),
        kind,
        minutes: Number(minutes.value) || undefined,
        at: later && at.value ? whenText(at.value) : undefined,
        place: place.value.trim() || undefined,
        steps: stepList(),
      });
      title.value = "";
      place.value = "";
      fill(steps);
      minutesTouched = false;
      preview();
      onCreated(r.activity, r.notes);
    }, errHost);
  }, { kind: "primary" });
  preview();
  return h(
    "div.af",
    h("div.af-row", icon("flag"), title),
    h("div.af-row", kinds, kindLabel),
    h("div.af-row", whenSeg, at, h("label.ac-field", icon("hourglass"), minutes, h("span.muted", t("ui-act-minutes")))),
    h("div.af-row", icon("pin"), place, datalist),
    steps,
    h("div.af-row", btn(t("ui-act-add-step"), "plus", () => addStep(), { kind: "quiet" })),
    previewHost,
    h("div.row-end", errHost, create),
  );
}
