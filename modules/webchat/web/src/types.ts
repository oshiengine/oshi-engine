// Shapes of the engine answers this part reads (docs/api.md).

export interface Me {
  key_id: string;
  name: string;
  level: string;
  user_id: string | null;
  expires_at: string | null;
  session: boolean;
  login: { id: string; username: string } | null;
  user: { id: string; display_name: string; role: string; enabled?: boolean } | null;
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

export type AttachmentKind = "image" | "audio" | "video" | "file" | "sticker";

export interface Attachment {
  kind: AttachmentKind;
  media_id?: string | null;
  mime?: string | null;
  name?: string | null;
  description?: string | null;
  transcript?: string | null;
}

export interface StoredMessage {
  id: string;
  chat_id: string;
  role: "user" | "assistant" | "system";
  platform: string;
  content: string;
  created_at: string;
  external_id?: string | null;
  meta?: { attachments?: Attachment[] } | null;
}

export interface Chat {
  id: string;
  platform: string;
  user_id: string | null;
  last_message_at: string | null;
}

export interface Receipt {
  status: "accepted" | "duplicate" | "ignored" | "pending";
  chat_id?: string;
  message_id?: string;
  notice?: string;
}

export interface Outbound {
  id: string;
  chat_id: string;
  platform: string;
  external_chat_id: string;
  text: string;
  attachments?: Attachment[];
  typing_ms: number;
}

export interface Presence {
  platform: string;
  online: boolean;
  since?: string;
  until?: string;
  activity?: string;
  activity_label?: string;
}

export interface ExtTheme {
  id: string;
  name: string;
  scheme: "dark" | "light" | string;
  css: string;
}

export interface ExtSticker {
  emoji: string;
  url: string;
}

export interface Extension {
  module: string;
  version: string;
  themes: ExtTheme[];
  stickers: ExtSticker[];
  attachments: string[];
}

export interface SignupInfo {
  mode: "off" | "invite" | "open";
  min_password: number;
}

export interface Session {
  token: string;
  pending?: boolean;
}

export interface LinkCode {
  code: string;
  expires_at: string;
  links: Record<string, string>;
}
