// Dark, OLED and light themes from the same tokens as the other parts,
// plus the themes extension modules add. The choice lives in localStorage
// (`oshi.theme`) and carries over between parts on the same domain; a part
// that does not know a theme falls back to the browser preference.

import { h } from "./dom";
import { has, t } from "./i18n";
import type { ExtTheme } from "./types";

const BUILTIN = ["dark", "oled", "light"];
const KEY = "oshi.theme";

/** Extension themes by id, with their CSS loading. */
const ext = new Map<string, { theme: ExtTheme; ready: Promise<void> }>();
const listeners = new Set<() => void>();

function fallback(): string {
  return matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

function known(id: string | null): id is string {
  return Boolean(id && (BUILTIN.includes(id) || ext.has(id)));
}

export function storedTheme(): string {
  const v = localStorage.getItem(KEY);
  return known(v) ? v : fallback();
}

/** Loads the CSS of extension themes; each sets tokens under its own data-theme. */
export function registerThemes(list: ExtTheme[]) {
  for (const th of list) {
    if (ext.has(th.id) || BUILTIN.includes(th.id)) continue;
    const link = h("link", { rel: "stylesheet", href: th.css, "data-ext-theme": th.id }) as HTMLLinkElement;
    const ready = new Promise<void>((done) => {
      link.addEventListener("load", () => done(), { once: true });
      link.addEventListener("error", () => done(), { once: true });
    });
    document.head.append(link);
    ext.set(th.id, { theme: th, ready });
  }
}

export function themeScheme(id = document.documentElement.dataset.theme ?? "dark"): "dark" | "light" {
  if (id === "light") return "light";
  return ext.get(id)?.theme.scheme === "light" ? "light" : "dark";
}

export async function applyTheme(id: string, save = false) {
  if (!known(id)) id = fallback();
  if (save) localStorage.setItem(KEY, id);
  await ext.get(id)?.ready;
  document.documentElement.dataset.theme = id;
  const bg = getComputedStyle(document.documentElement).getPropertyValue("--bg").trim();
  document.querySelector('meta[name="theme-color"]')?.setAttribute("content", bg);
  for (const el of document.querySelectorAll<HTMLElement>(".theme-pick button")) {
    el.setAttribute("aria-checked", String(el.dataset.th === id));
  }
  for (const fn of listeners) fn();
}

export function onThemeChange(fn: () => void): () => void {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

function themeName(id: string): string {
  const e = ext.get(id);
  if (e) return e.theme.name;
  return has(`ui-theme-${id}`) ? t(`ui-theme-${id}`) : id;
}

/** Swatches, each a tiny preview of its theme: background, her bubble, yours. */
export function themePicker(): HTMLElement {
  const cur = document.documentElement.dataset.theme ?? storedTheme();
  const ids = [...BUILTIN, ...ext.keys()];
  return h(
    "div.theme-pick",
    { role: "radiogroup", "aria-label": t("ui-theme") },
    ...ids.map((id) => {
      const b = h(
        "button",
        { type: "button", role: "radio", "data-th": id, "aria-checked": String(id === cur), title: themeName(id) },
        h("span.swatch", { "data-theme": id }, h("i.sw-her"), h("i.sw-me")),
        h("small", themeName(id)),
      );
      b.addEventListener("click", () => void applyTheme(id, true));
      return b;
    }),
  );
}
