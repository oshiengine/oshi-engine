// Files from `GET /v1/media/{id}`. The route needs the key, which `<img>`
// cannot send, so each file is fetched once into a blob URL and kept.

import { api } from "./api";

const cache = new Map<string, Promise<string>>();

export function mediaUrl(id: string): Promise<string> {
  let p = cache.get(id);
  if (!p) {
    p = api.blob(`/v1/media/${encodeURIComponent(id)}`).then((b) => URL.createObjectURL(b));
    // a failed fetch may work later
    p.catch(() => cache.delete(id));
    cache.set(id, p);
  }
  return p;
}

/** A local file already shown under this id after an upload. */
export function seedMedia(id: string, url: string) {
  cache.set(id, Promise.resolve(url));
}

export function forgetMedia() {
  for (const p of cache.values()) p.then((u) => URL.revokeObjectURL(u), () => undefined);
  cache.clear();
}
