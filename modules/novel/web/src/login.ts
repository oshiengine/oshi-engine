// Sign-in: a compact card over a blurred default scene. Same login as the
// settings part; the session key is shared through `oshi.key`.

import { ApiError, api, errorText, setToken } from "@shared/api";
import { flash, h } from "@shared/dom";
import { t } from "@shared/i18n";
import type { UiInfo } from "@shared/types";
import { icon } from "./icons";
import { settingsUrl } from "./menu";
import { backdrop } from "./stage";

function blurredScene(): HTMLElement {
  return h("div.scene.blurred", backdrop(null, "her_home", false));
}

function failure(err: unknown): HTMLElement {
  if (err instanceof ApiError && err.status === 429) {
    const m = /(\d+)\s*min/.exec(err.message);
    return h("div.err.wait", { role: "alert" }, icon("hourglass"), h("span", t("ui-login-rate-limited", { minutes: m ? Number(m[1]) : 1 })));
  }
  const key = err instanceof ApiError ? (err.status === 401 ? "ui-login-wrong" : err.status === 403 ? "ui-login-disabled" : null) : null;
  return h("div.err", { role: "alert" }, icon("alert"), h("span", key ? t(key) : errorText(err)));
}

export function signIn(ui: UiInfo | null, setupNeeded: boolean, onDone: () => void): HTMLElement {
  const head = h("header.card-h", icon("novel"), h("h1", t("novel-title")));
  if (setupNeeded) {
    // the owner login is created once, in the settings part
    const url = settingsUrl(ui);
    return h(
      "div.signin",
      blurredScene(),
      h("div.card", head, h("p.muted", t("novel-setup-first")), url ? h("a.btn.primary.wide", { href: url }, icon("settings"), h("span", t("novel-part-settings")), icon("right")) : null),
    );
  }
  const user = h("input", { type: "text", autocomplete: "username", placeholder: t("ui-login-username"), autocapitalize: "off", spellcheck: "false", required: true }) as HTMLInputElement;
  const pw = h("input", { type: "password", autocomplete: "current-password", placeholder: t("ui-login-password"), required: true }) as HTMLInputElement;
  const errs = h("div.errs");
  const submit = h("button.btn.primary.wide", { type: "submit" }, h("span", t("ui-login")), icon("right")) as HTMLButtonElement;
  const form = h("form.card", head, h("label.in", icon("user"), user), h("label.in", icon("lock"), pw), errs, submit);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!user.value.trim()) return flash(user.parentElement!, "shake");
    submit.disabled = true;
    submit.dataset.state = "busy";
    try {
      const s = await api.publicPost<{ token: string }>("/v1/auth/login", { username: user.value.trim(), password: pw.value });
      setToken(s.token);
      submit.dataset.state = "done";
      onDone();
    } catch (err) {
      const limited = err instanceof ApiError && err.status === 429;
      submit.disabled = limited;
      delete submit.dataset.state;
      flash(form, "shake");
      errs.replaceChildren(failure(err));
      // the button comes back once the wait is over
      if (limited) {
        const m = /(\d+)\s*min/.exec(err.message);
        setTimeout(
          () => {
            submit.disabled = false;
            errs.replaceChildren();
          },
          (m ? Number(m[1]) : 1) * 60000,
        );
      }
    }
  });
  queueMicrotask(() => user.focus());
  return h("div.signin", blurredScene(), form);
}

/** Shown when the signed-in key cannot play (no user, novel mode off) or the engine failed. */
export function blocked(text: string, onLogout: () => void, ui: UiInfo | null, onRetry?: () => void): HTMLElement {
  const out = h("button.btn.ghost.wide", { type: "button" }, icon("logout"), h("span", t("ui-logout")));
  out.addEventListener("click", onLogout);
  let retry: HTMLElement | null = null;
  if (onRetry) {
    retry = h("button.btn.primary.wide", { type: "button" }, icon("backlog"), h("span", t("ui-retry")));
    retry.addEventListener("click", onRetry);
  }
  const url = settingsUrl(ui);
  return h(
    "div.signin",
    blurredScene(),
    h(
      "div.card",
      h("header.card-h", icon(onRetry ? "alert" : "lock"), h("h1", t("novel-title"))),
      h("p.muted", text),
      retry,
      !onRetry && url ? h("a.btn.ghost.wide", { href: url }, icon("settings"), h("span", t("novel-part-settings"))) : null,
      out,
    ),
  );
}
