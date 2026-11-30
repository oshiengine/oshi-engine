// Bars, scores and the mood face.

import { h } from "../dom";
import { fmtNumber, t } from "../i18n";

const clamp = (v: number, lo = 0, hi = 1) => Math.max(lo, Math.min(hi, v));

/** Horizontal meter for a value in 0..1. */
export function bar(value: number, opts: { cls?: string; title?: string; label?: string } = {}): HTMLElement {
  const v = clamp(value);
  return h(
    `div.meter${opts.cls ? `.${opts.cls}` : ""}`,
    { title: opts.title ?? fmtNumber(v), role: "meter", "aria-valuenow": String(v), "aria-valuemin": "0", "aria-valuemax": "1" },
    opts.label ? h("span.meter-l", opts.label) : null,
    h("span.meter-track", h("i", { style: { width: `${v * 100}%` } })),
  );
}

/** Labelled meter row: name, bar, value. */
export function meterRow(label: string, value: number, cls = ""): HTMLElement {
  const v = clamp(value);
  return h(
    `div.mrow${cls ? `.${cls}` : ""}`,
    h("span.mrow-l", label),
    h("span.meter-track", h("i", { style: { width: `${v * 100}%` } })),
    h("span.mrow-v", `${Math.round(v * 100)}`),
  );
}

/** Ten cells, filled up to the score; colour runs from no (0) to yes (10). */
export function scoreBar(score: number): HTMLElement {
  const s = Math.round(clamp(score, 0, 10));
  const cells = Array.from({ length: 10 }, (_, i) => h(`i${i < s ? ".on" : ""}`));
  return h("span.score", { style: { "--score": String(s / 10) }, title: `${s}/10` }, h("b", String(s)), h("span.score-cells", ...cells));
}

export const EMOTIONS = [
  "joy",
  "excitement",
  "affection",
  "trust",
  "surprise",
  "boredom",
  "loneliness",
  "sadness",
  "fear",
  "stress",
  "anger",
  "disgust",
];

/** Bars for every emotion above zero, strongest first. */
export function emotionBars(levels: Record<string, number>, energy?: number): HTMLElement {
  const list = Object.entries(levels)
    .filter(([, v]) => v > 0.01)
    .sort((a, b) => b[1] - a[1]);
  return h(
    "div.emo-bars",
    ...list.map(([k, v]) => meterRow(t(`ui-emotion-${k}`), v, `emo-${k}`)),
    energy === undefined ? null : meterRow(t("ui-energy"), energy, "energy"),
  );
}

// Same weights as the engine (oshi-core emotion.rs), for stored states that come without PAD.
const PAD: Record<string, [number, number, number]> = {
  joy: [0.8, 0.4, 0.3],
  sadness: [-0.7, -0.4, -0.4],
  anger: [-0.6, 0.7, 0.5],
  fear: [-0.7, 0.6, -0.6],
  surprise: [0.1, 0.8, -0.1],
  disgust: [-0.6, 0.3, 0.3],
  affection: [0.8, 0.2, 0.1],
  trust: [0.5, -0.1, 0.2],
  loneliness: [-0.5, -0.3, -0.4],
  stress: [-0.5, 0.6, -0.3],
  boredom: [-0.3, -0.6, -0.1],
  excitement: [0.6, 0.9, 0.3],
};

export function padOf(state: { levels: Record<string, number>; energy: number }) {
  let p = 0;
  let a = 0;
  let d = 0;
  let w = 0;
  for (const [k, v] of Object.entries(state.levels ?? {})) {
    const [ep, ea, ed] = PAD[k] ?? [0, 0, 0];
    p += ep * v;
    a += ea * v;
    d += ed * v;
    w += v;
  }
  if (w <= 1e-6) return { pleasure: 0, arousal: (state.energy - 0.5) * 0.4, dominance: 0 };
  const n = Math.max(w, 1);
  return { pleasure: clamp(p / n, -1, 1), arousal: clamp(a / n + (state.energy - 0.5) * 0.3, -1, 1), dominance: clamp(d / n, -1, 1) };
}

/** Small face for a stored emotional state, e.g. next to a memory. */
export function moodGlyph(state: { levels: Record<string, number>; energy: number } | null | undefined): SVGSVGElement {
  const st = state ?? { levels: {}, energy: 0.6 };
  const dom = dominantEmotion(st.levels);
  const g = moodFace(padOf(st), st.energy, dom, 26);
  const title = document.createElementNS("http://www.w3.org/2000/svg", "title");
  title.textContent = Object.entries(st.levels)
    .filter(([, v]) => v > 0.05)
    .sort((a, b) => b[1] - a[1])
    .map(([k, v]) => `${t(`ui-emotion-${k}`)} ${Math.round(v * 100)}`)
    .join(" · ");
  g.prepend(title);
  return g;
}

export function dominantEmotion(levels: Record<string, number>): string | null {
  let best: string | null = null;
  let max = 0.05;
  for (const [k, v] of Object.entries(levels)) {
    if (v > max) {
      max = v;
      best = k;
    }
  }
  return best;
}

const NS = "http://www.w3.org/2000/svg";
function s(tag: string, attrs: Record<string, string | number>): SVGElement {
  const el = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, String(v));
  return el;
}

/**
 * A face drawn from pleasure, arousal and energy: the mouth curves with
 * pleasure, the eyes close as energy drops, the brows knit under stress.
 */
export function moodFace(pad: { pleasure: number; arousal: number; dominance: number }, energy: number, emotion: string | null, size = 96): SVGSVGElement {
  const p = clamp(pad.pleasure, -1, 1);
  const a = clamp(pad.arousal, -1, 1);
  const e = clamp(energy);
  const svg = document.createElementNS(NS, "svg") as SVGSVGElement;
  svg.setAttribute("viewBox", "0 0 64 64");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("class", `mood-face emo-${emotion ?? "none"}`);
  svg.setAttribute("role", "img");
  svg.append(s("circle", { cx: 32, cy: 32, r: 29, class: "mf-skin" }));
  const eyeRy = 0.6 + 3.4 * e;
  for (const cx of [22, 42]) svg.append(s("ellipse", { cx, cy: 27, rx: 3.2, ry: eyeRy, class: "mf-ink" }));
  const knit = p < 0 && a > 0.1 ? Math.min(1, -p + a) * 4 : 0;
  const lift = p > 0.2 && a > 0.3 ? 2 : 0;
  svg.append(s("path", { d: `M16 ${19 - lift} L27 ${19 - lift + knit}`, class: "mf-line" }));
  svg.append(s("path", { d: `M48 ${19 - lift} L37 ${19 - lift + knit}`, class: "mf-line" }));
  const curve = 42 + p * 12;
  const open = a > 0.5 && p > 0.3 ? 3 : 0;
  svg.append(s("path", { d: `M20 42 Q32 ${curve} 44 42${open ? ` Q32 ${curve + open} 20 42` : ""}`, class: "mf-line" }));
  return svg;
}

/** Characters used against a limit, drawn as a filling bar. */
export function usage(): { el: HTMLElement; set(n: number, max: number): void } {
  const fillEl = h("i");
  const num = h("span.usage-n");
  const el = h("span.usage", h("span.meter-track", fillEl), num);
  return {
    el,
    set(n, max) {
      const r = max ? n / max : 0;
      fillEl.style.width = `${clamp(r) * 100}%`;
      num.textContent = `${fmtNumber(n, 0)} / ${fmtNumber(max, 0)}`;
      el.dataset.level = r > 1 ? "over" : r > 0.9 ? "near" : "ok";
    },
  };
}
