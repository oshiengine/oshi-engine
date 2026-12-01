// Engine answers read by more than one UI part (docs/api.md). Shapes only
// one part reads stay in that part.

export type Level = "viewer" | "user" | "module" | "admin" | "owner";

/** `GET /v1/auth/me`: who the key belongs to. */
export interface Me {
  key_id: string;
  name: string;
  level: Level;
  scopes: string[];
  user_id: string | null;
  module_id: string | null;
  expires_at: string | null;
  session: boolean;
  login: { id: string; username: string } | null;
  /** `enabled` is false while a sign-up waits for approval; `features` are the built-in ones in effect. */
  user: { id: string; display_name: string; role: string; enabled: boolean; features: Record<string, boolean> } | null;
}

export interface UiPart {
  /** `chat`, `novel`, `settings`, or the module id for other parts. */
  id: string;
  module: string;
  route: string;
  url: string;
  standalone: boolean;
  own_domain: boolean;
}

/** `GET /v1/ui`. */
export interface UiInfo {
  version: string;
  serve_ui: boolean;
  public_url: string | null;
  parts: UiPart[];
  /** Chat and novel pages go idle after this many minutes without input. */
  client_idle_minutes?: number;
}

/** A frame of the event stream (`/v1/events`). */
export interface EngineEvent {
  type: string;
  [k: string]: unknown;
}

export type AttachmentKind = "image" | "audio" | "video" | "file" | "sticker";

export interface Attachment {
  kind: AttachmentKind;
  media_id?: string | null;
  url?: string | null;
  mime?: string | null;
  name?: string | null;
  description?: string | null;
  /** Added by the engine once it has listened to a voice message. */
  transcript?: string | null;
}

export interface StoredMessage {
  id: string;
  chat_id: string;
  user_id?: string;
  role: "user" | "assistant" | "system";
  origin: "platform" | "character" | "engine";
  platform: string;
  content: string;
  created_at: string;
  external_id?: string | null;
  meta: { attachments?: Attachment[] } | null;
}

/** Answer to `POST /v1/messages`. */
export interface Receipt {
  status: "accepted" | "duplicate" | "ignored" | "pending";
  chat_id?: string;
  message_id?: string;
  user_id?: string;
  /** Engine text to show the sender. */
  notice?: string;
  /** The notice answers something the sender just did: show it every time. */
  answer?: boolean;
}

/** `message_outbound` events: one of her messages. */
export interface Outbound {
  id: string;
  chat_id: string;
  platform: string;
  external_chat_id: string;
  text: string;
  attachments?: Attachment[];
  reply_to_external_id?: string;
  /** Suggested typing delay before it shows, in milliseconds. */
  typing_ms: number;
}
