// Dark, OLED and light themes from the same tokens (tokens.css). The choice
// lives in localStorage under `oshi.theme`, so it carries over between parts
// on one domain. Without a stored choice the browser preference picks one.

import { h } from "./dom";
import { t } from "./i18n";

export type Theme = "dark" | "oled" | "light";
export const THEMES: readonly Theme[] = ["dark", "oled", "light"];
const KEY = "oshi.theme";

/** The stored choice as it is; a part may know more themes than these three. */
export function savedTheme(): string | null {
  return localStorage.getItem(KEY);
}

export function preferredTheme(): Theme {
  return matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

export function storedTheme(): Theme {
  const v = savedTheme();
  return THEMES.includes(v as Theme) ? (v as Theme) : preferredTheme();
}

/** Shows a theme; `save` keeps it as the choice. */
export function applyTheme(id: string, save = false) {
  document.documentElement.dataset.theme = id;
  if (save) localStorage.setItem(KEY, id);
  const bg = getComputedStyle(document.documentElement).getPropertyValue("--bg").trim();
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", bg);
  for (const el of document.querySelectorAll<HTMLElement>(".theme-pick button")) {
    el.setAttribute("aria-checked", String(el.dataset.th === id));
  }
}

export interface PickerOpts {
  /** Themes in order; the built-in three by default. */
  ids?: readonly string[];
  current?: string;
  name?: (id: string) => string;
  /** Tags of the marks inside each swatch. */
  marks?: readonly string[];
  /** Tag of the name shown under each swatch; none by default. */
  label?: string;
  /** Runs on a tap; saves and shows the theme by default. */
  pick?: (id: string) => void;
}

/** Swatches, each a tiny preview of its theme. */
export function themePicker(o: PickerOpts = {}): HTMLElement {
  const current = o.current ?? storedTheme();
  const name = o.name ?? ((id: string) => t(`ui-theme-${id}`));
  const pick = o.pick ?? ((id: string) => applyTheme(id, true));
  const marks = o.marks ?? ["i", "i", "i"];
  return h(
    "div.theme-pick",
    { role: "radiogroup", "aria-label": t("ui-theme") },
    ...(o.ids ?? THEMES).map((id) => {
      const b = h(
        "button",
        { type: "button", role: "radio", "data-th": id, "aria-checked": String(id === current), title: name(id) },
        h("span.swatch", { "data-theme": id }, ...marks.map((m) => h(m))),
        o.label ? h(o.label, name(id)) : null,
      );
      b.addEventListener("click", () => pick(id));
      return b;
    }),
  );
}
