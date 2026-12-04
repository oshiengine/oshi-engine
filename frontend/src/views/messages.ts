// Messages: every line in and out, on every app and with everyone, newest
// first. Filters at the top; a tap opens the chat around that line (a
// panel on 16:9, a sheet on 1:2).

import { api, qs } from "@shared/api";
import { debounce, fill, flash, h, input, wide } from "@shared/dom";
import { fmtDay, fmtTime, t } from "@shared/i18n";
import { closePopup, popup } from "@shared/popup";
import { avatar, btn, card, empty, errorLine, segmented } from "../components/controls";
import { platformIcon } from "../components/people";
import { icon } from "../icons";
import { type ViewCtx, type ViewResult, viewHead } from "../view";

type Json = any;
type Dir = "" | "in" | "out" | "engine";

const PAGE = 60;

/** Who a line is from, as a chip of avatar and name. */
function who(m: Json, her: string): HTMLElement {
  if (m.direction === "engine") return h("span.ml-who.engine", icon("bolt"), h("span", t("ui-messages-engine")));
  if (m.direction === "out") {
    const to = m.chat_kind === "private" ? m.user_name : null;
    return h("span.ml-who.her", avatar(her, "her"), h("span", her), to ? h("span.ml-to", icon("right"), to) : null);
  }
  const name = m.user_name ?? "?";
  return h("span.ml-who", avatar(name, m.user_id ?? name), h("span", name));
}

function dayKey(iso: string): string {
  return new Date(iso).toDateString();
}

export async function messages(ctx: ViewCtx): Promise<ViewResult> {
  const [users, chats, profile] = await Promise.all([
    api.get<Json[]>("/v1/users").catch(() => []),
    api.get<Json[]>("/v1/chats").catch(() => []),
    api.get<Json>("/v1/character/profile").catch(() => ({})),
  ]);
  const her: string = profile.name || t("ui-messages-her");
  const chatById = new Map<string, Json>(chats.map((c: Json) => [c.id, c]));
  const userName = new Map<string, string>(users.map((u: Json) => [u.user.id, u.user.display_name]));
  const platforms = [...new Set(chats.map((c: Json) => String(c.platform)))].sort();

  // filters
  const f = { user: "", platform: "", chat: "", direction: "" as Dir, hide_engine: false, q: "", to: "" };
  let list: Json[] = [];
  let more = false;
  let picked: string | null = ctx.params[0] ?? null;

  const count = h("span.count");
  const listEl = h("div.ml-list");
  const moreBtn = btn(t("ui-messages-older"), "down", () => load(false), { kind: "quiet" });
  const moreRow = h("div.ml-more", moreBtn);
  const ctxEl = h("div.ml-ctx");

  const chatLabel = (id: string) => {
    const c = chatById.get(id);
    if (!c) return id.slice(0, 8);
    if (c.title) return c.title;
    const u = c.user_id ? userName.get(c.user_id) : null;
    return u ?? c.external_id;
  };

  const sel = (ic: string, title: string, options: [string, string][], onChange: (v: string) => void) => {
    const s = h("select", { "aria-label": title, title }, ...options.map(([v, l]) => h("option", { value: v }, l))) as HTMLSelectElement;
    s.addEventListener("change", () => onChange(s.value));
    return Object.assign(h("label.sel.ml-f", icon(ic), s), { select: s });
  };
  const userSel = sel("user", t("ui-messages-person"), [["", t("ui-messages-everyone")], ...users.map((u: Json) => [u.user.id, u.user.display_name] as [string, string])], (v) => {
    f.user = v;
    reload();
  });
  const platformSel = sel("chat", t("ui-messages-app"), [["", t("ui-messages-every-app")], ...platforms.map((p) => [p, p] as [string, string])], (v) => {
    f.platform = v;
    reload();
  });
  const chatSel = sel("message", t("ui-messages-chat"), [["", t("ui-messages-every-chat")], ...chats.map((c: Json) => [c.id, `${c.platform} · ${chatLabel(c.id)}`] as [string, string])], (v) => {
    f.chat = v;
    reload();
  });
  const dirSeg = segmented<Dir>(
    [
      { value: "", label: t("ui-all") },
      { value: "in", icon: "msg_in", title: t("ui-messages-in") },
      { value: "out", icon: "msg_out", title: t("ui-messages-out") },
      { value: "engine", icon: "bolt", title: t("ui-messages-engine-rows") },
    ],
    "",
    (v) => {
      f.direction = v;
      hideBtn.disabled = v === "engine";
      reload();
    },
    { cls: "ml-dir" },
  );
  const hideBtn = h("button.chip.pickable.ml-hide", { type: "button", "aria-pressed": "false", title: t("ui-messages-hide-engine-hint") }, icon("eyeOff"), h("span", t("ui-messages-hide-engine"))) as HTMLButtonElement;
  hideBtn.addEventListener("click", () => {
    f.hide_engine = !f.hide_engine;
    hideBtn.setAttribute("aria-pressed", String(f.hide_engine));
    reload();
  });
  const search = input({ type: "search", placeholder: t("ui-messages-search"), "aria-label": t("ui-messages-search") });
  search.addEventListener("input", debounce(() => {
    f.q = search.value.trim();
    reload();
  }, 250));
  const until = input({ type: "date", title: t("ui-messages-until"), "aria-label": t("ui-messages-until") });
  until.addEventListener("change", () => {
    f.to = until.value ? new Date(`${until.value}T23:59:59.999`).toISOString() : "";
    reload();
  });
  const filters = h("div.ml-filters", h("label.ml-search", icon("search"), search), userSel, platformSel, chatSel, dirSeg, hideBtn, h("label.sel.ml-f", icon("calendar"), until));

  const query = (extra: Record<string, string | number>) =>
    qs({ user: f.user, platform: f.platform, chat: f.chat, direction: f.direction, hide_engine: f.hide_engine ? "true" : "", q: f.q, to: f.to, ...extra });

  const row = (m: Json) => {
    const c = chatById.get(m.chat_id);
    const group = m.chat_kind !== "private";
    const r = h(
      `button.ml-row.d-${m.direction}${m.id === picked ? ".sel" : ""}`,
      { type: "button", "data-id": m.id, title: fmtTime(m.created_at) },
      h("span.ml-time", fmtTime(m.created_at)),
      h("span.ml-pf", { title: m.platform }, icon(platformIcon(m.platform))),
      who(m, her),
      group ? h("span.ml-chat", { title: t("ui-messages-group") }, icon("users"), m.chat_title ?? c?.external_id ?? "") : null,
      h("span.ml-text", m.content || (m.meta?.attachments?.length ? t("ui-messages-attachment") : "")),
    );
    return r;
  };

  const paint = (fresh: string[] = []) => {
    count.textContent = String(list.length) + (more ? "+" : "");
    if (!list.length) {
      fill(listEl, empty(t("ui-messages-none"), "message"));
      moreRow.hidden = true;
      return;
    }
    const out: HTMLElement[] = [];
    let day = "";
    for (const m of list) {
      const d = dayKey(m.created_at);
      if (d !== day) {
        day = d;
        out.push(h("div.ml-day", fmtDay(m.created_at)));
      }
      out.push(row(m));
    }
    fill(listEl, out);
    moreRow.hidden = !more;
    for (const id of fresh) {
      const el = listEl.querySelector(`.ml-row[data-id="${id}"]`);
      if (el) flash(el, "restored");
    }
  };

  let seq = 0;
  /** Fresh list from the top, or the next page down. */
  const load = async (top: boolean) => {
    const mine = ++seq;
    const before = top ? undefined : list[list.length - 1]?.id;
    listEl.dataset.state = "busy";
    try {
      const v = await api.get<Json>(`/v1/logs/messages${query({ limit: PAGE, before: before ?? "" })}`);
      if (mine !== seq) return;
      list = top ? v.messages : [...list, ...v.messages];
      more = v.more;
      paint();
    } catch (e) {
      fill(listEl, errorLine(e));
    } finally {
      if (mine === seq) delete listEl.dataset.state;
    }
  };
  const reload = () => {
    listEl.scrollTop = 0;
    load(true);
  };

  /** New lines since the newest one shown. */
  const pull = async () => {
    if (!list.length || listEl.dataset.state === "busy") return;
    const v = await api.get<Json>(`/v1/logs/messages${query({ limit: 200, after: list[0].id })}`).catch(() => null);
    if (!v?.messages?.length) return;
    const known = new Set(list.map((m) => m.id));
    const fresh = v.messages.filter((m: Json) => !known.has(m.id));
    if (!fresh.length) return;
    list = [...fresh, ...list];
    paint(fresh.map((m: Json) => m.id));
  };

  // the chat around one line
  const ctxList = h("div.ml-bubbles");
  let around: Json[] = [];
  let ctxChat = "";
  const bubble = (m: Json) => {
    const name = m.direction === "out" ? her : m.direction === "engine" ? t("ui-messages-engine") : (m.user_name ?? "?");
    return h(
      `div.mb.d-${m.direction}${m.id === picked ? ".here" : ""}`,
      { "data-id": m.id },
      m.direction === "engine" ? icon("bolt") : null,
      h("div.mb-body", m.direction === "engine" ? null : h("b.mb-name", name), h("div.mb-text", m.content), h("span.mb-time", fmtTime(m.created_at))),
    );
  };
  const paintCtx = () => {
    const out: HTMLElement[] = [];
    let day = "";
    for (const m of around) {
      const d = dayKey(m.created_at);
      if (d !== day) {
        day = d;
        out.push(h("div.ml-day", fmtDay(m.created_at)));
      }
      out.push(bubble(m));
    }
    fill(ctxList, out);
  };
  const earlier = btn(t("ui-messages-earlier"), "up", async () => {
    const v = await api.get<Json>(`/v1/logs/messages${qs({ chat: ctxChat, before: around[0]?.id, limit: 30 })}`);
    around = [...v.messages.reverse(), ...around];
    earlier.hidden = !v.more;
    const first = ctxList.firstElementChild;
    paintCtx();
    first?.scrollIntoView({ block: "start" });
  }, { kind: "quiet" });
  const later = btn(t("ui-messages-later"), "down", async () => {
    const v = await api.get<Json>(`/v1/logs/messages${qs({ chat: ctxChat, after: around[around.length - 1]?.id, limit: 30 })}`);
    around = [...around, ...v.messages.reverse()];
    later.hidden = !v.more;
    paintCtx();
  }, { kind: "quiet" });

  const openCtx = async (id: string | null) => {
    picked = id;
    for (const el of listEl.querySelectorAll(".ml-row")) el.classList.toggle("sel", (el as HTMLElement).dataset.id === id);
    root.dataset.ctx = String(Boolean(id));
    if (!id) {
      closePopup();
      fill(ctxEl, empty(t("ui-messages-pick"), "message"));
      return;
    }
    const m = list.find((x) => x.id === id);
    if (!m) {
      // a link to a line that is not loaded under these filters
      fill(ctxEl, empty(t("ui-messages-pick"), "message"));
      return;
    }
    try {
      ctxChat = m.chat_id;
      const [b, a] = await Promise.all([
        api.get<Json>(`/v1/logs/messages${qs({ chat: ctxChat, before: id, limit: 12 })}`),
        api.get<Json>(`/v1/logs/messages${qs({ chat: ctxChat, after: id, limit: 12 })}`),
      ]);
      around = [...b.messages.reverse(), m, ...a.messages.reverse()];
      earlier.hidden = !b.more;
      later.hidden = !a.more;
    } catch (e) {
      fill(ctxEl, errorLine(e));
      return;
    }
    const c = chatById.get(ctxChat);
    const person = c?.user_id ?? null;
    const head = h(
      "header.ml-ctx-h",
      h("span.ml-pf", icon(platformIcon(m.platform))),
      h("div.ml-ctx-t", h("b", chatLabel(ctxChat)), h("span.muted", `${m.platform} · ${t(c?.kind === "private" ? "ui-messages-private" : "ui-messages-group")}`)),
      h("span.grow"),
      person ? h("a.btn.quiet.icon-only", { href: `#users/${person}`, title: t("ui-messages-open-person"), "aria-label": t("ui-messages-open-person") }, icon("user")) : null,
      btn(null, "filter", () => {
        chatSel.select.value = ctxChat;
        f.chat = ctxChat;
        reload();
      }, { kind: "quiet", title: t("ui-messages-only-chat") }),
      btn(null, "x", () => ctx.go("messages"), { kind: "quiet", title: t("ui-close") }),
    );
    const body = h("div.ml-ctx-body", head, h("div.ml-ctx-scroll", earlier, ctxList, later));
    paintCtx();
    if (wide()) {
      fill(ctxEl, body);
      if (!matchMedia("(prefers-reduced-motion: reduce)").matches) body.animate([{ opacity: 0, transform: "translateX(8px)" }, { opacity: 1, transform: "none" }], { duration: 180 });
    } else {
      const anchor = listEl.querySelector<HTMLElement>(`.ml-row[data-id="${id}"]`) ?? listEl;
      closePopup();
      popup(anchor, () => {
        const scrim = h("div.pop-scrim");
        const el = h("div.pop.ml-sheet", { role: "dialog" }, body);
        scrim.addEventListener("click", () => ctx.go("messages"));
        document.body.append(scrim, el);
        return {
          el,
          remove: () => {
            el.remove();
            scrim.remove();
            if (picked && location.hash.startsWith("#messages/")) history.replaceState(null, "", "#messages");
            picked = null;
            for (const r of listEl.querySelectorAll(".ml-row.sel")) r.classList.remove("sel");
          },
        };
      });
    }
    requestAnimationFrame(() => ctxList.querySelector(".mb.here")?.scrollIntoView({ block: "center" }));
  };

  listEl.addEventListener("click", (e) => {
    const r = (e.target as HTMLElement).closest<HTMLElement>(".ml-row");
    if (r?.dataset.id) ctx.go(`messages/${r.dataset.id}`);
  });
  // the next page when the end comes near
  const io = new IntersectionObserver((es) => {
    if (es.some((x) => x.isIntersecting) && more && listEl.dataset.state !== "busy") load(false);
  });
  io.observe(moreRow);
  ctx.cleanup(() => {
    io.disconnect();
    closePopup();
  });

  const root = h(
    "div.view.msglog",
    viewHead(t("ui-nav-messages"), "log", count),
    filters,
    h("div.ml-grid", card(null, { cls: "fill ml-card" }, listEl, moreRow), h("aside.ml-side", ctxEl)),
  );
  await load(true);
  await openCtx(picked);

  // her lines arrive as events; theirs are picked up every few seconds
  ctx.on("message_outbound", () => pull());
  ctx.every(5000, () => {
    if (!document.hidden) pull();
  });
  return {
    el: root,
    update: (p) => {
      openCtx(p[0] ?? null);
    },
  };
}

