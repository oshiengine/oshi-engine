// Calendars in the account menu: the person's connected calendars with
// their state, adding one (a calendar link or a CalDAV account), what she
// now knows of their plans, and a link to her own schedule for calendar
// apps. Shown only when the `calendar` feature is on for them.

import { ApiError, api, errorText } from "./api";
import { flash, h } from "./dom";
import { busy, copy, errLine, field, submitButton, textInput } from "./forms";
import { locale, t } from "./i18n";
import { icon } from "./icons";
import type { CalendarEvent, CalendarSource, Feed, Me } from "./types";

export function calendarAllowed(me: Me): boolean {
  return Boolean(me.user?.features?.calendar);
}

function copyButton(text: string): HTMLElement {
  const b = h("button.icon-btn", { type: "button", title: t("chat-copy"), "aria-label": t("chat-copy") }, icon("copy", "i-idle"), icon("check", "i-done"));
  b.addEventListener("click", () => void copy(text, b));
  return b;
}

function ago(iso: string | null): string {
  if (!iso) return "";
  const m = Math.max(0, Math.round((Date.now() - Date.parse(iso)) / 60000));
  if (m < 1) return t("chat-cal-now");
  if (m < 60) return t("chat-cal-min-ago", { n: m });
  return t("chat-cal-h-ago", { n: Math.round(m / 60) });
}

/** Today, tomorrow or the weekday, then the time. */
function when(e: CalendarEvent): string {
  const s = new Date(e.start);
  const day = new Date(s);
  day.setHours(0, 0, 0, 0);
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  const diff = Math.round((day.getTime() - today.getTime()) / 86400000);
  const d =
    diff === 0
      ? t("chat-cal-today")
      : diff === 1
        ? t("chat-cal-tomorrow")
        : s.toLocaleDateString(locale(), { weekday: "short", day: "numeric", month: "short" });
  if (e.all_day) return d;
  return `${d} ${s.toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" })}`;
}

function sourceRow(src: CalendarSource, refresh: () => void): HTMLElement {
  const state = src.last_error ? "bad" : src.last_sync_at ? "ok" : "wait";
  const sync = h("button.icon-btn", { type: "button", title: t("chat-cal-sync"), "aria-label": t("chat-cal-sync") }, icon("retry"));
  const remove = h("button.icon-btn", { type: "button", title: t("chat-cal-remove"), "aria-label": t("chat-cal-remove") }, icon("trash"));
  const row = h(
    "div.cal-src",
    { "data-state": state },
    h("span.cal-kind", icon(src.kind === "caldav" ? "server" : "link")),
    h(
      "div.cal-main",
      h("b", src.name),
      src.last_error
        ? h("small.cal-err", icon("alert"), h("span", src.last_error))
        : h("small", icon("calendar"), h("span", t("chat-cal-events", { n: src.event_count })), src.last_sync_at ? h("span.dim", ` · ${ago(src.last_sync_at)}`) : null),
    ),
    sync,
    remove,
  );
  sync.addEventListener("click", async () => {
    row.dataset.state = "busy";
    try {
      await api.post(`/v1/calendars/${encodeURIComponent(src.id)}/sync`);
    } catch {
      // the error is kept on the source and shown after the refresh
    }
    refresh();
  });
  // Removing waits for a second tap on the same spot.
  remove.addEventListener("click", async () => {
    if (row.dataset.confirm !== "true") {
      row.dataset.confirm = "true";
      remove.replaceChildren(icon("check"));
      flash(remove, "pop");
      setTimeout(() => {
        if (row.isConnected) {
          delete row.dataset.confirm;
          remove.replaceChildren(icon("trash"));
        }
      }, 3000);
      return;
    }
    row.classList.add("leaving");
    try {
      await api.del(`/v1/calendars/${encodeURIComponent(src.id)}`);
    } catch {
      row.classList.remove("leaving");
      flash(row, "shake");
      return;
    }
    setTimeout(refresh, 200);
  });
  return row;
}

/** Adding a calendar: a link, or an account with a password. */
function addForm(onAdded: (src: CalendarSource) => void): HTMLElement {
  let kind: "ics" | "caldav" = "ics";
  const url = textInput({ type: "url", inputmode: "url", placeholder: t("chat-cal-url-ics"), required: true });
  const user = textInput({ autocomplete: "username", placeholder: t("chat-cal-username") });
  const pass = h("input", { type: "password", autocomplete: "current-password", placeholder: t("chat-cal-password") }) as HTMLInputElement;
  const account = h("div.cal-account", { hidden: true }, field("user", user), field("lock", pass));
  const pick = (k: "ics" | "caldav") => {
    kind = k;
    for (const b of tabs.querySelectorAll("button")) b.setAttribute("aria-checked", String(b.dataset.kind === k));
    account.hidden = k !== "caldav";
    user.required = k === "caldav";
    url.placeholder = t(k === "caldav" ? "chat-cal-url-caldav" : "chat-cal-url-ics");
    flash(account.hidden ? url.parentElement! : account, "rise");
  };
  const tab = (k: "ics" | "caldav", ic: string, label: string) => {
    const b = h("button.cal-tab", { type: "button", role: "radio", "data-kind": k, "aria-checked": String(k === kind) }, icon(ic), h("span", label));
    b.addEventListener("click", () => pick(k));
    return b;
  };
  const tabs = h("div.cal-tabs", { role: "radiogroup" }, tab("ics", "link", t("chat-cal-kind-ics")), tab("caldav", "server", t("chat-cal-kind-caldav")));
  const errs = h("div.errs");
  const submit = submitButton(t("chat-cal-add"), "plus");
  const form = h("form.cal-add", tabs, field("link", url), account, errs, submit);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!url.value.trim()) return flash(url.parentElement!, "shake");
    if (kind === "caldav" && !user.value.trim()) return flash(user.parentElement!, "shake");
    busy(submit, true);
    errs.replaceChildren();
    try {
      const body: Record<string, string> = { kind, url: url.value.trim() };
      if (kind === "caldav") {
        body.username = user.value.trim();
        body.password = pass.value;
      }
      const src = await api.post<CalendarSource>("/v1/calendars", body);
      busy(submit, false);
      url.value = "";
      pass.value = "";
      onAdded(src);
    } catch (err) {
      busy(submit, false);
      flash(form, "shake");
      const text = err instanceof ApiError && err.kind !== "internal" && err.message ? err.message : errorText(err);
      errs.replaceChildren(errLine(text));
    }
  });
  return form;
}

/** Her schedule for calendar apps: one link per person, shown in full once. */
async function feedSection(host: HTMLElement) {
  host.replaceChildren(h("div.acct-busy", icon("clock")));
  let feeds: Feed[] = [];
  try {
    feeds = await api.get<Feed[]>("/v1/calendar/feeds");
  } catch {
    host.replaceChildren();
    return;
  }
  const make = h("button.btn.ghost.wide", { type: "button" }, icon("calendar"), h("span", t(feeds.length ? "chat-cal-feed-new" : "chat-cal-feed-make")));
  make.addEventListener("click", async () => {
    busy(make as HTMLButtonElement, true);
    try {
      // One link at a time: an old one stops working.
      for (const f of feeds) await api.del(`/v1/calendar/feeds/${encodeURIComponent(f.id)}`);
      const f = await api.post<Feed>("/v1/calendar/feeds");
      const link = f.url ?? `${location.origin}${f.path ?? ""}`;
      const webcal = f.webcal ?? link.replace(/^https?:\/\//, "webcal://");
      host.replaceChildren(
        h(
          "div.cal-feed",
          h("div.cmd", icon("link"), h("code", link), copyButton(link)),
          h("a.btn.primary.wide", { href: webcal }, icon("calendar"), h("span", t("chat-cal-feed-open"))),
          h("small.dim", icon("eye"), h("span", t("chat-cal-feed-once"))),
        ),
      );
      flash(host, "rise");
    } catch (err) {
      busy(make as HTMLButtonElement, false);
      host.append(errLine(err instanceof ApiError && err.status === 403 ? t("chat-cal-feed-off") : errorText(err)));
    }
  });
  host.replaceChildren(make);
  if (feeds.length) host.prepend(h("small.dim.cal-feed-state", icon("check"), h("span", t("chat-cal-feed-has", { when: ago(feeds[0].last_fetch_at) || "—" }))));
}

export async function calendarPanel(host: HTMLElement) {
  host.replaceChildren(h("div.acct-busy", icon("clock")));
  const list = h("div.cal-list");
  const upcoming = h("div.cal-up");
  const feed = h("div.cal-feed-host");
  const refresh = async () => {
    let sources: CalendarSource[] = [];
    let events: CalendarEvent[] = [];
    try {
      [sources, events] = await Promise.all([api.get<CalendarSource[]>("/v1/calendars"), api.get<CalendarEvent[]>("/v1/calendars/events?days=7")]);
    } catch (err) {
      list.replaceChildren(errLine(errorText(err)));
      return;
    }
    list.replaceChildren(...sources.map((s) => sourceRow(s, () => void refresh())));
    const next = events.filter((e) => Date.parse(e.end) > Date.now()).slice(0, 5);
    upcoming.replaceChildren();
    if (next.length) {
      upcoming.append(
        h("div.acct-label", icon("eye"), h("span", t("chat-cal-she-knows"))),
        ...next.map((e) => h("div.cal-ev", h("time", when(e)), h("span", e.summary), e.recurring ? icon("repeat", "dim") : null)),
      );
    }
  };
  const form = addForm((src) => {
    void refresh().then(() => {
      const row = list.querySelector(`.cal-src:last-child`);
      if (row) flash(row, src.last_error ? "shake" : "rise");
    });
  });
  host.replaceChildren(list, form, upcoming, h("div.acct-label", icon("calendar"), h("span", t("chat-cal-her"))), feed);
  await refresh();
  void feedSection(feed);
}
