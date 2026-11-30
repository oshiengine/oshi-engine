// Watcher incidents: what the guardrails caught, by kind.

import { api } from "@shared/api";
import { fill, flash, h } from "@shared/dom";
import { fmtDateTime, t } from "@shared/i18n";
import { card, chip, empty } from "../components/controls";
import { ago, now } from "../components/time";
import { icon } from "../icons";
import { type ViewCtx, type ViewResult, viewHead } from "../view";

type Json = any;

export const INCIDENT_KINDS = [
  "loop",
  "artifact",
  "template_leak",
  "too_long",
  "empty_reply",
  "duplicate_tool_call",
  "tool_flush",
  "tool_spam",
  "malformed_tool_call",
  "unknown_tool",
  "compaction_spam",
  "memory_rejected",
  "context_overflow",
  "provider_error",
];

export function incidentLabel(kind: string): string {
  return t(`ui-incident-${kind.replace(/_/g, "-")}`);
}

export async function watcher(ctx: ViewCtx): Promise<ViewResult> {
  const [raw, chats] = await Promise.all([api.get<Json[]>("/v1/watcher/incidents?limit=200"), api.get<Json[]>("/v1/chats").catch(() => [])]);
  const chatName = new Map<string, string>(chats.map((c: Json) => [c.id, `${c.platform}${c.title ? ` · ${c.title}` : ""}`]));
  let list: Json[] = raw.map((r) => ({ at: r.at, chat_id: r.chat_id, kind: r.incident.kind, detail: r.incident.detail }));
  list.sort((a, b) => new Date(b.at).getTime() - new Date(a.at).getTime());
  let filter = ctx.params[0] ?? "";

  const kindsEl = h("div.inc-kinds");
  const listEl = h("div.inc-list");
  const count = h("span.count");

  const row = (i: Json) =>
    h(
      `div.inc-row.k-${i.kind}`,
      h("span.inc-ic", icon(i.kind)),
      h(
        "div.inc-main",
        h("div.inc-top", h("b", incidentLabel(i.kind)), h("span.grow"), i.chat_id ? chip(chatName.get(i.chat_id) ?? i.chat_id.slice(0, 8), { icon: "chat", title: i.chat_id }) : null, h("span.muted", { title: fmtDateTime(i.at) }, ago(i.at))),
        h("div.inc-detail", i.detail),
      ),
    );

  const paint = () => {
    const counts = new Map<string, number>();
    for (const i of list) counts.set(i.kind, (counts.get(i.kind) ?? 0) + 1);
    const max = Math.max(1, ...counts.values());
    const kinds = [...INCIDENT_KINDS].sort((a, b) => (counts.get(b) ?? 0) - (counts.get(a) ?? 0));
    fill(
      kindsEl,
      h(`button.inc-kind.all${filter === "" ? ".sel" : ""}`, { type: "button", "data-k": "" }, icon("filter"), h("span.ik-l", t("ui-all")), h("span.ik-bar", h("i", { style: { width: "100%" } })), h("b", String(list.length))),
      ...kinds.map((k) =>
        h(
          `button.inc-kind.k-${k}${filter === k ? ".sel" : ""}${counts.has(k) ? "" : ".zero"}`,
          { type: "button", "data-k": k },
          icon(k),
          h("span.ik-l", incidentLabel(k)),
          h("span.ik-bar", h("i", { style: { width: `${((counts.get(k) ?? 0) / max) * 100}%` } })),
          h("b", String(counts.get(k) ?? 0)),
        ),
      ),
    );
    const shown = filter ? list.filter((i) => i.kind === filter) : list;
    count.textContent = String(shown.length);
    fill(listEl, shown.length ? shown.map(row) : empty(t("ui-watcher-none"), "shield"));
  };
  kindsEl.addEventListener("click", (e) => {
    const b = (e.target as HTMLElement).closest<HTMLElement>(".inc-kind");
    if (!b) return;
    filter = filter === b.dataset.k ? "" : (b.dataset.k ?? "");
    history.replaceState(null, "", filter ? `#watcher/${filter}` : "#watcher");
    paint();
  });
  paint();

  ctx.on("watcher_incident", (e) => {
    const i = { at: new Date(now()).toISOString(), chat_id: e.chat_id ?? null, kind: String(e.kind), detail: String(e.detail ?? "") };
    list = [i, ...list];
    paint();
    const first = listEl.firstElementChild;
    if (first && (!filter || filter === i.kind)) flash(first, "restored");
  });

  const root = h(
    "div.view.watcher",
    viewHead(t("ui-nav-watcher"), "watcher"),
    h("div.inc-grid", card(t("ui-watcher-kinds"), { icon: "filter", cls: "kinds-card scroll" }, kindsEl), card(t("ui-watcher-incidents"), { icon: "watcher", cls: "fill scroll", actions: [count] }, listEl)),
  );
  return {
    el: root,
    update: (p) => {
      filter = p[0] ?? "";
      paint();
    },
  };
}
