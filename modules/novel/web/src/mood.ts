// Her mood face. The brows knit when the strongest feeling is a tense one;
// an excited, happy one lifts them and opens the mouth.

import { drawFace } from "@shared/face";
import type { Mood } from "./types";

const TENSE = new Set(["anger", "stress", "fear", "disgust"]);
const AROUSED = new Set(["excitement", "surprise", "anger", "fear", "stress"]);

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

export function moodFace(m: Mood, size = 26): SVGSVGElement {
  const p = clamp(m.valence, -1, 1);
  const dom = m.dominant;
  const aroused = Boolean(dom && AROUSED.has(dom));
  const svg = drawFace(
    {
      valence: p,
      energy: m.energy,
      knit: dom && TENSE.has(dom) ? 2 + 2 * clamp(m.level, 0, 1) : 0,
      lift: aroused && p > 0.2 ? 2 : 0,
      open: aroused && p > 0.3 ? 3 : 0,
    },
    dom,
    size,
  );
  svg.setAttribute("aria-hidden", "true");
  return svg;
}
