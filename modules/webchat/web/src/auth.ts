// Sign-in and sign-up. On 16:9 both forms sit side by side; on 1:2 a
// switch on top shows one. `#signup/<code>` opens sign-up with the invite
// code filled in. The session key is shared with the other parts
// through `oshi.key`.

import { ApiError, api, setToken } from "@shared/api";
import { flash, h, wide } from "@shared/dom";
import { t } from "@shared/i18n";
import type { Me, UiInfo } from "@shared/types";
import { displayName, settingsUrl } from "./account";
import { busy, codeInput, errLine, field, formatCode, passwordField, showFailure, submitButton, textInput } from "./forms";
import { monogram } from "./her";
import { icon } from "./icons";
import type { Session, SignupInfo } from "./types";

export interface AuthOpts {
  ui: UiInfo | null;
  signup: SignupInfo;
  /** Invite code from `#signup/<code>`. */
  code: string | null;
  /** Already signed in (an invite link opened in a signed-in browser). */
  current: Me | null;
  onDone: (s: Session) => void;
  onContinue: () => void;
}

const USERNAME = /^[A-Za-z0-9._@-]{1,64}$/;

function brand(): HTMLElement {
  return h("header.auth-brand", h("span.brand-ic", icon("chat")), h("h1", t("chat-title")));
}

function signInForm(o: AuthOpts): HTMLElement {
  const user = textInput({ autocomplete: "username", placeholder: t("chat-username"), required: true });
  const pw = h("input", { type: "password", autocomplete: "current-password", placeholder: t("chat-password"), required: true }) as HTMLInputElement;
  const errs = h("div.errs");
  const submit = submitButton(t("chat-sign-in"), "login");
  const form = h("form.auth-card", { "data-form": "in" }, h("h2", icon("login"), h("span", t("chat-sign-in"))), field("user", user), field("lock", pw), errs, submit);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!user.value.trim()) return flash(user.parentElement!, "shake");
    if (!pw.value) return flash(pw.parentElement!, "shake");
    busy(submit, true);
    try {
      const s = await api.publicPost<Session>("/v1/auth/login", { username: user.value.trim(), password: pw.value });
      submit.dataset.state = "done";
      setToken(s.token);
      o.onDone(s);
    } catch (err) {
      busy(submit, false);
      const st = err instanceof ApiError ? err.status : 0;
      const text = st === 401 ? t("chat-login-wrong") : st === 403 ? t("chat-login-disabled") : undefined;
      showFailure(form, errs, submit, err, text);
    }
  });
  return form;
}

function signUpForm(o: AuthOpts): HTMLElement {
  const mode = o.signup.mode;
  const user = textInput({ autocomplete: "username", placeholder: t("chat-username"), required: true, maxlength: "64" });
  const pw = passwordField(o.signup.min_password || 8, { autocomplete: "new-password", placeholder: t("chat-password"), required: true });
  const name = textInput({ autocomplete: "nickname", autocapitalize: "words", spellcheck: "false", placeholder: t("chat-display-name"), maxlength: "60" });
  const code = codeInput({ placeholder: mode === "invite" ? t("chat-invite-code") : t("chat-invite-optional"), required: mode === "invite" });
  const codeField = field("ticket", code);
  if (o.code) {
    code.value = formatCode(o.code);
    codeField.dataset.filled = "true";
  }
  const errs = h("div.errs");
  const submit = submitButton(t("chat-sign-up"), "plus");
  const form = h(
    "form.auth-card",
    { "data-form": "up" },
    h("h2", icon("plus"), h("span", t("chat-sign-up"))),
    codeField,
    field("user", user),
    pw.el,
    field("id", name),
    errs,
    submit,
  );
  user.addEventListener("input", () => user.parentElement!.classList.toggle("bad", Boolean(user.value) && !USERNAME.test(user.value.trim())));
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (mode === "invite" && code.value.replace(/-/g, "").length < 8) return flash(codeField, "shake");
    if (!USERNAME.test(user.value.trim())) return flash(user.parentElement!, "shake");
    if (!pw.ok()) return flash(pw.el, "shake");
    busy(submit, true);
    try {
      const s = await api.publicPost<Session>("/v1/auth/signup", {
        username: user.value.trim(),
        password: pw.input.value,
        display_name: name.value.trim() || undefined,
        invite: code.value.trim() || undefined,
      });
      submit.dataset.state = "done";
      setToken(s.token);
      o.onDone(s);
    } catch (err) {
      busy(submit, false);
      const st = err instanceof ApiError ? err.status : 0;
      let text: string | undefined;
      if (st === 403) {
        text = code.value ? t("chat-invite-wrong") : t("chat-signup-closed");
        if (code.value) flash(codeField, "shake");
      } else if (st === 409) {
        text = t("chat-username-taken");
        flash(user.parentElement!, "shake");
      } else if (st === 400) text = t("chat-signup-invalid");
      showFailure(form, errs, submit, err, text);
    }
  });
  return form;
}

export function authScreen(o: AuthOpts): HTMLElement {
  const canSignUp = o.signup.mode !== "off";
  const inForm = signInForm(o);
  const upForm = canSignUp ? signUpForm(o) : null;
  const startUp = Boolean(o.code) && canSignUp;
  const root = h("div.auth", { "data-show": startUp ? "up" : "in", "data-both": String(Boolean(upForm)) });

  let sw: HTMLElement | null = null;
  if (upForm) {
    // 1:2 only: one form at a time
    const opt = (id: "in" | "up", label: string, ic: string) => {
      const b = h("button", { type: "button", role: "tab", "aria-selected": String(root.dataset.show === id) }, icon(ic), h("span", label));
      b.addEventListener("click", () => {
        root.dataset.show = id;
        for (const x of sw!.querySelectorAll("button")) x.setAttribute("aria-selected", String(x === b));
        (root.querySelector(`[data-form="${id}"] input`) as HTMLInputElement | null)?.focus();
      });
      return b;
    };
    sw = h("div.auth-switch", { role: "tablist" }, opt("in", t("chat-sign-in"), "login"), opt("up", t("chat-sign-up"), "plus"));
  }

  let cont: HTMLElement | null = null;
  if (o.current) {
    const name = displayName(o.current);
    cont = h("button.continue", { type: "button" }, monogram(name, "sm"), h("span", t("chat-continue-as", { name })), icon("right"));
    cont.addEventListener("click", o.onContinue);
  }

  root.append(brand(), cont ?? "", sw ?? "", h("div.auth-forms", inForm, upForm));
  queueMicrotask(() => {
    const target = startUp && upForm ? (upForm.querySelector('input[autocomplete="username"]') as HTMLInputElement) : (inForm.querySelector("input") as HTMLInputElement);
    if (wide() || !startUp) target?.focus();
    if (startUp && upForm) flash(upForm.querySelector("[data-filled]") ?? upForm, "pop");
  });
  return root;
}

/** No owner login yet: it is made once, in the settings part. */
export function setupFirst(ui: UiInfo | null): HTMLElement {
  const url = settingsUrl(ui);
  return h(
    "div.auth",
    brand(),
    h(
      "div.auth-forms",
      h("div.auth-card", h("h2", icon("settings"), h("span", t("chat-setup-first"))), url ? h("a.btn.primary", { href: url }, icon("settings"), h("span", t("chat-part-settings")), icon("right")) : null),
    ),
  );
}

/** The key cannot chat (no person behind it), or the engine failed. */
export function blocked(text: string, onLogout: () => void, onRetry?: () => void): HTMLElement {
  const out = h("button.btn.ghost", { type: "button" }, icon("logout"), h("span", t("chat-sign-out")));
  out.addEventListener("click", onLogout);
  let retry: HTMLElement | null = null;
  if (onRetry) {
    retry = h("button.btn.primary", { type: "button" }, icon("retry"), h("span", t("chat-retry")));
    retry.addEventListener("click", onRetry);
  }
  return h("div.auth", brand(), h("div.auth-forms", h("div.auth-card", errLine(text, onRetry ? "wifiOff" : "lock"), retry, out)));
}
