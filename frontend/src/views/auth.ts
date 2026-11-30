// Sign-in and first-start setup screens.

import { ApiError, api, setToken } from "@shared/api";
import { expand, flash, h, input } from "@shared/dom";
import { t } from "@shared/i18n";
import { themePicker } from "@shared/theme";
import { btn, errorLine } from "../components/controls";
import { MIN_PASSWORD, passwordField } from "../components/password";
import { countdown } from "../components/time";
import { icon } from "../icons";

interface Session {
  token: string;
}

/** Minutes from "try again in N min"; the API has no structured field. */
function retryMinutes(err: ApiError): number {
  const m = /(\d+)\s*min/.exec(err.message);
  return m ? Number(m[1]) : 1;
}

/** Shows why sign-in failed, with a timer bar for rate limits. Returns the wait in ms. */
function authError(host: HTMLElement, err: unknown, submit: HTMLButtonElement): void {
  host.replaceChildren();
  if (err instanceof ApiError && err.status === 429) {
    const mins = retryMinutes(err);
    const ms = mins * 60000;
    submit.disabled = true;
    host.append(
      h(
        "div.err.wait",
        { role: "alert" },
        icon("hourglass"),
        h("span", t("ui-login-rate-limited", { minutes: mins })),
        countdown(Date.now() + ms, {
          total: ms,
          onDone: () => {
            submit.disabled = false;
            host.replaceChildren();
          },
        }),
      ),
    );
    return;
  }
  const key =
    err instanceof ApiError
      ? err.status === 401
        ? "ui-login-wrong"
        : err.status === 403
          ? "ui-login-disabled"
          : null
      : null;
  host.append(key ? h("div.err", { role: "alert" }, icon("alert"), h("span", t(key))) : errorLine(err));
}

function terminal(lines: (string | HTMLElement)[][]): HTMLElement {
  return h("pre.term", h("span.term-dots", h("i"), h("i"), h("i")), ...lines.map((parts) => h("code", ...parts)));
}

function authShell(main: HTMLElement, side: HTMLElement, sideToggle?: { label: string; icon: string }): HTMLElement {
  const top = h("div.auth-top", h("span.brand", icon("heart"), t("ui-app-name")), h("span.grow"), themePicker({ label: "span.sw-l" }));
  let sideWrap: HTMLElement = side;
  if (sideToggle) {
    const open = h("button.btn.ghost.side-open", { type: "button", "aria-expanded": "false" }, icon(sideToggle.icon), h("span", sideToggle.label), icon("down"));
    open.addEventListener("click", () => {
      const on = sideWrap.dataset.open !== "true";
      sideWrap.dataset.open = String(on);
      open.setAttribute("aria-expanded", String(on));
      if (on) expand(side);
    });
    sideWrap = h("div.auth-side-wrap", open, side);
  }
  return h("div.auth", top, h("div.auth-grid", main, sideWrap));
}

export function loginScreen(onDone: () => void): HTMLElement {
  const user = input({ type: "text", autocomplete: "username", placeholder: t("ui-login-username"), required: true, autocapitalize: "off", spellcheck: "false" });
  const pw = passwordField({ placeholder: t("ui-login-password") });
  const errs = h("div.errs");
  const submit = h("button.btn.primary.wide", { type: "submit" }, icon("right"), h("span", t("ui-login"))) as HTMLButtonElement;
  const form = h(
    "form.auth-card",
    h("header.card-h", icon("user"), h("h2", t("ui-login-title"))),
    h("label.in", icon("user"), user),
    pw.boxed(icon("lock")),
    errs,
    h("div.auth-actions", submit),
  );
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!user.value.trim()) return flash(user, "shake");
    submit.disabled = true;
    submit.dataset.state = "busy";
    try {
      const s = await api.publicPost<Session>("/v1/auth/login", { username: user.value.trim(), password: pw.input.value });
      setToken(s.token);
      submit.dataset.state = "done";
      onDone();
    } catch (err) {
      submit.disabled = false;
      delete submit.dataset.state;
      flash(form, "shake");
      authError(errs, err, submit);
    }
  });

  const key = input({ type: "password", placeholder: "oshi_…", autocomplete: "off", spellcheck: "false", class: "mono" });
  const keyErr = h("div.errs");
  const useKey = h("button.btn.ghost.wide", { type: "submit" }, icon("key"), h("span", t("ui-login-use-key"))) as HTMLButtonElement;
  const keyForm = h(
    "form.auth-card.side",
    h("header.card-h", icon("key"), h("h2", t("ui-login-key-title"))),
    terminal([["$ ", h("b", "oshi key create browser --level admin")], [h("span.term-ok", "oshi_3f2a…_9c1e…")]]),
    h("label.in", icon("key"), key),
    keyErr,
    h("div.auth-actions", useKey),
  );
  keyForm.addEventListener("submit", async (e) => {
    e.preventDefault();
    const k = key.value.trim();
    if (!k) return flash(key, "shake");
    useKey.disabled = true;
    try {
      await api.getWith("/v1/auth/me", k);
      setToken(k);
      onDone();
    } catch (err) {
      useKey.disabled = false;
      flash(keyForm, "shake");
      keyErr.replaceChildren(err instanceof ApiError && err.status === 401 ? h("div.err", icon("alert"), h("span", t("ui-login-key-wrong"))) : errorLine(err));
    }
  });
  const el = authShell(form, keyForm, { label: t("ui-login-key-title"), icon: "key" });
  queueMicrotask(() => user.focus());
  return el;
}

/** Normalizes a setup code to XXXX-XXXX while typing. */
function codeInput(): HTMLInputElement {
  const el = input({ type: "text", class: "code-in", placeholder: "XXXX-XXXX", autocomplete: "one-time-code", autocapitalize: "characters", spellcheck: "false", maxlength: "9" });
  el.addEventListener("input", () => {
    const raw = el.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 8);
    el.value = raw.length > 4 ? `${raw.slice(0, 4)}-${raw.slice(4)}` : raw;
    el.dataset.ok = String(raw.length === 8);
    delete el.dataset.bad;
  });
  return el;
}

export function setupScreen(onDone: () => void): HTMLElement {
  const code = codeInput();
  const user = input({ type: "text", autocomplete: "username", placeholder: t("ui-login-username"), autocapitalize: "off", spellcheck: "false", value: "admin" });
  const name = input({ type: "text", autocomplete: "name", placeholder: t("ui-setup-name") });
  const pw = passwordField({ placeholder: t("ui-login-password"), autocomplete: "new-password", meter: true });
  const errs = h("div.errs");
  const submit = h("button.btn.primary.wide", { type: "submit", disabled: true }, icon("check"), h("span", t("ui-setup-submit"))) as HTMLButtonElement;
  const step = (n: number, ic: string, label: string, ...body: HTMLElement[]) =>
    h("div.step", { "data-step": String(n) }, h("span.step-n", String(n)), h("div.step-b", h("span.step-l", icon(ic), label), ...body));
  const form = h(
    "form.auth-card",
    h("header.card-h", icon("shield"), h("h2", t("ui-setup-title"))),
    step(1, "terminal", t("ui-setup-code"), code),
    step(2, "user", t("ui-setup-account"), h("label.in", icon("user"), user), h("label.in", icon("heart"), name), ...pw.boxed(icon("lock"))),
    errs,
    h("div.auth-actions", submit),
  );
  const check = () => {
    const okCode = code.value.replace("-", "").length === 8;
    const okUser = /^[A-Za-z0-9._@-]{1,64}$/.test(user.value.trim());
    user.parentElement!.dataset.ok = String(okUser);
    submit.disabled = !(okCode && okUser && pw.valid());
    form.querySelector<HTMLElement>('[data-step="1"]')!.dataset.done = String(okCode);
    form.querySelector<HTMLElement>('[data-step="2"]')!.dataset.done = String(okUser && pw.valid());
  };
  form.addEventListener("input", check);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (pw.input.value.length < MIN_PASSWORD) return flash(pw.el, "shake");
    submit.disabled = true;
    submit.dataset.state = "busy";
    try {
      const s = await api.publicPost<Session>("/v1/auth/setup", {
        code: code.value,
        username: user.value.trim(),
        password: pw.input.value,
        display_name: name.value.trim() || undefined,
      });
      setToken(s.token);
      onDone();
    } catch (err) {
      delete submit.dataset.state;
      check();
      flash(form, "shake");
      if (err instanceof ApiError && err.status === 403) {
        errs.replaceChildren(h("div.err", icon("alert"), h("span", t("ui-setup-wrong-code"))));
        code.dataset.bad = "true";
        form.querySelector<HTMLElement>('[data-step="1"]')!.dataset.done = "bad";
        flash(code, "shake");
        code.focus();
      } else if (err instanceof ApiError && err.status === 409) {
        errs.replaceChildren(h("div.err", icon("info"), h("span", t("ui-setup-done-already"))), btn(t("ui-login"), "right", onDone, { kind: "primary" }));
      } else {
        authError(errs, err, submit);
      }
    }
  });

  const hint = h(
    "div.auth-card.side",
    h("header.card-h", icon("terminal"), h("h2", t("ui-setup-where"))),
    terminal([
      ["$ ", h("b", "oshi serve")],
      [h("span.term-warn", "WARN "), t("ui-setup-log-line"), " ", h("mark", "K7QM-4XPA")],
    ]),
    terminal([["$ ", h("b", "oshi init")], [t("ui-setup-init-line"), " ", h("mark", "K7QM-4XPA")]]),
    terminal([["$ ", h("b", "cat <data>/run/setup-code")], [h("mark", "K7QM-4XPA")]]),
  );
  const el = authShell(form, hint);
  el.classList.add("setup");
  queueMicrotask(() => code.focus());
  check();
  return el;
}
