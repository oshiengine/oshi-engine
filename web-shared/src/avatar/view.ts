// Mounting an avatar: loads its runtimes, picks the renderer for its kind
// and keeps it when the next avatar is of the same kind. The novel page
// and the settings preview both use this.

import { loadRuntimes } from "./runtime";
import type { AvatarInfo, AvatarKind, AvatarRenderer, RuntimeScript, TrackPart } from "./types";

/** Track of an `act` animation; the idle stays on 0. Matches the engine. */
export const ACT_TRACK = 1;
export const MOUTH_TRACK = 2;

export interface MountInfo {
  model: AvatarInfo;
  /** Live2D: the model file; Spine: the base. */
  url: string;
  base_url: string;
  idle?: string | null;
  scripts: RuntimeScript[];
}

// The renderer modules load on demand: each is its own chunk.
type Live2d = import("./live2d-render").Renderer;
type Spine = import("./spine-render").SpineRenderer;

export interface Mounted {
  kind: AvatarKind;
  r: AvatarRenderer;
  live2d?: Live2d;
  spine?: Spine;
}

export const kindOf = (m: AvatarInfo | null | undefined): AvatarKind => m?.kind ?? "live2d";

/** Every Spine animation name of the skeletons that are shown. */
export function animations(m: AvatarInfo): string[] {
  const out = new Set<string>();
  for (const s of m.skeletons ?? []) if (!s.hidden) for (const a of s.rig?.animations ?? []) out.add(a.name);
  return [...out];
}

export function skins(m: AvatarInfo): string[] {
  const out = new Set<string>();
  for (const s of m.skeletons ?? []) if (!s.hidden) for (const k of s.rig?.skins ?? []) out.add(k);
  return [...out];
}

/** Touch areas: Live2D hit areas, Spine bounding boxes. */
export function areas(m: AvatarInfo): string[] {
  if (kindOf(m) !== "spine") return m.hit_areas ?? [];
  const out = new Set<string>();
  for (const s of m.skeletons ?? []) if (!s.hidden) for (const b of s.rig?.bounding_boxes ?? []) out.add(b);
  return [...out];
}

/** The animation looped on the mouth track while she speaks: the `_M`
 * half of a pair, or the talk animation itself. */
export function talkOf(m: AvatarInfo): string | null {
  const t = m.talk;
  if (!t) return null;
  const all = animations(m);
  if (all.includes(`${t}_M`)) return `${t}_M`;
  return all.includes(t) ? t : null;
}

/** An animation or a Blue Archive pair (`X_A` with `X_M`) on its tracks. */
export function tracksFor(m: AvatarInfo, name: string): TrackPart[] {
  const all = animations(m);
  if (all.includes(`${name}_A`) && all.includes(`${name}_M`)) {
    return [
      { track: ACT_TRACK, animation: `${name}_A` },
      { track: MOUTH_TRACK, animation: `${name}_M` },
    ];
  }
  return all.includes(name) ? [{ track: ACT_TRACK, animation: name }] : [];
}

const flat = (s: string) => s.toLowerCase().replace(/[^a-z]/g, "");

/** `Touch_Head` -> `head`; `Touch_Point` -> ``. */
export function areaWord(area: string): string {
  return flat(area).replace(/touch|hitarea|hit|area|box|point|collider/g, "");
}

/** What the rig does when the user touches `area`: a Live2D motion group
 * or Spine tracks, found by name. */
export function reaction(m: AvatarInfo, area: string, gesture: "tap" | "pat"): { group?: string; tracks?: TrackPart[] } | null {
  const word = areaWord(area);
  const verbs = gesture === "pat" ? ["pat", "stroke", "touch", "tap"] : ["tap", "touch", "poke", "pat"];
  const score = (name: string) => {
    const n = flat(name);
    const verb = verbs.findIndex((v) => n.includes(v));
    if (verb < 0) return -1;
    return (word && n.includes(word) ? 10 : 0) + (verbs.length - verb);
  };
  const best = (names: string[]) => {
    let pick: string | null = null;
    let top = 0;
    for (const n of names) {
      const s = score(n);
      if (s > top) [pick, top] = [n, s];
    }
    return pick;
  };
  if (kindOf(m) !== "spine") {
    const g = best(m.motions.map((x) => x.group));
    return g ? { group: g } : null;
  }
  // pairs count once, under their shared name
  const names = new Set<string>();
  for (const a of animations(m)) names.add(a.replace(/_[AM]$/, ""));
  const pick = best([...names]);
  return pick ? { tracks: tracksFor(m, pick) } : null;
}

/** Loads `info` into `prev` when the kind matches, or into a new renderer. */
export async function mount(host: HTMLElement, info: MountInfo, prev: Mounted | null): Promise<Mounted> {
  const kind = kindOf(info.model);
  const spines = await loadRuntimes(info.scripts);
  if (prev && prev.kind !== kind) {
    prev.r.destroy();
    prev = null;
  }
  if (kind === "spine") {
    const mod = await import("./spine-render");
    const r = prev?.spine ?? mod.SpineRenderer.create(host);
    await r.load({
      base: info.base_url,
      skeletons: info.model.skeletons ?? [],
      runtimes: spines,
      idle: info.idle,
      talk: talkOf(info.model),
      skin: info.model.skin,
      follow: info.model.follow,
      drag: info.model.drag,
    });
    return { kind, r, spine: r };
  }
  const mod = await import("./live2d-render");
  // each build checks for its runtime when it is imported
  const lib = (kind === "cubism2" ? await import("untitled-pixi-live2d-engine/cubism-legacy") : await import("untitled-pixi-live2d-engine/cubism")) as import("./live2d-render").Lib;
  const r = prev?.live2d ?? (await mod.Renderer.create(host, lib, kind === "cubism2"));
  await r.load(info.url, info.idle || (kind === "cubism2" ? "idle" : "Idle"), info.model.drag ?? []);
  return { kind, r, live2d: r };
}
