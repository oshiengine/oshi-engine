// Debug mode (owner only): the switch, what the log takes on disk, and
// every entry the engine wrote while it was on. A model request opens as
// the conversation the model saw, with its tools and its answer.

import { api, qs } from "@shared/api";
import { copyText, debounce, fill, flash, h, input, wide } from "@shared/dom";
import { fmtBytes, fmtDateTime, fmtDay, fmtNumber, fmtTime, t } from "@shared/i18n";
import { badge, btn, card, chip, confirmButton, empty, errorLine, toggle } from "../components/controls";
import { icon } from "../icons";
import { type ViewCtx, type ViewResult, viewHead } from "../view";

type Json = any;

/** Entry groups in the order the engine lists them, with their icon. */
export const GROUPS: [string, string][] = [
  ["llm", "models"],
  ["tool", "puzzle"],
  ["scheduler", "clock"],
  ["life", "character"],
  ["watcher", "watcher"],
  ["background", "server"],
  ["people", "users"],
  ["travel", "route"],
  ["avatar", "spark"],
  ["message", "message"],
  ["debug", "bug"],
];
const GROUP_ICON = new Map(GROUPS);

const group = (kind: string) => kind.split(".")[0];
const groupLabel = (g: string) => t(`ui-debug-g-${g}`);

function pretty(v: unknown): HTMLElement {
  return h("pre.dbg-json", JSON.stringify(v, null, 2));
}

/** A text block that starts folded when it is long. */
function foldable(text: string, lines = 10): HTMLElement {
  const pre = h("div.dbg-text", text);
  const long = text.split("\n").length > lines || text.length > 900;
  if (!long) return pre;
  pre.classList.add("folded");
  const more = h("button.dbg-unfold", { type: "button" }, icon("down"), h("span", t("ui-debug-show-all", { n: text.length })));
  more.addEventListener("click", () => {
    const open = pre.classList.toggle("folded");
    more.classList.toggle("open", !open);
    fill(more, icon(open ? "down" : "up"), h("span", open ? t("ui-debug-show-all", { n: text.length }) : t("ui-debug-show-less")));
  });
  return h("div.dbg-fold", pre, more);
}

/** One message of a prompt as a block: who, then what. */
function messageBlock(m: Json): HTMLElement {
  const role = String(m.role ?? "?");
  const ic = role === "system" ? "settings" : role === "assistant" ? "spark" : role === "tool" ? "puzzle" : "user";
  const calls = (m.tool_calls ?? []) as Json[];
  return h(
    `div.dbg-msg.r-${role}`,
    h("div.dbg-role", icon(ic), h("b", t(`ui-debug-role-${role}`)), m.name ? h("span.muted", m.name) : null, m.tool_call_id ? h("code.muted", m.tool_call_id) : null),
    m.content ? foldable(String(m.content), role === "system" ? 8 : 14) : null,
    ...(m.images ?? []).map((i: string) => chip(i, { icon: "image" })),
    ...calls.map((c) => h("div.dbg-call", icon("puzzle"), h("b", c.name), h("code", typeof c.arguments === "string" ? c.arguments : JSON.stringify(c.arguments)))),
  );
}

function metaChips(b: Json): HTMLElement {
  const cs: HTMLElement[] = [];
  const add = (ic: string, text: string | number | null | undefined, title?: string) => {
    if (text !== null && text !== undefined && text !== "") cs.push(chip(String(text), { icon: ic, title }));
  };
  add("route", b.route, t("ui-debug-route"));
  add("models", b.model, b.provider);
  add("clock", b.duration_ms != null ? `${fmtNumber(b.duration_ms / 1000, 1)} s` : null, t("ui-debug-took"));
  add("bolt", b.first_token_ms != null ? `${fmtNumber(b.first_token_ms / 1000, 1)} s` : null, t("ui-debug-first-token"));
  if (b.usage) add("gauge", `${b.usage.prompt_tokens} → ${b.usage.completion_tokens}`, t("ui-debug-tokens"));
  add("sliders", b.params?.temperature != null ? `t ${b.params.temperature}` : null, t("ui-debug-temperature"));
  if (b.params?.json_mode) add("template_leak", "JSON");
  if (b.stream) add("play", t("ui-debug-streamed"));
  add("server", b.job, t("ui-debug-job"));
  return h("div.dbg-chips", cs);
}

/** The body of a model request, as the conversation the model saw. */
function llmBody(b: Json): HTMLElement {
  const answer = b.answer;
  const tools = (b.tools ?? []) as Json[];
  return h(
    "div.dbg-llm",
    metaChips(b),
    h("h3.dbg-sec", icon("message"), t("ui-debug-prompt"), h("span.count", String((b.messages ?? []).length))),
    h("div.dbg-convo", (b.messages ?? []).map(messageBlock)),
    tools.length
      ? h(
          "details.dbg-tools",
          h("summary", icon("puzzle"), t("ui-debug-tools"), h("span.count", String(tools.length))),
          tools.map((tl) => h("div.dbg-tool", h("b", tl.name), h("div.muted", tl.description), pretty(tl.parameters))),
        )
      : null,
    h("h3.dbg-sec", icon("spark"), t("ui-debug-answer"), answer?.finish_reason ? badge(answer.finish_reason, "muted") : null),
    answer
      ? messageBlock({ role: "assistant", content: answer.content, tool_calls: answer.tool_calls })
      : h(
          "div.dbg-msg.r-error",
          h("div.dbg-role", icon(b.stopped ? "stop" : "alert"), h("b", t(b.stopped ? "ui-debug-stopped" : "ui-debug-failed"))),
          b.error ? h("div.dbg-text", b.error) : null,
          b.partial ? foldable(String(b.partial)) : null,
        ),
    b.params && Object.values(b.params).some((v) => v !== null && v !== false) ? h("details.dbg-tools", h("summary", icon("sliders"), t("ui-debug-params")), pretty(b.params)) : null,
  );
}

function toolBody(b: Json): HTMLElement {
  const fixed = (b.corrections ?? []).length > 0;
  return h(
    "div.dbg-llm",
    h("div.dbg-chips", chip(b.name, { icon: "puzzle" }), b.owner ? chip(b.owner, { icon: "modules" }) : null, b.duration_ms != null ? chip(`${b.duration_ms} ms`, { icon: "clock" }) : null),
    h("h3.dbg-sec", icon("upload"), t("ui-debug-arguments")),
    pretty(b.arguments),
    fixed ? h("details.dbg-tools", h("summary", icon("watcher"), t("ui-debug-corrected")), pretty({ sent: b.sent, corrections: b.corrections })) : null,
    h("h3.dbg-sec", icon("download"), t("ui-debug-result")),
    foldable(String(b.result ?? ""), 16),
  );
}

export async function debug(ctx: ViewCtx): Promise<ViewResult> {
  const [users, chats] = await Promise.all([api.get<Json[]>("/v1/users").catch(() => []), api.get<Json[]>("/v1/chats").catch(() => [])]);
  const userName = new Map<string, string>(users.map((u: Json) => [u.user.id, u.user.display_name]));
  const chatName = (id: string) => {
    const c = chats.find((x: Json) => x.id === id);
    if (!c) return id.slice(0, 8);
    return `${c.platform} · ${c.title ?? (c.user_id ? userName.get(c.user_id) : null) ?? c.external_id}`;
  };

  let status: Json = await api.get<Json>("/v1/debug");
  const f = { kinds: new Set<string>(), user: "", chat: "", q: "", to: "" };
  let list: Json[] = [];
  let counts: Record<string, number> = {};
  let more = false;
  let picked: number | null = ctx.params[0] ? Number(ctx.params[0]) : null;

  // switch, size and clear
  const sw = toggle(status.enabled, async (on) => {
    status = await api.put<Json>("/v1/debug", { enabled: on });
    paintStatus();
    if (on) setTimeout(pull, 400);
  }, { big: true, label: t("ui-debug-switch"), disabled: status.locked });
  const statusEl = h("div.dbg-status");
  const paintStatus = () => {
    sw.set(status.enabled);
    root.dataset.on = String(status.enabled);
    const cap = status.max_mb * 1024 * 1024;
    const used = Math.max(status.db_bytes, status.files_bytes);
    fill(
      statusEl,
      h("div.dbg-meter", { title: t("ui-debug-size-hint") }, h("i", { style: { width: `${Math.min(100, (used / cap) * 100)}%` } })),
      h(
        "div.dbg-nums",
        h("span", icon("box"), t("ui-debug-entries", { n: status.entries })),
        h("span", icon("server"), `${fmtBytes(status.db_bytes)} · ${t("ui-debug-files", { n: status.files })} ${fmtBytes(status.files_bytes)}`),
        h("span", { title: status.dir }, icon("clock"), t("ui-debug-caps", { days: status.days, mb: status.max_mb })),
        status.dropped ? h("span.warn", icon("alert"), t("ui-debug-dropped", { n: status.dropped })) : null,
      ),
    );
  };
  const clear = confirmButton(t("ui-debug-clear"), "trash", async () => {
    await api.del("/v1/debug/entries");
    status = await api.get<Json>("/v1/debug");
    paintStatus();
    picked = null;
    await reload();
    showEntry(null);
  }, { confirmLabel: t("ui-debug-clear-confirm") });
  const head = card(
    null,
    { cls: "dbg-head" },
    h(
      "div.dbg-switch",
      sw,
      h(
        "div.dbg-what",
        h("b", t("ui-debug-switch")),
        h("span.muted", t("ui-debug-what")),
        status.locked ? h("span.lock", { title: "OSHI_LOGGING__DEBUG" }, icon("lock"), h("span", t("ui-from-env")), h("code", "OSHI_LOGGING__DEBUG")) : null,
      ),
    ),
    statusEl,
    h("div.dbg-clear", clear),
  );

  // filters
  const groupsEl = h("div.dbg-groups");
  const paintGroups = () => {
    const total = Object.values(counts).reduce((a, b) => a + b, 0);
    const max = Math.max(1, ...Object.values(counts));
    fill(
      groupsEl,
      h(`button.inc-kind.all${f.kinds.size === 0 ? ".sel" : ""}`, { type: "button", "data-g": "" }, icon("filter"), h("span.ik-l", t("ui-all")), h("span.ik-bar", h("i", { style: { width: "100%" } })), h("b", String(total))),
      ...GROUPS.map(([g, ic]) =>
        h(
          `button.inc-kind.g-${g}${f.kinds.has(g) ? ".sel" : ""}${counts[g] ? "" : ".zero"}`,
          { type: "button", "data-g": g, "aria-pressed": String(f.kinds.has(g)) },
          icon(ic),
          h("span.ik-l", groupLabel(g)),
          h("span.ik-bar", h("i", { style: { width: `${((counts[g] ?? 0) / max) * 100}%` } })),
          h("b", String(counts[g] ?? 0)),
        ),
      ),
    );
  };
  groupsEl.addEventListener("click", (e) => {
    const b = (e.target as HTMLElement).closest<HTMLElement>(".inc-kind");
    if (!b) return;
    const g = b.dataset.g ?? "";
    if (!g) f.kinds.clear();
    else if (f.kinds.has(g)) f.kinds.delete(g);
    else f.kinds.add(g);
    reload();
  });
  const sel = (ic: string, title: string, options: [string, string][], onChange: (v: string) => void) => {
    const s = h("select", { "aria-label": title, title }, ...options.map(([v, l]) => h("option", { value: v }, l))) as HTMLSelectElement;
    s.addEventListener("change", () => onChange(s.value));
    return h("label.sel", icon(ic), s);
  };
  const search = input({ type: "search", placeholder: t("ui-debug-search"), "aria-label": t("ui-debug-search") });
  search.addEventListener("input", debounce(() => {
    f.q = search.value.trim();
    reload();
  }, 250));
  const until = input({ type: "datetime-local", title: t("ui-messages-until"), "aria-label": t("ui-messages-until") });
  until.addEventListener("change", () => {
    f.to = until.value ? new Date(until.value).toISOString() : "";
    reload();
  });
  const filters = h(
    "div.dbg-filters",
    h("label.ml-search", icon("search"), search),
    sel("user", t("ui-messages-person"), [["", t("ui-messages-everyone")], ...users.map((u: Json) => [u.user.id, u.user.display_name] as [string, string])], (v) => {
      f.user = v;
      reload();
    }),
    sel("message", t("ui-messages-chat"), [["", t("ui-messages-every-chat")], ...chats.map((c: Json) => [c.id, chatName(c.id)] as [string, string])], (v) => {
      f.chat = v;
      reload();
    }),
    h("label.sel", icon("calendar"), until),
  );

  // the list
  const listEl = h("div.dbg-list");
  const count = h("span.count");
  const moreRow = h("div.ml-more", btn(t("ui-messages-older"), "down", () => load(false), { kind: "quiet" }));
  const query = (extra: Record<string, string | number>) => qs({ kind: [...f.kinds].join(","), user: f.user, chat: f.chat, q: f.q, to: f.to, ...extra });
  const row = (e: Json) => {
    const g = group(e.kind);
    return h(
      `button.dbg-row.g-${g}${e.id === picked ? ".sel" : ""}`,
      { type: "button", "data-id": String(e.id), title: fmtDateTime(e.at) },
      h("span.dbg-ic", icon(GROUP_ICON.get(g) ?? "dot")),
      h("span.ml-time", fmtTime(e.at)),
      h("span.dbg-kind", e.kind.slice(g.length + 1) || e.kind),
      h("span.ml-text", e.summary),
      e.user_id ? h("span.dbg-who", { title: e.user_id }, userName.get(e.user_id) ?? e.user_id.slice(0, 6)) : null,
    );
  };
  const paint = (fresh: number[] = []) => {
    count.textContent = String(list.length) + (more ? "+" : "");
    paintGroups();
    if (!list.length) {
      fill(listEl, empty(status.enabled ? t("ui-debug-none-yet") : t("ui-debug-none-off"), "bug"));
      moreRow.hidden = true;
      return;
    }
    const out: HTMLElement[] = [];
    let day = "";
    for (const e of list) {
      const d = new Date(e.at).toDateString();
      if (d !== day) {
        day = d;
        out.push(h("div.ml-day", fmtDay(e.at)));
      }
      out.push(row(e));
    }
    fill(listEl, out);
    moreRow.hidden = !more;
    for (const id of fresh) {
      const el = listEl.querySelector(`.dbg-row[data-id="${id}"]`);
      if (el) flash(el, "restored");
    }
  };
  let seq = 0;
  const load = async (top: boolean) => {
    const mine = ++seq;
    listEl.dataset.state = "busy";
    try {
      const v = await api.get<Json>(`/v1/debug/entries${query({ limit: 150, before: top ? "" : (list[list.length - 1]?.id ?? "") })}`);
      if (mine !== seq) return;
      list = top ? v.entries : [...list, ...v.entries];
      more = v.more;
      counts = v.counts ?? {};
      paint();
    } catch (err) {
      fill(listEl, errorLine(err));
    } finally {
      if (mine === seq) delete listEl.dataset.state;
    }
  };
  const reload = () => {
    listEl.scrollTop = 0;
    return load(true);
  };
  const pull = async () => {
    if (listEl.dataset.state === "busy") return;
    const newest = list[0]?.id ?? 0;
    const v = await api.get<Json>(`/v1/debug/entries${query({ limit: 500, after: newest })}`).catch(() => null);
    if (!v) return;
    counts = v.counts ?? counts;
    if (!v.entries.length) return paintGroups();
    list = [...v.entries, ...list];
    paint(v.entries.map((e: Json) => e.id));
  };

  // one entry
  const detailEl = h("div.dbg-detail");
  const showEntry = async (id: number | null) => {
    picked = id;
    root.dataset.detail = String(id !== null);
    for (const el of listEl.querySelectorAll<HTMLElement>(".dbg-row")) el.classList.toggle("sel", Number(el.dataset.id) === id);
    if (id === null) {
      fill(detailEl, empty(t("ui-debug-pick"), "bug"));
      return;
    }
    detailEl.dataset.state = "busy";
    try {
      const e = await api.get<Json>(`/v1/debug/entries/${id}`);
      const g = group(e.kind);
      const b = e.body ?? {};
      const copy = btn(t("ui-copy"), "copy", () => copyText(JSON.stringify(e, null, 2), copy), { kind: "quiet", title: t("ui-debug-copy") });
      const top = h(
        `header.dbg-dh.g-${g}`,
        h("span.dbg-ic", icon(GROUP_ICON.get(g) ?? "dot")),
        h("div.dbg-dt", h("b", e.summary), h("div.dbg-chips", badge(e.kind, "muted"), h("span.muted", fmtDateTime(e.at)), e.user_id ? h("a.chip", { href: `#users/${e.user_id}` }, icon("user"), h("span", userName.get(e.user_id) ?? e.user_id.slice(0, 8))) : null, e.chat_id ? chip(chatName(e.chat_id), { icon: "chat", title: e.chat_id }) : null)),
        copy,
      );
      const body = e.kind === "llm.request" ? llmBody(b) : e.kind === "tool.call" ? toolBody(b) : pretty(b);
      const back = h("div.ud-back", btn(t("ui-back"), "left", () => ctx.go("debug"), { kind: "quiet" }));
      fill(detailEl, back, top, body);
      if (!matchMedia("(prefers-reduced-motion: reduce)").matches) detailEl.animate([{ opacity: 0.4 }, { opacity: 1 }], { duration: 160 });
    } catch (err) {
      fill(detailEl, errorLine(err));
    } finally {
      delete detailEl.dataset.state;
    }
  };
  listEl.addEventListener("click", (e) => {
    const r = (e.target as HTMLElement).closest<HTMLElement>(".dbg-row");
    if (r?.dataset.id) ctx.go(`debug/${r.dataset.id}`);
  });
  const io = new IntersectionObserver((es) => {
    if (es.some((x) => x.isIntersecting) && more && listEl.dataset.state !== "busy") load(false);
  });
  io.observe(moreRow);
  ctx.cleanup(() => io.disconnect());

  const root = h(
    "div.view.debuglog",
    viewHead(t("ui-nav-debug"), "bug", count),
    head,
    h(
      "div.dbg-grid",
      h("aside.dbg-side", card(t("ui-debug-kinds"), { icon: "filter", cls: "scroll" }, groupsEl)),
      card(null, { cls: "fill dbg-list-card" }, filters, listEl, moreRow),
      card(null, { cls: "fill scroll dbg-detail-card" }, detailEl),
    ),
  );
  paintStatus();
  await load(true);
  await showEntry(picked ?? (wide() ? (list[0]?.id ?? null) : null));

  // new entries while it is on, and the size now and then
  let ticks = 0;
  ctx.every(2500, async () => {
    if (document.hidden) return;
    if (status.enabled) await pull();
    if (++ticks % 4 === 0) {
      status = await api.get<Json>("/v1/debug").catch(() => status);
      paintStatus();
    }
  });
  return {
    el: root,
    update: (p) => {
      showEntry(p[0] ? Number(p[0]) : null);
    },
  };
}
