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

function authHeaders(pub: boolean): Record<string, string> {
  const tk = token();
  return tk && !pub ? { Authorization: `Bearer ${tk}` } : {};
}

async function finish<T>(res: Response, pub: boolean): Promise<T> {
  const data = await res.json().catch(() => null);
  if (!res.ok) {
    if (res.status === 401 && !pub && token()) onUnauthorized();
    throw new ApiError(res.status, data?.error?.kind ?? String(res.status), data?.error?.message ?? res.statusText);
  }
  return data as T;
}

async function send(path: string, init: RequestInit): Promise<Response> {
  try {
    return await fetch(path, init);
  } catch (e) {
    throw new ApiError(0, "network", e instanceof Error ? e.message : String(e));
  }
}

async function call<T>(method: string, path: string, body?: unknown, pub = false): Promise<T> {
  const headers = authHeaders(pub);
  if (body !== undefined) headers["Content-Type"] = "application/json";
  const res = await send(path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  return finish<T>(res, pub);
}

export interface MediaInfo {
  id: string;
  mime: string;
  size: number;
  name: string | null;
}

export const api = {
  get: <T>(p: string) => call<T>("GET", p),
  post: <T>(p: string, b: unknown = {}) => call<T>("POST", p, b),
  del: <T>(p: string) => call<T>("DELETE", p),
  publicGet: <T>(p: string) => call<T>("GET", p, undefined, true),
  publicPost: <T>(p: string, b: unknown) => call<T>("POST", p, b, true),

  /** Raw file body to `POST /v1/media`. */
  async upload(file: Blob, name: string): Promise<MediaInfo> {
    const headers = authHeaders(false);
    headers["Content-Type"] = file.type || "application/octet-stream";
    const res = await send(`/v1/media?name=${encodeURIComponent(name)}`, { method: "POST", headers, body: file });
    return finish<MediaInfo>(res, false);
  },

  /** A file the key may read, as a Blob (`<img>` cannot send the key). */
  async blob(path: string): Promise<Blob> {
    const res = await send(path, { headers: authHeaders(false) });
    if (!res.ok) await finish(res, false);
    return res.blob();
  },
};

/** Localized text for an API error, by kind. */
export function errorText(err: unknown): string {
  if (err instanceof ApiError) {
    const key = `ui-error-${err.kind.replace(/_/g, "-")}`;
    return has(key) ? t(key) : t("ui-error-generic");
  }
  return t("ui-error-generic");
}
