// Shapes of the engine answers only this part reads (docs/api.md). The
// ones the other parts read too are in web-shared/src/types.ts.

/** A file stored by `POST /v1/media`. */
export interface MediaInfo {
  id: string;
  mime: string;
  size: number;
  name: string | null;
}

export interface Chat {
  id: string;
  platform: string;
  user_id: string | null;
  last_message_at: string | null;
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

/** A calendar connected by the person (`GET /v1/calendars`). */
export interface CalendarSource {
  id: string;
  kind: "ics" | "caldav";
  name: string;
  url: string;
  username: string;
  calendars: { url: string; name: string; enabled: boolean }[];
  enabled: boolean;
  last_sync_at: string | null;
  last_error: string | null;
  event_count: number;
}

/** What she knows of the person's plans (`GET /v1/calendars/events`). */
export interface CalendarEvent {
  uid: string;
  start: string;
  end: string;
  all_day: boolean;
  recurring: boolean;
  summary: string;
  location: string;
}

/** A link to her schedule (`POST /v1/calendar/feeds`). */
export interface Feed {
  id: string;
  created_at: string;
  last_fetch_at: string | null;
  path?: string;
  url?: string | null;
  webcal?: string | null;
}
