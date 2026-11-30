// The account menu: who is signed in, themes, linking another app with a
// one-time code, a new password, the other parts and signing out. Each
// action opens in place under its button.

import { ApiError, api } from "./api";
import { flash, h } from "./dom";
import { busy, copy, errLine, field, passwordField, showFailure, submitButton } from "./forms";
import { has, t } from "./i18n";
import { icon, platformIcon } from "./icons";
import { monogram } from "./her";
import { closeMenus } from "./sheet";
import { themePicker } from "./theme";
import { calendarAllowed, calendarPanel } from "./calendar";
import type { LinkCode, Me, UiInfo, UiPart } from "./types";

const PART_ICON: Record<string, string> = { chat: "chat", settings: "settings", novel: "novel" };

export function displayName(me: Me): string {
  return me.user?.display_name || me.login?.username || me.name;
}

export function isStaff(me: Me): boolean {
  return me.level === "admin" || me.level === "owner";
}

/**
 * Parts to link to. On the chat's own domain only the chat is served, so a
 * path like `/settings/` would just reload it; parts with their own URL work.
 */
export function otherParts(ui: UiInfo | null, me: Me | null): UiPart[] {
  const chat = ui?.parts.find((p) => p.id === "chat");
  const onOwnDomain = Boolean(chat?.url && /^https?:\/\//.test(chat.url) && new URL(chat.url).host === location.host);
  return (ui?.parts ?? []).filter((p) => p.id !== "chat" && (p.id !== "settings" || (me && isStaff(me))) && (!onOwnDomain || /^https?:\/\//.test(p.url)));
}

export function settingsUrl(ui: UiInfo | null): string | null {
  const p = (ui?.parts ?? []).find((x) => x.id === "settings");
  return p ? p.url : null;
}

function partLabel(p: UiPart): string {
  return has(`chat-part-${p.id}`) ? t(`chat-part-${p.id}`) : p.module;
}

/** A button that opens a section under itself; a second tap folds it. */
function expander(label: string, ic: string, build: (host: HTMLElement) => void): HTMLElement {
  const host = h("div.acct-x", { hidden: true });
  const b = h("button.acct-row", { type: "button", "aria-expanded": "false" }, icon(ic), h("span", label), icon("down", "chev"));
  b.addEventListener("click", () => {
    const open = host.hidden;
    host.hidden = !open;
    b.setAttribute("aria-expanded", String(open));
    if (open) {
      host.replaceChildren();
      build(host);
      flash(host, "rise");
    }
  });
  return h("div.acct-sec", b, host);
}

function fmtCode(c: string): string {
  return c.length === 8 ? `${c.slice(0, 4)} ${c.slice(4)}` : c;
}

function platformName(p: string): string {
  return has(`chat-platform-${p}`) ? t(`chat-platform-${p}`) : p.charAt(0).toUpperCase() + p.slice(1);
}

/** A fresh link code, big, with the app links and a strip that runs out. */
async function linkCode(host: HTMLElement, me: Me) {
  host.replaceChildren(h("div.acct-busy", icon("clock")));
  let code: LinkCode;
  try {
    code = await api.post<LinkCode>(`/v1/users/${encodeURIComponent(me.user_id ?? "")}/link-codes`);
  } catch (e) {
    host.replaceChildren(errLine(e instanceof ApiError && e.status === 403 ? t("chat-link-forbidden") : t("ui-error-generic")));
    return;
  }
  const copyBtn = h("button.icon-btn", { type: "button", title: t("chat-copy"), "aria-label": t("chat-copy") }, icon("copy", "i-idle"), icon("check", "i-done"));
  copyBtn.addEventListener("click", () => void copy(code.code, copyBtn));
  const strip = h("i.strip-fill");
  const left = h("span.left");
  const links = Object.entries(code.links ?? {});
  const cmd = `/link ${code.code}`;
  const cmdCopy = h("button.icon-btn", { type: "button", title: t("chat-copy"), "aria-label": t("chat-copy") }, icon("copy", "i-idle"), icon("check", "i-done"));
  cmdCopy.addEventListener("click", () => void copy(cmd, cmdCopy));
  const again = h("button.btn.ghost", { type: "button", hidden: true }, icon("retry"), h("span", t("chat-link-new")));
  again.addEventListener("click", () => void linkCode(host, me));
  const card = h(
    "div.link-card",
    h("div.code-big", h("code", fmtCode(code.code)), copyBtn),
    h("div.strip", h("span.track", strip), left),
    links.length
      ? h(
          "div.link-apps",
          ...links.map(([p, url]) => h("a.btn.app", { href: url, target: "_blank", rel: "noopener noreferrer" }, icon(platformIcon(p)), h("span", platformName(p)), icon("external", "ext"))),
        )
      : null,
    h("div.cmd", icon("chat"), h("code", cmd), cmdCopy),
    again,
  );
  host.replaceChildren(card);
  const end = Date.parse(code.expires_at);
  const total = Math.max(1, end - Date.now());
  const tick = () => {
    if (!card.isConnected) return clearInterval(timer);
    const ms = end - Date.now();
    strip.style.width = `${Math.max(0, (ms / total) * 100)}%`;
    const s = Math.max(0, Math.ceil(ms / 1000));
    left.textContent = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
    if (ms <= 0) {
      clearInterval(timer);
      card.dataset.expired = "true";
      again.hidden = false;
      flash(again, "pop");
    }
  };
  const timer = window.setInterval(tick, 1000);
  tick();
}

function passwordForm(host: HTMLElement) {
  const cur = h("input", { type: "password", autocomplete: "current-password", placeholder: t("chat-password-current"), required: true }) as HTMLInputElement;
  const next = passwordField(8, { autocomplete: "new-password", placeholder: t("chat-password-new"), required: true });
  const errs = h("div.errs");
  const submit = submitButton(t("chat-password-save"), "key");
  const form = h("form.pw-form", field("lock", cur), next.el, errs, submit);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!cur.value) return flash(cur.parentElement!, "shake");
    if (!next.ok()) return flash(next.el, "shake");
    busy(submit, true);
    try {
      const r = await api.post<{ revoked_sessions: number }>("/v1/auth/password", { current: cur.value, new: next.input.value });
      submit.dataset.state = "done";
      host.replaceChildren(h("div.ok-line", icon("check"), h("span", t("chat-password-changed", { n: r.revoked_sessions ?? 0 }))));
    } catch (err) {
      busy(submit, false);
      const wrong = err instanceof ApiError && err.status === 401;
      if (wrong) flash(cur.parentElement!, "shake");
      showFailure(form, errs, submit, err, wrong ? t("chat-password-wrong") : undefined);
    }
  });
  host.replaceChildren(form);
  cur.focus();
}

export function accountMenu(me: Me, ui: UiInfo | null, onLogout: () => void): HTMLElement {
  const name = displayName(me);
  const out = h("button.btn.danger.wide", { type: "button" }, icon("logout"), h("span", t("chat-sign-out")));
  out.addEventListener("click", () => {
    closeMenus();
    onLogout();
  });
  const parts = otherParts(ui, me);
  return h(
    "div.acct",
    h(
      "div.acct-who",
      monogram(name, "md"),
      h("div", h("b", name), h("small", me.login ? `@${me.login.username}` : me.name, " · ", has(`ui-level-${me.level}`) ? t(`ui-level-${me.level}`) : me.level)),
    ),
    h("div.acct-sec", h("div.acct-label", icon("palette"), h("span", t("ui-theme"))), themePicker()),
    me.user_id ? expander(t("chat-link-app"), "link", (host) => void linkCode(host, me)) : null,
    calendarAllowed(me) ? expander(t("chat-cal-title"), "calendar", (host) => void calendarPanel(host)) : null,
    me.session ? expander(t("chat-password-change"), "key", passwordForm) : null,
    parts.length
      ? h("nav.acct-parts", ...parts.map((p) => h("a.acct-row", { href: p.url }, icon(PART_ICON[p.id] ?? "part"), h("span", partLabel(p)), icon("external", "chev"))))
      : null,
    out,
  );
}
