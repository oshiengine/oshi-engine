// Tiny DOM helper: h("div.card", {onclick}, child, ...). Same as the
// settings part, copied so the two builds stay independent.

export type Attrs = Record<string, unknown>;
export type Child = Node | string | number | null | undefined | false | Child[];

function append(el: Element, c: Child) {
  if (c === null || c === undefined || c === false) return;
  if (Array.isArray(c)) {
    for (const x of c) append(el, x);
    return;
  }
  el.append(c instanceof Node ? c : document.createTextNode(String(c)));
}

export function h(tag: string, attrs?: Attrs | Child, ...children: Child[]): HTMLElement {
  const [name, ...classes] = tag.split(".");
  const el = document.createElement(name || "div");
  if (classes.length) el.className = classes.join(" ");
  if (attrs !== undefined && (attrs instanceof Node || Array.isArray(attrs) || typeof attrs !== "object" || attrs === null)) {
    children.unshift(attrs as Child);
    attrs = {};
  }
  for (const [k, v] of Object.entries((attrs ?? {}) as Attrs)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith("on") && typeof v === "function") {
      el.addEventListener(k.slice(2), v as EventListener);
    } else if (k === "class") {
      el.className = `${el.className} ${v}`.trim();
    } else if (k === "style" && typeof v === "object") {
      for (const [sk, sv] of Object.entries(v as Record<string, string>)) {
        if (sk.startsWith("--")) el.style.setProperty(sk, sv);
        else (el.style as unknown as Record<string, string>)[sk] = sv;
      }
    } else if (k === "value" && "value" in el) {
      (el as HTMLInputElement).value = String(v);
    } else {
      el.setAttribute(k, v === true ? "" : String(v));
    }
  }
  for (const c of children) append(el, c);
  return el;
}

export function fill(el: Element, ...children: Child[]) {
  el.replaceChildren();
  for (const c of children) append(el, c);
}

export function reducedMotion(): boolean {
  return matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function wide(): boolean {
  return matchMedia("(min-aspect-ratio: 1/1)").matches;
}

/** Restarts a CSS animation class so the same cue can play again. */
export function flash(el: Element, cls: string) {
  el.classList.remove(cls);
  void (el as HTMLElement).offsetWidth;
  el.classList.add(cls);
  el.addEventListener("animationend", () => el.classList.remove(cls), { once: true });
}
