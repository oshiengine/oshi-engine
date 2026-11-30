// Settings forms drawn from GET /v1/settings/schema. Each field saves on
// its own when committed (change, Enter, release of a slider) and shows
// the result in place: a check when saved, a lock when .env kept its
// value, the error and a way back when the engine refused it.

import { api } from "@shared/api";
import { type Child, flash, h, input } from "@shared/dom";
import { fmtNumber, has, t } from "@shared/i18n";
import { icon } from "../icons";
import { badge, btn, chip, errorLine, segmented, toggle, tristate } from "./controls";

export interface FieldSpec {
  type: string;
  min?: number;
  max?: number;
  unit?: string;
  format?: string;
  optional?: boolean;
  secret?: boolean;
  restart?: boolean;
  default?: unknown;
  options?: string[];
  item?: FieldSpec;
  len?: number;
  keys?: string[];
}
export type Schema = Record<string, FieldSpec>;
export interface SaveResult {
  saved?: boolean;
  restart_required?: boolean;
  locked_ignored?: string[];
}

type Json = any;

export const MASK = "••••";

function clone<T>(v: T): T {
  return v === undefined ? v : JSON.parse(JSON.stringify(v));
}

export function same(a: unknown, b: unknown): boolean {
  if (typeof a === "number" && typeof b === "number") return Math.abs(a - b) < 1e-6;
  return JSON.stringify(a) === JSON.stringify(b);
}

function getIn(obj: Json, parts: string[]): unknown {
  let cur = obj;
  for (const p of parts) {
    if (cur === null || typeof cur !== "object") return undefined;
    cur = cur[p];
  }
  return cur;
}

function setIn(obj: Json, parts: string[], v: unknown) {
  let cur = obj;
  for (const p of parts.slice(0, -1)) {
    if (cur[p] === null || typeof cur[p] !== "object") cur[p] = {};
    cur = cur[p];
  }
  const last = parts[parts.length - 1];
  if (v === undefined) delete cur[last];
  else cur[last] = v;
}

/**
 * A config document (the whole settings, or the character profile).
 * Every save reads the current document first, changes only the given
 * paths, and sends the whole thing back, one save at a time.
 */
export class ConfigDoc implements Doc {
  value: Json = {};
  private chain: Promise<unknown> = Promise.resolve();
  private listeners = new Set<() => void>();

  constructor(
    private url: string,
    /** Path prefix the document sits at, e.g. "character". */
    private root = "",
  ) {}

  async load() {
    this.value = await api.get<Json>(this.url);
    for (const fn of this.listeners) fn();
    return this;
  }

  onChange(fn: () => void) {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  private parts(path: string): string[] {
    const rel = this.root && path.startsWith(`${this.root}.`) ? path.slice(this.root.length + 1) : this.root === path ? "" : path;
    return rel ? rel.split(".") : [];
  }

  get(path: string): unknown {
    return getIn(this.value, this.parts(path));
  }

  commit(changes: [string, unknown][]): Promise<SaveResult> {
    const run = async () => {
      const fresh = await api.get<Json>(this.url);
      for (const [path, v] of changes) setIn(fresh, this.parts(path), clone(v));
      const res = await api.put<SaveResult>(this.url, fresh);
      await this.load();
      return res;
    };
    const p = this.chain.then(run, run);
    this.chain = p.catch(() => undefined);
    return p;
  }
}

export interface Doc {
  get(path: string): unknown;
  commit(changes: [string, unknown][]): Promise<SaveResult>;
}

export interface FormCtx {
  schema: Schema;
  doc: Doc;
  locked: Record<string, string>;
  canWrite: boolean;
  /** Provider names, for fields with format "provider". */
  providers?: () => string[];
}

/** Schema entry for a concrete path; map children match `*`. */
export function specFor(schema: Schema, path: string): { key: string; spec: FieldSpec } | undefined {
  let cur = "";
  for (const seg of path.split(".")) {
    const exact = cur ? `${cur}.${seg}` : seg;
    if (schema[exact]) cur = exact;
    else if (schema[`${cur}.*`]) cur = `${cur}.*`;
    else return undefined;
  }
  return schema[cur] ? { key: cur, spec: schema[cur] } : undefined;
}

/** Direct children of a section in the schema, in schema order. */
export function childrenOf(schema: Schema, key: string): string[] {
  const pre = key ? `${key}.` : "";
  return Object.keys(schema).filter((k) => k.startsWith(pre) && !k.slice(pre.length).includes(".") && !k.endsWith("*"));
}

function slug(key: string): string {
  return key.replace(/\.\*/g, "").replace(/[._]/g, "-");
}

const MAP_KEY_LABELS: Record<string, string> = {
  "emotion.baseline": "ui-emotion-",
  "live2d.emotion_expressions": "ui-emotion-",
  "users.default_features": "ui-feature-name-",
};

export function labelFor(path: string, key: string): string {
  const k = `ui-set-${slug(key)}`;
  if (!key.endsWith("*") && has(k)) return t(k);
  const parent = path.split(".").slice(0, -1).join(".");
  const last = path.split(".").pop() ?? path;
  const pre = MAP_KEY_LABELS[parent];
  if (pre && has(pre + last)) return t(pre + last);
  return last.replace(/_/g, " ");
}

export function optionLabel(o: string): string {
  const k = `ui-opt-${o.replace(/[._]/g, "-")}`;
  return has(k) ? t(k) : o;
}

/** `ui-opt-<field>-<option>` first, for options whose words depend on the field. */
function enumLabel(key: string, o: string): string {
  const k = `ui-opt-${slug(key)}-${o.replace(/[._]/g, "-")}`;
  return has(k) ? t(k) : optionLabel(o);
}

export function lockedVar(ctx: FormCtx, path: string): string | undefined {
  const parts = path.split(".");
  for (let i = parts.length; i > 0; i--) {
    const v = ctx.locked[parts.slice(0, i).join(".")];
    if (v) return v;
  }
  return undefined;
}

function lockBadge(envVar: string): HTMLElement {
  return h("span.lock", { title: envVar, tabindex: "0" }, icon("lock"), h("span", t("ui-from-env")), h("code", envVar));
}

// ---- editors -------------------------------------------------------------------

interface Editor {
  el: HTMLElement;
  set(v: unknown): void;
  /** Wide editors take a whole row. */
  wide?: boolean;
}

type Commit = (v: unknown) => void;

function numberEditor(spec: FieldSpec, v: unknown, commit: Commit, disabled: boolean): Editor {
  const isInt = spec.type === "int";
  const hasRange = spec.min !== undefined && spec.max !== undefined;
  const step = isInt ? 1 : hasRange ? Math.max((spec.max! - spec.min!) / 100, 0.001) : "any";
  const box = input({ type: "number", step: String(step), min: spec.min, max: spec.max, disabled, placeholder: spec.optional ? t("ui-auto") : "" });
  const unit = spec.unit ? h("span.unit", t(`ui-unit-${spec.unit}`)) : null;
  let range: HTMLInputElement | null = null;
  const wrap = h("span.num");
  if (hasRange && (!isInt || spec.max! - spec.min! <= 200)) {
    range = input({ type: "range", min: spec.min, max: spec.max, step: String(step), disabled });
    wrap.append(range);
    range.addEventListener("input", () => {
      box.value = range!.value;
      wrap.dataset.unset = "false";
    });
    range.addEventListener("change", () => commit(Number(range!.value)));
  }
  wrap.append(h("span.num-box", box, unit));
  let clear: HTMLElement | null = null;
  if (spec.optional) {
    clear = btn(null, "x", () => commit(null), { kind: "quiet", title: t("ui-auto"), attrs: { disabled } });
    wrap.append(clear);
  }
  const valid = (n: number) => !Number.isNaN(n) && (spec.min === undefined || n >= spec.min) && (spec.max === undefined || n <= spec.max) && (!isInt || Number.isInteger(n));
  box.addEventListener("input", () => {
    const n = Number(box.value);
    wrap.dataset.invalid = String(box.value !== "" && !valid(n));
    if (range && box.value !== "" && valid(n)) range.value = box.value;
  });
  box.addEventListener("change", () => {
    if (box.value === "") {
      if (spec.optional) commit(null);
      return;
    }
    const n = Number(box.value);
    if (!valid(n)) {
      flash(wrap, "shake");
      return;
    }
    commit(n);
  });
  const set = (x: unknown) => {
    const n = typeof x === "number" ? x : null;
    box.value = n === null ? "" : isInt ? String(n) : String(Number(n.toFixed(4)));
    if (range) range.value = String(n ?? spec.default ?? spec.min);
    wrap.dataset.unset = String(n === null);
    wrap.dataset.invalid = "false";
    if (clear) clear.hidden = n === null || disabled;
  };
  set(v);
  return { el: wrap, set };
}

function stringEditor(ctx: FormCtx, spec: FieldSpec, v: unknown, commit: Commit, disabled: boolean): Editor {
  if (spec.format === "provider" && ctx.providers) {
    const sel = h("select", { disabled }) as HTMLSelectElement;
    const fillOpts = (cur: string) => {
      const names = ctx.providers!();
      if (cur && !names.includes(cur)) names.push(cur);
      sel.replaceChildren(...names.map((n) => h("option", { value: n }, n)));
      sel.value = cur;
    };
    sel.addEventListener("change", () => commit(sel.value));
    return { el: h("span.sel", icon("models"), sel), set: (x) => fillOpts(String(x ?? "")) };
  }
  if (spec.secret) {
    const box = input({ type: "password", autocomplete: "new-password", disabled });
    const state = h("span.secret-state");
    const clear = spec.optional ? btn(null, "x", () => commit(null), { kind: "quiet", title: t("ui-clear"), attrs: { disabled } }) : null;
    box.addEventListener("change", () => {
      if (box.value) commit(box.value);
    });
    const set = (x: unknown) => {
      const isSet = typeof x === "string" && x !== "";
      box.value = "";
      box.placeholder = isSet ? MASK : t("ui-secret-empty");
      state.replaceChildren(icon(isSet ? "lock" : "minus"));
      state.dataset.set = String(isSet);
      if (clear) clear.hidden = !isSet || disabled;
    };
    set(v);
    return { el: h("span.secret", state, box, clear), set };
  }
  const attrs: Record<string, unknown> = { type: "text", disabled, spellcheck: "false" };
  let lead: Child = null;
  if (spec.format === "url") {
    attrs.type = "url";
    attrs.placeholder = "https://";
    lead = icon("globe");
  } else if (spec.format === "timezone") {
    attrs.list = "oshi-tz";
    lead = icon("clock");
    ensureTzList();
  } else if (spec.format === "env_var") {
    attrs.class = "mono";
    attrs.placeholder = "OSHI_…";
    lead = icon("key");
  } else if (["address", "log_filter", "repo", "origin", "profile", "language", "live2d_model"].includes(spec.format ?? "")) {
    attrs.class = "mono";
  }
  if (spec.optional) attrs.placeholder = attrs.placeholder ?? t("ui-auto");
  const box = input(attrs);
  box.addEventListener("change", () => {
    const val = box.value.trim();
    commit(val === "" && spec.optional ? null : val);
  });
  box.addEventListener("keydown", (e) => {
    if (e.key === "Enter") box.blur();
  });
  return {
    el: lead ? h("span.lead", lead, box) : box,
    set: (x) => {
      box.value = x === null || x === undefined ? "" : String(x);
    },
  };
}

let tzDone = false;
function ensureTzList() {
  if (tzDone) return;
  tzDone = true;
  const zones: string[] = (Intl as Json).supportedValuesOf?.("timeZone") ?? [];
  document.body.append(h("datalist", { id: "oshi-tz" }, ...zones.map((z) => h("option", { value: z }))));
}

function enumEditor(spec: FieldSpec, v: unknown, commit: Commit, disabled: boolean, label: (o: string) => string = optionLabel): Editor {
  const opts = spec.options ?? [];
  if (opts.length <= 4) {
    const seg = segmented(opts.map((o) => ({ value: o, label: label(o) })), String(v ?? ""), (x) => commit(x), { disabled });
    return { el: seg, set: (x) => seg.set(String(x ?? "")) };
  }
  const sel = h("select", { disabled }, ...opts.map((o) => h("option", { value: o }, label(o)))) as HTMLSelectElement;
  sel.value = String(v ?? "");
  sel.addEventListener("change", () => commit(sel.value));
  return { el: sel, set: (x) => (sel.value = String(x ?? "")) };
}

/** 24 cells, the hours from start to end filled. */
function hourStrip(): { el: HTMLElement; set(a: number, b: number): void } {
  const cells = Array.from({ length: 24 }, (_, i) => h("i", { title: `${i}:00`, "data-h": String(i) }));
  const el = h("span.hours", ...cells);
  return {
    el,
    set(a, b) {
      cells.forEach((c, i) => c.classList.toggle("on", a <= b ? i >= a && i < b : i >= a || i < b));
    },
  };
}

function listEditor(spec: FieldSpec, v: unknown, commit: Commit, disabled: boolean, label: (o: string) => string = optionLabel): Editor {
  const item = spec.item ?? { type: "string" };
  let cur: unknown[] = Array.isArray(v) ? [...v] : [];
  // multi-select of fixed options
  if (item.type === "enum" && item.options) {
    const wrap = h("span.chips.pick");
    const paint = () => {
      wrap.replaceChildren(
        ...item.options!.map((o) => {
          const on = cur.includes(o);
          const b = h("button.chip.pickable", { type: "button", "aria-pressed": String(on), disabled }, on ? icon("check") : null, h("span", label(o)));
          b.addEventListener("click", () => {
            const next = on ? cur.filter((x) => x !== o) : item.options!.filter((x) => x === o || cur.includes(x));
            commit(next);
          });
          return b;
        }),
      );
    };
    paint();
    return {
      el: wrap,
      set: (x) => {
        cur = Array.isArray(x) ? [...x] : [];
        paint();
      },
      wide: true,
    };
  }
  // fixed length numbers, e.g. quiet hours [23, 8]
  if (spec.len && (item.type === "int" || item.type === "float")) {
    const strip = item.unit === "hours" && spec.len === 2 ? hourStrip() : null;
    const boxes = Array.from({ length: spec.len }, () => input({ type: "number", min: item.min, max: item.max, step: item.type === "int" ? "1" : "any", disabled }));
    const read = () => boxes.map((b) => Number(b.value));
    for (const b of boxes) {
      b.addEventListener("input", () => {
        const r = read();
        if (strip && r.every((n) => !Number.isNaN(n))) strip.set(r[0], r[1]);
      });
      b.addEventListener("change", () => {
        const r = read();
        if (r.some((n) => Number.isNaN(n) || (item.min !== undefined && n < item.min) || (item.max !== undefined && n > item.max))) {
          flash(b, "shake");
          return;
        }
        commit(r);
      });
    }
    const set = (x: unknown) => {
      const arr = Array.isArray(x) ? x : [];
      boxes.forEach((b, i) => (b.value = arr[i] === undefined ? "" : String(arr[i])));
      if (strip && arr.length === 2) strip.set(Number(arr[0]), Number(arr[1]));
    };
    set(v);
    const sep = item.unit === "hours" ? icon("right") : null;
    return { el: h("span.fixed-list", boxes[0], sep, ...boxes.slice(1), strip?.el), set, wide: Boolean(strip) };
  }
  // free list of strings
  const wrap = h("span.chips");
  const add = input({ type: "text", placeholder: t("ui-add"), disabled, class: "chip-in" });
  const paint = () => {
    wrap.replaceChildren(
      ...cur.map((x, i) =>
        chip(String(x), {
          onRemove: disabled ? undefined : () => commit(cur.filter((_, j) => j !== i)),
        }),
      ),
      add,
    );
  };
  add.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === ",") {
      e.preventDefault();
      const val = add.value.trim();
      if (!val) return;
      add.value = "";
      commit([...cur, item.type === "int" || item.type === "float" ? Number(val) : val]);
    } else if (e.key === "Backspace" && !add.value && cur.length) {
      commit(cur.slice(0, -1));
    }
  });
  add.addEventListener("blur", () => {
    const val = add.value.trim();
    if (val) {
      add.value = "";
      commit([...cur, val]);
    }
  });
  paint();
  return {
    el: wrap,
    set: (x) => {
      const focused = document.activeElement === add;
      cur = Array.isArray(x) ? [...x] : [];
      paint();
      if (focused) add.focus();
    },
    wide: true,
  };
}

/** Map with known keys: each key can be set or left to its default. */
function mapEditor(ctx: FormCtx, path: string, key: string, spec: FieldSpec, v: unknown, commit: Commit, disabled: boolean): Editor {
  const child = ctx.schema[`${key}.*`] ?? { type: "string" };
  let cur: Record<string, unknown> = v && typeof v === "object" ? { ...(v as Record<string, unknown>) } : {};
  const wrap = h("div.map");
  const paint = () => {
    const names = [...new Set([...(spec.keys ?? []), ...Object.keys(cur)])];
    const rows: HTMLElement[] = names.map((name) => {
      const cpath = `${path}.${name}`;
      const env = lockedVar(ctx, cpath);
      const dis = disabled || Boolean(env);
      const isSet = name in cur;
      const label = h("span.map-k", labelFor(cpath, `${key}.*`));
      let ctl: Child;
      if (child.type === "bool") {
        // the built-in default is not in the schema, so the default segment stays neutral
        ctl = tristate(isSet ? Boolean(cur[name]) : null, null, async (x) => {
          const next = { ...cur };
          if (x === null) delete next[name];
          else next[name] = x;
          commit(next);
          return Boolean(x);
        }, { disabled: dis });
      } else if (child.type === "float" || child.type === "int") {
        if (isSet) {
          const ed = numberEditor({ ...child, optional: false }, cur[name], (x) => commit({ ...cur, [name]: x }), dis);
          const rm = btn(null, "x", () => {
            const next = { ...cur };
            delete next[name];
            commit(next);
          }, { kind: "quiet", title: t("ui-reset-default"), attrs: { disabled: dis } });
          ctl = h("span.map-v", ed.el, rm);
        } else {
          ctl = btn(t("ui-set-value"), "plus", () => commit({ ...cur, [name]: child.min ?? 0 }), { kind: "quiet", attrs: { disabled: dis } });
        }
      } else {
        const box = input({ type: "text", value: String(cur[name] ?? ""), disabled: dis });
        box.addEventListener("change", () => commit({ ...cur, [name]: box.value }));
        const rm = btn(null, "x", () => {
          const next = { ...cur };
          delete next[name];
          commit(next);
        }, { kind: "quiet", title: t("ui-remove"), attrs: { disabled: dis } });
        ctl = h("span.map-v", box, rm);
      }
      return h(`div.map-row${isSet ? ".set" : ""}${path === "emotion.baseline" ? `.emo-${name}` : ""}`, label, ctl, env ? lockBadge(env) : null);
    });
    // free maps get an "add key" row
    if (!spec.keys && child.type !== "section") {
      const k = input({ type: "text", placeholder: t("ui-key-name"), disabled, class: "mono" });
      const val = input({ type: "text", placeholder: t("ui-value"), disabled });
      const addBtn = btn(null, "plus", () => {
        if (!k.value.trim()) return flash(k, "shake");
        commit({ ...cur, [k.value.trim()]: val.value });
      }, { kind: "quiet", title: t("ui-add"), attrs: { disabled } });
      rows.push(h("div.map-row.add", k, h("span.map-v", val, addBtn)));
    }
    wrap.replaceChildren(...rows);
  };
  paint();
  return {
    el: wrap,
    set: (x) => {
      cur = x && typeof x === "object" ? { ...(x as Record<string, unknown>) } : {};
      paint();
    },
    wide: true,
  };
}

// ---- fields ----------------------------------------------------------------------

function fmtDefault(key: string, spec: FieldSpec, d: unknown): string {
  if (typeof d === "boolean") return d ? t("ui-enabled") : t("ui-disabled");
  if (typeof d === "number") return fmtNumber(d);
  if (Array.isArray(d)) return d.join(", ") || "∅";
  if (typeof d === "string" && spec.type === "enum") return enumLabel(key, d);
  return String(d);
}

/** One labelled field that saves itself. */
export function field(ctx: FormCtx, path: string, opts: { label?: string } = {}): HTMLElement {
  const found = specFor(ctx.schema, path);
  if (!found) return h("span");
  const { key, spec } = found;
  if (spec.type === "section") return section(ctx, path);
  const env = lockedVar(ctx, path);
  const disabled = !ctx.canWrite || Boolean(env);
  const status = h("span.fstatus", icon("check"));
  const fieldEl = h("div.field");
  let editor: Editor;

  const value = () => ctx.doc.get(path);
  const commit: Commit = async (v) => {
    fieldEl.querySelector(":scope > .err")?.remove();
    fieldEl.querySelector(":scope > .restart")?.remove();
    fieldEl.dataset.state = "busy";
    try {
      const res = await ctx.doc.commit([[path, v]]);
      editor.set(value());
      paintReset();
      if (res.locked_ignored?.some((p) => p === path || p.startsWith(`${path}.`))) {
        fieldEl.dataset.state = "locked";
        flash(fieldEl, "shake");
      } else {
        fieldEl.dataset.state = "saved";
        flash(status, "pop");
      }
      if (res.restart_required && spec.restart) {
        fieldEl.append(h("div.restart", icon("power"), h("span", t("ui-restart-needed"))));
      }
    } catch (e) {
      fieldEl.dataset.state = "error";
      flash(fieldEl, "shake");
      const line = errorLine(e);
      // switches and pickers roll back at once; typed values stay so they can be fixed
      if (["bool", "enum", "list", "map"].includes(spec.type)) {
        editor.set(value());
      } else {
        line.append(
          btn(t("ui-revert"), "undo", () => {
            editor.set(value());
            line.remove();
            delete fieldEl.dataset.state;
          }, { kind: "quiet" }),
        );
      }
      fieldEl.append(line);
    }
  };

  switch (spec.type) {
    case "bool": {
      const tg = toggle(Boolean(value()), async (n) => commit(n), { disabled });
      editor = { el: tg, set: (x) => tg.set(Boolean(x)) };
      break;
    }
    case "int":
    case "float":
      editor = numberEditor(spec, value(), commit, disabled);
      break;
    case "enum":
      editor = enumEditor(spec, value(), commit, disabled, (o) => enumLabel(key, o));
      break;
    case "time":
    case "date": {
      const box = input({ type: spec.type, disabled });
      const clear = spec.optional ? btn(null, "x", () => commit(null), { kind: "quiet", title: t("ui-clear"), attrs: { disabled } }) : null;
      box.addEventListener("change", () => commit(box.value === "" && spec.optional ? null : box.value));
      const set = (x: unknown) => {
        box.value = x ? String(x) : "";
        if (clear) clear.hidden = !x || disabled;
      };
      set(value());
      editor = { el: h("span.lead", icon(spec.type === "time" ? "clock" : "calendar"), box, clear), set };
      break;
    }
    case "list": {
      // guest features pick from the known feature names
      const keys = path === "users.guest_features" ? ctx.schema["users.default_features"]?.keys : undefined;
      editor = keys
        ? listEditor({ ...spec, item: { type: "enum", options: keys } }, value(), commit, disabled, (o) => (has(`ui-feature-name-${o}`) ? t(`ui-feature-name-${o}`) : o))
        : listEditor(spec, value(), commit, disabled);
      break;
    }
    case "map":
      editor = mapEditor(ctx, path, key, spec, value(), commit, disabled);
      break;
    default:
      editor = stringEditor(ctx, spec, value(), commit, disabled);
      editor.set(value());
  }

  const reset = btn(null, "undo", () => commit(clone(spec.default)), { kind: "quiet", attrs: { class: "reset" } });
  const paintReset = () => {
    const show = spec.default !== undefined && !disabled && !same(value(), spec.default);
    reset.hidden = !show;
    reset.title = `${t("ui-reset-default")}: ${fmtDefault(key, spec, spec.default)}`;
    fieldEl.dataset.changed = String(show);
  };
  paintReset();

  const label = h(
    "span.flabel",
    h("span.fname", opts.label ?? labelFor(path, key)),
    spec.restart ? badge(t("ui-restart-badge"), "warn", "power", t("ui-restart-needed")) : null,
    env ? lockBadge(env) : null,
  );
  fieldEl.append(label, h("span.fctl", editor.el, reset, status));
  fieldEl.classList.toggle("wide", Boolean(editor.wide));
  fieldEl.dataset.type = spec.type;
  if (env) fieldEl.dataset.locked = "true";
  return fieldEl;
}

/** A section: its fields, nested sections as groups. Optional ones get an on/off switch. */
export function section(ctx: FormCtx, path: string, opts: { title?: string; only?: string[]; skip?: string[]; flat?: boolean; seed?: () => unknown } = {}): HTMLElement {
  const found = specFor(ctx.schema, path);
  const key = found?.key ?? path;
  const spec = found?.spec;
  const body = h("div.fields");
  const names = childrenOf(ctx.schema, key)
    .map((k) => k.slice(key.length + (key ? 1 : 0)))
    .filter((n) => (!opts.only || opts.only.includes(n)) && !opts.skip?.includes(n));
  const paint = () => {
    const v = ctx.doc.get(path);
    const off = spec?.optional && (v === null || v === undefined);
    // short fields first, lists and maps below them
    const els = off ? [] : names.map((n) => field(ctx, path ? `${path}.${n}` : n));
    body.replaceChildren(...els.filter((e) => !e.classList.contains("wide") && !e.classList.contains("group")), ...els.filter((e) => e.classList.contains("wide") || e.classList.contains("group")));
    group.dataset.off = String(Boolean(off));
  };
  const title = opts.title ?? (path ? labelFor(path, key) : "");
  let head: HTMLElement | null = null;
  if (spec?.optional) {
    const env = lockedVar(ctx, path);
    const sw = toggle(ctx.doc.get(path) !== null && ctx.doc.get(path) !== undefined, async (on) => {
      const res = await ctx.doc.commit([[path, on ? (opts.seed?.() ?? {}) : null]]);
      if (res.locked_ignored?.length) throw new Error("locked");
      paint();
    }, { disabled: !ctx.canWrite || Boolean(env), label: title });
    head = h("header.group-h", h("h3", title), env ? lockBadge(env) : null, h("span.grow"), sw);
  } else if (!opts.flat && path.includes(".")) {
    head = h("header.group-h", h("h3", title));
  }
  const group = h(`div.group${opts.flat ? ".flat" : ""}`, head, body);
  paint();
  return group;
}

/** Loads settings, schema and locked paths in one go. */
export type SettingsCtx = FormCtx & { doc: ConfigDoc };

export async function loadSettings(canWrite: boolean): Promise<SettingsCtx> {
  const doc = new ConfigDoc("/v1/settings");
  const [schema, locked] = await Promise.all([
    api.get<{ fields: Schema }>("/v1/settings/schema"),
    api.get<{ locked: Record<string, string> }>("/v1/settings/locked"),
    doc.load(),
  ]);
  return {
    schema: schema.fields,
    locked: locked.locked,
    doc,
    canWrite,
    providers: () => Object.keys((doc.get("llm.providers") as object) ?? {}),
  };
}
