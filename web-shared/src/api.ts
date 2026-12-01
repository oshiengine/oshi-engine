// Engine API client. The token (a login session or an API key) lives in
// localStorage under `oshi.key`, shared by every part on the domain.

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

export interface CallOpts {
  raw?: Blob;
  contentType?: string;
  keepalive?: boolean;
  public?: boolean;
  /** Use this token instead of the stored one, without the 401 handler. */
  token?: string;
}

/** Sends a request and throws an ApiError unless the answer is 2xx. */
async function request(method: string, path: string, body: unknown, opts: CallOpts): Promise<Response> {
  const headers: Record<string, string> = {};
  const tk = opts.token ?? token();
  if (tk && !opts.public) headers.Authorization = `Bearer ${tk}`;
  let payload: BodyInit | undefined;
  if (opts.raw) {
    payload = opts.raw;
    headers["Content-Type"] = opts.contentType || opts.raw.type || "application/octet-stream";
  } else if (body !== undefined) {
    payload = JSON.stringify(body);
    headers["Content-Type"] = "application/json";
  }
  let res: Response;
  try {
    res = await fetch(path, { method, headers, body: payload, keepalive: opts.keepalive });
  } catch (e) {
    throw new ApiError(0, "network", e instanceof Error ? e.message : String(e));
  }
  if (!res.ok) {
    const data = await res.json().catch(() => null);
    const err = new ApiError(res.status, data?.error?.kind ?? String(res.status), data?.error?.message ?? res.statusText);
    if (res.status === 401 && !opts.public && !opts.token && tk) onUnauthorized();
    throw err;
  }
  return res;
}

async function call<T>(method: string, path: string, body?: unknown, opts: CallOpts = {}): Promise<T> {
  const res = await request(method, path, body, opts);
  return (await res.json().catch(() => null)) as T;
}

export const api = {
  get: <T>(p: string) => call<T>("GET", p),
  post: <T>(p: string, b: unknown = {}, o?: CallOpts) => call<T>("POST", p, b, o),
  put: <T>(p: string, b: unknown) => call<T>("PUT", p, b),
  patch: <T>(p: string, b: unknown) => call<T>("PATCH", p, b),
  del: <T>(p: string, o?: CallOpts) => call<T>("DELETE", p, undefined, o),
  /** Raw file body, e.g. to `POST /v1/media`. */
  upload: <T>(p: string, file: Blob) => call<T>("POST", p, undefined, { raw: file }),
  /** Raw file body with PUT, e.g. a runtime script. */
  putFile: <T>(p: string, file: Blob, contentType?: string) => call<T>("PUT", p, undefined, { raw: file, contentType }),
  publicGet: <T>(p: string) => call<T>("GET", p, undefined, { public: true }),
  publicPost: <T>(p: string, b: unknown) => call<T>("POST", p, b, { public: true }),
  getWith: <T>(p: string, tk: string) => call<T>("GET", p, undefined, { token: tk }),
  /** A file the key may read, as a Blob (`<img>` cannot send the key). */
  blob: async (p: string): Promise<Blob> => (await request("GET", p, undefined, {})).blob(),
};

/** Query string from the set values. */
export function qs(params: Record<string, string | number | null | undefined>): string {
  const u = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== null && v !== undefined && v !== "") u.set(k, String(v));
  const s = u.toString();
  return s ? `?${s}` : "";
}

/** Localized text for an API error, by kind. */
export function errorText(err: unknown): string {
  if (err instanceof ApiError) {
    const key = `ui-error-${err.kind.replace(/_/g, "-")}`;
    return has(key) ? t(key) : t("ui-error-generic");
  }
  return t("ui-error-generic");
}
