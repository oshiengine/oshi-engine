// Password input with a show/hide eye and a length and strength meter.

import { h, input } from "@shared/dom";
import { t } from "@shared/i18n";
import { icon } from "../icons";

export const MIN_PASSWORD = 8;

function strength(pw: string): number {
  const n = [...pw].length;
  if (n < MIN_PASSWORD) return 0;
  let s = 1;
  if (n >= 12) s++;
  if (n >= 16) s++;
  const classes = [/[a-z]/, /[A-Z]/, /[0-9]/, /[^a-zA-Z0-9]/].filter((r) => r.test(pw)).length;
  if (classes >= 3) s++;
  return Math.min(4, s);
}

export function passwordField(opts: { placeholder?: string; autocomplete?: string; meter?: boolean; name?: string } = {}) {
  const inp = input({
    type: "password",
    placeholder: opts.placeholder ?? "",
    autocomplete: opts.autocomplete ?? "current-password",
    name: opts.name,
    required: true,
  });
  const eye = h("button.eye", { type: "button", title: t("ui-password-show"), "aria-label": t("ui-password-show"), tabindex: "-1" }, icon("eye"));
  eye.addEventListener("click", () => {
    const show = inp.type === "password";
    inp.type = show ? "text" : "password";
    eye.replaceChildren(icon(show ? "eyeOff" : "eye"));
    inp.focus();
  });
  const wrap = h("div.pw", inp, eye);
  let meterEl: HTMLElement | null = null;
  if (opts.meter) {
    const cells = Array.from({ length: 4 }, () => h("i"));
    const count = h("span.pw-count");
    const word = h("span.pw-word");
    meterEl = h("div.pw-meter", { "data-level": "0" }, h("span.pw-cells", ...cells), count, word);
    const paint = () => {
      const n = [...inp.value].length;
      const s = strength(inp.value);
      meterEl!.dataset.level = String(s);
      cells.forEach((c, i) => c.classList.toggle("on", i < Math.max(s, n ? 0.5 : 0) || (s === 0 && i === 0 && n > 0)));
      count.textContent = n < MIN_PASSWORD ? `${n}/${MIN_PASSWORD}` : "";
      word.textContent = n ? t(["ui-pw-short", "ui-pw-ok", "ui-pw-good", "ui-pw-good", "ui-pw-strong"][s]) : "";
    };
    inp.addEventListener("input", paint);
    paint();
  }
  const el = h("div.pw-field", wrap, meterEl);
  return {
    el,
    input: inp,
    valid: () => [...inp.value].length >= MIN_PASSWORD,
    /** The field with a leading icon, and the meter as a separate row. */
    boxed: (ic: Element): HTMLElement[] => [h("label.in", ic, wrap), meterEl].filter((x): x is HTMLElement => x !== null),
  };
}
