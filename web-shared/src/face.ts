// Her mood as a small face. The mouth curves with valence and the eyes
// close as energy drops; each part decides how far the brows knit or lift
// and whether the mouth opens.

const NS = "http://www.w3.org/2000/svg";

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

function s(tag: string, attrs: Record<string, string | number>): SVGElement {
  const el = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, String(v));
  return el;
}

export interface FaceShape {
  /** -1 to 1. */
  valence: number;
  /** 0 to 1. */
  energy: number;
  /** How far the inner brows drop, in viewBox units. */
  knit: number;
  /** How far both brows rise. */
  lift: number;
  /** How far the mouth opens; 0 keeps it closed. */
  open: number;
}

/** The face on a 64x64 grid; `emotion` sets its colour (`.emo-*`). */
export function drawFace(f: FaceShape, emotion: string | null, size: number): SVGSVGElement {
  const p = clamp(f.valence, -1, 1);
  const e = clamp(f.energy, 0, 1);
  const svg = document.createElementNS(NS, "svg") as SVGSVGElement;
  svg.setAttribute("viewBox", "0 0 64 64");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("class", `mood-face emo-${emotion ?? "none"}`);
  svg.append(s("circle", { cx: 32, cy: 32, r: 29, class: "mf-skin" }));
  const eyeRy = 0.6 + 3.4 * e;
  for (const cx of [22, 42]) svg.append(s("ellipse", { cx, cy: 27, rx: 3.2, ry: eyeRy, class: "mf-ink" }));
  svg.append(s("path", { d: `M16 ${19 - f.lift} L27 ${19 - f.lift + f.knit}`, class: "mf-line" }));
  svg.append(s("path", { d: `M48 ${19 - f.lift} L37 ${19 - f.lift + f.knit}`, class: "mf-line" }));
  const curve = 42 + p * 12;
  svg.append(s("path", { d: `M20 42 Q32 ${curve} 44 42${f.open ? ` Q32 ${curve + f.open} 20 42` : ""}`, class: "mf-line" }));
  return svg;
}
