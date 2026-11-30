// Links between the UI parts listed by `GET /v1/ui`.

import type { UiInfo, UiPart } from "./types";

const ABSOLUTE = /^https?:\/\//;

/**
 * Parts the page of part `self` can link to. On a part's own domain only
 * that part is served, so a path like `/settings/` would just reload it;
 * parts with an absolute URL (their own domain) still work.
 */
export function linkableParts(ui: UiInfo | null, self: string): UiPart[] {
  const own = ui?.parts.find((p) => p.id === self);
  const onOwnDomain = Boolean(own?.url && ABSOLUTE.test(own.url) && new URL(own.url).host === location.host);
  return (ui?.parts ?? []).filter((p) => p.id !== self && (!onOwnDomain || ABSOLUTE.test(p.url)));
}
