// Whether people are around, per platform: a coloured dot per app, and
// rows that say online, away or when they were last seen.

import { h } from "@shared/dom";
import { fmtTime, t } from "@shared/i18n";
import { icon } from "../icons";
import { ago } from "./time";

export interface PlatformState {
  platform: string;
  state: "online" | "idle" | "offline";
  since: string;
  last_active_at?: string | null;
  shown: "full" | "last_seen" | "nothing";
}

export interface Whereabouts {
  source: "said" | "seen";
  place?: string | null;
  left?: string | null;
  at: string;
  until?: string | null;
}

const RANK = { online: 0, idle: 1, offline: 2 };

export function platformIcon(p: string): string {
  return p === "terminal" ? "terminal" : p === "webchat" ? "globe" : p === "novel" ? "novel" : "chat";
}

/** The most present state across platforms. */
export function best(list: PlatformState[] | undefined): PlatformState["state"] {
  return (list ?? []).reduce<PlatformState["state"]>((b, p) => (RANK[p.state] < RANK[b] ? p.state : b), "offline");
}

/** Newest last activity across platforms. */
export function lastSeen(list: PlatformState[] | undefined): string | null {
  let out: string | null = null;
  for (const p of list ?? []) if (p.last_active_at && (!out || p.last_active_at > out)) out = p.last_active_at;
  return out;
}

export function stateLabel(s: PlatformState["state"]): string {
  return t(`ui-people-${s}`);
}

/** A dot on the corner of an avatar. */
export function avatarDot(list: PlatformState[] | undefined): HTMLElement {
  const s = best(list);
  return h("span.pres-dot", { "data-state": s, title: stateLabel(s) });
}

/** The platform icon tinted by the state there. */
export function platformMark(platform: string, p: PlatformState | undefined): HTMLElement {
  const s = p?.state ?? "offline";
  return h("span.pf", { "data-state": s, title: `${platform} · ${stateLabel(s)}` }, icon(platformIcon(platform)));
}

/** One row per platform: dot, app, state, and since or last seen. */
export function presenceRows(list: PlatformState[]): HTMLElement {
  if (!list.length) return h("div.muted.pres-none", icon("offline"), h("span", t("ui-people-none")));
  return h(
    "div.ppl-rows",
    ...list.map((p) =>
      h(
        "div.ppl-row",
        { "data-state": p.state, title: t(`ui-people-shown-${p.shown}`) },
        h("span.pres-dot", { "data-state": p.state }),
        icon(platformIcon(p.platform)),
        h("b", p.platform),
        h("span.ppl-state", stateLabel(p.state)),
        h("span.grow"),
        p.state === "offline"
          ? p.last_active_at
            ? h("span.muted.ppl-when", t("ui-people-last-seen"), " ", ago(p.last_active_at))
            : null
          : h("span.muted.ppl-when", ago(p.since)),
      ),
    ),
  );
}

/** Where they said they were going, or where she saw them go. */
export function whereLine(w: Whereabouts | null | undefined, tz?: string): HTMLElement | null {
  if (!w) return null;
  const until = w.until ? ` ${t("ui-where-until", { time: fmtTime(w.until, tz) })}` : "";
  const text =
    w.source === "said"
      ? t("ui-where-said", { place: w.place ?? "" }) + until
      : w.place
        ? t("ui-where-seen", { place: w.place })
        : t("ui-where-left", { place: w.left ?? "" });
  return h("div.ppl-where", icon(w.source === "said" ? "message" : "eye"), h("span.grow", text), ago(w.at));
}

/** Puts one `user_presence` event into a list kept per user. */
export function applyEvent(list: PlatformState[], e: PlatformState): PlatformState[] {
  const out = list.filter((p) => p.platform !== e.platform);
  out.push({ platform: e.platform, state: e.state, since: e.since, last_active_at: e.last_active_at, shown: e.shown });
  return out.sort((a, b) => a.platform.localeCompare(b.platform));
}
