// Shapes of the engine answers this part reads (docs/novel.md).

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

export interface Me {
  key_id: string;
  name: string;
  level: string;
  user_id: string | null;
  expires_at: string | null;
  session: boolean;
  login: { id: string; username: string } | null;
  user: { id: string; display_name: string; role: string } | null;
}

export interface UiPart {
  id: string;
  module: string;
  route: string;
  url: string;
}

export interface UiInfo {
  parts: UiPart[];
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

export interface StoredMessage {
  id: string;
  role: "user" | "assistant" | "system";
  content: string;
  created_at: string;
}

export interface Receipt {
  status: "accepted" | "duplicate" | "ignored" | "pending";
  chat_id?: string;
  message_id?: string;
  notice?: string;
}

export interface Animation {
  chat_id: string;
  motion?: string | null;
  expression?: string | null;
  start_at: string;
  duration_ms?: number | null;
}
