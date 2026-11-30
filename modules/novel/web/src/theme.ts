// Dark, OLED and light themes from the same tokens as the settings part.
// The choice lives in localStorage (`oshi.theme`) and carries over between
// parts on the same domain. Themes style the chrome; the scene stays as is.

import { h } from "./dom";
import { t } from "./i18n";

export type Theme = "dark" | "oled" | "light";
const THEMES: Theme[] = ["dark", "oled", "light"];
const KEY = "oshi.theme";

export function storedTheme(): Theme {
  const v = localStorage.getItem(KEY) as Theme | null;
  if (v && THEMES.includes(v)) return v;
  return matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

export function applyTheme(theme: Theme, save = false) {
  document.documentElement.dataset.theme = theme;
  if (save) localStorage.setItem(KEY, theme);
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", getComputedStyle(document.documentElement).getPropertyValue("--bg").trim());
  for (const el of document.querySelectorAll<HTMLElement>(".theme-pick button")) {
    el.setAttribute("aria-checked", String(el.dataset.th === theme));
  }
}

/** Three swatches, each a tiny preview of its theme. */
export function themePicker(): HTMLElement {
  const cur = storedTheme();
  return h(
    "div.theme-pick",
    { role: "radiogroup", "aria-label": t("ui-theme") },
    ...THEMES.map((th) => {
      const b = h(
        "button",
        { type: "button", role: "radio", "data-th": th, "aria-checked": String(th === cur), title: t(`ui-theme-${th}`) },
        h("span.swatch", { "data-theme": th }, h("i"), h("i"), h("i")),
      );
      b.addEventListener("click", () => applyTheme(th, true));
      return b;
    }),
  );
}
