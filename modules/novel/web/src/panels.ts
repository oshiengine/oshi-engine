// Places (where to go) and the backlog (what was said). On 16:9 they open
// as a side panel and the stage makes room; on 1:2 as a bottom sheet.

import { api, errorText } from "@shared/api";
import { fill, flash, h, reducedMotion, wide } from "@shared/dom";
import { fmtDay, fmtTime, t } from "@shared/i18n";
import type { StoredMessage } from "@shared/types";
import { icon, kindIcon } from "./icons";
import { backdrop } from "./stage";
import { lineNodes } from "./text";
import type { Line, NovelView, PickerScene } from "./types";

export type PanelKind = "map" | "backlog";

const PAGE = 40;

export class Panel {
  readonly el: HTMLElement;
  readonly scrim = h("div.scrim", { hidden: true });
  private title = h("h2");
  private body = h("div.panel-body");
  kind: PanelKind | null = null;

  constructor(private onToggle: (kind: PanelKind | null) => void) {
    const close = h("button.tool", { type: "button", title: t("novel-close"), "aria-label": t("novel-close") }, icon("x"));
    close.addEventListener("click", () => this.close());
    this.scrim.addEventListener("click", () => this.close());
    this.el = h("aside.panel", { hidden: true, role: "dialog" }, h("header.panel-h", h("span.grab"), this.title, close), this.body);
  }

  open(kind: PanelKind, title: string, ic: string, content: HTMLElement) {
    const was = this.kind;
    this.kind = kind;
    fill(this.title, icon(ic), h("span", title));
    fill(this.body, content);
    this.el.dataset.kind = kind;
    if (was) return this.onToggle(kind);
    this.el.hidden = false;
    this.scrim.hidden = wide();
    if (!reducedMotion()) {
      const from = wide() ? "translateX(calc(100% + 24px))" : "translateY(100%)";
      this.el.animate([{ transform: from }, { transform: "none" }], { duration: 220, easing: "cubic-bezier(.2,.8,.2,1)" });
    }
    this.onToggle(kind);
  }

  close() {
    if (!this.kind) return;
    this.kind = null;
    this.scrim.hidden = true;
    this.onToggle(null);
    if (reducedMotion()) {
      this.el.hidden = true;
      return;
    }
    const to = wide() ? "translateX(calc(100% + 24px))" : "translateY(100%)";
    this.el.animate([{ transform: "none" }, { transform: to }], { duration: 180, easing: "ease-in" }).finished.then(
      () => {
        if (!this.kind) this.el.hidden = true;
      },
      () => undefined,
    );
  }
}

// ---- places --------------------------------------------------------------------

export function mapView(v: NovelView, herName: string, onMove: (id: string, card: HTMLElement) => void): HTMLElement {
  const cards = v.scenes.map((s) => placeCard(s, v.night, herName, onMove));
  return h("div.places", ...cards);
}

function placeCard(s: PickerScene, night: boolean, herName: string, onMove: (id: string, card: HTMLElement) => void): HTMLElement {
  const url = night ? (s.background_night_url ?? s.background_url) : s.background_url;
  const thumb = backdrop(url, s.kind, night);
  thumb.classList.add("thumb");
  const marks = h(
    "span.marks",
    s.here ? h("span.mark.you", { title: t("novel-here-you") }, icon("user")) : null,
    s.her_here ? h("span.mark.she", { title: t("novel-here-her", { name: herName }) }, icon("heart")) : null,
  );
  const card = h(
    "button.place",
    {
      type: "button",
      "data-here": String(s.here),
      "data-her": String(s.her_here),
      "aria-current": s.here ? "location" : undefined,
      title: s.here ? t("novel-here-you") : t("novel-walk", { place: s.name }),
    },
    h("span.thumb-wrap", thumb, marks),
    h("span.place-l", kindIcon(s.kind), h("span.place-n", s.name), s.public ? null : icon("lock", "priv")),
    // How far it is, so a long trip is no surprise.
    s.minutes && s.mode ? h("span.place-far", { title: t(`ui-travel-mode-${s.mode}`) }, icon(s.mode), t("novel-trip-min", { n: s.minutes })) : null,
  );
  card.addEventListener("click", () => {
    if (s.here || card.dataset.state === "busy") return;
    onMove(s.id, card);
  });
  return card;
}

// ---- backlog -------------------------------------------------------------------

export class Backlog {
  /** Oldest first. */
  messages: Line[] = [];
  private done = false;
  private loadingOlder = false;
  private list = h("div.log-list");
  private earlier: HTMLButtonElement;
  private err = h("div.log-err");
  readonly el: HTMLElement;
  private youName = "";
  private herName = "";

  constructor(private chatId: string) {
    this.earlier = h("button.earlier", { type: "button" }, icon("up"), h("span", t("novel-earlier"))) as HTMLButtonElement;
    this.earlier.addEventListener("click", () => void this.older());
    this.el = h("div.log", this.earlier, this.err, this.list);
  }

  setNames(you: string, her: string) {
    this.youName = you;
    this.herName = her;
  }

  /** One page, oldest first. */
  private async page(before?: string): Promise<StoredMessage[]> {
    const q = new URLSearchParams({ limit: String(PAGE) });
    if (before) q.set("before", before);
    const r = await api.get<{ messages: StoredMessage[] }>(`/v1/chats/${encodeURIComponent(this.chatId)}/messages?${q}`);
    return r.messages.filter((m) => m.role !== "system").reverse();
  }

  /** Newest page; merges with what is already here. */
  async latest(): Promise<void> {
    const page = await this.page();
    const known = new Set(this.messages.map((m) => m.id));
    const fresh = page.filter((m) => !known.has(m.id));
    if (!this.messages.length) {
      this.messages = page;
      // pages leave engine notes out, so they can come back a little short
      this.done = page.length < PAGE / 2;
    } else if (fresh.length) {
      this.messages = [...this.messages, ...fresh].sort((a, b) => a.created_at.localeCompare(b.created_at));
    }
    this.paint();
  }

  private async older() {
    if (this.done || this.loadingOlder || !this.messages.length) return;
    this.loadingOlder = true;
    this.earlier.dataset.state = "busy";
    const top = this.list.firstElementChild;
    try {
      const page = await this.page(this.messages[0].created_at);
      if (!page.length) this.done = true;
      this.messages = [...page, ...this.messages];
      this.err.replaceChildren();
      const keep = top ? top.getBoundingClientRect().top : 0;
      this.paint();
      // keep the line that was on top in place
      if (top?.isConnected) this.el.parentElement?.scrollBy(0, top.getBoundingClientRect().top - keep);
    } catch (e) {
      this.err.replaceChildren(h("div.err", icon("alert"), h("span", errorText(e))));
    } finally {
      this.loadingOlder = false;
      delete this.earlier.dataset.state;
    }
  }

  add(m: Line) {
    if (this.messages.some((x) => x.id === m.id)) return;
    this.messages.push(m);
    const row = this.row(m, this.messages[this.messages.length - 2]);
    if (this.el.isConnected) {
      const sc = this.el.parentElement;
      const atEnd = sc ? sc.scrollHeight - sc.scrollTop - sc.clientHeight < 40 : true;
      this.list.append(...row);
      flash(row[row.length - 1], "rise");
      if (atEnd && sc) sc.scrollTop = sc.scrollHeight;
    } else this.list.append(...row);
  }

  last(): Line | undefined {
    return this.messages[this.messages.length - 1];
  }

  private row(m: Line, prev?: Line): HTMLElement[] {
    const out: HTMLElement[] = [];
    const day = fmtDay(m.created_at);
    if (!prev || fmtDay(prev.created_at) !== day) out.push(h("div.day", day));
    const her = m.role === "assistant";
    out.push(
      h(
        "div.msg",
        { "data-who": her ? "her" : "you" },
        h("div.msg-h", h("b", her ? this.herName : this.youName || t("novel-you")), h("time", { datetime: m.created_at }, fmtTime(m.created_at))),
        h("p.msg-t", ...lineNodes(m.content)),
      ),
    );
    return out;
  }

  paint() {
    const rows: HTMLElement[] = [];
    this.messages.forEach((m, i) => rows.push(...this.row(m, this.messages[i - 1])));
    this.list.replaceChildren(...rows);
    this.earlier.hidden = this.done || this.messages.length === 0;
    if (!this.messages.length) this.list.append(h("div.log-empty", icon("backlog"), h("span", t("novel-backlog-empty"))));
  }

  /** Scrolls to the newest line. */
  toEnd() {
    const sc = this.el.parentElement;
    if (sc) sc.scrollTop = sc.scrollHeight;
  }
}
