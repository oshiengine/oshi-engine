// The Live2D renderer: PixiJS v8 and untitled-pixi-live2d-engine. The
// library comes in two builds, for Cubism 3 and later and for Cubism 2;
// each needs its runtime loaded first and is imported by view.ts.

// Pixi compiles shader code with `new Function` unless this is loaded;
// the page CSP allows WebAssembly, not eval.
import "pixi.js/unsafe-eval";
import { Application, extensions } from "pixi.js";
import type { CubismInternalModel, Live2DModel } from "untitled-pixi-live2d-engine/cubism";
import type { AvatarRenderer, Fit } from "./types";

/** `untitled-pixi-live2d-engine/cubism` or `/cubism-legacy`. */
export type Lib = typeof import("untitled-pixi-live2d-engine/cubism");

// Both builds register a render pipe called "live2d": only one at a time.
let registered: unknown = null;
function usePlugin(plugin: unknown) {
  if (registered === plugin) return;
  if (registered) extensions.remove(registered as any);
  extensions.add(plugin as any);
  registered = plugin;
}

// Cubism 2 models have their own parameter calls.
type Core = any;

export class Renderer implements AvatarRenderer {
  private model: Live2DModel | null = null;
  private mouth: (number | string)[] = [];
  private speaking = false;
  private targetX = 0;
  private fitting: Fit = { scale: 1, tall: false, cx: 0.5 };
  /** Parameters that follow a drag, with their range. */
  private dragParams: { index: number | string; min: number; max: number; at: number }[] = [];
  private dragNames: string[] = [];
  private dragBy: { x: number; y: number } | null = null;

  private constructor(
    private app: Application,
    private host: HTMLElement,
    private lib: Lib,
    /** Cubism 2. */
    private legacy: boolean,
  ) {
    app.ticker.add(() => this.step());
    new ResizeObserver(() => {
      app.resize();
      this.layout(true);
    }).observe(host);
  }

  static async create(host: HTMLElement, lib: Lib, legacy = false): Promise<Renderer> {
    usePlugin(lib.Live2DPlugin);
    const app = new Application();
    await app.init({
      backgroundAlpha: 0,
      resizeTo: host,
      antialias: true,
      autoDensity: true,
      resolution: Math.min(window.devicePixelRatio || 1, 2),
      // The models draw with WebGL. Without it this throws and the page
      // keeps the placeholder.
      preference: ["webgl"],
    });
    app.canvas.classList.add("l2d-canvas");
    host.append(app.canvas);
    return new Renderer(app, host, lib, legacy);
  }

  private core(): Core {
    return (this.model?.internalModel as CubismInternalModel | undefined)?.coreModel ?? null;
  }

  /** Index and range of each parameter id, for both generations. */
  private param(id: string): { index: number | string; min: number; max: number } | null {
    const core = this.core();
    if (!core) return null;
    if (this.legacy) {
      if (core.getParamIndex(id) < 0) return null;
      // Cubism 2 does not tell the range; angles go to 30, the rest to 1
      const r = /ANGLE/i.test(id) ? 30 : 1;
      return { index: id, min: -r, max: r };
    }
    for (let i = 0; i < core.getParameterCount(); i++) {
      if (core.getParameterId(i).getString().s === id) return { index: i, min: core.getParameterMinimumValue(i), max: core.getParameterMaximumValue(i) };
    }
    return null;
  }

  private set(index: number | string, v: number) {
    const core = this.core();
    if (!core) return;
    if (this.legacy) core.setParamFloat(index, v);
    else core.setParameterValueByIndex(index, v);
  }

  async load(url: string, idleGroup: string, drag: string[] = []): Promise<void> {
    const model = (await this.lib.Live2DModel.from(url, {
      ticker: this.app.ticker,
      autoHitTest: false,
      autoFocus: false,
      idleMotionGroup: idleGroup,
      // every motion now: the signed file URLs expire after some hours
      motionPreload: this.lib.MotionPreloadStrategy.ALL,
    })) as Live2DModel;
    this.unload();
    this.model = model;
    model.anchor.set(0.5, 0);
    this.app.stage.addChild(model);
    const im = model.internalModel as CubismInternalModel;
    const fallback = this.legacy ? "PARAM_MOUTH_OPEN_Y" : "ParamMouthOpenY";
    const ids = im.motionManager.lipSyncIds?.length ? im.motionManager.lipSyncIds : [fallback];
    this.mouth = ids.map((id) => this.param(id)?.index).filter((i): i is number | string => i !== undefined);
    this.setDrag(drag);
    im.on("beforeModelUpdate", () => {
      if (this.speaking && this.mouth.length) {
        // a loose open-close rhythm, roughly syllables
        const t = performance.now() / 1000;
        const v = 0.15 + 0.75 * Math.abs(Math.sin(t * 9.5) * Math.sin(t * 3.1 + 1));
        for (const i of this.mouth) this.set(i, v);
      }
      this.applyDrag();
    });
    this.layout(true);
  }

  /** Parameter ids of the model, for the preview; Cubism 2 cannot list them. */
  parameters(): string[] {
    const core = this.core();
    if (!core || this.legacy) return [];
    const out: string[] = [];
    for (let i = 0; i < core.getParameterCount(); i++) out.push(core.getParameterId(i).getString().s);
    return out;
  }

  setDrag(names: string[]) {
    this.dragNames = names;
    this.dragParams = [];
    for (const n of names) {
      const p = this.param(n);
      if (p) this.dragParams.push({ ...p, at: 0 });
    }
  }

  /** A held drag moves the marked parameters; they ease back after. */
  private applyDrag() {
    if (!this.core() || !this.dragParams.length) return;
    const h = this.host.clientHeight || 1;
    for (const [n, p] of this.dragParams.entries()) {
      // the first parameter follows sideways, the next up and down, and so on
      const d = this.dragBy ? (n % 2 === 0 ? this.dragBy.x : -this.dragBy.y) / (h * 0.25) : 0;
      const want = Math.max(-1, Math.min(1, d));
      p.at += (want - p.at) * (this.dragBy ? 0.3 : 0.1);
      const mid = (p.min + p.max) / 2;
      const half = (p.max - p.min) / 2;
      this.set(p.index, mid + p.at * half);
    }
  }

  drag(dx: number | null, dy = 0) {
    this.dragBy = dx === null ? null : { x: dx, y: dy };
  }

  unload() {
    if (!this.model) return;
    this.app.stage.removeChild(this.model);
    this.model.destroy();
    this.model = null;
  }

  fit(f: Fit, instant = false) {
    this.fitting = f;
    this.layout(instant);
  }

  private layout(instant: boolean) {
    const m = this.model;
    if (!m) return;
    const { width: w, height: h } = this.app.screen;
    const im = m.internalModel;
    if (!im.height || !h) return;
    // a little larger than the stage: the dialogue box covers her legs
    const k = this.fitting.tall ? 1.2 : 1.25;
    const s = ((h * k) / im.height) * this.fitting.scale;
    m.scale.set(s);
    m.y = h * (this.fitting.tall ? 0.06 : 0.03);
    this.targetX = w * this.fitting.cx;
    if (instant) m.x = this.targetX;
  }

  private step() {
    const m = this.model;
    if (!m) return;
    // ease towards the free centre when a side panel opens or closes
    const dx = this.targetX - m.x;
    m.x = Math.abs(dx) < 0.5 ? this.targetX : m.x + dx * 0.2;
  }

  /** Looks at a point in page coordinates. */
  lookAt(x: number, y: number) {
    const r = this.host.getBoundingClientRect();
    this.model?.focus(x - r.left, y - r.top);
  }

  hitTest(x: number, y: number): string[] {
    const r = this.host.getBoundingClientRect();
    return this.model?.hitTest(x - r.left, y - r.top) ?? [];
  }

  motion(group: string, index: number) {
    void this.model?.motion(group, index, this.lib.MotionPriority.FORCE);
  }

  expression(name: string) {
    void this.model?.expression(name);
  }

  tracks() {}
  skin() {}

  setSpeaking(on: boolean) {
    this.speaking = on;
  }

  /** Stops drawing while she is not on screen. */
  run(on: boolean) {
    if (on) this.app.ticker.start();
    else this.app.ticker.stop();
  }

  destroy() {
    this.unload();
    this.app.destroy(true, { children: true });
  }

  get dragging(): string[] {
    return this.dragNames;
  }
}
