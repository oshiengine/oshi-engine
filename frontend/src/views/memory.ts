// Memory: the short note, long memory search and recall, her opinions.

import { api, qs } from "@shared/api";
import { debounce, fill, h, input } from "@shared/dom";
import { fmtDateTime, fmtNumber, t } from "@shared/i18n";
import { badge, btn, card, chip, empty, errorLine, segmented } from "../components/controls";
import { textEditor } from "../components/editor";
import { bar, moodGlyph, scoreBar } from "../components/meters";
import { countdown } from "../components/time";
import { undoable } from "../components/undo";
import { icon } from "../icons";
import { can } from "../session";
import { type ViewCtx, type ViewResult, panelTabs, viewHead } from "../view";

type Json = any;

const KINDS = ["episode", "fact", "preference", "event", "summary", "reflection"];
const KIND_ICON: Record<string, string> = { episode: "message", fact: "info", preference: "heart", event: "calendar", summary: "too_long", reflection: "spark" };
const PAGE = 40;

function agreement(score: number): string {
  return score <= 1 ? "strong-no" : score <= 3 ? "no" : score <= 6 ? "mixed" : score <= 8 ? "yes" : "strong-yes";
}

export async function memory(ctx: ViewCtx): Promise<ViewResult> {
  const writable = can("memory:write");
  const [short, userList, settings] = await Promise.all([
    api.get<{ text: string }>("/v1/memory/short"),
    can("users:read") ? api.get<Json[]>("/v1/users").catch(() => []) : Promise.resolve([]),
    can("settings:read") ? api.get<Json>("/v1/settings").catch(() => null) : Promise.resolve(null),
  ]);
  const names = new Map<string, string>(userList.map((e: Json) => [e.user.id, e.user.display_name]));
  const who = (id: string | null) => (id ? (names.get(id) ?? id.slice(0, 8)) : t("ui-memory-everyone"));
  const userSelect = (onChange: (v: string) => void) => {
    const sel = h(
      "select.user-sel",
      h("option", { value: "" }, t("ui-memory-all-users")),
      ...userList.map((e: Json) => h("option", { value: e.user.id }, e.user.display_name)),
    ) as HTMLSelectElement;
    sel.addEventListener("change", () => onChange(sel.value));
    return h("span.sel", icon("user"), sel);
  };

  // short memory
  const shortEd = textEditor({
    value: short.text,
    max: settings?.memory?.short_memory_max_chars,
    readOnly: !writable,
    cls: "tall",
    placeholder: t("ui-memory-short-empty"),
    save: async (text) => (await api.put<{ text: string }>("/v1/memory/short", { text })).text,
  });

  // long memory
  let mode: "search" | "recall" = "search";
  let kind = "";
  let user = "";
  let offset = 0;
  const q = input({ type: "search", placeholder: t("ui-memory-search") });
  const results = h("div.mem-list");
  const more = btn(t("ui-more"), "down", () => runSearch(true), { kind: "quiet" });
  const kindChips = h(
    "div.chips.kind-chips",
    ...["", ...KINDS].map((k) => {
      const b = h(`button.chip.pickable.k-${k || "all"}`, { type: "button", "aria-pressed": String(k === kind) }, k ? icon(KIND_ICON[k]) : icon("filter"), h("span", k ? t(`ui-memory-kind-${k}`) : t("ui-all")));
      b.addEventListener("click", () => {
        kind = k;
        for (const c of kindChips.children) c.setAttribute("aria-pressed", String(c === b));
        runSearch();
      });
      return b;
    }),
  );
  const memRow = (m: Json, score?: number) => {
    const row: HTMLElement = h(
      `div.mem-row.k-${m.kind}`,
      h("span.mem-k", { title: t(`ui-memory-kind-${m.kind}`) }, icon(KIND_ICON[m.kind] ?? "info")),
      h(
        "div.mem-main",
        h("div.mem-text", m.content),
        h(
          "div.mem-meta",
          h("span", icon("clock"), fmtDateTime(m.created_at)),
          h("span", icon("user"), who(m.user_id)),
          m.platform ? h("span", icon("chat"), m.platform) : null,
          h("span.imp", { title: t("ui-memory-importance") }, icon("star"), bar(m.importance)),
          m.recall_count ? h("span", { title: t("ui-memory-recalled") }, icon("refresh"), String(m.recall_count)) : null,
          ...(m.tags ?? []).map((tg: string) => h("span.tag", `#${tg}`)),
        ),
      ),
      score === undefined ? null : h("span.mem-score", { title: t("ui-memory-score") }, bar(score), h("b", fmtNumber(score))),
      h("span.mem-emo", moodGlyph(m.emotion)),
      writable
        ? btn(null, "trash", () => undoable(row, { label: m.content, commit: (o) => api.del(`/v1/memory/${m.id}`, o) }), { kind: "quiet", title: t("ui-delete") })
        : null,
    );
    return row;
  };
  const runSearch = async (append = false) => {
    if (!append) offset = 0;
    results.dataset.state = "busy";
    try {
      if (mode === "recall") {
        more.hidden = true;
        if (!q.value.trim()) {
          fill(results, empty(t("ui-memory-recall-hint"), "spark"));
          return;
        }
        const hits = await api.get<Json[]>(`/v1/memory/recall${qs({ q: q.value.trim(), user, k: 12 })}`);
        fill(results, hits.length ? hits.map((r) => memRow(r.memory, r.score)) : empty(t("ui-memory-none"), "search"));
        return;
      }
      const list = await api.get<Json[]>(`/v1/memory${qs({ q: q.value.trim(), kind, user, limit: PAGE, offset })}`);
      offset += list.length;
      more.hidden = list.length < PAGE;
      if (append) results.append(...list.map((m) => memRow(m)));
      else fill(results, list.length ? list.map((m) => memRow(m)) : empty(t("ui-memory-none"), "search"));
    } catch (e) {
      fill(results, errorLine(e));
    } finally {
      delete results.dataset.state;
    }
  };
  q.addEventListener("input", debounce(() => mode === "search" && runSearch(), 300));
  q.addEventListener("keydown", (e) => e.key === "Enter" && runSearch());
  const modeSeg = segmented<"search" | "recall">(
    [
      { value: "search", icon: "search", label: t("ui-memory-mode-search") },
      { value: "recall", icon: "spark", label: t("ui-memory-mode-recall") },
    ],
    mode,
    (v) => {
      mode = v;
      longCard.dataset.mode = v;
      q.placeholder = v === "recall" ? t("ui-memory-recall-placeholder") : t("ui-memory-search");
      runSearch();
      q.focus();
    },
  );
  const go = btn(null, "right", () => runSearch(), { kind: "primary", title: t("ui-memory-recall-run"), attrs: { class: "recall-go" } });
  const longCard = card(
    t("ui-memory-long"),
    { icon: "memory", cls: "fill long-card", actions: [modeSeg] },
    h("div.mem-tools", h("span.lead.grow", icon("search"), q), go, userSelect((v) => ((user = v), runSearch()))),
    kindChips,
    results,
    more,
  );
  longCard.dataset.mode = mode;
  await runSearch();

  // stances
  let stanceUser = "";
  const stanceList = h("div.st-list");
  const loadStances = async () => {
    stanceList.dataset.state = "busy";
    try {
      const list = await api.get<Json[]>(`/v1/stances${qs({ user: stanceUser })}`);
      list.sort((a, b) => Number(b.locked) - Number(a.locked) || new Date(b.stance.rated_at).getTime() - new Date(a.stance.rated_at).getTime());
      fill(
        stanceList,
        list.length
          ? list.map((s) => {
              const st = s.stance;
              const total = new Date(st.locked_until).getTime() - new Date(st.rated_at).getTime();
              const row: HTMLElement = h(
                `div.st-row.ag-${agreement(st.score)}${s.locked ? ".locked" : ""}`,
                h("div.st-top", h("span.st-kind", { title: t(`ui-stance-kind-${st.kind}`) }, icon(st.kind === "question" ? "unknown_tool" : "check")), h("span.st-text", st.statement), scoreBar(st.score)),
                h(
                  "div.st-meta",
                  badge(t(`ui-stance-${agreement(st.score)}`), "muted"),
                  s.locked
                    ? h("span.st-lock", { title: t("ui-stance-locked") }, icon("lock"), countdown(st.locked_until, { total, onDone: () => row.classList.remove("locked") }))
                    : h("span.st-lock.open", { title: t("ui-stance-open") }, icon("refresh"), t("ui-stance-open")),
                  h("span", icon("user"), who(st.user_id)),
                  st.challenges ? h("span", { title: t("ui-stance-challenges") }, icon("bolt"), String(st.challenges)) : null,
                  st.revisions?.length ? h("span", { title: t("ui-stance-revisions") }, icon("rollback"), String(st.revisions.length)) : null,
                  h("span.muted", fmtDateTime(st.rated_at)),
                ),
                st.reason ? h("div.st-reason", st.reason) : null,
                writable ? btn(null, "trash", () => undoable(row, { label: st.statement, commit: (o) => api.del(`/v1/stances/${st.id}`, o) }), { kind: "quiet", title: t("ui-delete"), attrs: { class: "st-del" } }) : null,
              );
              return row;
            })
          : empty(t("ui-stance-none"), "spark"),
      );
    } catch (e) {
      fill(stanceList, errorLine(e));
    } finally {
      delete stanceList.dataset.state;
    }
  };
  await loadStances();

  const panels = h(
    "div.panels.mem-grid",
    h("div.panel", { "data-id": "short" }, card(t("ui-memory-short"), { icon: "edit", cls: "fill" }, shortEd.el)),
    h("div.panel", { "data-id": "long" }, longCard),
    h(
      "div.panel",
      { "data-id": "stances" },
      card(t("ui-memory-stances"), { icon: "spark", cls: "fill scroll", actions: [userSelect((v) => ((stanceUser = v), loadStances()))] }, h("div.st-legend", chip("0", { cls: "ag-strong-no" }), icon("right"), chip("10", { cls: "ag-strong-yes" })), stanceList),
    ),
  );
  const tabs = panelTabs(
    panels,
    [
      { id: "short", label: t("ui-memory-short"), icon: "edit" },
      { id: "long", label: t("ui-memory-long"), icon: "memory" },
      { id: "stances", label: t("ui-memory-stances"), icon: "spark" },
    ],
    ctx.params[0] ?? "long",
  );
  return { el: h("div.view.memory", viewHead(t("ui-nav-memory"), "memory"), tabs, panels), update: () => undefined };
}
