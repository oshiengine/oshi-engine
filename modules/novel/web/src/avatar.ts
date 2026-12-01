// Avatar controller. Asks the engine which avatar is active and, only while
// she is on screen, loads Cubism Core (script tag) and then the renderer
// chunk. Animations start on the engine clock.

import { api } from "@shared/api";
import { msUntil } from "@shared/clock";
import type { Fit, Renderer } from "./live2d-render";
import type { ActiveModel, Animation } from "./types";

declare global {
  interface Window {
    Live2DCubismCore?: unknown;
  }
}

let core: Promise<void> | null = null;

function loadCore(url: string): Promise<void> {
  if (window.Live2DCubismCore) return Promise.resolve();
  core ??= new Promise<void>((resolve, reject) => {
    const s = document.createElement("script");
    s.src = url;
    s.onload = () => resolve();
    s.onerror = () => {
      core = null;
      s.remove();
      reject(new Error("Cubism Core did not load"));
    };
    document.head.append(s);
  });
  return core;
}

function splitMotion(m: string): [string, number | undefined] {
  const i = m.lastIndexOf(":");
  if (i > 0 && /^\d+$/.test(m.slice(i + 1))) return [m.slice(0, i), Number(m.slice(i + 1))];
  return [m, undefined];
}

export class Avatar {
  info: ActiveModel | null = null;
  /** The model is loaded and drawn. */
  ready = false;
  private r: Renderer | null = null;
  private key = "";
  private failedKey = "";
  private want = false;
  private loading: Promise<void> | null = null;
  private timer: number | undefined;
  private stopTimer: number | undefined;
  private fitting: Fit = { scale: 1, tall: false, cx: 0.5 };
  private mood: string | null = null;
  private pending: number[] = [];

  constructor(
    private host: HTMLElement,
    private onChange: () => void,
  ) {
    addEventListener("pointermove", (e) => this.r?.lookAt(e.clientX, e.clientY), { passive: true });
  }

  /** Model, Core and the `live2d` feature can all show her. */
  get available(): boolean {
    const i = this.info;
    return Boolean(i && i.enabled && i.core.installed && i.model && i.url && (i.model.kind ?? "live2d") === "live2d");
  }

  async refresh(): Promise<void> {
    clearTimeout(this.timer);
    try {
      this.info = await api.get<ActiveModel>("/v1/avatars/active");
    } catch {
      this.timer = window.setTimeout(() => this.refresh(), 60000);
      return;
    }
    // ask again well before the signed URLs run out
    const left = this.info.expires_at ? msUntil(this.info.expires_at) - 30 * 60000 : 30 * 60000;
    this.timer = window.setTimeout(() => this.refresh(), Math.max(60000, Math.min(left, 6 * 3600000)));
    this.fitting.scale = this.info.scale ?? 1;
    this.onChange();
    await this.apply();
  }

  private modelKey(): string {
    const i = this.info;
    return i?.model ? `${i.model.id}|${i.model.created_at}|${i.idle_motion_group ?? ""}` : "";
  }

  private async apply() {
    if (!this.available) {
      this.teardown();
      return;
    }
    if (!this.want) return;
    if (this.r && this.key === this.modelKey()) {
      this.r.fit(this.fitting);
      return;
    }
    if (this.failedKey === this.modelKey()) return;
    await this.ensure();
  }

  private ensure(): Promise<void> {
    if (this.loading) return this.loading;
    this.loading = (async () => {
      let retried = false;
      for (;;) {
        const i = this.info;
        if (!i?.model || !i.url) return;
        const key = this.modelKey();
        try {
          await loadCore(i.core.url);
          const mod = await import("./live2d-render");
          this.r ??= await mod.Renderer.create(this.host);
          this.r.run(this.want);
          await this.r.load(i.url, i.idle_motion_group || "Idle");
          this.key = key;
          this.r.fit(this.fitting, true);
          this.setReady(true);
          this.applyMood();
          return;
        } catch (e) {
          if (retried) {
            console.warn("live2d:", e);
            this.failedKey = key;
            this.setReady(false);
            return;
          }
          // a file may have failed because its signed URL ran out
          retried = true;
          try {
            this.info = await api.get<ActiveModel>("/v1/avatars/active");
          } catch {
            /* keep the old answer */
          }
          if (!this.available) return this.teardown();
        }
      }
    })().finally(() => {
      this.loading = null;
    });
    return this.loading;
  }

  private teardown() {
    this.r?.destroy();
    this.r = null;
    this.key = "";
    this.setReady(false);
  }

  private setReady(v: boolean) {
    if (this.ready === v) return;
    this.ready = v;
    this.onChange();
  }

  /** She is in the same scene: load or wake the renderer. */
  setPresent(on: boolean) {
    this.want = on;
    clearTimeout(this.stopTimer);
    if (on) {
      this.r?.run(true);
      void this.apply();
    } else {
      // stop drawing once she has faded out
      this.stopTimer = window.setTimeout(() => this.r?.run(false), 400);
    }
  }

  fit(f: Partial<Fit>) {
    Object.assign(this.fitting, f);
    this.r?.fit(this.fitting);
  }

  setSpeaking(on: boolean) {
    this.r?.setSpeaking(on);
  }

  /** Her strongest feeling; shown with `live2d.emotion_expressions` when mapped. */
  setMood(dominant: string | null) {
    if (dominant === this.mood) return;
    this.mood = dominant;
    this.applyMood();
  }

  private applyMood() {
    const name = this.mood ? this.info?.emotion_expressions?.[this.mood] : undefined;
    if (name && this.ready) this.r?.expression(name);
  }

  /** An `animation` event: starts at `start_at` on the engine clock. */
  play(a: Animation) {
    if (!this.ready || !this.r) return;
    const wait = msUntil(a.start_at);
    const later = (fn: () => void) => {
      const id = window.setTimeout(() => {
        this.pending = this.pending.filter((x) => x !== id);
        fn();
      }, Math.max(0, wait));
      this.pending.push(id);
    };
    if (a.expression) {
      const name = a.expression;
      later(() => this.r?.expression(name));
    }
    if (a.motion) {
      // a late event whose motion is already over is skipped
      if (wait < 0 && a.duration_ms && -wait >= a.duration_ms) return;
      const [group, index] = splitMotion(a.motion);
      later(() => {
        if (index === undefined) this.r?.motion(group, Math.floor(Math.random() * this.count(group)));
        else this.r?.motion(group, index);
      });
    }
  }

  private count(group: string): number {
    return this.info?.model?.motions.find((m) => m.group === group)?.count || 1;
  }

  stop() {
    clearTimeout(this.timer);
    clearTimeout(this.stopTimer);
    for (const id of this.pending) clearTimeout(id);
    this.teardown();
  }
}
