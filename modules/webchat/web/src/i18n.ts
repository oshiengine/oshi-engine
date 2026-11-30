// Fluent strings from the engine (`GET /v1/i18n/{locale}`). Plain messages
// with `{ $name }` placeables only, like the other parts.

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

export function fmtTime(iso: string | number | Date, timeZone?: string): string {
  return new Date(iso).toLocaleTimeString(lang, { hour: "2-digit", minute: "2-digit", timeZone });
}

function dayKey(d: Date): string {
  return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
}

export function sameDay(a: number, b: number): boolean {
  return dayKey(new Date(a)) === dayKey(new Date(b));
}

/** "Today", "Yesterday", a weekday this week, or a date. */
export function fmtDay(ms: number): string {
  const d = new Date(ms);
  const now = new Date();
  if (sameDay(ms, now.getTime())) return t("chat-today");
  const y = new Date(now);
  y.setDate(now.getDate() - 1);
  if (sameDay(ms, y.getTime())) return t("chat-yesterday");
  const age = now.getTime() - ms;
  if (age < 6 * 86400000) return d.toLocaleDateString(lang, { weekday: "long" });
  const year = d.getFullYear() === now.getFullYear() ? undefined : "numeric";
  return d.toLocaleDateString(lang, { weekday: "short", day: "numeric", month: "long", year });
}

export function fmtShortDate(ms: number): string {
  return new Date(ms).toLocaleDateString(lang, { day: "numeric", month: "short" });
}

export function locale(): string {
  return lang;
}
