// Her spoken lines. The novel prompt asks for small actions between
// asterisks (*laughs*); they show as stage directions, italic and dimmed.

import { h } from "@shared/dom";

export interface Seg {
  text: string;
  act: boolean;
}

export function parseLine(raw: string): Seg[] {
  const out: Seg[] = [];
  const re = /\*([^*\n]+)\*/g;
  let at = 0;
  for (let m = re.exec(raw); m; m = re.exec(raw)) {
    if (m.index > at) out.push({ text: raw.slice(at, m.index), act: false });
    out.push({ text: m[1].trim(), act: true });
    at = m.index + m[0].length;
  }
  if (at < raw.length) out.push({ text: raw.slice(at), act: false });
  // an unpaired asterisk stays as text
  return out.filter((s) => s.text.length > 0).map((s) => (s.act ? s : { text: s.text.replace(/\s+/g, " "), act: false }));
}

/** Static rendering, for the backlog and lines shown at once. */
export function lineNodes(raw: string): Node[] {
  return parseLine(raw).map((s) => (s.act ? h("span.act", s.text) : document.createTextNode(s.text)));
}

/**
 * Types a line into `el` over `ms` milliseconds. `onSpeak` follows whether
 * spoken words (not stage directions) are appearing, for lip movement.
 */
export class Typewriter {
  private raf = 0;
  private done: (() => void) | null = null;
  private nodes: Text[] = [];
  private segs: Seg[] = [];
  private total = 0;
  private speaking = false;
  typing = false;

  constructor(
    private el: HTMLElement,
    private onSpeak: (on: boolean) => void,
  ) {}

  play(raw: string, ms: number): Promise<void> {
    this.stop();
    this.segs = parseLine(raw);
    this.nodes = [];
    const parts: Node[] = [];
    for (const s of this.segs) {
      const tn = document.createTextNode("");
      this.nodes.push(tn);
      parts.push(s.act ? h("span.act", tn) : tn);
    }
    this.el.replaceChildren(...parts);
    this.total = this.segs.reduce((n, s) => n + s.text.length, 0);
    if (!this.total) return Promise.resolve();
    const per = Math.min(90, Math.max(12, ms / this.total));
    const start = performance.now();
    this.typing = true;
    return new Promise((resolve) => {
      this.done = resolve;
      const tick = (now: number) => {
        const n = Math.min(this.total, Math.floor((now - start) / per) + 1);
        this.show(n);
        if (n >= this.total) return this.finish();
        this.raf = requestAnimationFrame(tick);
      };
      this.raf = requestAnimationFrame(tick);
    });
  }

  private show(n: number) {
    let left = n;
    // the segment the next character belongs to
    let next: Seg | null = null;
    for (let i = 0; i < this.segs.length; i++) {
      const s = this.segs[i];
      const k = Math.max(0, Math.min(s.text.length, left));
      if (this.nodes[i].data.length !== k) this.nodes[i].data = s.text.slice(0, k);
      if (!next && left < s.text.length) next = s;
      left -= s.text.length;
    }
    this.setSpeaking(next !== null && !next.act);
  }

  private setSpeaking(on: boolean) {
    if (on === this.speaking) return;
    this.speaking = on;
    this.onSpeak(on);
  }

  /** Shows the rest of the line at once. */
  finish() {
    cancelAnimationFrame(this.raf);
    if (this.typing) this.show(this.total);
    this.typing = false;
    this.setSpeaking(false);
    const d = this.done;
    this.done = null;
    d?.();
  }

  stop() {
    cancelAnimationFrame(this.raf);
    this.typing = false;
    this.setSpeaking(false);
    const d = this.done;
    this.done = null;
    d?.();
  }
}
