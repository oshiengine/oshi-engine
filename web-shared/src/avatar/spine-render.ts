// The Spine renderer. Draws every skeleton of an avatar into one WebGL
// canvas, each with the official spine-webgl build of its version (they
// share the context). No npm package: the builds come from the engine.

import type { SpineNS } from "./runtime";
import type { AvatarRenderer, Fit, Rig, Skeleton as SkelInfo, TrackPart } from "./types";

/** Mix between animations, seconds. */
const MIX = 0.2;
/** Track of the mouth while she speaks; matches the engine. */
export const MOUTH_TRACK = 2;

// spine-webgl objects differ between versions; only this file uses them.
type Any = any;

interface Scene {
  ctx: Any;
  scene: Any;
}

interface FollowBone {
  bone: Any;
  /** target: an IK target or look bone that moves to the pointer;
   * rotate: a head that leans; move: an eye that shifts. */
  how: "target" | "rotate" | "move";
  ox: number;
  oy: number;
  rot: number;
}

interface Part {
  info: SkelInfo;
  ns: SpineNS;
  scene: Scene;
  data: Any;
  skeleton: Any;
  state: Any;
  textures: Any[];
  /** Bounds at scale 1 in the idle pose. */
  box: { x: number; y: number; w: number; h: number };
  follow: FollowBone[];
  drag: FollowBone[];
}

export interface SpineLoad {
  base: string;
  skeletons: SkelInfo[];
  runtimes: Map<string, SpineNS>;
  idle?: string | null;
  /** Animation looped on the mouth track while she speaks. */
  talk?: string | null;
  skin?: string | null;
  /** Bone or IK names that follow the pointer; empty: found by name. */
  follow?: string[];
  /** Bones that follow a drag. */
  drag?: string[];
}

const enc = (p: string) => p.split("/").map(encodeURIComponent).join("/");
const dirOf = (p: string) => (p.includes("/") ? p.slice(0, p.lastIndexOf("/") + 1) : "");
const webgl = (ns: SpineNS) => ns.webgl ?? ns;
const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

function image(url: string): Promise<HTMLImageElement> {
  const img = new Image();
  img.src = url;
  return img.decode().then(() => img);
}

/** The idle animation by name, like the engine finds it. */
export function idleIn(names: string[]): string | null {
  const l = (n: string) => n.toLowerCase();
  return (
    names.find((n) => l(n) === "idle") ??
    names.find((n) => l(n).startsWith("idle")) ??
    names.find((n) => l(n) === "normal" || l(n) === "stand") ??
    names.find((n) => l(n).includes("idle")) ??
    null
  );
}

/** Every attachment of a skin with its slot; 3.6 and 3.7 skins keep
 * one name map per slot and have no getAttachments. */
export function skinEntries(skin: Any): { slotIndex: number; name: string; attachment: Any }[] {
  if (!skin) return [];
  if (typeof skin.getAttachments === "function") return skin.getAttachments();
  const out: { slotIndex: number; name: string; attachment: Any }[] = [];
  (skin.attachments ?? []).forEach((map: Record<string, Any> | undefined, slotIndex: number) => {
    for (const [name, attachment] of Object.entries(map ?? {})) out.push({ slotIndex, name, attachment });
  });
  return out;
}

function inside(v: ArrayLike<number>, n: number, x: number, y: number): boolean {
  let c = false;
  for (let i = 0, j = n - 2; i < n; j = i, i += 2) {
    const [xi, yi, xj, yj] = [v[i], v[i + 1], v[j], v[j + 1]];
    if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) c = !c;
  }
  return c;
}

/** Names in skeleton data, as the engine stores them. */
export function rigOf(ns: SpineNS, data: Any): Rig {
  const names = (list: Any[] | undefined) => (list ?? []).map((x: Any) => String(x.name));
  const boxes: string[] = [];
  for (const skin of data.skins ?? []) {
    for (const e of skinEntries(skin)) {
      if (ns.BoundingBoxAttachment && e.attachment instanceof ns.BoundingBoxAttachment) boxes.push(String(e.name));
    }
  }
  return {
    animations: (data.animations ?? []).map((a: Any) => ({ name: String(a.name), duration_ms: Math.round((a.duration ?? 0) * 1000) })),
    skins: names(data.skins),
    slots: names(data.slots),
    bones: names(data.bones),
    bounding_boxes: [...new Set(boxes)],
    ik: names(data.ikConstraints),
  };
}

export class SpineRenderer implements AvatarRenderer {
  private gl: WebGLRenderingContext;
  private scenes = new Map<string, Scene>();
  private parts: Part[] = [];
  private frame = 0;
  private running = false;
  private last = 0;
  private fitting: Fit = { scale: 1, tall: false, cx: 0.5 };
  private union = { x: 0, y: 0, w: 1, h: 1 };
  private s = 1;
  private rootX = 0;
  private targetX = 0;
  private rootY = 0;
  private pointer: { x: number; y: number } | null = null;
  private dragAt: { x: number; y: number } | null = null;
  private talk: string | null = null;
  private idle: string | null = null;
  private speaking = false;
  /** Rigs without a talk animation: a mouth slot whose attachment flips. */
  private mouths: { p: Part; slot: string; closed: string | null; open: string }[] = [];
  private dpr = 1;

  private constructor(
    private canvas: HTMLCanvasElement,
    private host: HTMLElement,
  ) {
    const gl = canvas.getContext("webgl", { alpha: true, premultipliedAlpha: true, antialias: true });
    if (!gl) throw new Error("WebGL is not available");
    this.gl = gl;
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    new ResizeObserver(() => this.resize()).observe(host);
    this.resize();
  }

  static create(host: HTMLElement): SpineRenderer {
    const canvas = document.createElement("canvas");
    canvas.className = "l2d-canvas";
    host.append(canvas);
    try {
      return new SpineRenderer(canvas, host);
    } catch (e) {
      canvas.remove();
      throw e;
    }
  }

  private sceneFor(version: string, ns: SpineNS): Scene {
    let s = this.scenes.get(version);
    if (!s) {
      const W = webgl(ns);
      const ctx = new W.ManagedWebGLRenderingContext(this.gl);
      s = { ctx, scene: new W.SceneRenderer(this.canvas, ctx, true) };
      this.scenes.set(version, s);
    }
    return s;
  }

  async load(o: SpineLoad): Promise<void> {
    const parts: Part[] = [];
    try {
      for (const info of [...o.skeletons].sort((a, b) => a.order - b.order)) {
        const ns = o.runtimes.get(info.runtime);
        if (!ns) throw new Error(`no Spine ${info.runtime} runtime`);
        parts.push(await this.part(o.base, info, ns));
      }
    } catch (e) {
      for (const p of parts) this.dispose(p);
      throw e;
    }
    this.unload();
    this.parts = parts;
    this.idle = o.idle ?? idleIn(parts.flatMap((p) => (p.data.animations ?? []).map((a: Any) => String(a.name))));
    this.talk = o.talk ?? null;
    if (o.skin) this.skin(o.skin);
    this.setIdle(this.idle);
    this.findMouths();
    this.measure();
    this.setFollow(o.follow ?? []);
    this.setDrag(o.drag ?? []);
    this.layout(true);
  }

  private async part(base: string, info: SkelInfo, ns: SpineNS): Promise<Part> {
    const scene = this.sceneFor(info.runtime, ns);
    const W = webgl(ns);
    const atlasText = await (await fetch(base + enc(info.atlas))).text();
    // Pages load before the atlas is built: 3.x asks for them synchronously.
    const byName = new Map<string, Any>();
    const textures: Any[] = [];
    for (const page of info.pages) {
      const tex = new W.GLTexture(scene.ctx, await image(base + enc(page)));
      textures.push(tex);
      byName.set(page.toLowerCase(), tex);
    }
    const texFor = (name: string) => {
      const t = byName.get((dirOf(info.atlas) + name).toLowerCase()) ?? byName.get(name.toLowerCase());
      if (!t) throw new Error(`${info.atlas}: no page ${name}`);
      return t;
    };
    let atlas: Any;
    if (info.runtime.startsWith("3")) {
      atlas = new ns.TextureAtlas(atlasText, texFor);
    } else {
      atlas = new ns.TextureAtlas(atlasText);
      for (const p of atlas.pages) p.setTexture(texFor(p.name));
    }
    const loader = new ns.AtlasAttachmentLoader(atlas);
    const resp = await fetch(base + enc(info.file));
    if (!resp.ok) throw new Error(`${info.file}: HTTP ${resp.status}`);
    const data = info.binary
      ? new ns.SkeletonBinary(loader).readSkeletonData(new Uint8Array(await resp.arrayBuffer()))
      : new ns.SkeletonJson(loader).readSkeletonData(await resp.text());
    const skeleton = new ns.Skeleton(data);
    skeleton.setToSetupPose();
    const stateData = new ns.AnimationStateData(data);
    stateData.defaultMix = MIX;
    const state = new ns.AnimationState(stateData);
    return { info, ns, scene, data, skeleton, state, textures, box: { x: 0, y: 0, w: 0, h: 0 }, follow: [], drag: [] };
  }

  private has(p: Part, anim: string): boolean {
    return Boolean(p.data.findAnimation(anim));
  }

  private shown(): Part[] {
    return this.parts.filter((p) => !p.info.hidden);
  }

  private world(p: Part) {
    if (typeof p.skeleton.update === "function") p.skeleton.update(0);
    if (p.ns.Physics) p.skeleton.updateWorldTransform(p.ns.Physics.update);
    else p.skeleton.updateWorldTransform();
  }

  /** Bounds of each skeleton in the idle pose, and of all shown together. */
  private measure() {
    let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
    for (const p of this.parts) {
      const sk = p.skeleton;
      sk.x = 0;
      sk.y = 0;
      sk.scaleX = sk.scaleY = 1;
      p.state.apply(sk);
      this.world(p);
      const off = new p.ns.Vector2();
      const size = new p.ns.Vector2();
      sk.getBounds(off, size, []);
      const ok = Number.isFinite(off.x) && Number.isFinite(size.y) && size.y > 0;
      p.box = ok ? { x: off.x, y: off.y, w: size.x, h: size.y } : { x: -50, y: 0, w: 100, h: 100 };
      if (p.info.hidden) continue;
      x0 = Math.min(x0, p.box.x);
      y0 = Math.min(y0, p.box.y);
      x1 = Math.max(x1, p.box.x + p.box.w);
      y1 = Math.max(y1, p.box.y + p.box.h);
    }
    this.union = Number.isFinite(x0) ? { x: x0, y: y0, w: x1 - x0, h: y1 - y0 } : { x: -50, y: 0, w: 100, h: 100 };
  }

  private resize() {
    this.dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = Math.max(1, Math.round(this.host.clientWidth * this.dpr));
    const h = Math.max(1, Math.round(this.host.clientHeight * this.dpr));
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    this.layout(true);
    if (!this.running) this.draw(0);
  }

  fit(f: Fit, instant = false) {
    this.fitting = f;
    this.layout(instant);
  }

  private layout(instant: boolean) {
    const { width: w, height: h } = this.canvas;
    const u = this.union;
    if (!u.h || !h) return;
    // like Live2D: a little larger than the stage, the dialogue box covers her legs
    const k = this.fitting.tall ? 1.05 : 1.1;
    this.s = Math.min((h * k) / u.h, (w * 1.15) / u.w) * this.fitting.scale;
    this.rootY = h * (this.fitting.tall ? 0.95 : 0.98) - (u.y + u.h) * this.s;
    this.targetX = w * this.fitting.cx - (u.x + u.w / 2) * this.s;
    if (instant) this.rootX = this.targetX;
  }

  /** Changes order, offsets, scale, visibility and alpha without a reload. */
  arrange(list: SkelInfo[]) {
    for (const p of this.parts) {
      const n = list.find((s) => s.id === p.info.id);
      if (n) p.info = { ...p.info, ...n, rig: p.info.rig };
    }
    this.parts.sort((a, b) => a.info.order - b.info.order);
    this.measure();
    this.layout(true);
  }

  setIdle(name: string | null) {
    this.idle = name;
    for (const p of this.parts) {
      if (name && this.has(p, name)) p.state.setAnimation(0, name, true);
      else p.state.setEmptyAnimation(0, 0);
    }
  }

  setTalk(name: string | null) {
    this.setSpeaking(false);
    this.talk = name;
    this.findMouths();
  }

  /** A slot named like mouth with an open and a closed attachment. */
  private findMouths() {
    this.mouths = [];
    if (this.talk && this.parts.some((p) => this.has(p, this.talk!))) return;
    for (const p of this.parts) {
      const slot = (p.data.slots ?? []).find((s: Any) => /mouth|kuchi/i.test(String(s.name)));
      if (!slot) continue;
      const names = new Set<string>();
      const skin = p.skeleton.skin ?? p.data.defaultSkin;
      for (const sk of [skin, p.data.defaultSkin]) {
        for (const e of skinEntries(sk)) if (e.slotIndex === slot.index) names.add(String(e.name));
      }
      const closed: string | null = slot.attachmentName ?? null;
      const others = [...names].filter((n) => n !== closed);
      const open = others.find((n) => /open|talk|a$/i.test(n)) ?? others[0];
      if (open) this.mouths.push({ p, slot: String(slot.name), closed, open });
    }
  }

  tracks(parts: TrackPart[]) {
    for (const p of this.shown()) {
      for (const t of parts) {
        if (!this.has(p, t.animation)) continue;
        const st = p.state;
        if (!st.getCurrent(t.track)) st.setEmptyAnimation(t.track, 0);
        const e = st.addAnimation(t.track, t.animation, false, 0);
        e.mixDuration = MIX;
        st.addEmptyAnimation(t.track, MIX, 0);
      }
    }
  }

  /** Plays an animation on track 0 in place of the idle; for the preview. */
  play(name: string) {
    for (const p of this.parts) {
      if (!this.has(p, name)) continue;
      p.state.setAnimation(0, name, false);
      if (this.idle && this.has(p, this.idle)) p.state.addAnimation(0, this.idle, true, 0);
    }
  }

  skin(name: string) {
    for (const p of this.parts) {
      if (!p.data.findSkin(name)) continue;
      p.skeleton.setSkinByName(name);
      p.skeleton.setSlotsToSetupPose();
      p.state.apply(p.skeleton);
    }
  }

  motion() {}
  expression() {}

  setSpeaking(on: boolean) {
    const was = this.speaking;
    this.speaking = on;
    if (was && !on) for (const m of this.mouths) m.p.skeleton.setAttachment(m.slot, m.closed);
    const talk = this.talk;
    if (!talk) return;
    for (const p of this.parts) {
      if (!this.has(p, talk)) continue;
      if (on) {
        if (p.state.getCurrent(MOUTH_TRACK)?.animation?.name !== talk) {
          if (!p.state.getCurrent(MOUTH_TRACK)) p.state.setEmptyAnimation(MOUTH_TRACK, 0);
          p.state.addAnimation(MOUTH_TRACK, talk, true, 0).mixDuration = 0.1;
        }
      } else if (p.state.getCurrent(MOUTH_TRACK)) {
        p.state.setEmptyAnimation(MOUTH_TRACK, 0.15);
      }
    }
  }

  /** Page point to world (canvas pixels, y up). */
  private toWorld(x: number, y: number) {
    const r = this.canvas.getBoundingClientRect();
    return { x: (x - r.left) * this.dpr, y: (r.bottom - y) * this.dpr };
  }

  lookAt(x: number, y: number) {
    this.pointer = this.toWorld(x, y);
  }

  /** Bounding boxes of the current and default skin, also on slots that
   * show nothing (rigs keep touch boxes there). */
  hitTest(x: number, y: number): string[] {
    const w = this.toWorld(x, y);
    const out: string[] = [];
    for (const p of [...this.shown()].reverse()) {
      const BB = p.ns.BoundingBoxAttachment;
      if (!BB) continue;
      const skins = new Set([p.skeleton.skin, p.data.defaultSkin].filter(Boolean));
      for (const skin of skins) {
        for (const e of skinEntries(skin)) {
          if (!(e.attachment instanceof BB) || out.includes(e.name)) continue;
          const a = e.attachment;
          const slot = p.skeleton.slots[e.slotIndex];
          if (!slot) continue;
          const n = a.worldVerticesLength;
          const v = new Float32Array(n);
          a.computeWorldVertices(slot, 0, n, v, 0, 2);
          if (inside(v, n, w.x, w.y)) out.push(String(e.name));
        }
      }
    }
    return out;
  }

  drag(dx: number | null, dy = 0) {
    this.dragAt = dx === null ? null : { x: dx * this.dpr, y: -dy * this.dpr };
  }

  private bones(p: Part, names: string[], auto: boolean): FollowBone[] {
    const out: FollowBone[] = [];
    const add = (bone: Any, how: FollowBone["how"]) => {
      if (bone && !out.some((f) => f.bone === bone)) out.push({ bone, how, ox: 0, oy: 0, rot: 0 });
    };
    const kind = (name: string): FollowBone["how"] => {
      const n = name.toLowerCase();
      if (/eye|pupil|iris/.test(n)) return "move";
      if (/target|look|aim|point/.test(n)) return "target";
      return "rotate";
    };
    const ik = (name: string) => p.data.ikConstraints?.find((c: Any) => c.name === name);
    for (const n of names) {
      const c = ik(n);
      if (c) add(p.skeleton.findBone(c.target.name), "target");
      else {
        const b = p.skeleton.findBone(n);
        if (b) add(b, kind(n));
      }
    }
    if (auto && !names.length) {
      for (const c of p.data.ikConstraints ?? []) {
        if (/look|aim|eye|head|target/i.test(c.name)) add(p.skeleton.findBone(c.target.name), "target");
      }
      if (!out.length) {
        for (const b of p.skeleton.bones) {
          const n = String(b.data.name);
          if (/^(head|neck)$/i.test(n) || /^(eye|pupil)[_ .-]?(l|r|left|right)?$/i.test(n)) add(b, kind(n));
        }
      }
    }
    return out;
  }

  setFollow(names: string[]) {
    for (const p of this.parts) p.follow = this.bones(p, names, true);
  }

  setDrag(names: string[]) {
    for (const p of this.parts) p.drag = this.bones(p, names, false);
  }

  /** Eases each follow bone towards the pointer, after the animations. */
  private follow(p: Part, list: FollowBone[], at: { x: number; y: number } | null, relative: boolean) {
    const reach = this.union.h * 0.06;
    for (const f of list) {
      const b = f.bone;
      const parent = b.parent;
      let wantX = 0;
      let wantY = 0;
      let wantRot = 0;
      if (at && parent) {
        const tx = relative ? b.worldX + at.x : at.x;
        const ty = relative ? b.worldY + at.y : at.y;
        const dx = tx - b.worldX;
        const dy = ty - b.worldY;
        const span = this.union.h * this.s;
        if (f.how === "rotate") {
          wantRot = clamp((-dx / span) * 40, -10, 10);
        } else {
          const len = Math.hypot(dx, dy) || 1;
          const r = Math.min(len, (f.how === "move" ? reach * 0.25 : reach) * this.s * (relative ? 2 : 1));
          const q = new p.ns.Vector2(b.worldX + (dx / len) * r, b.worldY + (dy / len) * r);
          const o = new p.ns.Vector2(b.worldX, b.worldY);
          parent.worldToLocal(q);
          parent.worldToLocal(o);
          wantX = q.x - o.x;
          wantY = q.y - o.y;
        }
      }
      const k = at ? 0.12 : 0.08;
      f.ox += (wantX - f.ox) * k;
      f.oy += (wantY - f.oy) * k;
      f.rot += (wantRot - f.rot) * k;
      b.x += f.ox;
      b.y += f.oy;
      b.rotation += f.rot;
    }
  }

  private draw(dt: number) {
    const gl = this.gl;
    const { width: w, height: h } = this.canvas;
    gl.viewport(0, 0, w, h);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    const dx = this.targetX - this.rootX;
    this.rootX = Math.abs(dx) < 0.5 ? this.targetX : this.rootX + dx * 0.2;
    const unit = this.union.h * this.s;
    for (const p of this.shown()) {
      const sk = p.skeleton;
      sk.scaleX = sk.scaleY = this.s * (p.info.scale || 1);
      sk.x = this.rootX + p.info.x * unit;
      sk.y = this.rootY + p.info.y * unit;
      p.state.update(dt);
      // bones no animation keys would keep last frame's offset
      for (const f of p.follow) f.bone.setToSetupPose();
      for (const f of p.drag) f.bone.setToSetupPose();
      p.state.apply(sk);
      if (this.speaking) {
        // a loose open-close rhythm, roughly syllables
        const t = performance.now() / 1000;
        const open = Math.abs(Math.sin(t * 9.5) * Math.sin(t * 3.1 + 1)) > 0.35;
        for (const m of this.mouths) if (m.p === p) sk.setAttachment(m.slot, open ? m.open : m.closed);
      }
      this.follow(p, p.follow, this.pointer, false);
      this.follow(p, p.drag, this.dragAt, true);
      if (typeof sk.update === "function") sk.update(dt);
      if (p.ns.Physics) sk.updateWorldTransform(p.ns.Physics.update);
      else sk.updateWorldTransform();
      const r = p.scene.scene;
      const cam = r.camera;
      cam.viewportWidth = w;
      cam.viewportHeight = h;
      cam.zoom = 1;
      cam.position.x = w / 2;
      cam.position.y = h / 2;
      r.begin();
      r.drawSkeleton(sk, p.info.pma);
      r.end();
    }
  }

  private loop = (t: number) => {
    if (!this.running) return;
    const dt = this.last ? Math.min((t - this.last) / 1000, 0.1) : 0;
    this.last = t;
    this.draw(dt);
    this.frame = requestAnimationFrame(this.loop);
  };

  run(on: boolean) {
    if (on === this.running) return;
    this.running = on;
    cancelAnimationFrame(this.frame);
    this.last = 0;
    if (on) this.frame = requestAnimationFrame(this.loop);
  }

  /** Names each skeleton holds, read by the runtime. */
  rigs(): Record<string, Rig> {
    const out: Record<string, Rig> = {};
    for (const p of this.parts) out[p.info.id] = rigOf(p.ns, p.data);
    return out;
  }

  private dispose(p: Part) {
    for (const t of p.textures) t.dispose?.();
  }

  private unload() {
    for (const p of this.parts) this.dispose(p);
    this.parts = [];
  }

  destroy() {
    this.run(false);
    this.unload();
    this.scenes.forEach((s) => s.scene.dispose?.());
    this.scenes.clear();
    this.gl.getExtension("WEBGL_lose_context")?.loseContext();
    this.canvas.remove();
  }
}
