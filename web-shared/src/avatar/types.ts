// What GET /v1/avatars/active and /v1/avatars return (docs/novel.md, Avatars).

export type AvatarKind = "live2d" | "spine" | "cubism2";

export interface MotionGroup {
  group: string;
  count: number;
  durations_ms: (number | null)[];
}

export interface SpineAnimation {
  name: string;
  duration_ms?: number | null;
}

export interface Rig {
  animations: SpineAnimation[];
  skins: string[];
  slots: string[];
  bones: string[];
  bounding_boxes: string[];
  ik: string[];
}

export interface Skeleton {
  id: string;
  file: string;
  atlas: string;
  pages: string[];
  version: string;
  runtime: string;
  binary: boolean;
  pma: boolean;
  pma_from: "atlas" | "guess" | "owner";
  order: number;
  x: number;
  y: number;
  scale: number;
  hidden: boolean;
  rig?: Rig | null;
}

export interface AvatarInfo {
  id: string;
  name: string;
  kind?: AvatarKind;
  model_file: string;
  motions: MotionGroup[];
  expressions: string[];
  hit_areas?: string[];
  skeletons?: Skeleton[];
  notes?: Record<string, string>;
  idle?: string | null;
  talk?: string | null;
  skin?: string | null;
  follow?: string[];
  drag?: string[];
  size?: number;
  files?: number;
  skipped?: string[];
  created_at: string;
  active?: boolean;
}

export interface RuntimeScript {
  id: string;
  version?: string;
  url: string;
  installed: boolean;
}

export interface ActiveAvatar {
  model: AvatarInfo | null;
  url?: string;
  base_url?: string;
  expires_at?: string;
  scale?: number;
  idle_motion_group?: string;
  emotion_expressions?: Record<string, string>;
  enabled: boolean;
  runtime: { installed: boolean; license_url: string; scripts: RuntimeScript[] } | null;
  core: { installed: boolean; url: string };
}

/** One animation of an `animation` event on a Spine track. */
export interface TrackPart {
  track: number;
  animation: string;
}

export interface Animation {
  chat_id: string;
  motion?: string | null;
  expression?: string | null;
  /** Spine: what plays on which track. */
  tracks?: TrackPart[] | null;
  /** Spine: the outfit she changes into. */
  skin?: string | null;
  start_at: string;
  duration_ms?: number | null;
}

/** Where she stands: the scale setting, layout and free centre. */
export interface Fit {
  /** Setting `avatar.scale`. */
  scale: number;
  /** Portrait layout: she is shown larger. */
  tall: boolean;
  /** Horizontal centre of the free stage, 0 to 1. */
  cx: number;
}

/** What both renderers can do. */
export interface AvatarRenderer {
  fit(f: Fit, instant?: boolean): void;
  lookAt(x: number, y: number): void;
  /** Live2D: a motion of a group. */
  motion(group: string, index: number): void;
  expression(name: string): void;
  /** Spine: animations on their tracks, back to the idle after. */
  tracks(parts: TrackPart[]): void;
  skin(name: string): void;
  setSpeaking(on: boolean): void;
  /** Touch areas under a point in page coordinates. */
  hitTest(x: number, y: number): string[];
  /** A drag on the avatar, in page coordinates; null when it ends. */
  drag(dx: number | null, dy?: number): void;
  run(on: boolean): void;
  destroy(): void;
}
