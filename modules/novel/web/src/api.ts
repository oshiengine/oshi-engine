// Engine API client. The token (a login session or an API key) lives in
// localStorage under `oshi.key`, shared with the other parts on the domain.

import { has, t } from "./i18n";

const KEY = "oshi.key";

export class ApiError extends Error {
  constructor(
    public status: number,
    public kind: string,
    message: string,
  ) {
    super(message);
  }
}

export function token(): string | null {
  return localStorage.getItem(KEY);
}

export function setToken(v: string | null) {
  if (v) localStorage.setItem(KEY, v);
  else localStorage.removeItem(KEY);
}

let onUnauthorized: () => void = () => undefined;

/** Called on any 401 from an authenticated call. */
export function setUnauthorizedHandler(fn: () => void) {
  onUnauthorized = fn;
}

async function call<T>(method: string, path: string, body?: unknown, pub = false): Promise<T> {
  const headers: Record<string, string> = {};
  const tk = token();
  if (tk && !pub) headers.Authorization = `Bearer ${tk}`;
  if (body !== undefined) headers["Content-Type"] = "application/json";
  let res: Response;
  try {
    res = await fetch(path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  } catch (e) {
    throw new ApiError(0, "network", e instanceof Error ? e.message : String(e));
  }
  const data = await res.json().catch(() => null);
  if (!res.ok) {
    if (res.status === 401 && !pub && tk) onUnauthorized();
    throw new ApiError(res.status, data?.error?.kind ?? String(res.status), data?.error?.message ?? res.statusText);
  }
  return data as T;
}

export const api = {
  get: <T>(p: string) => call<T>("GET", p),
  post: <T>(p: string, b: unknown = {}) => call<T>("POST", p, b),
  publicGet: <T>(p: string) => call<T>("GET", p, undefined, true),
  publicPost: <T>(p: string, b: unknown) => call<T>("POST", p, b, true),
};

/** Localized text for an API error, by kind. */
export function errorText(err: unknown): string {
  if (err instanceof ApiError) {
    const key = `ui-error-${err.kind.replace(/_/g, "-")}`;
    return has(key) ? t(key) : t("ui-error-generic");
  }
  return t("ui-error-generic");
}
