// Small form pieces shared by sign-up and the account menu: an input with
// an icon, a password field whose ticks light up to the minimum length,
// the invite code box and a busy/done button.

import { ApiError, errorText } from "./api";
import { flash, h } from "./dom";
import { t } from "./i18n";
import { icon } from "./icons";

export function field(ic: string, input: HTMLInputElement, extra?: HTMLElement | null): HTMLElement {
  return h("label.in", icon(ic), input, extra ?? null);
}

export function textInput(attrs: Record<string, unknown>): HTMLInputElement {
  return h("input", { type: "text", autocapitalize: "off", spellcheck: "false", ...attrs }) as HTMLInputElement;
}

/** Password input with a show button and `min` ticks that fill while typing. */
export function passwordField(min: number, attrs: Record<string, unknown>): { el: HTMLElement; input: HTMLInputElement; ok: () => boolean } {
  const input = h("input", { type: "password", minlength: String(min), ...attrs }) as HTMLInputElement;
  const eye = h("button.eye", { type: "button", tabindex: "-1", title: t("chat-password-show"), "aria-label": t("chat-password-show"), "aria-pressed": "false" }, icon("eye"));
  eye.addEventListener("click", () => {
    const show = input.type === "password";
    input.type = show ? "text" : "password";
    eye.setAttribute("aria-pressed", String(show));
  });
  const ticks = Array.from({ length: min }, () => h("i"));
  const done = icon("check", "len-ok");
  const meter = h("span.len", { "aria-hidden": "true" }, ...ticks, done);
  const paint = () => {
    const n = [...input.value].length;
    ticks.forEach((tk, i) => tk.classList.toggle("on", i < n));
    meter.dataset.ok = String(n >= min);
  };
  input.addEventListener("input", paint);
  paint();
  const el = h("div.pw", field("lock", input, eye), meter);
  return { el, input, ok: () => [...input.value].length >= min };
}

/** `XXXX-XXXX` while typing; spaces and case do not matter to the engine. */
export function codeInput(attrs: Record<string, unknown>): HTMLInputElement {
  const input = textInput({ inputmode: "text", autocomplete: "off", maxlength: "9", class: "code", ...attrs });
  input.addEventListener("input", () => {
    const raw = input.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 8);
    input.value = raw.length > 4 ? `${raw.slice(0, 4)}-${raw.slice(4)}` : raw;
  });
  return input;
}

export function formatCode(code: string): string {
  const raw = code.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 8);
  return raw.length > 4 ? `${raw.slice(0, 4)}-${raw.slice(4)}` : raw;
}

export function submitButton(label: string, ic: string, cls = "primary"): HTMLButtonElement {
  return h(`button.btn.${cls}`, { type: "submit" }, icon(ic, "i-idle"), icon("clock", "i-busy"), icon("check", "i-done"), h("span", label)) as HTMLButtonElement;
}

export function busy(b: HTMLButtonElement, on: boolean) {
  b.disabled = on;
  if (on) b.dataset.state = "busy";
  else delete b.dataset.state;
}

/** Minutes from a 429 message ("try again in 12 min"). */
export function waitMinutes(err: unknown): number {
  const m = err instanceof Error ? /(\d+)\s*min/.exec(err.message) : null;
  return m ? Number(m[1]) : 1;
}

export function errLine(text: string, ic = "alert"): HTMLElement {
  return h("div.err", { role: "alert" }, icon(ic), h("span", text));
}

/** Shows an API error under a form; 429 keeps the button off until the wait is over. */
export function showFailure(form: HTMLElement, errs: HTMLElement, submit: HTMLButtonElement, err: unknown, text?: string) {
  const limited = err instanceof ApiError && err.status === 429;
  flash(form, "shake");
  if (limited) {
    const minutes = waitMinutes(err);
    errs.replaceChildren(errLine(t("chat-rate-limited", { minutes }), "hourglass"));
    submit.disabled = true;
    setTimeout(() => {
      submit.disabled = false;
      errs.replaceChildren();
    }, minutes * 60000);
    return;
  }
  errs.replaceChildren(errLine(text ?? errorText(err)));
}

export async function copy(text: string, btn: HTMLElement) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    // older browsers or no permission: select a temporary field
    const ta = h("textarea", { style: { position: "fixed", opacity: "0" } }) as HTMLTextAreaElement;
    ta.value = text;
    document.body.append(ta);
    ta.select();
    document.execCommand("copy");
    ta.remove();
  }
  btn.dataset.state = "done";
  flash(btn, "pop");
  setTimeout(() => delete btn.dataset.state, 1400);
}
