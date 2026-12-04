import "@shared/tokens.css";
import "@shared/base.css";
import "@shared/controls.css";
import "./style.css";
import { ApiError, api, setToken, setUnauthorizedHandler, token } from "@shared/api";
import { fill, flash, h, reducedMotion } from "@shared/dom";
import { fmtDate, loadLocale, t } from "@shared/i18n";
import { closePopup } from "@shared/popup";
import { applyTheme, storedTheme, themePicker } from "@shared/theme";
import { act, avatar, badge, btn, errorLine } from "./components/controls";
import { passwordField } from "./components/password";
import { openPopover } from "./components/popover";
import { countdown } from "./components/time";
import { flushPending } from "./components/undo";
import { onEvent, onLive, startEvents, stopEvents } from "./events";
import { icon } from "./icons";
import { can, clearMe, levelAtLeast, loadMe, loadUi, me, ui } from "./session";
import type { ViewCtx, ViewResult } from "./view";
import { PAGES, type Page } from "./views";
import { loginScreen, setupScreen } from "./views/auth";

const app = document.getElementById("app")!;

function visiblePages(): Page[] {
  return PAGES.filter((p) => (p.owner ? levelAtLeast("owner") : p.admin ? levelAtLeast("admin") : !p.scope || can(p.scope)));
}

const PART_ICON: Record<string, string> = { chat: "chat", novel: "novel" };

// ---- account panel -------------------------------------------------------------

function accountPanel(): HTMLElement {
  const m = me!;
  const who = m.login?.username ?? m.name;
  const pwHost = h("div.acc-pw");
  const changePw = m.session
    ? btn(t("ui-account-change-password"), "key", () => {
        if (pwHost.childElementCount) return fill(pwHost);
        const cur = passwordField({ placeholder: t("ui-account-current"), autocomplete: "current-password" });
        const next = passwordField({ placeholder: t("ui-account-new"), autocomplete: "new-password", meter: true });
        const save = btn(t("ui-save"), "check", () => {
          if (!next.valid()) return flash(next.el, "shake");
          act(save, async () => {
            try {
              // a wrong current password answers 401 without ending this session
              const r = await api.post<{ revoked_sessions: number }>("/v1/auth/password", { current: cur.input.value, new: next.input.value }, { token: token() ?? "" });
              fill(pwHost, h("div.ok-line", icon("check"), h("span", t("ui-account-password-changed", { n: r.revoked_sessions }))));
            } catch (e) {
              if (e instanceof ApiError && e.status === 401) {
                flash(cur.input, "shake");
                throw new ApiError(401, "wrong_current", e.message);
              }
              throw e;
            }
          }, pwHost);
        }, { kind: "primary" });
        fill(pwHost, cur.boxed(icon("lock")), next.boxed(icon("key")), h("div.row-end", save));
        cur.input.focus();
      }, { kind: "ghost" })
    : null;
  const out = btn(t("ui-logout"), "logout", async () => {
    if (me?.session) await api.post("/v1/auth/logout").catch(() => undefined);
    signOut();
  }, { kind: "danger" });
  const until = m.expires_at
    ? h("div.acc-until", icon("hourglass"), h("span.muted", t("ui-account-until")), new Date(m.expires_at).getTime() - Date.now() < 2 * 86400000 ? countdown(m.expires_at) : h("b", fmtDate(m.expires_at)))
    : null;
  return h(
    "div.acc",
    h("div.acc-top", avatar(who, m.login?.id ?? m.key_id), h("div", h("b", who), h("div", badge(t(`ui-level-${m.level}`), m.level === "owner" ? "accent" : "info"), m.user ? h("span.muted", ` ${m.user.display_name}`) : null))),
    until,
    changePw,
    pwHost,
    out,
  );
}

// ---- shell ---------------------------------------------------------------------

let current: { id: string; result: ViewResult; cleanup: (() => void)[] } | null = null;
let rail: HTMLElement | null = null;
let main: HTMLElement | null = null;
const badges = new Map<string, number>();

function setBadge(id: string, n: number) {
  badges.set(id, n);
  for (const el of document.querySelectorAll<HTMLElement>(`[data-nav="${id}"] .nav-badge`)) {
    el.textContent = n > 9 ? "9+" : String(n);
    el.hidden = n === 0;
    if (n) flash(el, "pop");
  }
}

function navItem(p: Page, cls = ""): HTMLElement {
  return h(
    `a.nav${p.primary ? ".primary" : ".secondary"}${cls}`,
    { href: `#${p.id}`, "data-nav": p.id, title: t(p.label), "aria-label": t(p.label) },
    h("span.nav-ic", icon(p.icon), h("span.nav-badge", { hidden: !badges.get(p.id) }, String(badges.get(p.id) ?? ""))),
    h("span.nav-l", t(p.label)),
  );
}

function partLinks(): HTMLElement[] {
  return (ui?.parts ?? [])
    .filter((p) => p.id !== "settings")
    .map((p) =>
      h("a.nav.part", { href: p.url, title: p.id, "data-part": p.id }, h("span.nav-ic", icon(PART_ICON[p.id] ?? "part")), h("span.nav-l", p.id === "chat" || p.id === "novel" ? t(`ui-part-${p.id}`) : p.module)),
    );
}

function moreSheet(): HTMLElement {
  return h(
    "div.more",
    h("div.more-grid", ...visiblePages().filter((p) => !p.primary).map((p) => navItem(p, ".tile")), ...partLinks().map((a) => (a.classList.add("tile"), a))),
    h("div.more-theme", themePicker({ label: "span.sw-l" })),
    accountPanel(),
  );
}

function buildShell() {
  const pages = visiblePages();
  const live = h("span.live", { title: t("ui-live-off") });
  onLive((on) => {
    live.dataset.on = String(on);
    live.title = on ? t("ui-live-on") : t("ui-live-off");
  });
  const themeBtn = h("button.nav.theme-btn", { type: "button", title: t("ui-theme"), "aria-label": t("ui-theme") }, h("span.nav-ic", icon("contrast")), h("span.nav-l", t("ui-theme")));
  themeBtn.addEventListener("click", () => openPopover(themeBtn, themePicker({ label: "span.sw-l" }), { cls: "theme-pop" }));
  const who = me?.login?.username ?? me?.name ?? "?";
  const accBtn = h("button.nav.acc-btn", { type: "button", title: who, "aria-label": who }, h("span.nav-ic", avatar(who, me?.login?.id ?? me?.key_id ?? who), live), h("span.nav-l", who));
  accBtn.addEventListener("click", () => openPopover(accBtn, accountPanel(), { cls: "acc-pop" }));
  const moreBtn = h("button.nav.more-btn", { type: "button", title: t("ui-more"), "aria-label": t("ui-more") }, h("span.nav-ic", icon("more"), h("span.nav-badge", { hidden: true })), h("span.nav-l", t("ui-more")));
  moreBtn.addEventListener("click", () => openPopover(moreBtn, moreSheet(), { cls: "more-pop" }));
  rail = h(
    "nav.rail",
    h("div.rail-items", ...pages.map((p) => navItem(p)), moreBtn),
    h("div.rail-parts", ...partLinks()),
    h("div.rail-foot", themeBtn, accBtn),
  );
  main = h("main", { id: "main" });
  app.className = "shell";
  app.replaceChildren(rail, main);
}

function parseHash(): [string, string[]] {
  const parts = decodeURIComponent(location.hash.slice(1)).split("/").filter(Boolean);
  return [parts[0] ?? "", parts.slice(1)];
}

function leaveView() {
  flushPending();
  if (current) for (const fn of current.cleanup) fn();
  current = null;
}

async function route() {
  if (!rail || !main) return;
  closePopup();
  const pages = visiblePages();
  let [id, params] = parseHash();
  const page = pages.find((p) => p.id === id) ?? pages[0];
  if (!page) {
    fill(main, h("div.view", errorLine(new ApiError(403, "forbidden", "no views for this key"))));
    return;
  }
  id = page.id;
  for (const a of rail.querySelectorAll<HTMLElement>("[data-nav]")) a.setAttribute("aria-current", String(a.dataset.nav === id));
  rail.querySelector(".more-btn")?.setAttribute("aria-current", String(!page.primary));
  document.title = `${t(page.label)} · ${t("ui-app-name")}`;
  if (id === "watcher") setBadge("watcher", 0);
  if (id === "modules") setBadge("modules", 0);

  if (current?.id === id && current.result.update) {
    current.result.update(params);
    return;
  }
  leaveView();
  const cleanup: (() => void)[] = [];
  const ctx: ViewCtx = {
    params,
    cleanup: (fn) => cleanup.push(fn),
    on: (type, fn) => cleanup.push(onEvent(type, fn)),
    every: (ms, fn) => {
      const timer = window.setInterval(fn, ms);
      cleanup.push(() => clearInterval(timer));
    },
    go: (hash) => {
      location.hash = hash;
    },
  };
  const mine = { id, result: { el: h("div") } as ViewResult, cleanup };
  current = mine;
  main.dataset.state = "busy";
  try {
    const out = await page.view(ctx);
    if (current !== mine) {
      for (const fn of cleanup) fn();
      return;
    }
    mine.result = out instanceof HTMLElement ? { el: out } : out;
    main.replaceChildren(mine.result.el);
    main.scrollTop = 0;
    if (!reducedMotion()) mine.result.el.animate([{ opacity: 0, transform: "translateY(4px)" }, { opacity: 1, transform: "none" }], { duration: 160, easing: "ease-out" });
  } catch (err) {
    if (current !== mine) return;
    if (err instanceof ApiError && err.status === 401) return;
    const retry = btn(t("ui-retry"), "refresh", () => {
      current = null;
      route();
    }, { kind: "primary" });
    fill(main, h("div.view", h("div.load-err", errorLine(err), retry)));
  } finally {
    if (current === mine) delete main.dataset.state;
  }
}

function signOut() {
  leaveView();
  setToken(null);
  clearMe();
  stopEvents();
  closePopup();
  rail = main = null;
  start();
}

async function enterShell() {
  try {
    await loadMe();
  } catch (e) {
    if (e instanceof ApiError && e.status === 401) {
      setToken(null);
      return showLogin();
    }
    app.className = "auth-host";
    app.replaceChildren(h("div.view", h("div.load-err", errorLine(e), btn(t("ui-retry"), "refresh", () => start(), { kind: "primary" }))));
    return;
  }
  await loadUi();
  buildShell();
  startEvents();
  route();
}

function showLogin() {
  stopEvents();
  rail = main = null;
  document.title = `${t("ui-login")} · ${t("ui-app-name")}`;
  app.className = "auth-host";
  app.replaceChildren(loginScreen(() => enterShell()));
}

async function start() {
  const setup = await api.publicGet<{ needed: boolean }>("/v1/auth/setup").catch(() => ({ needed: false }));
  if (setup.needed) {
    app.className = "auth-host";
    app.replaceChildren(setupScreen(() => enterShell()));
    return;
  }
  if (!token()) return showLogin();
  await enterShell();
}

async function boot() {
  applyTheme(storedTheme());
  await loadLocale((navigator.language || "en").split("-")[0]).catch(() => undefined);
  setUnauthorizedHandler(() => {
    leaveView();
    setToken(null);
    clearMe();
    showLogin();
  });
  window.addEventListener("hashchange", () => route());
  onEvent("watcher_incident", () => {
    if (current?.id !== "watcher") setBadge("watcher", (badges.get("watcher") ?? 0) + 1);
  });
  onEvent("module_status", (e) => {
    if (current?.id !== "modules" && ["crashed", "failed", "error", "broken", "rolled_back"].includes(String(e.status))) setBadge("modules", (badges.get("modules") ?? 0) + 1);
  });
  onEvent("update_status", (e) => {
    if (current?.id !== "updates" && e.status !== "waiting") setBadge("updates", 1);
  });
  await start();
}

boot();
