// Tiny DOM helper: h("div.card", {onclick}, child, ...)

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

export function h<K extends keyof HTMLElementTagNameMap>(tag: K | string, attrs?: Attrs | Child, ...children: Child[]): HTMLElement {
  const [name, ...classes] = String(tag).split(".");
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
    } else if (k === "checked" && "checked" in el) {
      (el as HTMLInputElement).checked = Boolean(v);
    } else {
      el.setAttribute(k, v === true ? "" : String(v));
    }
  }
  for (const c of children) append(el, c);
  return el;
}

export function input(attrs: Attrs = {}): HTMLInputElement {
  return h("input", attrs) as HTMLInputElement;
}

/** Swaps the children of `el`. */
export function fill(el: Element, ...children: Child[]) {
  el.replaceChildren();
  for (const c of children) append(el, c);
}

export function reducedMotion(): boolean {
  return matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** The 16:9 layout; portrait screens get the 1:2 one. */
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

/** Collapses an element to zero height, then resolves. */
export function collapse(el: HTMLElement, ms = 200): Promise<void> {
  if (reducedMotion() || !el.isConnected) return Promise.resolve();
  const h0 = el.getBoundingClientRect().height;
  const anim = el.animate(
    [
      { height: `${h0}px`, opacity: 1 },
      { height: "0px", opacity: 0, paddingTop: "0px", paddingBottom: "0px", marginTop: "0px", marginBottom: "0px" },
    ],
    { duration: ms, easing: "ease-in" },
  );
  el.style.overflow = "hidden";
  return anim.finished.then(
    () => {
      el.style.height = "0px";
    },
    () => undefined,
  );
}

/** Grows an element from zero height to its own. */
export function expand(el: HTMLElement, ms = 200) {
  if (reducedMotion()) return;
  const h1 = el.getBoundingClientRect().height;
  el.animate(
    [
      { height: "0px", opacity: 0, overflow: "hidden" },
      { height: `${h1}px`, opacity: 1, overflow: "hidden" },
    ],
    { duration: ms, easing: "ease-out" },
  );
}

/** Copies text and marks the button as done for `ms`. */
export async function copyText(text: string, btn?: HTMLElement, ms = 1500) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = h("textarea", { style: "position:fixed;opacity:0" }) as HTMLTextAreaElement;
    ta.value = text;
    document.body.append(ta);
    ta.select();
    document.execCommand("copy");
    ta.remove();
  }
  if (btn) {
    btn.dataset.state = "done";
    setTimeout(() => delete btn.dataset.state, ms);
  }
}

export function debounce<A extends unknown[]>(fn: (...a: A) => void, ms: number): (...a: A) => void {
  let timer: number | undefined;
  return (...a: A) => {
    clearTimeout(timer);
    timer = window.setTimeout(() => fn(...a), ms);
  };
}
