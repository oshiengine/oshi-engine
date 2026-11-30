// Loads Fluent strings from the engine (`GET /v1/i18n/{locale}`). The UIs
// only use plain messages with `{ $name }` placeables, so a small parser is
// enough. Indented lines continue the message above them.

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
  // the engine falls back to English for unknown locales; format like the strings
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

/** `t(key)` when the key exists, otherwise `fallback`. */
export function tOr(key: string, fallback: string, args: Record<string, string | number> = {}): string {
  return key in strings ? t(key, args) : fallback;
}

export function locale(): string {
  return lang;
}

// ---- formatting --------------------------------------------------------------

export function fmtTime(iso: string | number | Date, tz?: string): string {
  return new Date(iso).toLocaleTimeString(lang, { hour: "2-digit", minute: "2-digit", timeZone: tz });
}

export function fmtHour(iso: string | number | Date, tz?: string): string {
  return new Date(iso).toLocaleTimeString(lang, { hour: "numeric", timeZone: tz });
}

/** Short weekday and date: "Mon 3 Nov". */
export function fmtDay(iso: string | number | Date): string {
  return new Date(iso).toLocaleDateString(lang, { weekday: "short", day: "numeric", month: "short" });
}

export function fmtShortDate(iso: string | number | Date): string {
  return new Date(iso).toLocaleDateString(lang, { day: "numeric", month: "short" });
}

export function fmtDate(iso: string | number | Date, tz?: string): string {
  return new Date(iso).toLocaleDateString(lang, { day: "numeric", month: "short", year: "numeric", timeZone: tz });
}

export function fmtDateTime(iso: string | number | Date, tz?: string): string {
  return new Date(iso).toLocaleString(lang, {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    timeZone: tz,
  });
}

function dayKey(d: Date): string {
  return `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
}

/** Whether two times fall on the same local day. */
export function sameDay(a: number, b: number): boolean {
  return dayKey(new Date(a)) === dayKey(new Date(b));
}

const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ["year", 31536000],
  ["month", 2592000],
  ["week", 604800],
  ["day", 86400],
  ["hour", 3600],
  ["minute", 60],
  ["second", 1],
];

/** "3 minutes ago", "in 2 hours", from the browser's own locale data. */
export function fmtRelative(iso: string | number | Date, now = Date.now()): string {
  const secs = Math.round((new Date(iso).getTime() - now) / 1000);
  const rtf = new Intl.RelativeTimeFormat(lang, { numeric: "auto", style: "short" });
  for (const [unit, size] of UNITS) {
    if (Math.abs(secs) >= size || unit === "second") return rtf.format(Math.round(secs / size), unit);
  }
  return "";
}

/** Remaining time as a clock: 2d 04:10:05, 04:10:05 or 10:05. */
export function fmtClock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const d = Math.floor(total / 86400);
  const hh = Math.floor((total % 86400) / 3600);
  const mm = Math.floor((total % 3600) / 60);
  const ss = total % 60;
  const p = (n: number) => String(n).padStart(2, "0");
  const clock = hh || d ? `${p(hh)}:${p(mm)}:${p(ss)}` : `${p(mm)}:${p(ss)}`;
  return d ? `${t("ui-days-short", { n: d })} ${clock}` : clock;
}

export function fmtBytes(n: number): string {
  const units = ["byte", "kilobyte", "megabyte", "gigabyte"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return new Intl.NumberFormat(lang, { style: "unit", unit: units[i], unitDisplay: "short", maximumFractionDigits: 1 }).format(n);
}

export function fmtNumber(n: number, digits = 2): string {
  return new Intl.NumberFormat(lang, { maximumFractionDigits: digits }).format(n);
}
