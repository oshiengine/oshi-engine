// Engine API client. The token (a login session or a pasted API key) is
// kept in localStorage under `oshi.key`, shared by every part on the domain.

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

export function setToken(t: string | null) {
  if (t) localStorage.setItem(KEY, t);
  else localStorage.removeItem(KEY);
}

let onUnauthorized: () => void = () => undefined;

/** Called on any 401 from an authenticated call. */
export function setUnauthorizedHandler(fn: () => void) {
  onUnauthorized = fn;
}

interface CallOpts {
  raw?: Blob;
  contentType?: string;
  keepalive?: boolean;
  public?: boolean;
  /** Use this token instead of the stored one, without the 401 handler. */
  token?: string;
}

async function call<T>(method: string, path: string, body?: unknown, opts: CallOpts = {}): Promise<T> {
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
  const data = await res.json().catch(() => null);
  if (!res.ok) {
    const err = new ApiError(res.status, data?.error?.kind ?? String(res.status), data?.error?.message ?? res.statusText);
    if (res.status === 401 && !opts.public && !opts.token && tk) onUnauthorized();
    throw err;
  }
  return data as T;
}

export const api = {
  get: <T>(p: string) => call<T>("GET", p),
  post: <T>(p: string, b: unknown = {}, o?: CallOpts) => call<T>("POST", p, b, o),
  put: <T>(p: string, b: unknown) => call<T>("PUT", p, b),
  patch: <T>(p: string, b: unknown) => call<T>("PATCH", p, b),
  del: <T>(p: string, o?: CallOpts) => call<T>("DELETE", p, undefined, o),
  upload: <T>(p: string, file: Blob) => call<T>("POST", p, undefined, { raw: file }),
  publicGet: <T>(p: string) => call<T>("GET", p, undefined, { public: true }),
  getWith: <T>(p: string, tk: string) => call<T>("GET", p, undefined, { token: tk }),
  publicPost: <T>(p: string, b: unknown) => call<T>("POST", p, b, { public: true }),
};

/** Query string from the set values. */
export function qs(params: Record<string, string | number | null | undefined>): string {
  const u = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== null && v !== undefined && v !== "") u.set(k, String(v));
  const s = u.toString();
  return s ? `?${s}` : "";
}

// ---- media ------------------------------------------------------------------

const blobs = new Map<string, Promise<string>>();

/** Object URL for a media file. `<img src>` cannot send the bearer header. */
export function mediaUrl(id: string): Promise<string> {
  let p = blobs.get(id);
  if (!p) {
    p = fetch(`/v1/media/${encodeURIComponent(id)}`, { headers: { Authorization: `Bearer ${token() ?? ""}` } }).then(
      async (r) => {
        if (!r.ok) throw new ApiError(r.status, "media", r.statusText);
        return URL.createObjectURL(await r.blob());
      },
    );
    p.catch(() => blobs.delete(id));
    blobs.set(id, p);
  }
  return p;
}

// ---- event stream -------------------------------------------------------------

export interface EngineEvent {
  type: string;
  [k: string]: unknown;
}

type Listener = (e: EngineEvent) => void;
const listeners = new Map<string, Set<Listener>>();
const stateListeners = new Set<(live: boolean) => void>();
let ws: WebSocket | null = null;
let retry = 1000;
let live = false;
let stopped = true;

function setLive(v: boolean) {
  live = v;
  for (const fn of stateListeners) fn(v);
}

function open() {
  if (stopped || !token()) return;
  const proto = location.protocol === "https:" ? "wss" : "ws";
  const sock = new WebSocket(`${proto}://${location.host}/v1/events?token=${encodeURIComponent(token() ?? "")}`);
  ws = sock;
  sock.onopen = () => {
    retry = 1000;
    setLive(true);
  };
  sock.onmessage = (m) => {
    let env: { event?: EngineEvent };
    try {
      env = JSON.parse(m.data);
    } catch {
      return;
    }
    const ev = env.event;
    if (!ev) return;
    for (const fn of listeners.get(ev.type) ?? []) fn(ev);
    for (const fn of listeners.get("*") ?? []) fn(ev);
  };
  sock.onclose = () => {
    if (ws !== sock) return;
    ws = null;
    setLive(false);
    if (!stopped) setTimeout(open, retry);
    retry = Math.min(retry * 2, 30000);
  };
}

export function startEvents() {
  if (!stopped) return;
  stopped = false;
  open();
}

export function stopEvents() {
  stopped = true;
  ws?.close();
  ws = null;
  setLive(false);
}

/** Subscribes to one event type ("*" for all). Returns the unsubscribe. */
export function onEvent(type: string, fn: Listener): () => void {
  let set = listeners.get(type);
  if (!set) listeners.set(type, (set = new Set()));
  set.add(fn);
  return () => set.delete(fn);
}

export function onLive(fn: (live: boolean) => void): () => void {
  stateListeners.add(fn);
  fn(live);
  return () => stateListeners.delete(fn);
}
