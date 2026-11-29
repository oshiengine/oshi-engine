// Tiny DOM helper: h("div.card", {onclick}, child, ...)

type Attrs = Record<string, unknown>;
type Child = Node | string | number | null | undefined | false;

export function h(tag: string, attrs: Attrs | Child = {}, ...children: Child[]): HTMLElement {
  const [name, ...classes] = tag.split(".");
  const el = document.createElement(name || "div");
  if (classes.length) el.className = classes.join(" ");
  if (attrs instanceof Node || typeof attrs !== "object" || attrs === null) {
    children.unshift(attrs as Child);
    attrs = {};
  }
  for (const [k, v] of Object.entries(attrs as Attrs)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith("on") && typeof v === "function") {
      el.addEventListener(k.slice(2), v as EventListener);
    } else if (k === "class") {
      el.className += ` ${v}`;
    } else {
      el.setAttribute(k, v === true ? "" : String(v));
    }
  }
  for (const c of children) {
    if (c === null || c === undefined || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return el;
}

/** Pill toggle; the state is visible from its shape and colour. */
export function toggle(on: boolean, onChange: (next: boolean) => Promise<void>): HTMLElement {
  const b = h("button.toggle", { "aria-pressed": String(on), type: "button" });
  b.addEventListener("click", async () => {
    const next = b.getAttribute("aria-pressed") !== "true";
    b.setAttribute("aria-pressed", String(next));
    try {
      await onChange(next);
    } catch {
      b.setAttribute("aria-pressed", String(!next));
    }
  });
  return b;
}

/** Save button that turns green in place once the save went through. */
export function saveButton(label: string, savedLabel: string, action: () => Promise<void>): HTMLElement {
  const b = h("button.btn", { type: "button" }, label);
  b.addEventListener("click", async () => {
    b.setAttribute("disabled", "");
    try {
      await action();
      b.dataset.state = "saved";
      b.textContent = savedLabel;
    } finally {
      b.removeAttribute("disabled");
    }
  });
  return b;
}
