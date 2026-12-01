// A small tile map for real places and a board for made-up ones. Both show
// pins, pan by dragging and zoom with the wheel or the buttons. A click on
// an empty spot reports where it was.

import { h } from "@shared/dom";
import { t } from "@shared/i18n";
import { icon } from "../icons";

export interface Pin {
  id: string;
  label: string;
  /** Map: lat, lon. Board: x, y in metres. */
  a: number;
  b: number;
  cls?: string;
}

export interface MapEl {
  el: HTMLElement;
  setPins(pins: Pin[], selected?: string | null): void;
  /** Centres on a point, keeping the zoom unless one is given. */
  center(a: number, b: number, zoom?: number): void;
  /** Fits every pin. */
  fit(): void;
  refresh(): void;
}

interface Opts {
  onPick?: (a: number, b: number) => void;
  onSelect?: (id: string) => void;
  /** Board only: a pin was dragged to a new spot. */
  onMove?: (id: string, a: number, b: number) => void;
  /** Board only: lines from the dragged pin to the others, with labels. */
  lines?: (from: Pin, to: Pin) => string;
}

const TILE = 256;
const ZMIN = 2;
const ZMAX = 19;

/** Web Mercator pixels at zoom `z`. */
function project(lat: number, lon: number, z: number): [number, number] {
  const s = TILE * 2 ** z;
  const r = (Math.max(-85, Math.min(85, lat)) * Math.PI) / 180;
  return [((lon + 180) / 360) * s, ((1 - Math.log(Math.tan(r) + 1 / Math.cos(r)) / Math.PI) / 2) * s];
}

function unproject(x: number, y: number, z: number): [number, number] {
  const s = TILE * 2 ** z;
  const lon = (x / s) * 360 - 180;
  const n = Math.PI - (2 * Math.PI * y) / s;
  return [(180 / Math.PI) * Math.atan(Math.sinh(n)), lon];
}

function zoomButtons(step: (d: number) => void): HTMLElement {
  const b = (ic: string, d: number, title: string) => {
    const el = h("button", { type: "button", title, "aria-label": title }, icon(ic));
    el.addEventListener("click", (e) => {
      e.stopPropagation();
      step(d);
    });
    return el;
  };
  return h("div.map-zoom", b("plus", 1, t("ui-map-zoom-in")), b("minus", -1, t("ui-map-zoom-out")));
}

/** Pan, click and wheel on `el`; `toWorld` turns a drag into a move. */
function gestures(el: HTMLElement, o: { pan(dx: number, dy: number): void; click(x: number, y: number): void; wheel(d: number, x: number, y: number): void }) {
  let start: { x: number; y: number; lx: number; ly: number; moved: boolean } | null = null;
  el.addEventListener("pointerdown", (e) => {
    if ((e.target as HTMLElement).closest(".pin, .map-zoom, .map-attr")) return;
    el.setPointerCapture(e.pointerId);
    start = { x: e.clientX, y: e.clientY, lx: e.clientX, ly: e.clientY, moved: false };
  });
  el.addEventListener("pointermove", (e) => {
    if (!start) return;
    if (Math.abs(e.clientX - start.x) + Math.abs(e.clientY - start.y) > 4) start.moved = true;
    if (start.moved) {
      el.dataset.drag = "1";
      o.pan(e.clientX - start.lx, e.clientY - start.ly);
    }
    start.lx = e.clientX;
    start.ly = e.clientY;
  });
  const end = (e: PointerEvent) => {
    if (!start) return;
    const r = el.getBoundingClientRect();
    if (!start.moved) o.click(e.clientX - r.left, e.clientY - r.top);
    start = null;
    delete el.dataset.drag;
  };
  el.addEventListener("pointerup", end);
  el.addEventListener("pointercancel", () => {
    start = null;
    delete el.dataset.drag;
  });
  el.addEventListener(
    "wheel",
    (e) => {
      e.preventDefault();
      const r = el.getBoundingClientRect();
      o.wheel(e.deltaY < 0 ? 1 : -1, e.clientX - r.left, e.clientY - r.top);
    },
    { passive: false },
  );
}

/** OpenStreetMap-style tiles from `tiles` (`{z}/{x}/{y}`). */
export function tileMap(tiles: string, opts: Opts = {}): MapEl {
  const layer = h("div.map-layer");
  const pinLayer = h("div.map-pins");
  const attr = h(
    "div.map-attr",
    "© ",
    h("a", { href: "https://www.openstreetmap.org/copyright", target: "_blank", rel: "noopener" }, "OpenStreetMap"),
  );
  const el = h("div.map.tiles", layer, pinLayer, attr);
  let z = 12;
  // Centre in world pixels at zoom z.
  let cx = 0;
  let cy = 0;
  [cx, cy] = project(41.9, 12.5, z);
  let pins: Pin[] = [];
  let selected: string | null = null;
  // A fit asked for while hidden waits until there is a size.
  let pending: (() => void) | null = null;
  const imgs = new Map<string, HTMLImageElement>();

  const draw = () => {
    const w = el.clientWidth || 400;
    const hgt = el.clientHeight || 300;
    const left = cx - w / 2;
    const top = cy - hgt / 2;
    const n = 2 ** z;
    const want = new Set<string>();
    for (let tx = Math.floor(left / TILE); tx <= Math.floor((left + w) / TILE); tx++) {
      for (let ty = Math.floor(top / TILE); ty <= Math.floor((top + hgt) / TILE); ty++) {
        if (ty < 0 || ty >= n) continue;
        const wx = ((tx % n) + n) % n;
        const key = `${z}/${tx}/${ty}`;
        want.add(key);
        let img = imgs.get(key);
        if (!img) {
          img = h("img", { alt: "", draggable: "false", referrerpolicy: "strict-origin-when-cross-origin" }) as HTMLImageElement;
          img.src = tiles.replace("{z}", String(z)).replace("{x}", String(wx)).replace("{y}", String(ty));
          imgs.set(key, img);
          layer.append(img);
        }
        // Whole pixels, or seams show between tiles.
        img.style.transform = `translate(${Math.round(tx * TILE - left)}px, ${Math.round(ty * TILE - top)}px)`;
      }
    }
    for (const [k, img] of imgs) {
      if (!want.has(k)) {
        img.remove();
        imgs.delete(k);
      }
    }
    for (const p of pinLayer.children as HTMLCollectionOf<HTMLElement>) {
      const pin = pins.find((x) => x.id === p.dataset.id);
      if (!pin) continue;
      const [px, py] = project(pin.a, pin.b, z);
      p.style.transform = `translate(${px - left}px, ${py - top}px)`;
    }
  };

  const zoomAt = (d: number, x: number, y: number) => {
    const nz = Math.max(ZMIN, Math.min(ZMAX, z + d));
    if (nz === z) return;
    const w = el.clientWidth;
    const hgt = el.clientHeight;
    const [lat, lon] = unproject(cx - w / 2 + x, cy - hgt / 2 + y, z);
    z = nz;
    const [px, py] = project(lat, lon, z);
    cx = px - x + w / 2;
    cy = py - y + hgt / 2;
    draw();
  };

  gestures(el, {
    pan: (dx, dy) => {
      cx -= dx;
      cy -= dy;
      draw();
    },
    click: (x, y) => {
      if (!opts.onPick) return;
      const [lat, lon] = unproject(cx - el.clientWidth / 2 + x, cy - el.clientHeight / 2 + y, z);
      opts.onPick(lat, lon);
    },
    wheel: zoomAt,
  });
  el.append(zoomButtons((d) => zoomAt(d, el.clientWidth / 2, el.clientHeight / 2)));

  const m: MapEl = {
    el,
    setPins(list, sel) {
      pins = list;
      selected = sel ?? null;
      pinLayer.replaceChildren(
        ...list.map((p) => {
          const pe = h(`button.pin${p.cls ? `.${p.cls}` : ""}`, { type: "button", "data-id": p.id, title: p.label, "aria-pressed": String(p.id === selected) }, h("span.pin-dot"), h("span.pin-l", p.label));
          pe.addEventListener("click", () => opts.onSelect?.(p.id));
          return pe;
        }),
      );
      draw();
    },
    center(a, b, zoom) {
      if (zoom !== undefined) z = Math.max(ZMIN, Math.min(ZMAX, zoom));
      [cx, cy] = project(a, b, z);
      pending = null;
      draw();
    },
    fit() {
      if (!el.clientWidth) {
        pending = () => m.fit();
        return;
      }
      if (!pins.length) return draw();
      const lats = pins.map((p) => p.a);
      const lons = pins.map((p) => p.b);
      const w = el.clientWidth || 400;
      const hgt = el.clientHeight || 300;
      let fz = ZMAX - 3;
      while (fz > ZMIN) {
        const [x1, y1] = project(Math.max(...lats), Math.min(...lons), fz);
        const [x2, y2] = project(Math.min(...lats), Math.max(...lons), fz);
        if (x2 - x1 < w - 80 && y2 - y1 < hgt - 80) break;
        fz--;
      }
      m.center((Math.max(...lats) + Math.min(...lats)) / 2, (Math.max(...lons) + Math.min(...lons)) / 2, fz);
    },
    refresh: draw,
  };
  new ResizeObserver(() => {
    const p = pending;
    pending = null;
    if (p && el.clientWidth) p();
    else draw();
  }).observe(el);
  return m;
}

/** Same walking time as the engine's guess: 1.3 times the straight line at 4.8 km/h. */
export function walkMinutes(metres: number): number {
  return Math.max(1, Math.ceil(((metres * 1.3) / 1000 / 4.8) * 60));
}

export function fmtDistance(m: number): string {
  return m < 1000 ? `${Math.round(m / 10) * 10} m` : `${(m / 1000).toFixed(m < 20000 ? 1 : 0)} km`;
}

/** A board in metres for made-up places, x to the east and y to the south. */
export function board(opts: Opts = {}): MapEl {
  const grid = h("div.board-grid");
  const svgNs = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(svgNs, "svg");
  svg.classList.add("board-lines");
  const pinLayer = h("div.map-pins");
  const scaleLabel = h("span.board-scale-l");
  const scale = h("div.board-scale", h("span.board-scale-bar"), scaleLabel);
  const el = h("div.map.board", grid, svg, pinLayer, scale);
  // Metres per pixel, and the metre point at the centre.
  let mpp = 10;
  let cx = 0;
  let cy = 0;
  let pins: Pin[] = [];
  let selected: string | null = null;
  let dragging: { id: string; a: number; b: number } | null = null;
  let pendingFit = false;

  const toPx = (a: number, b: number): [number, number] => [(a - cx) / mpp + el.clientWidth / 2, (b - cy) / mpp + el.clientHeight / 2];
  const toM = (x: number, y: number): [number, number] => [(x - el.clientWidth / 2) * mpp + cx, (y - el.clientHeight / 2) * mpp + cy];

  const niceStep = () => {
    const raw = mpp * 80;
    const p = 10 ** Math.floor(Math.log10(raw));
    return [1, 2, 5, 10].map((k) => k * p).find((s) => s >= raw) ?? raw;
  };

  const draw = () => {
    const step = niceStep();
    const px = step / mpp;
    const [ox, oy] = toPx(0, 0);
    grid.style.backgroundSize = `${px}px ${px}px`;
    grid.style.backgroundPosition = `${ox}px ${oy}px`;
    scale.querySelector<HTMLElement>(".board-scale-bar")!.style.width = `${px}px`;
    scaleLabel.textContent = fmtDistance(step);
    const pos = (p: Pin) => (dragging?.id === p.id ? [dragging.a, dragging.b] : [p.a, p.b]);
    for (const pe of pinLayer.children as HTMLCollectionOf<HTMLElement>) {
      const pin = pins.find((x) => x.id === pe.dataset.id);
      if (!pin) continue;
      const [a, b] = pos(pin);
      const [x, y] = toPx(a, b);
      pe.style.transform = `translate(${x}px, ${y}px)`;
    }
    // Lines from the selected (or dragged) pin to every other one.
    svg.replaceChildren();
    const fromId = dragging?.id ?? selected;
    const from = pins.find((p) => p.id === fromId);
    if (!from || !opts.lines) return;
    const [fa, fb] = pos(from);
    const [x1, y1] = toPx(fa, fb);
    for (const to of pins) {
      if (to.id === from.id) continue;
      const [x2, y2] = toPx(to.a, to.b);
      const line = document.createElementNS(svgNs, "line");
      for (const [k, v] of [["x1", x1], ["y1", y1], ["x2", x2], ["y2", y2]] as const) line.setAttribute(k, String(v));
      const label = document.createElementNS(svgNs, "text");
      label.setAttribute("x", String((x1 + x2) / 2));
      label.setAttribute("y", String((y1 + y2) / 2 - 4));
      label.textContent = opts.lines({ ...from, a: fa, b: fb }, to);
      svg.append(line, label);
    }
  };

  const zoomAt = (d: number, x: number, y: number) => {
    const [ma, mb] = toM(x, y);
    mpp = Math.max(0.5, Math.min(5000, mpp * (d > 0 ? 0.7 : 1 / 0.7)));
    cx = ma - (x - el.clientWidth / 2) * mpp;
    cy = mb - (y - el.clientHeight / 2) * mpp;
    draw();
  };

  gestures(el, {
    pan: (dx, dy) => {
      cx -= dx * mpp;
      cy -= dy * mpp;
      draw();
    },
    click: (x, y) => {
      const [a, b] = toM(x, y);
      opts.onPick?.(Math.round(a), Math.round(b));
    },
    wheel: zoomAt,
  });
  el.append(zoomButtons((d) => zoomAt(d, el.clientWidth / 2, el.clientHeight / 2)));

  const pinEl = (p: Pin) => {
    const pe = h(`button.pin${p.cls ? `.${p.cls}` : ""}`, { type: "button", "data-id": p.id, title: p.label, "aria-pressed": String(p.id === selected) }, h("span.pin-dot"), h("span.pin-l", p.label));
    let start: { x: number; y: number; moved: boolean } | null = null;
    pe.addEventListener("pointerdown", (e) => {
      e.stopPropagation();
      pe.setPointerCapture(e.pointerId);
      start = { x: e.clientX, y: e.clientY, moved: false };
    });
    pe.addEventListener("pointermove", (e) => {
      if (!start || !opts.onMove) return;
      if (Math.abs(e.clientX - start.x) + Math.abs(e.clientY - start.y) > 4) start.moved = true;
      if (!start.moved) return;
      const r = el.getBoundingClientRect();
      const [a, b] = toM(e.clientX - r.left, e.clientY - r.top);
      dragging = { id: p.id, a: Math.round(a), b: Math.round(b) };
      pe.dataset.drag = "1";
      draw();
    });
    pe.addEventListener("pointerup", () => {
      const moved = start?.moved && dragging;
      start = null;
      delete pe.dataset.drag;
      if (moved && dragging) {
        const d = dragging;
        p.a = d.a;
        p.b = d.b;
        dragging = null;
        opts.onMove?.(d.id, d.a, d.b);
      } else {
        dragging = null;
        opts.onSelect?.(p.id);
      }
      draw();
    });
    return pe;
  };

  const m: MapEl = {
    el,
    setPins(list, sel) {
      pins = list.map((p) => ({ ...p }));
      selected = sel ?? null;
      pinLayer.replaceChildren(...pins.map(pinEl));
      draw();
    },
    center(a, b) {
      cx = a;
      cy = b;
      draw();
    },
    fit() {
      if (!el.clientWidth) {
        pendingFit = true;
        return;
      }
      pendingFit = false;
      if (!pins.length) {
        cx = cy = 0;
        mpp = 10;
        return draw();
      }
      const xs = pins.map((p) => p.a);
      const ys = pins.map((p) => p.b);
      // Room for labels, which hang to the right of each pin.
      const w = Math.max(160, (el.clientWidth || 400) - 260);
      const hgt = Math.max(140, (el.clientHeight || 300) - 120);
      const span = Math.max((Math.max(...xs) - Math.min(...xs)) / w, (Math.max(...ys) - Math.min(...ys)) / hgt);
      mpp = Math.max(1, span || 10);
      cx = (Math.max(...xs) + Math.min(...xs)) / 2 + 50 * mpp;
      cy = (Math.max(...ys) + Math.min(...ys)) / 2;
      draw();
    },
    refresh: draw,
  };
  new ResizeObserver(() => (pendingFit && el.clientWidth ? m.fit() : draw())).observe(el);
  return m;
}
