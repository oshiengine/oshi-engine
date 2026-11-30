// Dark, OLED and light themes from the same tokens. The choice is kept in
// localStorage (`oshi.theme`), which every part on the domain reads.

import { h } from "./dom";
import { t } from "./i18n";

export type Theme = "dark" | "oled" | "light";
export const THEMES: Theme[] = ["dark", "oled", "light"];
const KEY = "oshi.theme";

export function storedTheme(): Theme {
  const v = localStorage.getItem(KEY) as Theme | null;
  if (v && THEMES.includes(v)) return v;
  return matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

export function applyTheme(theme: Theme) {
  document.documentElement.dataset.theme = theme;
  localStorage.setItem(KEY, theme);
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
        h("span.sw-l", t(`ui-theme-${th}`)),
      );
      b.addEventListener("click", () => applyTheme(th));
      return b;
    }),
  );
}
