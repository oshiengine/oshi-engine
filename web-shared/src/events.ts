// Event stream: one WebSocket with backoff, clock pings, and a callback on
// every reconnect so the page can fetch its state again.

import { token } from "./api";
import { addPong } from "./clock";
import type { EngineEvent } from "./types";

export interface StreamOpts {
  /** Ask for every chat's events (owner and admin keys). */
  mine: boolean;
  onEvent: (e: EngineEvent) => void;
  /** After a reconnect or a `lagged` frame: state may be stale. */
  onStale: () => void;
  onLive: (live: boolean) => void;
}

export class Stream {
  private ws: WebSocket | null = null;
  private retry = 1000;
  private stopped = false;
  private opened = false;
  private timers: number[] = [];
  private reopen: number | undefined;

  constructor(private opts: StreamOpts) {
    this.open();
    document.addEventListener("visibilitychange", this.onVisible);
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
    const mine = this.opts.mine ? "&mine=true" : "";
    const sock = new WebSocket(`${proto}://${location.host}/v1/events?token=${encodeURIComponent(tk)}${mine}`);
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
      let v: { type?: string; event?: EngineEvent; t?: number; server?: number };
      try {
        v = JSON.parse(m.data);
      } catch {
        return;
      }
      if (v.type === "pong") return addPong(Number(v.t), Number(v.server));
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
    document.removeEventListener("visibilitychange", this.onVisible);
    const ws = this.ws;
    this.ws = null;
    ws?.close();
    this.opts.onLive(false);
  }
}
