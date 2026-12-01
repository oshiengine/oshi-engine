import "@shared/tokens.css";
import "@shared/base.css";
import "@shared/controls.css";
import "./style.css";
import { ApiError, api, errorText, setToken, setUnauthorizedHandler, token } from "@shared/api";
import { seed, serverNow } from "@shared/clock";
import { fill, flash, h, wide } from "@shared/dom";
import { Stream } from "@shared/events";
import { loadLocale, t } from "@shared/i18n";
import { idleVeil } from "@shared/idle";
import { closePopup } from "@shared/popup";
import { applyTheme, storedTheme } from "@shared/theme";
import type { EngineEvent, Me, Outbound, Receipt, UiInfo } from "@shared/types";
import { Dock } from "./dock";
import { icon, kindIcon } from "./icons";
import { Avatar } from "./avatar";
import { Toucher } from "@shared/avatar/touch";
import { blocked, signIn } from "./login";
import { live2dHint, menuButton } from "./menu";
import { Backlog, Panel, type PanelKind, mapView } from "./panels";
import { Stage } from "./stage";
import type { Animation } from "@shared/avatar/types";
import type { Line, NovelView } from "./types";

const app = document.getElementById("app")!;
let ui: UiInfo | null = null;
let session: Session | null = null;

/** One signed-in visit: the scene, her, the dialogue and the event stream. */
class Session {
  private stage: Stage;
  private dock: Dock;
  private panel: Panel;
  private backlog: Backlog;
  private live2d: Avatar;
  private stream: Stream;
  private where = h("button.where", { type: "button" });
  private menu: { el: HTMLElement; setLive: (on: boolean) => void };
  private hint: ReturnType<typeof live2dHint>;
  private drawn = false;
  private lineShown = false;
  private shownAt = 0;
  private refreshing = false;
  private again: string | null = null;
  private moodTimer: number | undefined;
  private onResize = () => this.fit();
  private onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape" && this.panel.kind) this.panel.close();
  };

  constructor(
    private me: Me,
    private state: NovelView,
    private herName: string,
  ) {
    this.stage = new Stage(
      (id) => void this.move(id),
      () => void this.refresh("arrived"),
    );
    this.dock = new Dock(
      (on) => this.live2d.setSpeaking(on),
      (text) => this.send(text),
    );
    this.panel = new Panel((kind) => this.onPanel(kind));
    this.backlog = new Backlog(state.chat_id);
    this.backlog.setNames(me.user?.display_name ?? me.login?.username ?? "", herName);
    this.live2d = new Avatar(this.stage.l2dHost, () => this.onLive2d(), me.level === "admin" || me.level === "owner");
    this.menu = menuButton(me, ui, () => void logout());
    this.hint = live2dHint(() => void this.live2d.refresh());
    this.where.addEventListener("click", () => this.toggle("map"));
    this.dock.mapBtn.addEventListener("click", () => this.toggle("map"));
    this.dock.logBtn.addEventListener("click", () => this.toggle("backlog"));

    // Idle: she no longer sees them; any input brings them back.
    const veil = idleVeil({
      icon: icon("away"),
      title: t("novel-idle-title"),
      text: t("novel-idle-text", { name: herName || t("novel-her") }),
      action: t("novel-idle-back"),
      actionIcon: icon("walk"),
      onBack: () => this.stream.wake(),
    });
    app.className = "novel";
    app.replaceChildren(this.stage.el, h("header.top", this.where, h("span.grow"), this.hint.el, this.menu.el), this.dock.el, this.panel.scrim, this.panel.el, veil.el);
    addEventListener("resize", this.onResize);
    addEventListener("keydown", this.onKey);

    // she reacts in the rig at once; the engine tells her
    new Toucher(
      this.stage.el,
      () => {
        const m = this.live2d.mounted;
        const model = this.live2d.info?.model;
        return m && model && this.live2d.info?.enabled ? { m, model } : null;
      },
      (area, gesture) => void api.post("/v1/novel/touch", { area, gesture }).catch(() => undefined),
    );
    this.render(state, "sync");
    this.drawn = true;
    void this.loadHistory();
    void this.live2d.refresh();
    const admin = me.level === "admin" || me.level === "owner";
    this.stream = new Stream({
      mine: admin,
      onEvent: (e) => this.onEvent(e),
      onStale: () => void this.resync(),
      onLive: (on) => this.menu.setLive(on),
      presence: {
        platform: "novel",
        minutes: ui?.client_idle_minutes ?? 10,
        onIdle: (idle) => {
          app.dataset.idle = String(idle);
          veil.show(idle);
        },
      },
    });
  }

  // ---- drawing --------------------------------------------------------------

  private render(v: NovelView, reason: string) {
    const prev = this.drawn ? this.state : null;
    this.state = v;
    const animate = this.drawn && reason !== "sync";
    this.stage.render(v, this.herName, this.live2d.ready, animate);
    const s = v.scene;
    fill(this.where, s ? kindIcon(s.kind) : icon("other"), h("span", s?.name ?? t("novel-no-scene")), v.night ? icon("moon", "night") : null, icon("map", "go"));
    this.where.title = t("novel-map");
    if (animate && prev?.scene?.id !== s?.id) flash(this.where, "pop");
    const hears = v.her.present && !v.her.asleep;
    this.dock.setHer(this.herName, hears);
    if (hears) this.dock.setNotice(null);
    this.live2d.setPresent(v.her.present);
    this.live2d.setMood(v.her.mood.dominant);
    if (this.panel.kind === "map") this.openMap();
    this.fit();
  }

  /** Centre of the free stage: a side panel on 16:9 takes the right part. */
  private fit() {
    const tall = !wide();
    let cx = 0.5;
    if (!tall && this.panel.kind) {
      const pw = this.panel.el.getBoundingClientRect().width + 24;
      cx = Math.max(0.25, (innerWidth - pw) / 2 / innerWidth);
    }
    this.panel.scrim.hidden = !this.panel.kind || !tall;
    this.stage.setCentre(cx);
    this.live2d.fit({ tall, cx });
  }

  private onLive2d() {
    this.hint.update(this.me, ui, this.live2d.info);
    this.stage.live2d(this.live2d.ready);
    this.fit();
  }

  // ---- panels ---------------------------------------------------------------

  private toggle(kind: PanelKind) {
    if (this.panel.kind === kind) return this.panel.close();
    if (kind === "map") this.openMap();
    else {
      this.panel.open("backlog", t("novel-backlog"), "backlog", this.backlog.el);
      requestAnimationFrame(() => this.backlog.toEnd());
    }
  }

  private openMap() {
    this.panel.open(
      "map",
      t("novel-map"),
      "map",
      mapView(this.state, this.herName, (id, card) => void this.move(id, card)),
    );
  }

  private onPanel(kind: PanelKind | null) {
    this.dock.mapBtn.setAttribute("aria-pressed", String(kind === "map"));
    this.dock.logBtn.setAttribute("aria-pressed", String(kind === "backlog"));
    app.dataset.panel = kind ?? "";
    this.fit();
  }

  // ---- actions --------------------------------------------------------------

  private async move(scene: string, card?: HTMLElement) {
    if (card) card.dataset.state = "busy";
    try {
      const v = await api.post<NovelView>("/v1/novel/move", { scene });
      this.render(v, "user_moved");
      if (!wide()) this.panel.close();
    } catch (e) {
      if (card?.isConnected) flash(card, "shake");
      this.dock.setNotice(e instanceof ApiError && e.status === 403 ? t("novel-cannot-go") : errorText(e), "error");
      this.stage.resetAway();
      // the picker may be out of date
      void this.refresh("sync");
    } finally {
      if (card) delete card.dataset.state;
    }
  }

  private async send(text: string) {
    let r: Receipt;
    try {
      r = await api.post<Receipt>("/v1/messages", { platform: "novel", text });
    } catch (e) {
      this.dock.setNotice(errorText(e), "error");
      throw e;
    }
    this.lineShown = true;
    this.shownAt = serverNow();
    if (r.status === "accepted" || r.status === "duplicate") {
      this.backlog.add({ id: r.message_id ?? `local-${Date.now()}`, role: "user", content: text, created_at: new Date(serverNow()).toISOString() });
    }
    this.dock.setNotice(r.notice ?? null);
  }

  // ---- engine events --------------------------------------------------------

  private onEvent(e: EngineEvent) {
    const chat = this.state.chat_id;
    switch (e.type) {
      case "message_outbound": {
        const m = e.message as Outbound | undefined;
        if (!m || m.chat_id !== chat) return;
        this.lineShown = true;
        this.shownAt = serverNow();
        this.dock.her(m.text, m.typing_ms);
        this.backlog.add({ id: m.id, role: "assistant", content: m.text, created_at: new Date(serverNow()).toISOString() });
        // her mood may have moved with the line
        clearTimeout(this.moodTimer);
        this.moodTimer = window.setTimeout(() => void this.refresh("mood"), 2500);
        return;
      }
      case "typing":
        if (e.platform === "novel" && e.external_chat_id === this.state.user_id) this.dock.setTyping(Boolean(e.active));
        return;
      case "scene_changed":
        if (e.chat_id === chat) void this.refresh(String(e.reason ?? "time"));
        return;
      case "animation":
        if (e.chat_id === chat) this.live2d.play(e as unknown as Animation);
        return;
      case "avatar_changed":
        void this.live2d.refresh();
        return;
    }
  }

  /** Fetches the state again; overlapping calls fold into one more. */
  private async refresh(reason: string) {
    if (this.refreshing) {
      this.again = reason;
      return;
    }
    this.refreshing = true;
    try {
      this.render(await api.get<NovelView>("/v1/novel/state"), reason);
    } catch (e) {
      if (e instanceof ApiError && e.status === 403) showBlocked(t("novel-off"));
    } finally {
      this.refreshing = false;
      const r = this.again;
      this.again = null;
      if (r) void this.refresh(r);
    }
  }

  /** After a reconnect: what changed meanwhile, and lines missed. */
  private async resync() {
    await this.refresh("reconnect");
    void this.live2d.refresh();
    await this.loadHistory();
  }

  private async loadHistory() {
    try {
      await this.backlog.latest();
    } catch {
      return;
    }
    const last: Line | undefined = this.backlog.last();
    if (!last) return;
    const at = Date.parse(last.created_at);
    if (this.lineShown && at <= this.shownAt) return;
    this.lineShown = true;
    this.shownAt = at;
    this.dock.showStatic(last.role === "assistant" ? "her" : "you", last.content);
  }

  stop() {
    this.stream.stop();
    this.live2d.stop();
    clearTimeout(this.moodTimer);
    removeEventListener("resize", this.onResize);
    removeEventListener("keydown", this.onKey);
    closePopup();
  }
}

// ---- boot ---------------------------------------------------------------------

function endSession() {
  session?.stop();
  session = null;
  delete app.dataset.panel;
  delete app.dataset.idle;
}

async function logout() {
  await api.post("/v1/auth/logout").catch(() => undefined);
  setToken(null);
  endSession();
  showSignIn(false);
}

function showSignIn(setupNeeded: boolean) {
  endSession();
  document.title = t("novel-title");
  app.className = "novel-auth";
  app.replaceChildren(signIn(ui, setupNeeded, () => void enter()));
}

function showBlocked(text: string, retry?: () => void) {
  endSession();
  app.className = "novel-auth";
  app.replaceChildren(blocked(text, () => void logout(), ui, retry));
}

async function enter() {
  let me: Me;
  try {
    me = await api.get<Me>("/v1/auth/me");
  } catch (e) {
    if (e instanceof ApiError && e.status === 401) return;
    return showBlocked(errorText(e), () => void enter());
  }
  if (!me.user_id) return showBlocked(t("novel-no-user"));
  const sentAt = Date.now();
  const [state, profile] = await Promise.allSettled([api.get<NovelView>("/v1/novel/state"), api.get<{ name: string }>("/v1/character/profile")]);
  if (state.status === "rejected") {
    const e = state.reason;
    if (e instanceof ApiError && e.status === 401) return;
    if (e instanceof ApiError && e.status === 403) return showBlocked(t("novel-off"));
    return showBlocked(errorText(e), () => void enter());
  }
  seed(state.value.server_now, sentAt);
  const name = profile.status === "fulfilled" ? profile.value.name : "";
  document.title = name ? `${name} · ${t("novel-title")}` : t("novel-title");
  endSession();
  session = new Session(me, state.value, name);
}

async function boot() {
  applyTheme(storedTheme());
  await loadLocale((navigator.language || "en").split("-")[0]).catch(() => undefined);
  ui = await api.publicGet<UiInfo>("/v1/ui").catch(() => null);
  setUnauthorizedHandler(() => {
    setToken(null);
    showSignIn(false);
  });
  if (token()) return enter();
  const setup = await api.publicGet<{ needed: boolean }>("/v1/auth/setup").catch(() => ({ needed: false }));
  showSignIn(setup.needed);
}

void boot();
