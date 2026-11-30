// A person's calendars in their user page: each source with its state,
// read now, remove with undo, and adding one for them. Admins may add a
// calendar on a private address (a home server); people cannot.

import { api } from "@shared/api";
import { fill, flash, h, input } from "@shared/dom";
import { t } from "@shared/i18n";
import { icon } from "../icons";
import { can } from "../session";
import { btn, card, empty, errorLine, segmented, toggle } from "./controls";
import { ago } from "./time";
import { undoable } from "./undo";

type Json = any;

function sourceRow(userId: string, s: Json, refresh: () => void): HTMLElement {
  const state = s.last_error ? "error" : s.last_sync_at ? "saved" : "busy";
  const row: HTMLElement = h(
    "div.cal-row",
    { "data-state": state },
    icon(s.kind === "caldav" ? "server" : "link"),
    h(
      "div.cal-row-main",
      h("b", s.name),
      s.last_error
        ? h("small.bad", icon("alert"), h("span", s.last_error))
        : h("small.muted", t("ui-cal-events", { n: s.event_count }), s.last_sync_at ? [" · ", ago(s.last_sync_at)] : null, s.allow_private ? [" · ", icon("lock"), t("ui-cal-private")] : null),
    ),
    can("users:write")
      ? [
          btn(null, "refresh", async () => {
            row.dataset.state = "busy";
            await api.post(`/v1/calendars/${encodeURIComponent(s.id)}/sync`).catch(() => null);
            refresh();
          }, { kind: "quiet", title: t("ui-cal-sync") }),
          btn(null, "trash", () =>
            undoable(row, {
              label: s.name,
              commit: (o) => api.del(`/v1/calendars/${encodeURIComponent(s.id)}`, o),
              onCommitted: refresh,
            }), { kind: "quiet", title: t("ui-delete") }),
        ]
      : null,
  );
  void userId;
  return row;
}

function addForm(userId: string, onAdded: () => void): HTMLElement {
  let kind = "ics";
  const url = input({ type: "url", placeholder: t("ui-cal-url"), required: true });
  const user = input({ type: "text", placeholder: t("ui-cal-username"), autocomplete: "off" });
  const pass = input({ type: "password", placeholder: t("ui-cal-password"), autocomplete: "new-password" });
  const account = h("div.cal-acct", { hidden: true }, user, pass);
  const kindSeg = segmented(
    [
      { value: "ics", label: t("ui-cal-kind-ics"), icon: "link" },
      { value: "caldav", label: t("ui-cal-kind-caldav"), icon: "server" },
    ],
    kind,
    (v) => {
      kind = v;
      account.hidden = v !== "caldav";
      if (!account.hidden) flash(account, "rise");
    },
  );
  let priv = false;
  const privToggle = toggle(false, async (on) => {
    priv = on;
    return on;
  }, { label: t("ui-cal-private-allow") });
  const errs = h("div.errs");
  const add = btn(t("ui-cal-add"), "plus", async () => {
    errs.replaceChildren();
    if (!url.value.trim()) return flash(url, "shake");
    const body: Json = { user: userId, kind, url: url.value.trim(), allow_private: priv };
    if (kind === "caldav") {
      body.username = user.value.trim();
      body.password = pass.value;
    }
    try {
      await api.post("/v1/calendars", body);
      url.value = "";
      user.value = "";
      pass.value = "";
      onAdded();
    } catch (e) {
      flash(add, "shake");
      errs.append(errorLine(e));
    }
  }, { kind: "primary" });
  return h("div.cal-add", kindSeg, url, account, h("label.cal-priv", privToggle, icon("lock"), h("span", t("ui-cal-private-allow"))), errs, add);
}

/** The card, or null when the viewer cannot read users. */
export async function calendarsCard(userId: string, featureOn: boolean): Promise<HTMLElement | null> {
  if (!can("users:read")) return null;
  const list = h("div.cal-rows");
  const refresh = async () => {
    let sources: Json[] = [];
    try {
      sources = await api.get<Json[]>(`/v1/calendars?user=${encodeURIComponent(userId)}`);
    } catch (e) {
      fill(list, errorLine(e));
      return;
    }
    fill(list, sources.length ? sources.map((s) => sourceRow(userId, s, () => void refresh())) : empty(t("ui-cal-none"), "calendar"));
  };
  await refresh();
  const off = featureOn ? null : h("div.muted.cal-off", icon("power"), h("span", t("ui-cal-feature-off")));
  const form = can("users:write") ? addForm(userId, () => void refresh().then(() => flash(list.lastElementChild ?? list, "rise"))) : null;
  return card(t("ui-cal-title"), { icon: "calendar" }, off, list, form);
}
