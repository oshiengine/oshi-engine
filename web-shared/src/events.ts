// Event stream: one WebSocket with backoff, clock pings, and a callback on
// every reconnect so the page can fetch its state again. A chat page also
// says whether its person is using it (`active` and `idle` frames).

import { token } from "./api";
import { addPong } from "./clock";
import { IdleWatch } from "./idle";
import type { EngineEvent } from "./types";

export interface StreamOpts {
  /** Ask for every chat's events (owner and admin keys). */
  mine: boolean;
  onEvent: (e: EngineEvent) => void;
  /** After a reconnect, a `lagged` frame or coming back from idle: state may be stale. */
  onStale: () => void;
  onLive: (live: boolean) => void;
  /** A chat page of this platform: its person counts as online there while it is in use. */
  presence?: {
    platform: string;
    /** `client_idle_minutes` from `GET /v1/ui`; pongs carry later changes. */
    minutes: number;
    onIdle: (idle: boolean) => void;
  };
}

export class Stream {
  private ws: WebSocket | null = null;
  private retry = 1000;
  private stopped = false;
  private opened = false;
  private timers: number[] = [];
  private reopen: number | undefined;
  private watch: IdleWatch | null = null;

  constructor(private opts: StreamOpts) {
    const p = opts.presence;
    if (p) {
      this.watch = new IdleWatch({
        minutes: p.minutes,
        onIdle: (idle) => {
          this.send({ type: idle ? "idle" : "active" });
          p.onIdle(idle);
          if (!idle) opts.onStale();
        },
        onUse: () => this.send({ type: "active" }),
      });
    }
    this.open();
    document.addEventListener("visibilitychange", this.onVisible);
  }

  /** Whether the page counts as idle now. */
  get idle(): boolean {
    return this.watch?.idle ?? false;
  }

  /** Leaves the idle state, as any input would. */
  wake() {
    this.watch?.wake();
  }

  private onVisible = () => {
    if (document.visibilityState !== "visible") return;
    if (!this.ws && !this.stopped) {
      clearTimeout(this.reopen);
      this.open();
    } else this.burst();
  };

  private send(v: unknown) {
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(v));
  }

  private ping = () => this.send({ type: "ping", t: Date.now() });

  /** Three pings a moment apart, for a fresh clock estimate. */
  private burst() {
    for (const ms of [0, 700, 1500]) this.timers.push(window.setTimeout(this.ping, ms));
  }

  private clearTimers() {
    for (const id of this.timers) clearTimeout(id);
    this.timers = [];
  }

  private open() {
    const tk = token();
    if (this.stopped || !tk) return;
    const proto = location.protocol === "https:" ? "wss" : "ws";
    let q = this.opts.mine ? "&mine=true" : "";
    if (this.opts.presence) q += `&platform=${encodeURIComponent(this.opts.presence.platform)}${this.idle ? "&idle=true" : ""}`;
    const sock = new WebSocket(`${proto}://${location.host}/v1/events?token=${encodeURIComponent(tk)}${q}`);
    this.ws = sock;
    sock.onopen = () => {
      this.retry = 1000;
      this.opts.onLive(true);
      this.burst();
      // every 10 to 30 seconds
      const loop = () => {
        this.ping();
        this.timers.push(window.setTimeout(loop, 10000 + Math.random() * 15000));
      };
      this.timers.push(window.setTimeout(loop, 12000));
      if (this.opened) this.opts.onStale();
      this.opened = true;
    };
    sock.onmessage = (m) => {
      let v: { type?: string; event?: EngineEvent; t?: number; server?: number; idle_minutes?: number };
      try {
        v = JSON.parse(m.data);
      } catch {
        return;
      }
      if (v.type === "pong") {
        if (v.idle_minutes) this.watch?.setMinutes(v.idle_minutes);
        return addPong(Number(v.t), Number(v.server));
      }
      if (v.type === "lagged") return this.opts.onStale();
      if (v.event) this.opts.onEvent(v.event);
    };
    sock.onclose = () => {
      if (this.ws !== sock) return;
      this.ws = null;
      this.clearTimers();
      this.opts.onLive(false);
      if (this.stopped) return;
      const wait = this.retry * (0.75 + Math.random() * 0.5);
      this.retry = Math.min(this.retry * 2, 30000);
      this.reopen = window.setTimeout(() => this.open(), wait);
    };
  }

  stop() {
    this.stopped = true;
    clearTimeout(this.reopen);
    this.clearTimers();
    this.watch?.stop();
    document.removeEventListener("visibilitychange", this.onVisible);
    const ws = this.ws;
    this.ws = null;
    ws?.close();
    this.opts.onLive(false);
  }
}
