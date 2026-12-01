// The conversation: her card or header, the message list with day
// separators and history paging, her typing paced by `typing_ms`, your
// bubbles with their state, and the composer. Events come from the stream.

import { ApiError, api, errorText } from "@shared/api";
import { serverNow } from "@shared/clock";
import { flash, h, reducedMotion } from "@shared/dom";
import { Stream } from "@shared/events";
import { locale, sameDay, t } from "@shared/i18n";
import { idleVeil } from "@shared/idle";
import { mediaUrl, seedMedia } from "@shared/media";
import { closePopup } from "@shared/popup";
import type { Attachment, EngineEvent, Me, Outbound, Receipt, StoredMessage, UiInfo } from "@shared/types";
import { accountMenu, displayName, isStaff } from "./account";
import { type Item, type SendState, fromStored, render, setState } from "./bubbles";
import { Composer, stickerGrid } from "./composer";
import { allows, stickerList } from "./ext";
import { Her, monogram } from "./her";
import { icon } from "./icons";
import { lightbox } from "./media";
import { menu } from "./sheet";
import type { MediaInfo, Presence } from "./types";

const PAGE = 50;
const GROUP_MS = 5 * 60000;
const MAX_TYPING_MS = 12000;

export interface ChatInit {
  me: Me;
  ui: UiInfo | null;
  name: string;
  timezone: string | null;
  presence: Presence | null;
  chatId: string | null;
  pending: boolean;
  onLogout: () => void;
}

/** A file or sticker of a message being sent. */
interface Draft {
  att: Attachment;
  blob?: Blob;
  name?: string;
  url?: string;
  mediaId?: string;
}

interface Mine extends Item {
  ext: string;
  draft: Draft[];
}

function localId(): string {
  const a = new Uint8Array(12);
  crypto.getRandomValues(a);
  return `wc-${[...a].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
}

function sleep(ms: number): Promise<void> {
  return new Promise((ok) => setTimeout(ok, ms));
}

/** "Today", "Yesterday", a weekday this week, or a date. */
function dayLabel(ms: number): string {
  const d = new Date(ms);
  const now = new Date();
  if (sameDay(ms, now.getTime())) return t("chat-today");
  const y = new Date(now);
  y.setDate(now.getDate() - 1);
  if (sameDay(ms, y.getTime())) return t("chat-yesterday");
  const age = now.getTime() - ms;
  if (age < 6 * 86400000) return d.toLocaleDateString(locale(), { weekday: "long" });
  const year = d.getFullYear() === now.getFullYear() ? undefined : "numeric";
  return d.toLocaleDateString(locale(), { weekday: "short", day: "numeric", month: "long", year });
}

export class ChatView {
  readonly el: HTMLElement;
  private me: Me;
  private items: Item[] = [];
  private list = h("div.list", { role: "log", "aria-live": "polite" });
  private scroller: HTMLElement;
  private top = h("div.top-mark", { "data-state": "more" });
  private empty: HTMLElement;
  private typingRow = h("div.msg.her.typing-row", { hidden: true }, h("div.bubble.typing", { "aria-label": t("chat-typing") }, h("i"), h("i"), h("i")));
  private toBottom: HTMLButtonElement;
  private belowBadge = h("span.badge", { hidden: true });
  private composer: Composer;
  private her: Her;
  private stream: Stream;
  private chatId: string | null;
  private oldestIso: string | null = null;
  private hasMore = true;
  private loadingOlder = false;
  private stick = true;
  private below = 0;
  private unread = 0;
  private queue: Outbound[] = [];
  private draining = false;
  private turnTyping = false;
  private pending: boolean;
  private pendingTimer: number | undefined;
  private photoStrip = h("div.photo-strip");
  private photoSec: HTMLElement;
  private photoIds = "";
  private liveDots: HTMLElement[] = [];
  private observer: IntersectionObserver;
  private resize: ResizeObserver;
  private onVisible = () => this.visible();

  constructor(private o: ChatInit) {
    this.me = o.me;
    this.chatId = o.chatId;
    this.pending = o.pending;
    this.her = new Her(o.name, o.timezone);
    this.her.setPresence(o.presence);

    this.composer = new Composer({
      text: (text) => this.send(text, []),
      photo: (file, caption) => this.send(caption, [{ att: { kind: "image" }, blob: file, name: file.name || "photo", url: URL.createObjectURL(file) }]),
      sticker: (emoji) => this.send("", [{ att: { kind: "sticker", name: emoji } }]),
      voice: (blob, secs, mime) => {
        const ext = mime.includes("ogg") ? "ogg" : mime.includes("mp4") ? "m4a" : "webm";
        this.send("", [{ att: { kind: "audio", name: `voice.${ext}`, description: `${secs} s`, mime }, blob, name: `voice.${ext}`, url: URL.createObjectURL(blob) }]);
      },
    });

    // empty conversation: her, big, and a wave to start
    const wave = h("button.wave", { type: "button", title: "👋" }, "👋");
    wave.addEventListener("click", () => this.send("👋", []));
    this.empty = h("div.empty", { hidden: true }, monogram(o.name, "xl"), h("b", o.name), this.her.presenceLine(), wave);

    this.toBottom = h("button.to-bottom", { type: "button", hidden: true, "aria-label": t("chat-to-latest"), title: t("chat-to-latest") }, icon("down"), this.belowBadge) as HTMLButtonElement;
    this.toBottom.addEventListener("click", () => this.scrollToEnd(true));

    this.scroller = h("div.scroller", this.top, this.empty, this.list, this.typingRow);
    this.scroller.addEventListener("scroll", () => this.onScroll(), { passive: true });

    const main = h("main.conv", this.header(), h("div.stage", this.scroller, this.toBottom), this.composer.el);
    if (allows("image")) this.dropTarget(main);
    this.photoSec = h("section.side-sec", { hidden: true }, h("h3", icon("photo"), h("span", t("chat-her-photos"))), this.photoStrip);
    // Idle: shown as away; any input brings the page back.
    const veil = idleVeil({
      icon: icon("moon"),
      title: t("chat-idle-title"),
      text: t("chat-idle-text", { name: o.name }),
      action: t("chat-idle-back"),
      actionIcon: icon("right"),
      onBack: () => this.stream.wake(),
    });
    this.el = h("div.chat", this.side(), main, veil.el);

    this.observer = new IntersectionObserver((e) => e.some((x) => x.isIntersecting) && void this.loadOlder(), { root: this.scroller, rootMargin: "600px 0px 0px 0px" });
    this.observer.observe(this.top);
    // keyboard opening on phones, window resizes: stay at the end if we were there
    this.resize = new ResizeObserver(() => this.stick && this.scrollToEnd(false));
    this.resize.observe(this.scroller);

    document.addEventListener("visibilitychange", this.onVisible);
    this.el.dataset.pending = String(this.pending);
    this.composer.setWaiting(this.pending);
    if (this.pending) this.pollApproval();

    this.stream = new Stream({
      mine: isStaff(this.me),
      onEvent: (e) => this.onEvent(e),
      onStale: () => void this.resync(),
      onLive: (on) => this.liveDots.forEach((d) => (d.dataset.on = String(on))),
      presence: {
        platform: "webchat",
        minutes: o.ui?.client_idle_minutes ?? 10,
        onIdle: (idle) => {
          this.el.dataset.idle = String(idle);
          this.liveDots.forEach((d) => (d.dataset.idle = String(idle)));
          veil.show(idle);
          if (!idle) this.composer.focus();
        },
      },
    });
    this.updateTitle();
    void this.loadLatest(true);
  }

  // ---- frame --------------------------------------------------------------------

  private accountButton(cls: string, withName: boolean): HTMLElement {
    const name = displayName(this.me);
    const live = h("i.live", { "data-on": "false" });
    this.liveDots.push(live);
    const b = h(`button.${cls}`, { type: "button", "aria-expanded": "false", title: t("chat-account"), "aria-label": t("chat-account") }, h("span.av-wrap", monogram(name, "sm"), live), withName ? h("span.acct-name", h("b", name), h("small", this.me.login ? `@${this.me.login.username}` : "")) : null, withName ? icon("more") : null);
    b.addEventListener("click", () => menu(b, accountMenu(this.me, this.o.ui, this.o.onLogout), "acct-pop"));
    return b;
  }

  /** 1:2: her in a compact header, the account on the right. */
  private header(): HTMLElement {
    return h(
      "header.top",
      monogram(this.o.name, "md"),
      h("div.top-who", h("b", this.o.name), h("span.top-line", this.her.presenceLine(), this.her.localTime(true))),
      this.accountButton("acct-btn", false),
    );
  }

  /** 16:9: her card, her photos, the stickers, and the account at the bottom. */
  private side(): HTMLElement {
    const card = h("section.her-card", monogram(this.o.name, "xl"), h("h2", this.o.name), this.her.presenceLine(), this.her.localTime());
    const stickers = stickerList().length
      ? h(
          "section.side-sec",
          h("h3", icon("sticker"), h("span", t("chat-stickers"))),
          stickerGrid((emoji) => this.send("", [{ att: { kind: "sticker", name: emoji } }]), "dock"),
        )
      : null;
    return h("aside.side", card, h("div.side-scroll", this.photoSec, stickers), this.accountButton("acct-card", true));
  }

  private dropTarget(main: HTMLElement) {
    main.addEventListener("dragover", (e) => {
      if (![...(e.dataTransfer?.items ?? [])].some((i) => i.kind === "file")) return;
      e.preventDefault();
      main.dataset.drop = "true";
    });
    main.addEventListener("dragleave", (e) => {
      if (e.target === main || !main.contains(e.relatedTarget as Node)) delete main.dataset.drop;
    });
    main.addEventListener("drop", (e) => {
      delete main.dataset.drop;
      const f = [...(e.dataTransfer?.files ?? [])].find((x) => x.type.startsWith("image/"));
      if (!f) return;
      e.preventDefault();
      this.composer.stage(f);
    });
  }

  // ---- list ---------------------------------------------------------------------

  private daySep(at: number): HTMLElement {
    return h("div.day", h("span", dayLabel(at)));
  }

  private continues(prev: Item | undefined, it: Item | undefined): boolean {
    return Boolean(prev && it && prev.mine === it.mine && sameDay(prev.at, it.at) && it.at - prev.at < GROUP_MS);
  }

  /** Rebuilds the list from `items`, reusing the elements. */
  private layout() {
    const nodes: Node[] = [];
    let prev: Item | undefined;
    this.items.forEach((it, i) => {
      if (!prev || !sameDay(prev.at, it.at)) nodes.push(this.daySep(it.at));
      const el = it.el ?? render(it);
      el.classList.toggle("cont", this.continues(prev, it));
      el.classList.toggle("tail", !this.continues(it, this.items[i + 1]));
      nodes.push(el);
      prev = it;
    });
    this.list.replaceChildren(...nodes);
    this.paintEmpty();
    this.paintPhotos();
  }

  /** Adds one item; at the end without touching the rest. */
  private add(it: Item, animate: boolean) {
    const last = this.items[this.items.length - 1];
    if (last && it.at < last.at) {
      this.items.push(it);
      this.items.sort((a, b) => a.at - b.at);
      this.layout();
      return;
    }
    this.items.push(it);
    if (!last || !sameDay(last.at, it.at)) this.list.append(this.daySep(it.at));
    const el = render(it);
    const cont = this.continues(last, it);
    el.classList.toggle("cont", cont);
    el.classList.add("tail");
    if (cont) last!.el?.classList.remove("tail");
    if (animate && !reducedMotion()) {
      el.classList.add("in");
      el.addEventListener("animationend", () => el.classList.remove("in"), { once: true });
    }
    this.list.append(el);
    this.paintEmpty();
    this.paintPhotos();
  }

  private paintEmpty() {
    this.empty.hidden = this.items.length > 0 || this.loadingOlder;
    this.top.dataset.state = this.loadingOlder ? "loading" : this.hasMore && this.chatId ? "more" : "start";
  }

  /** Her photos, newest first, in the side card. */
  private paintPhotos() {
    const ids: string[] = [];
    for (let i = this.items.length - 1; i >= 0 && ids.length < 9; i--) {
      const it = this.items[i];
      if (it.mine) continue;
      for (const a of it.atts) if (a.kind === "image" && a.media_id && !ids.includes(a.media_id)) ids.push(a.media_id);
    }
    const key = ids.join(",");
    if (key === this.photoIds) return;
    this.photoIds = key;
    this.photoSec.hidden = ids.length === 0;
    this.photoStrip.replaceChildren(
      ...ids.slice(0, 9).map((id) => {
        const img = h("img", { alt: "" }) as HTMLImageElement;
        const b = h("button.thumb", { type: "button", "aria-label": t("chat-photo") }, img);
        mediaUrl(id).then(
          (u) => (img.src = u),
          () => b.remove(),
        );
        b.addEventListener("click", () => img.src && lightbox(img.src, b));
        return b;
      }),
    );
  }

  private byId(id: string): Item | undefined {
    return this.items.find((x) => x.id === id);
  }

  /** Stored messages into the list; skips ones shown or still being typed. */
  private merge(msgs: StoredMessage[]): number {
    let n = 0;
    for (const m of msgs) {
      if (this.byId(m.id) || this.queue.some((q) => q.id === m.id)) continue;
      if (m.external_id) {
        const mine = this.items.find((x) => (x as Mine).ext === m.external_id);
        if (mine) {
          mine.id = m.id;
          if (mine.state === "sending" || mine.state === "failed") setState(mine, "sent");
          continue;
        }
      }
      this.items.push(fromStored(m));
      n++;
    }
    if (n) this.items.sort((a, b) => a.at - b.at);
    return n;
  }

  /** Your messages before her latest reply count as seen. */
  private markSeenBefore() {
    let seen = false;
    for (let i = this.items.length - 1; i >= 0; i--) {
      const it = this.items[i];
      if (!it.mine) seen = true;
      else if (seen && it.state === "sent") {
        if (it.el) setState(it, "seen");
        else it.state = "seen";
      }
    }
  }

  private markSeen() {
    for (const it of this.items) if (it.mine && it.state === "sent") setState(it, "seen");
  }

  private async page(before: string | null): Promise<StoredMessage[]> {
    const q = new URLSearchParams({ limit: String(PAGE) });
    if (before) q.set("before", before);
    const r = await api.get<{ messages: StoredMessage[] }>(`/v1/chats/${encodeURIComponent(this.chatId!)}/messages?${q}`);
    return r.messages.filter((m) => m.role === "user" || m.role === "assistant").reverse();
  }

  private async loadLatest(first: boolean) {
    if (!this.chatId) {
      this.hasMore = false;
      this.paintEmpty();
      return;
    }
    let msgs: StoredMessage[];
    try {
      msgs = await this.page(null);
    } catch (e) {
      if (!(e instanceof ApiError && e.status === 401)) this.composer.notice(errorText(e), "error");
      return;
    }
    if (first) {
      this.hasMore = msgs.length >= PAGE;
      this.oldestIso = msgs[0]?.created_at ?? null;
    }
    const stick = this.stick;
    const n = this.merge(msgs);
    if (first) this.markSeenBefore();
    if (first || n) this.layout();
    if (first || stick) this.scrollToEnd(false);
    else if (n) this.bump(n);
  }

  private async loadOlder() {
    if (!this.hasMore || this.loadingOlder || !this.chatId || !this.oldestIso) return;
    this.loadingOlder = true;
    this.paintEmpty();
    try {
      const msgs = await this.page(this.oldestIso);
      this.hasMore = msgs.length >= PAGE;
      if (msgs.length) this.oldestIso = msgs[0].created_at;
      const from = this.scroller.scrollHeight - this.scroller.scrollTop;
      if (this.merge(msgs)) {
        this.markSeenBefore();
        this.layout();
        this.scroller.scrollTop = this.scroller.scrollHeight - from;
      }
    } catch {
      // the sentinel asks again when it comes back into view
    } finally {
      this.loadingOlder = false;
      this.paintEmpty();
    }
  }

  // ---- scrolling ------------------------------------------------------------------

  private onScroll() {
    const s = this.scroller;
    const gap = s.scrollHeight - s.scrollTop - s.clientHeight;
    this.stick = gap < 80;
    this.toBottom.hidden = gap < 320;
    if (this.stick && this.below) {
      this.below = 0;
      this.belowBadge.hidden = true;
    }
  }

  private scrollToEnd(smooth: boolean) {
    const s = this.scroller;
    s.scrollTo({ top: s.scrollHeight, behavior: smooth && !reducedMotion() ? "smooth" : "auto" });
    this.stick = true;
  }

  /** New messages arrived while scrolled up: count them on the button. */
  private bump(n: number) {
    this.below += n;
    this.belowBadge.textContent = String(this.below);
    this.belowBadge.hidden = false;
    flash(this.toBottom, "pop");
  }

  private afterAdd(mine: boolean) {
    if (mine || this.stick) this.scrollToEnd(true);
    else this.bump(1);
  }

  // ---- her ------------------------------------------------------------------------

  private setTyping() {
    const on = this.turnTyping || this.draining;
    this.her.setTyping(on);
    if (this.typingRow.hidden === !on) return;
    const stick = this.stick;
    this.typingRow.hidden = !on;
    if (on && stick) this.scrollToEnd(true);
  }

  private onOutbound(m: Outbound) {
    if (m.platform !== "webchat" || m.external_chat_id !== this.me.user_id) return;
    if (!this.chatId) this.chatId = m.chat_id;
    if (this.byId(m.id) || this.queue.some((q) => q.id === m.id)) return;
    this.markSeen();
    this.queue.push(m);
    if (!this.draining) void this.drain();
  }

  /** Her bubbles in order, each after showing her typing for its time. */
  private async drain() {
    this.draining = true;
    this.setTyping();
    while (this.queue.length) {
      const m = this.queue[0];
      await sleep(Math.min(Math.max(m.typing_ms, 400), MAX_TYPING_MS));
      this.queue.shift();
      if (this.byId(m.id)) continue;
      const it: Item = { key: m.id, id: m.id, mine: false, at: serverNow(), text: m.text.trim(), atts: m.attachments ?? [] };
      // the bubble takes the place of the dots
      if (!this.queue.length && !this.turnTyping) this.typingRow.hidden = true;
      this.add(it, true);
      this.afterAdd(false);
      if (document.hidden) {
        this.unread++;
        this.updateTitle();
      }
    }
    this.draining = false;
    this.setTyping();
  }

  private onEvent(e: EngineEvent) {
    switch (e.type) {
      case "message_outbound":
        return this.onOutbound(e.message as Outbound);
      case "typing":
        if (e.platform !== "webchat" || e.external_chat_id !== this.me.user_id) return;
        this.turnTyping = Boolean(e.active);
        if (this.turnTyping) this.markSeen();
        return this.setTyping();
      case "presence":
        if (e.platform === "webchat") this.her.setOnline(Boolean(e.online), serverNow());
        return;
    }
  }

  private async resync() {
    const [pres] = await Promise.allSettled([api.get<Presence[]>("/v1/character/presence"), this.loadLatest(false)]);
    if (pres.status === "fulfilled") this.her.setPresence(pres.value.find((p) => p.platform === "webchat") ?? null);
  }

  // ---- sending --------------------------------------------------------------------

  private send(text: string, draft: Draft[]) {
    if (this.pending) {
      this.composer.setWaiting(true);
      return;
    }
    const item: Mine = {
      key: localId(),
      id: null,
      mine: true,
      at: serverNow(),
      text: text.trim(),
      atts: draft.map((d) => d.att),
      local: draft.map((d) => d.url ?? ""),
      state: "sending",
      ext: "",
      draft,
    };
    item.ext = item.key;
    item.retry = () => {
      setState(item, "sending");
      void this.deliver(item);
    };
    this.add(item, true);
    this.afterAdd(true);
    void this.deliver(item);
  }

  private async deliver(item: Mine) {
    try {
      const atts: Attachment[] = [];
      for (const d of item.draft) {
        if (d.blob && !d.mediaId) {
          const info = await api.upload<MediaInfo>(`/v1/media?name=${encodeURIComponent(d.name ?? "file")}`, d.blob);
          d.mediaId = info.id;
          if (d.url) seedMedia(info.id, d.url);
        }
        atts.push({ ...d.att, media_id: d.mediaId ?? undefined });
      }
      item.atts = atts;
      const r = await api.post<Receipt>("/v1/messages", { platform: "webchat", text: item.text, attachments: atts, external_id: item.ext });
      this.onReceipt(item, r);
    } catch (e) {
      setState(item, "failed");
      if (e instanceof ApiError && e.status === 401) return;
      flash(item.el ?? this.list, "shake");
      const big = e instanceof ApiError && e.status === 413;
      this.composer.notice(big ? t("chat-too-large") : e instanceof ApiError && e.status === 400 ? t("chat-not-taken") : errorText(e), "error");
    }
  }

  private onReceipt(item: Mine, r: Receipt) {
    if (r.chat_id && !this.chatId) {
      this.chatId = r.chat_id;
      this.hasMore = false;
    }
    let st: SendState = "sent";
    if (r.status === "accepted") item.id = r.message_id ?? null;
    if (r.status === "pending" || r.status === "ignored") st = "refused";
    setState(item, st);
    if (st === "refused" && !r.notice) {
      // a sign-up still waiting for approval gets no notice
      void this.checkApproval(true);
      return;
    }
    this.composer.notice(r.notice ?? null, st === "refused" ? (r.status === "pending" ? "wait" : "error") : "info");
  }

  // ---- approval -----------------------------------------------------------------------

  private async checkApproval(fromSend = false) {
    try {
      const me = await api.get<Me>("/v1/auth/me");
      this.me = me;
      const waiting = me.user?.enabled === false;
      if (waiting !== this.pending) this.setPending(waiting);
      else if (fromSend && !waiting) this.composer.notice(t("chat-not-delivered"), "error");
    } catch {
      // next poll
    }
  }

  private setPending(on: boolean) {
    this.pending = on;
    this.el.dataset.pending = String(on);
    this.composer.setWaiting(on);
    if (on) this.pollApproval();
    else {
      clearTimeout(this.pendingTimer);
      this.composer.notice(t("chat-approved"), "info");
      this.composer.focus();
    }
  }

  private pollApproval() {
    clearTimeout(this.pendingTimer);
    this.pendingTimer = window.setTimeout(async () => {
      await this.checkApproval();
      if (this.pending) this.pollApproval();
    }, 15000);
  }

  // ---- page ---------------------------------------------------------------------------

  private visible() {
    if (document.hidden) return;
    if (this.unread) {
      this.unread = 0;
      this.updateTitle();
    }
    if (this.pending) void this.checkApproval();
  }

  private updateTitle() {
    const base = this.o.name || t("chat-title");
    document.title = this.unread ? `(${this.unread}) ${base}` : base;
  }

  stop() {
    this.stream.stop();
    this.her.stop();
    this.observer.disconnect();
    this.resize.disconnect();
    clearTimeout(this.pendingTimer);
    document.removeEventListener("visibilitychange", this.onVisible);
    closePopup();
  }
}
