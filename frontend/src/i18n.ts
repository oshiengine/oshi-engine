// Loads Fluent strings from the engine. Only plain messages are used in
// the UI, so a small parser for `key = value` lines is enough.

let strings: Record<string, string> = {};

export async function loadLocale(locale: string) {
  const res = await fetch(`/v1/i18n/${encodeURIComponent(locale)}`);
  if (!res.ok) return;
  const src = await res.text();
  const out: Record<string, string> = {};
  for (const line of src.split("\n")) {
    const m = /^([a-z][a-z0-9-]*)\s*=\s*(.*)$/.exec(line);
    if (m) out[m[1]] = m[2].trim();
  }
  strings = out;
}

export function t(key: string, args: Record<string, string> = {}): string {
  let s = strings[key] ?? key;
  for (const [k, v] of Object.entries(args)) s = s.replaceAll(`{ $${k} }`, v);
  return s;
}
