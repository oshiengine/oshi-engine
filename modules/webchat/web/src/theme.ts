// The built-in themes plus the ones extension modules add. A part that
// does not know a stored theme falls back to the browser preference.

import { h } from "@shared/dom";
import { has, t } from "@shared/i18n";
import { THEMES, applyTheme as show, preferredTheme, savedTheme, themePicker as picker } from "@shared/theme";
import type { ExtTheme } from "./types";

const BUILTIN: readonly string[] = THEMES;

/** Extension themes by id, with their CSS loading. */
const ext = new Map<string, { theme: ExtTheme; ready: Promise<void> }>();
const listeners = new Set<() => void>();

function known(id: string | null): id is string {
  return Boolean(id && (BUILTIN.includes(id) || ext.has(id)));
}

export function storedTheme(): string {
  const v = savedTheme();
  return known(v) ? v : preferredTheme();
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

/** Shows a theme once its CSS is in; `save` keeps it as the choice. */
export async function applyTheme(id: string, save = false) {
  if (!known(id)) id = preferredTheme();
  await ext.get(id)?.ready;
  show(id, save);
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
  return picker({
    ids: [...BUILTIN, ...ext.keys()],
    current: document.documentElement.dataset.theme ?? storedTheme(),
    name: themeName,
    marks: ["i.sw-her", "i.sw-me"],
    label: "small",
    pick: (id) => void applyTheme(id, true),
  });
}
