// Avatar controller. Asks the engine which avatar is active and, only while
// she is on screen, loads its runtimes (script tags) and then the renderer
// chunk for its kind. Animations start on the engine clock.

import { api } from "@shared/api";
import { msUntil } from "@shared/clock";
import type { ActiveAvatar, Animation, Fit } from "@shared/avatar/types";
import { type Mounted, kindOf, mount } from "@shared/avatar/view";

function splitMotion(m: string): [string, number | undefined] {
  const i = m.lastIndexOf(":");
  if (i > 0 && /^\d+$/.test(m.slice(i + 1))) return [m.slice(0, i), Number(m.slice(i + 1))];
  return [m, undefined];
}

export class Avatar {
  info: ActiveAvatar | null = null;
  /** The avatar is loaded and drawn. */
  ready = false;
  private m: Mounted | null = null;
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
    /** Owners and admins post the names a binary Spine skeleton holds. */
    private canEdit = false,
  ) {
    addEventListener("pointermove", (e) => this.m?.r.lookAt(e.clientX, e.clientY), { passive: true });
  }

  /** An avatar, its runtimes and the `avatar` feature can all show her. */
  get available(): boolean {
    const i = this.info;
    return Boolean(i && i.enabled && i.runtime?.installed && i.model && i.url && i.base_url && kindOf(i.model) !== "cubism2");
  }

  /** The renderer, for touches. */
  get mounted(): Mounted | null {
    return this.ready ? this.m : null;
  }

  async refresh(): Promise<void> {
    clearTimeout(this.timer);
    try {
      this.info = await api.get<ActiveAvatar>("/v1/avatars/active");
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

  /** What makes a reload necessary: the avatar and the choices drawn with it. */
  private modelKey(): string {
    const i = this.info;
    const m = i?.model;
    if (!m) return "";
    const sk = (m.skeletons ?? []).map((s) => `${s.id}:${s.order}:${s.x}:${s.y}:${s.scale}:${s.hidden}:${s.pma}:${Boolean(s.rig)}`);
    return [m.id, m.created_at, i.idle_motion_group ?? "", m.talk ?? "", m.skin ?? "", (m.follow ?? []).join(","), (m.drag ?? []).join(","), sk.join(";")].join("|");
  }

  private async apply() {
    if (!this.available) {
      this.teardown();
      return;
    }
    if (!this.want) return;
    if (this.m && this.key === this.modelKey()) {
      this.m.r.fit(this.fitting);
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
        if (!i?.model || !i.url || !i.base_url || !i.runtime) return;
        const key = this.modelKey();
        try {
          this.m = await mount(this.host, { model: i.model, url: i.url, base_url: i.base_url, idle: i.idle_motion_group, scripts: i.runtime.scripts }, this.m);
          this.m.r.run(this.want);
          this.key = key;
          this.m.r.fit(this.fitting, true);
          this.setReady(true);
          this.applyMood();
          void this.postRig();
          return;
        } catch (e) {
          if (retried) {
            console.warn("avatar:", e);
            this.failedKey = key;
            this.setReady(false);
            return;
          }
          // a file may have failed because its signed URL ran out
          retried = true;
          try {
            this.info = await api.get<ActiveAvatar>("/v1/avatars/active");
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

  /** Binary Spine skeletons are read here first: the engine keeps the names for `act`. */
  private async postRig() {
    const m = this.info?.model;
    const sp = this.m?.spine;
    if (!this.canEdit || !m || !sp || (m.skeletons ?? []).every((s) => s.rig)) return;
    try {
      await api.put(`/v1/avatars/${encodeURIComponent(m.id)}/rig`, { skeletons: sp.rigs() });
    } catch {
      /* the preview posts them too */
    }
  }

  private teardown() {
    this.m?.r.destroy();
    this.m = null;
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
      this.m?.r.run(true);
      void this.apply();
    } else {
      // stop drawing once she has faded out
      this.stopTimer = window.setTimeout(() => this.m?.r.run(false), 400);
    }
  }

  fit(f: Partial<Fit>) {
    Object.assign(this.fitting, f);
    this.m?.r.fit(this.fitting);
  }

  setSpeaking(on: boolean) {
    this.m?.r.setSpeaking(on);
  }

  /** Her strongest feeling; shown with `avatar.emotion_expressions` when mapped. */
  setMood(dominant: string | null) {
    if (dominant === this.mood) return;
    this.mood = dominant;
    this.applyMood();
  }

  private applyMood() {
    const name = this.mood ? this.info?.emotion_expressions?.[this.mood] : undefined;
    if (name && this.ready) this.m?.r.expression(name);
  }

  /** An `animation` event: starts at `start_at` on the engine clock. */
  play(a: Animation) {
    if (!this.ready || !this.m) return;
    const wait = msUntil(a.start_at);
    const later = (fn: () => void) => {
      const id = window.setTimeout(() => {
        this.pending = this.pending.filter((x) => x !== id);
        fn();
      }, Math.max(0, wait));
      this.pending.push(id);
    };
    if (a.skin) {
      const name = a.skin;
      later(() => this.m?.r.skin(name));
    }
    if (a.expression) {
      const name = a.expression;
      later(() => this.m?.r.expression(name));
    }
    // a late event whose motion is already over is skipped
    if (wait < 0 && a.duration_ms && -wait >= a.duration_ms) return;
    if (a.tracks?.length) {
      const parts = a.tracks;
      later(() => this.m?.r.tracks(parts));
    } else if (a.motion && this.m.kind !== "spine") {
      const [group, index] = splitMotion(a.motion);
      later(() => {
        if (index === undefined) this.m?.r.motion(group, Math.floor(Math.random() * this.count(group)));
        else this.m?.r.motion(group, index);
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
