// A small face for her mood, like the one in the settings part: the mouth
// curves with valence, the eyes close as energy drops, the brows knit
// when the strongest feeling is a tense one.

import type { Mood } from "./types";

const NS = "http://www.w3.org/2000/svg";
const TENSE = new Set(["anger", "stress", "fear", "disgust"]);
const AROUSED = new Set(["excitement", "surprise", "anger", "fear", "stress"]);

function s(tag: string, attrs: Record<string, string | number>): SVGElement {
  const el = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, String(v));
  return el;
}

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

export function moodFace(m: Mood, size = 26): SVGSVGElement {
  const p = clamp(m.valence, -1, 1);
  const e = clamp(m.energy, 0, 1);
  const dom = m.dominant;
  const svg = document.createElementNS(NS, "svg") as SVGSVGElement;
  svg.setAttribute("viewBox", "0 0 64 64");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("class", `mood-face emo-${dom ?? "none"}`);
  svg.setAttribute("aria-hidden", "true");
  svg.append(s("circle", { cx: 32, cy: 32, r: 29, class: "mf-skin" }));
  const eyeRy = 0.6 + 3.4 * e;
  for (const cx of [22, 42]) svg.append(s("ellipse", { cx, cy: 27, rx: 3.2, ry: eyeRy, class: "mf-ink" }));
  const knit = dom && TENSE.has(dom) ? 2 + 2 * clamp(m.level, 0, 1) : 0;
  const lift = dom && AROUSED.has(dom) && p > 0.2 ? 2 : 0;
  svg.append(s("path", { d: `M16 ${19 - lift} L27 ${19 - lift + knit}`, class: "mf-line" }));
  svg.append(s("path", { d: `M48 ${19 - lift} L37 ${19 - lift + knit}`, class: "mf-line" }));
  const curve = 42 + p * 12;
  const open = dom && AROUSED.has(dom) && p > 0.3 ? 3 : 0;
  svg.append(s("path", { d: `M20 42 Q32 ${curve} 44 42${open ? ` Q32 ${curve + open} 20 42` : ""}`, class: "mf-line" }));
  return svg;
}
