// Access: web logins, invites for the web chat, and API keys.

import { api } from "../api";
import { act, avatar, badge, btn, card, chip, dot, empty, errorLine, segmented, toggle } from "../components/controls";
import { MIN_PASSWORD, passwordField } from "../components/password";
import { field, loadSettings } from "../components/schemaForm";
import { ago, countdown } from "../components/time";
import { undoable } from "../components/undo";
import { copyText, expand, fill, flash, h, input } from "../dom";
import { fmtDate, t } from "../i18n";
import { icon } from "../icons";
import { can, levelsUpToMine, me } from "../session";
import { type ViewCtx, type ViewResult, panelTabs, viewHead } from "../view";

type Json = any;

const ALL_SCOPES = [
  "status:read",
  "chat:send",
  "chat:read",
  "events:subscribe",
  "tools:provide",
  "users:read",
  "users:write",
  "keys:manage",
  "character:read",
  "character:write",
  "memory:read",
  "memory:write",
  "settings:read",
  "settings:write",
  "modules:read",
  "modules:manage",
  "system:update",
];

const LEVEL_SCOPES: Record<string, string[]> = {
  viewer: ["status:read", "settings:read", "modules:read", "character:read", "users:read"],
  user: ["status:read", "chat:send", "chat:read", "events:subscribe", "character:read"],
  admin: ALL_SCOPES.filter((s) => s !== "system:update"),
  owner: ALL_SCOPES,
};

const LEVEL_ICON: Record<string, string> = { viewer: "eye", user: "user", module: "box", admin: "shield", owner: "star" };

function levelSelect(value: string, onChange: (v: string) => void, opts: { disabled?: boolean; allowUser?: boolean } = {}): HTMLSelectElement {
  const levels = levelsUpToMine().filter((l) => opts.allowUser !== false || l !== "user");
  const sel = h("select.level-sel", { disabled: opts.disabled }, ...levels.map((l) => h("option", { value: l }, t(`ui-level-${l}`)))) as HTMLSelectElement;
  if (!levels.includes(value)) sel.append(h("option", { value }, t(`ui-level-${value}`)));
  sel.value = value;
  sel.addEventListener("change", () => onChange(sel.value));
  return sel;
}

function userSelect(users: Json[]): HTMLSelectElement {
  return h("select", ...users.map((e) => h("option", { value: e.user.id }, e.user.display_name))) as HTMLSelectElement;
}

async function loginsPanel(users: Json[]): Promise<HTMLElement> {
  const list = h("div.login-list");
  const names = new Map(users.map((e) => [e.user.id, e.user.display_name]));
  const load = async () => {
    const logins = await api.get<Json[]>("/v1/logins");
    fill(
      list,
      logins.length
        ? logins.map((l) => {
            const pwHost = h("div.pw-reset");
            const levelSel = levelSelect(l.level, async (v) => {
              row.querySelector(":scope > .err")?.remove();
              try {
                Object.assign(l, await api.patch<Json>(`/v1/logins/${l.id}`, { level: v }));
                flash(levelSel, "pop");
              } catch (e) {
                levelSel.value = l.level;
                flash(levelSel, "shake");
                row.append(errorLine(e));
              }
            });
            const en = toggle(!l.disabled, async (on) => {
              Object.assign(l, await api.patch<Json>(`/v1/logins/${l.id}`, { disabled: !on }));
              row.classList.toggle("off", l.disabled);
            }, { label: t("ui-logins-enabled") });
            const resetBtn = btn(null, "key", () => {
              if (pwHost.childElementCount) return fill(pwHost);
              const pw = passwordField({ autocomplete: "new-password", meter: true, placeholder: t("ui-logins-new-password") });
              const save = btn(t("ui-save"), "check", () => {
                if (!pw.valid()) return flash(pw.el, "shake");
                act(save, async () => {
                  await api.patch(`/v1/logins/${l.id}`, { password: pw.input.value });
                  pw.input.value = "";
                  setTimeout(() => fill(pwHost), 900);
                }, pwHost);
              }, { kind: "primary" });
              fill(pwHost, h("div.pw-row", pw.el, save));
              expand(pwHost);
              pw.input.focus();
            }, { kind: "quiet", title: t("ui-logins-reset-password") });
            const del = btn(null, "trash", () => undoable(row, { label: t("ui-logins-deleted", { name: l.username }), commit: (o) => api.del(`/v1/logins/${l.id}`, o) }), { kind: "quiet", title: t("ui-delete") });
            const mine = me?.login?.id === l.id;
            const row: HTMLElement = h(
              `div.login-row${l.disabled ? ".off" : ""}`,
              h(
                "div.lr-top",
                avatar(l.username, l.id),
                h("span.lr-name", h("b", l.username), mine ? badge(t("ui-logins-you"), "accent", "user") : null, l.user_id ? h("span.muted", icon("user"), names.get(l.user_id) ?? "") : null),
                h("span.grow"),
                h("span.lr-meta", { title: t("ui-logins-sessions") }, icon("session"), String(l.sessions)),
                h("span.lr-meta", { title: t("ui-logins-last") }, icon("clock"), ago(l.last_login_at)),
                levelSel,
                en,
                resetBtn,
                mine ? null : del,
              ),
              pwHost,
            );
            return row;
          })
        : empty(t("ui-logins-none"), "user"),
    );
  };
  await load();

  // create
  const name = input({ type: "text", placeholder: t("ui-login-username"), autocapitalize: "off", spellcheck: "false", autocomplete: "off" });
  const pw = passwordField({ autocomplete: "new-password", meter: true, placeholder: t("ui-login-password") });
  let level = "viewer";
  const userSel = userSelect(users);
  const userRow = h("label.in", { hidden: true }, icon("user"), userSel);
  const lvl = levelSelect(level, (v) => {
    level = v;
    userRow.hidden = v !== "user";
  });
  const create = h("button.btn.primary", { type: "submit" }, icon("plus"), h("span", t("ui-logins-create"))) as HTMLButtonElement;
  const form = h("form.create-form", { hidden: true }, h("label.in", icon("user"), name), pw.boxed(icon("lock")), h("div.cf-row", h("span.lead", icon(LEVEL_ICON.viewer), lvl), userRow, h("span.grow"), create));
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    if (!name.value.trim()) return flash(name, "shake");
    if ([...pw.input.value].length < MIN_PASSWORD) return flash(pw.el, "shake");
    act(create, async () => {
      await api.post("/v1/logins", { username: name.value.trim(), password: pw.input.value, level, user_id: level === "user" ? userSel.value : undefined });
      name.value = "";
      pw.input.value = "";
      form.hidden = true;
      await load();
      flash(list.firstElementChild ?? list, "restored");
    }, form);
  });
  const open = btn(null, "plus", () => {
    form.hidden = !form.hidden;
    if (!form.hidden) {
      expand(form);
      name.focus();
    }
  }, { kind: "primary", title: t("ui-logins-create"), attrs: { class: "fab" } });
  return card(t("ui-logins"), { icon: "user", cls: "fill scroll", actions: [open] }, form, list);
}

async function keysPanel(users: Json[]): Promise<HTMLElement> {
  const list = h("div.key-list");
  let showRevoked = false;
  const load = async () => {
    const keys = await api.get<Json[]>("/v1/keys");
    const nowMs = Date.now();
    const shown = keys.filter((k) => showRevoked || (!k.revoked_at && !(k.expires_at && new Date(k.expires_at).getTime() < nowMs)));
    shown.sort((a, b) => new Date(b.created_at).getTime() - new Date(a.created_at).getTime());
    fill(
      list,
      shown.length
        ? shown.map((k) => {
            const dead = k.revoked_at || (k.expires_at && new Date(k.expires_at).getTime() < nowMs);
            const mine = me?.key_id === k.id;
            const row: HTMLElement = h(
              `div.key-row${dead ? ".off" : ""}`,
              dot(dead ? "off" : "ok"),
              h("span.kr-ic", icon(k.login_id ? "session" : (LEVEL_ICON[k.level] ?? "key"))),
              h(
                "div.kr-main",
                h("div", h("b", k.name), " ", h("code.mono.muted", `oshi_${k.prefix}_…`), mine ? badge(t("ui-keys-this-device"), "accent", "session") : null),
                h(
                  "div.kr-meta",
                  badge(t(`ui-level-${k.level}`), k.level === "owner" ? "accent" : k.level === "admin" ? "info" : "muted", LEVEL_ICON[k.level]),
                  h("span", { title: k.scopes.join("\n") }, icon("shield"), `${k.scopes.length}/${ALL_SCOPES.length}`),
                  h("span", { title: t("ui-keys-last-used") }, icon("clock"), ago(k.last_used_at)),
                  k.revoked_at
                    ? h("span", icon("x"), t("ui-keys-revoked"), " ", ago(k.revoked_at))
                    : k.expires_at
                      ? h("span", { title: t("ui-keys-expires") }, icon("hourglass"), new Date(k.expires_at).getTime() - nowMs < 86400000 * 2 ? countdown(k.expires_at) : fmtDate(k.expires_at))
                      : h("span", { title: t("ui-keys-no-expiry") }, icon("hourglass"), "∞"),
                  k.module_id ? h("span", icon("box"), k.module_id) : null,
                ),
              ),
              !dead && !mine
                ? btn(null, "trash", () => undoable(row, { label: t("ui-keys-revoked-name", { name: k.name }), commit: (o) => api.del(`/v1/keys/${k.id}`, o) }), { kind: "quiet", title: t("ui-keys-revoke") })
                : null,
            );
            return row;
          })
        : empty(t("ui-keys-none"), "key"),
    );
  };
  await load();

  // create
  const tokenHost = h("div.token-host");
  const name = input({ type: "text", placeholder: t("ui-keys-name"), autocomplete: "off" });
  let level = "viewer";
  let scopes = new Set(LEVEL_SCOPES.viewer);
  const scopeHost = h("div.chips.scopes");
  const paintScopes = () => {
    const allowed = LEVEL_SCOPES[level] ?? [];
    fill(
      scopeHost,
      allowed.map((s) => {
        const on = scopes.has(s);
        const b = h("button.chip.pickable", { type: "button", "aria-pressed": String(on) }, on ? icon("check") : null, h("span.mono", s));
        b.addEventListener("click", () => {
          if (on) scopes.delete(s);
          else scopes.add(s);
          paintScopes();
        });
        return b;
      }),
    );
  };
  paintScopes();
  const userSel = userSelect(users);
  const userRow = h("label.in", { hidden: true }, icon("user"), userSel);
  const expires = input({ type: "date", min: new Date().toISOString().slice(0, 10) });
  const lvl = levelSelect(level, (v) => {
    level = v;
    scopes = new Set(LEVEL_SCOPES[v] ?? []);
    userRow.hidden = v !== "user";
    paintScopes();
  });
  const create = h("button.btn.primary", { type: "submit" }, icon("plus"), h("span", t("ui-keys-create"))) as HTMLButtonElement;
  const form = h(
    "form.create-form",
    { hidden: true },
    h("label.in", icon("key"), name),
    h("div.cf-row", h("span.lead", icon("shield"), lvl), userRow, h("span.lead", { title: t("ui-keys-expires") }, icon("hourglass"), expires)),
    scopeHost,
    h("div.cf-row", h("span.grow"), create),
  );
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    if (!name.value.trim()) return flash(name, "shake");
    act(create, async () => {
      const all = LEVEL_SCOPES[level] ?? [];
      const narrowed = all.some((s) => !scopes.has(s));
      const issued = await api.post<Json>("/v1/keys", {
        name: name.value.trim(),
        level,
        scopes: narrowed ? [...scopes] : undefined,
        user_id: level === "user" ? userSel.value : undefined,
        expires_at: expires.value ? new Date(`${expires.value}T23:59:59`).toISOString() : undefined,
      });
      name.value = "";
      form.hidden = true;
      showToken(issued.token, issued.record?.name ?? "");
      await load();
    }, form);
  });
  const showToken = (tok: string, keyName: string) => {
    const copy = btn(t("ui-copy"), "copy", () => copyText(tok, copy), { kind: "primary" });
    const done = btn(t("ui-keys-copied"), "check", () => {
      panel.remove();
    }, { kind: "ghost" });
    const panel = h(
      "div.token-once",
      h("div.to-top", icon("eyeOff"), h("b", t("ui-keys-created-once")), h("span.grow"), chip(keyName, { icon: "key" })),
      h("div.to-token", h("code", tok), copy),
      h("div.to-foot", h("span.muted", icon("info"), t("ui-keys-once-hint")), h("span.grow"), done),
    );
    fill(tokenHost, panel);
    expand(panel);
  };
  const revokedToggle = h("label.mini-toggle", icon("x"), h("span", t("ui-keys-show-revoked")), toggle(false, async (on) => {
    showRevoked = on;
    await load();
  }));
  const open = btn(null, "plus", () => {
    form.hidden = !form.hidden;
    if (!form.hidden) {
      expand(form);
      name.focus();
    }
  }, { kind: "primary", title: t("ui-keys-create"), attrs: { class: "fab" } });
  return card(t("ui-nav-keys"), { icon: "key", cls: "fill scroll", actions: [revokedToggle, open] }, tokenHost, form, list);
}

/** A code and link shown once, with copy buttons, until "I copied it". */
function inviteOnce(inv: Json, who: string, onDone: () => void): HTMLElement {
  const url = inv.url ? new URL(inv.url, location.origin).href : null;
  const copyCode = btn(null, "copy", () => copyText(inv.code, copyCode), { kind: "quiet", title: t("ui-copy") });
  const copyUrl: HTMLButtonElement | null = url ? btn(t("ui-invites-copy-link"), "link", (): void => void copyText(url, copyUrl!), { kind: "primary" }) : null;
  const done = btn(t("ui-keys-copied"), "check", onDone, { kind: "ghost" });
  return h(
    "div.token-once.invite-once",
    h("div.to-top", icon("eyeOff"), h("b", t("ui-invites-once")), h("span.grow"), chip(who, { icon: "user" })),
    h("div.io-code", h("code", inv.code), copyCode),
    url ? h("div.to-token", h("code.io-url", url), copyUrl) : null,
    h("div.to-foot", h("span.muted", icon("hourglass"), countdown(inv.expires_at)), h("span.grow"), done),
  );
}

async function invitesPanel(users: Json[]): Promise<HTMLElement> {
  const list = h("div.key-list.invite-list");
  const write = can("users:write");
  const names = new Map(users.map((e) => [e.user.id, e.user.display_name]));
  const load = async () => {
    const [invites, logins] = await Promise.all([api.get<Json[]>("/v1/auth/invites"), api.get<Json[]>("/v1/logins").catch(() => [] as Json[])]);
    const loginName = new Map(logins.map((l) => [l.id, l.username]));
    const nowMs = Date.now();
    fill(
      list,
      invites.length
        ? invites.map((inv) => {
            const used = Boolean(inv.used_at);
            const expired = !used && new Date(inv.expires_at).getTime() < nowMs;
            const st = used ? "used" : expired ? "expired" : "open";
            const who = inv.user_id ? (names.get(inv.user_id) ?? "?") : null;
            const row: HTMLElement = h(
              `div.key-row.invite-row${st === "open" ? "" : ".off"}`,
              { "data-st": st },
              dot(st === "open" ? "ok" : st === "used" ? "accent" : "off", t(`ui-invites-${st}`)),
              h("span.kr-ic", icon(st === "used" ? "check" : "ticket")),
              h(
                "div.kr-main",
                h("div", h("b", inv.note || t("ui-invites-no-note")), badge(t(`ui-invites-${st}`), st === "open" ? "ok" : st === "used" ? "accent" : "muted")),
                h(
                  "div.kr-meta",
                  h("span", { title: t("ui-invites-for") }, icon(who ? "user" : "plus"), who ?? t("ui-invites-new-person")),
                  used
                    ? h("span", { title: t("ui-invites-used-by") }, icon("session"), inv.login_id ? `@${loginName.get(inv.login_id) ?? "?"}` : "–", " ", ago(inv.used_at))
                    : expired
                      ? h("span", icon("hourglass"), ago(inv.expires_at))
                      : h("span", { title: t("ui-keys-expires") }, icon("hourglass"), countdown(inv.expires_at)),
                ),
              ),
              write
                ? btn(null, st === "open" ? "x" : "trash", () => undoable(row, { label: t(st === "open" ? "ui-invites-withdrawn" : "ui-deleted"), commit: (o) => api.del(`/v1/auth/invites/${encodeURIComponent(inv.id)}`, o) }), { kind: "quiet", title: t(st === "open" ? "ui-invites-withdraw" : "ui-delete") })
                : null,
            );
            return row;
          })
        : empty(t("ui-invites-none"), "ticket"),
    );
  };
  await load();

  // create: for a new person, or for someone she already knows
  const onceHost = h("div.token-host");
  const note = input({ type: "text", placeholder: t("ui-invites-note"), maxlength: "120", autocomplete: "off" });
  let forUser = "";
  const pickable = users.filter((e) => e.user.role !== "owner");
  const target = segmented(
    [
      { value: "new", label: t("ui-invites-new-person"), icon: "plus" },
      { value: "user", label: t("ui-invites-known"), icon: "user" },
    ],
    "new",
    (v) => {
      userRow.hidden = v !== "user";
      forUser = v === "user" ? userSel.value : "";
      if (!userRow.hidden) expand(userRow);
    },
    { disabled: !pickable.length },
  );
  const userSel = userSelect(pickable);
  userSel.addEventListener("change", () => (forUser = userSel.value));
  const userRow = h("label.in", { hidden: true }, icon("user"), userSel);
  const create = h("button.btn.primary", { type: "submit" }, icon("ticket"), h("span", t("ui-invites-create"))) as HTMLButtonElement;
  const form = h("form.create-form", { hidden: true }, h("div.cf-row", target), userRow, h("label.in", icon("edit"), note), h("div.cf-row", h("span.grow"), create));
  form.addEventListener("submit", (e) => {
    e.preventDefault();
    act(create, async () => {
      const inv = await api.post<Json>("/v1/auth/invites", { user_id: forUser || undefined, note: note.value.trim() });
      const who = forUser ? (names.get(forUser) ?? "") : t("ui-invites-new-person");
      note.value = "";
      form.hidden = true;
      const panel = inviteOnce(inv, who, () => panel.remove());
      fill(onceHost, panel);
      expand(panel);
      await load();
      flash(list.firstElementChild ?? list, "restored");
    }, form);
  });
  const open = btn(null, "plus", () => {
    form.hidden = !form.hidden;
    if (!form.hidden) {
      expand(form);
      note.focus();
    }
  }, { kind: "primary", title: t("ui-invites-create"), attrs: { class: "fab" } });

  // the sign-up switch sits with the invites it decides about
  let mode: HTMLElement | null = null;
  if (can("settings:read")) {
    try {
      const s = await loadSettings(can("settings:write"));
      mode = h("div.fields.invite-mode", field(s, "auth.signup"));
    } catch {
      mode = null;
    }
  }
  return card(t("ui-invites"), { icon: "ticket", cls: "fill scroll", actions: write ? [open] : [] }, mode, onceHost, form, list);
}

export async function keys(ctx: ViewCtx): Promise<ViewResult> {
  const users = can("users:read") ? await api.get<Json[]>("/v1/users").catch(() => []) : [];
  const [lp, ip, kp] = await Promise.all([loginsPanel(users), can("users:read") ? invitesPanel(users).catch((e) => card(t("ui-invites"), { icon: "ticket" }, errorLine(e))) : null, keysPanel(users)]);
  const panels = h("div.panels.keys-grid", h("div.panel", { "data-id": "logins" }, lp), ip ? h("div.panel", { "data-id": "invites" }, ip) : null, h("div.panel", { "data-id": "keys" }, kp));
  const tabs = panelTabs(panels, [
    { id: "logins", label: t("ui-logins"), icon: "user" },
    ...(ip ? [{ id: "invites", label: t("ui-invites"), icon: "ticket" }] : []),
    { id: "keys", label: t("ui-nav-keys"), icon: "key" },
  ], ctx.params[0]);
  return { el: h("div.view.keys", viewHead(t("ui-nav-access"), "keys"), tabs, panels), update: () => undefined };
}
