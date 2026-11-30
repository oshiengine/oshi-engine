// Extension modules of the web chat (`GET /v1/ui/webchat/extensions`):
// themes, stickers and the attachment kinds people may send. Without any,
// the chat is text only.

import { api } from "@shared/api";
import { registerThemes } from "./theme";
import type { ExtSticker, Extension } from "./types";

let stickers: ExtSticker[] = [];
let kinds = new Set<string>();

/** Emoji without variation selectors, so "❤" and "❤️" find the same sticker. */
function base(emoji: string): string {
  return [...emoji].filter((c) => c !== "\ufe0f").join("");
}

export async function loadExtensions(): Promise<void> {
  const res = await api.publicGet<{ extensions: Extension[] }>("/v1/ui/webchat/extensions").catch(() => ({ extensions: [] as Extension[] }));
  const seen = new Set<string>();
  stickers = [];
  kinds = new Set();
  for (const x of res.extensions) {
    registerThemes(x.themes ?? []);
    for (const s of x.stickers ?? []) {
      const k = base(s.emoji);
      if (seen.has(k)) continue;
      seen.add(k);
      stickers.push(s);
    }
    for (const a of x.attachments ?? []) kinds.add(a);
  }
}

export function stickerList(): ExtSticker[] {
  return stickers;
}

export function stickerUrl(emoji: string): string | null {
  const k = base(emoji);
  return stickers.find((s) => base(s.emoji) === k)?.url ?? null;
}

/** People may send this kind here (`image`, `audio`). */
export function allows(kind: "image" | "audio"): boolean {
  return kinds.has(kind);
}
