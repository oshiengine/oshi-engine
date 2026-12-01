// Touching her avatar: the hand cursor shows where she can be touched; a
// tap or a pat (a stroke back and forth) plays the rig's reaction at once,
// shows a ring where it happened, and tells the engine. Dragging moves the
// parts the owner marked to follow a drag.

import { h } from "../dom";
import type { AvatarInfo } from "./types";
import { type Mounted, areas, reaction } from "./view";

/** Movement that still counts as a tap, px. */
const TAP_SLOP = 10;
/** Direction changes that make a stroke a pat. */
const PAT_TURNS = 2;

export type Gesture = "tap" | "pat";

export class Toucher {
  private down: { x: number; y: number; area: string | null; turns: number; lastDx: number; lastX: number; moved: number } | null = null;

  constructor(
    private stage: HTMLElement,
    private get: () => { m: Mounted; model: AvatarInfo } | null,
    private onTouch: (area: string, g: Gesture, reacted: string | null) => void,
  ) {
    stage.addEventListener("pointermove", (e) => this.move(e), { passive: true });
    stage.addEventListener("pointerdown", (e) => this.start(e));
    stage.addEventListener("pointerup", (e) => this.end(e));
    stage.addEventListener("pointercancel", () => this.cancel());
    stage.addEventListener("pointerleave", () => this.cancel());
  }

  private ignored(e: PointerEvent): boolean {
    return Boolean((e.target as HTMLElement | null)?.closest("button, a, input, .trip, .away"));
  }

  /** The first known touch area under a point. */
  private area(x: number, y: number): string | null {
    const cur = this.get();
    if (!cur) return null;
    const known = areas(cur.model);
    return cur.m.r.hitTest(x, y).find((a) => known.includes(a)) ?? null;
  }

  private move(e: PointerEvent) {
    const d = this.down;
    if (!d) {
      // the hand shows what can be touched
      this.stage.dataset.touch = String(!this.ignored(e) && Boolean(this.area(e.clientX, e.clientY)));
      return;
    }
    const dx = e.clientX - d.lastX;
    if (Math.abs(dx) > 4) {
      if (d.lastDx && Math.sign(dx) !== Math.sign(d.lastDx)) d.turns++;
      d.lastDx = dx;
      d.lastX = e.clientX;
    }
    d.moved = Math.max(d.moved, Math.hypot(e.clientX - d.x, e.clientY - d.y));
    this.get()?.m.r.drag(e.clientX - d.x, e.clientY - d.y);
  }

  private start(e: PointerEvent) {
    if (e.button !== 0 || this.ignored(e) || !this.get()) return;
    const area = this.area(e.clientX, e.clientY);
    const drags = (this.get()?.model.drag?.length ?? 0) > 0;
    if (!area && !drags) return;
    this.down = { x: e.clientX, y: e.clientY, area, turns: 0, lastDx: 0, lastX: e.clientX, moved: 0 };
    this.stage.setPointerCapture?.(e.pointerId);
  }

  private end(e: PointerEvent) {
    const d = this.down;
    this.down = null;
    const cur = this.get();
    cur?.m.r.drag(null);
    if (!d || !cur) return;
    const g: Gesture | null = d.turns >= PAT_TURNS ? "pat" : d.moved <= TAP_SLOP ? "tap" : null;
    const area = d.area ?? (g === "pat" ? this.area(e.clientX, e.clientY) : null);
    if (!g || !area) return;
    const r = reaction(cur.model, area, g);
    if (r?.group) cur.m.r.motion(r.group, Math.floor(Math.random() * (cur.model.motions.find((m) => m.group === r.group)?.count || 1)));
    if (r?.tracks?.length) cur.m.r.tracks(r.tracks);
    this.ring(e.clientX, e.clientY, g);
    this.onTouch(area, g, r?.group ?? r?.tracks?.[0]?.animation ?? null);
  }

  private cancel() {
    if (!this.down) return;
    this.down = null;
    this.get()?.m.r.drag(null);
  }

  /** A ring where the touch landed; two for a pat. */
  private ring(x: number, y: number, g: Gesture) {
    const r = this.stage.getBoundingClientRect();
    for (let i = 0; i < (g === "pat" ? 2 : 1); i++) {
      const el = h("span.touch-fx", { "data-g": g });
      el.style.left = `${x - r.left}px`;
      el.style.top = `${y - r.top}px`;
      el.style.animationDelay = `${i * 140}ms`;
      this.stage.append(el);
      el.addEventListener("animationend", () => el.remove());
    }
  }
}
