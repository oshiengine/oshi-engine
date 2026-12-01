// Small controls shared by every view.

import { errorText } from "@shared/api";
import { type Attrs, type Child, expand, flash, h } from "@shared/dom";
import { has, t } from "@shared/i18n";
import { icon } from "../icons";

/** Engine detail of an error (English, for diagnostics). */
export function errorDetail(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** Error line shown in place, next to what failed. */
export function errorLine(err: unknown): HTMLElement {
  return h("div.err", { role: "alert" }, icon("alert"), h("span", errorText(err)), h("span.err-detail", errorDetail(err)));
}

/** Why a running module's service refuses it, in the UI's language when the reason is known. */
export function moduleProblemText(p: { reason?: string | null; message: string }): string {
  const key = `engine-module-failing-${String(p.reason ?? "").replace(/_/g, "-")}`;
  return p.reason && has(key) ? t(key) : p.message;
}

export function btn(
  label: string | null,
  ic: string | null,
  onclick: (e: MouseEvent) => unknown,
  opts: { kind?: "primary" | "ghost" | "danger" | "quiet"; title?: string; attrs?: Attrs } = {},
): HTMLButtonElement {
  const b = h(
    `button.btn.${opts.kind ?? "ghost"}`,
    { type: "button", title: opts.title ?? label ?? undefined, "aria-label": opts.title ?? label ?? undefined, ...opts.attrs },
    ic ? icon(ic) : null,
    label ? h("span", label) : null,
  ) as HTMLButtonElement;
  if (!label) b.classList.add("icon-only");
  b.addEventListener("click", onclick);
  return b;
}

/**
 * Round add button for a card's header. A tap shows `form` (or hides it
 * again), grows it in and puts the cursor in `focus`.
 */
export function formToggle(form: HTMLElement, focus: HTMLElement, title: string): HTMLButtonElement {
  return btn(null, "plus", () => {
    form.hidden = !form.hidden;
    if (!form.hidden) {
      expand(form);
      focus.focus();
    }
  }, { kind: "primary", title, attrs: { class: "fab" } });
}

/**
 * Runs an async action from a button: shows the busy state, then a check
 * or the error next to the button.
 */
export async function act(b: HTMLElement, fn: () => Promise<unknown>, errorHost?: HTMLElement): Promise<boolean> {
  b.setAttribute("disabled", "");
  b.dataset.state = "busy";
  const host = errorHost ?? b.parentElement;
  host?.querySelector(":scope > .err")?.remove();
  try {
    await fn();
    b.dataset.state = "done";
    setTimeout(() => {
      if (b.dataset.state === "done") delete b.dataset.state;
    }, 1400);
    return true;
  } catch (e) {
    delete b.dataset.state;
    flash(b, "shake");
    host?.append(errorLine(e));
    return false;
  } finally {
    b.removeAttribute("disabled");
  }
}

export interface ToggleEl extends HTMLButtonElement {
  set(v: boolean): void;
}

/** Pill switch. Moves at once, rolls back if the server refuses. */
export function toggle(on: boolean, onChange: (next: boolean) => Promise<unknown>, opts: { disabled?: boolean; label?: string; big?: boolean } = {}): ToggleEl {
  const b = h(`button.toggle${opts.big ? ".big" : ""}`, {
    type: "button",
    role: "switch",
    "aria-checked": String(on),
    "aria-label": opts.label,
    title: opts.label,
    disabled: opts.disabled,
  }) as ToggleEl;
  b.append(h("span.knob", icon("check", "on-i"), icon("x", "off-i")));
  b.set = (v: boolean) => b.setAttribute("aria-checked", String(v));
  b.addEventListener("click", async () => {
    if (b.dataset.busy) return;
    const next = b.getAttribute("aria-checked") !== "true";
    b.set(next);
    b.dataset.busy = "1";
    b.parentElement?.querySelector(":scope > .err")?.remove();
    try {
      await onChange(next);
    } catch (e) {
      b.set(!next);
      flash(b, "shake");
      b.parentElement?.append(errorLine(e));
    } finally {
      delete b.dataset.busy;
    }
  });
  return b;
}

export interface SegOption<T> {
  value: T;
  label?: string;
  icon?: string;
  title?: string;
}

export interface SegEl<T> extends HTMLElement {
  set(v: T): void;
  value(): T;
}

/** Segmented control: every option visible, the chosen one filled. */
export function segmented<T>(options: SegOption<T>[], value: T, onChange: (v: T) => unknown, opts: { disabled?: boolean; cls?: string } = {}): SegEl<T> {
  const root = h(`div.seg${opts.cls ? `.${opts.cls}` : ""}`, { role: "radiogroup" }) as SegEl<T>;
  let cur = value;
  const buttons = options.map((o) => {
    const b = h(
      "button",
      { type: "button", role: "radio", title: o.title ?? o.label, disabled: opts.disabled },
      o.icon ? icon(o.icon) : null,
      o.label ? h("span", o.label) : null,
    );
    b.addEventListener("click", () => {
      if (o.value === cur) return;
      root.set(o.value);
      onChange(o.value);
    });
    return b;
  });
  root.append(...buttons);
  root.set = (v: T) => {
    cur = v;
    options.forEach((o, i) => buttons[i].setAttribute("aria-checked", String(o.value === v)));
  };
  root.value = () => cur;
  root.set(value);
  return root;
}

/**
 * Feature switch with three states: off, default, on. The default
 * segment shows what the default currently gives.
 */
export function tristate(
  value: boolean | null,
  effective: boolean | null,
  onChange: (v: boolean | null) => Promise<boolean>,
  opts: { disabled?: boolean } = {},
): HTMLElement {
  const wrap = h("div.tri");
  let cur = value;
  let eff = effective;
  const seg = segmented<boolean | null>(
    [
      { value: false, icon: "x", title: t("ui-feature-off") },
      { value: null, label: t("ui-feature-default"), title: t("ui-feature-default") },
      { value: true, icon: "check", title: t("ui-feature-on") },
    ],
    value,
    async (v) => {
      const prev = cur;
      cur = v;
      paint();
      wrap.querySelector(":scope > .err")?.remove();
      wrap.dataset.busy = "1";
      try {
        const back = await onChange(v);
        if (eff !== null) eff = back;
        paint();
      } catch (e) {
        cur = prev;
        seg.set(prev);
        paint();
        flash(seg, "shake");
        wrap.append(errorLine(e));
      } finally {
        delete wrap.dataset.busy;
      }
    },
    { disabled: opts.disabled },
  );
  const paint = () => {
    wrap.dataset.effective = String(cur === null ? (eff ?? "unknown") : cur);
    wrap.dataset.mode = cur === null ? "default" : "override";
  };
  paint();
  wrap.append(seg);
  return wrap;
}

export function badge(text: string, kind: "ok" | "warn" | "bad" | "muted" | "accent" | "info" = "muted", ic?: string, title?: string): HTMLElement {
  return h(`span.badge.${kind}`, { title }, ic ? icon(ic) : null, text);
}

export function dot(state: "ok" | "warn" | "bad" | "off" | "accent", title?: string): HTMLElement {
  return h(`span.dot.${state}`, { title, "aria-label": title });
}

export function chip(text: string, opts: { icon?: string; onRemove?: () => void; title?: string; cls?: string } = {}): HTMLElement {
  const c = h(`span.chip${opts.cls ? `.${opts.cls}` : ""}`, { title: opts.title }, opts.icon ? icon(opts.icon) : null, h("span", text));
  if (opts.onRemove) {
    const x = h("button.chip-x", { type: "button", title: t("ui-remove"), "aria-label": t("ui-remove") }, icon("x"));
    x.addEventListener("click", (e) => {
      e.stopPropagation();
      opts.onRemove?.();
    });
    c.append(x);
  }
  return c;
}

/** Card with a header (title, icon, actions on the right). */
export function card(title: string | null, opts: { icon?: string; actions?: Child[]; cls?: string; id?: string } = {}, ...body: Child[]): HTMLElement {
  return h(
    `section.card${opts.cls ? `.${opts.cls}` : ""}`,
    { id: opts.id },
    title !== null
      ? h("header.card-h", opts.icon ? icon(opts.icon) : null, h("h2", title), h("div.card-actions", ...(opts.actions ?? [])))
      : null,
    ...body,
  );
}

/** Empty-state row with an icon. */
export function empty(text: string, ic = "info"): HTMLElement {
  return h("div.empty", icon(ic), h("span", text));
}

export function avatar(name: string, seed = name): HTMLElement {
  let hash = 0;
  for (const c of seed) hash = (hash * 31 + c.charCodeAt(0)) >>> 0;
  return h("span.avatar", { style: { "--hue": String(hash % 360) } }, (name.trim()[0] ?? "?").toUpperCase());
}

/** Inline confirm: the button turns into "confirm / cancel" in place. */
export function confirmButton(label: string, ic: string, onConfirm: () => Promise<unknown>, opts: { confirmLabel?: string; kind?: "danger" | "primary" } = {}): HTMLElement {
  const wrap = h("span.confirm");
  const main = btn(label, ic, () => {
    wrap.dataset.open = "1";
    yes.focus();
  });
  const yes = btn(opts.confirmLabel ?? label, "check", async () => {
    await act(yes, onConfirm, wrap);
    delete wrap.dataset.open;
  }, { kind: opts.kind ?? "danger" });
  const no = btn(null, "x", () => delete wrap.dataset.open, { title: t("ui-cancel") });
  wrap.append(main, h("span.confirm-q", yes, no));
  return wrap;
}

/** Label + control row used in forms. */
export function row(label: string, control: Child, opts: { icon?: string; cls?: string } = {}): HTMLElement {
  return h(`label.frow${opts.cls ? `.${opts.cls}` : ""}`, h("span.flabel", opts.icon ? icon(opts.icon) : null, label), h("span.fctl", control));
}
