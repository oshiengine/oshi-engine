// Shapes of the engine answers only this part reads (docs/novel.md). The
// ones the other parts read too are in web-shared/src/types.ts.

import type { StoredMessage } from "@shared/types";

export type SceneKind = "home" | "her_home" | "cafe" | "park" | "street" | "work" | "school" | "shop" | "other";

export interface SceneOut {
  id: string;
  name: string;
  description: string;
  kind: SceneKind;
  public: boolean;
  order: number;
  background_url: string | null;
  background_night_url: string | null;
}

export interface PickerScene extends SceneOut {
  here: boolean;
  her_here: boolean;
}

export interface Mood {
  dominant: string | null;
  level: number;
  energy: number;
  valence: number;
}

export interface Her {
  present: boolean;
  scene_id: string | null;
  scene_name: string | null;
  reason: string;
  activity: string;
  activity_kind: string;
  asleep: boolean;
  until: string;
  mood: Mood;
}

export interface NovelView {
  server_now: string;
  user_id: string;
  chat_id: string;
  scene: SceneOut | null;
  night: boolean;
  background_url: string | null;
  her: Her;
  scenes: PickerScene[];
}

export interface MotionGroup {
  group: string;
  count: number;
  durations_ms: (number | null)[];
}

export interface Live2dModel {
  id: string;
  name: string;
  model_file: string;
  motions: MotionGroup[];
  expressions: string[];
  created_at: string;
}

export interface ActiveModel {
  model: Live2dModel | null;
  url?: string;
  base_url?: string;
  expires_at?: string;
  scale?: number;
  idle_motion_group?: string;
  emotion_expressions?: Record<string, string>;
  enabled: boolean;
  core: { installed: boolean; url: string };
}

export interface Animation {
  chat_id: string;
  motion?: string | null;
  expression?: string | null;
  start_at: string;
  duration_ms?: number | null;
}

/** A line in the backlog: a stored message, or one just said here. */
export type Line = Pick<StoredMessage, "id" | "role" | "content" | "created_at">;
