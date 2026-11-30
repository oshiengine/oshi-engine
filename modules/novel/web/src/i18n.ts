// Fluent strings from the engine (`GET /v1/i18n/{locale}`). Plain messages
// with `{ $name }` placeables only, like the settings part.

let strings: Record<string, string> = {};
let lang = "en";

export async function loadLocale(locale: string) {
  let res = await fetch(`/v1/i18n/${encodeURIComponent(locale)}`);
  if (!res.ok && locale !== "en") res = await fetch("/v1/i18n/en");
  if (!res.ok) return;
  const out: Record<string, string> = {};
  let last: string | null = null;
  for (const line of (await res.text()).split("\n")) {
    const m = /^([a-zA-Z][a-zA-Z0-9_-]*)\s*=\s*(.*)$/.exec(line);
    if (m) {
      last = m[1];
      out[last] = m[2].trim();
    } else if (last && /^\s+\S/.test(line) && !/^\s*[.[*]/.test(line)) {
      out[last] = `${out[last]} ${line.trim()}`.trim();
    } else if (!line.trim() || line.startsWith("#")) {
      last = null;
    }
  }
  strings = out;
  lang = out["ui-locale"] ?? "en";
  document.documentElement.lang = lang;
}

export function has(key: string): boolean {
  return key in strings;
}

export function t(key: string, args: Record<string, string | number> = {}): string {
  let s = strings[key] ?? key;
  for (const [k, v] of Object.entries(args)) s = s.replace(new RegExp(`\\{\\s*\\$${k}\\s*\\}`, "g"), String(v));
  return s;
}

export function fmtTime(iso: string | number | Date): string {
  return new Date(iso).toLocaleTimeString(lang, { hour: "2-digit", minute: "2-digit" });
}

export function fmtDay(iso: string | number | Date): string {
  return new Date(iso).toLocaleDateString(lang, { weekday: "short", day: "numeric", month: "short" });
}
