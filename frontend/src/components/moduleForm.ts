// Module settings form from the manifest schema (GET /v1/modules/{id}/schema).
// Saves one key at a time with PUT /v1/modules/{id}/settings; secrets
// come back as •••• and keep their value unless a new one is typed.

import { api } from "@shared/api";
import { h } from "@shared/dom";
import { t } from "@shared/i18n";
import { icon } from "../icons";
import { type Doc, type FieldSpec, type SaveResult, field } from "./schemaForm";

export interface ModuleSetting {
  type: "string" | "integer" | "number" | "boolean" | "array" | "object";
  secret?: boolean;
  required?: boolean;
  default?: unknown;
  description?: string;
  enum?: unknown[];
  min?: number;
  max?: number;
}

function toSpec(s: ModuleSetting): FieldSpec {
  if (s.enum?.length) return { type: "enum", options: s.enum.map(String), default: s.default };
  const type = { string: "string", integer: "int", number: "float", boolean: "bool", array: "list", object: "map" }[s.type] ?? "string";
  return {
    type,
    secret: s.secret,
    min: s.min,
    max: s.max,
    default: s.default,
    optional: !s.required && (type === "string" || type === "int" || type === "float"),
    item: type === "list" ? { type: "string" } : undefined,
  };
}

class ModuleDoc implements Doc {
  constructor(
    private id: string,
    public values: Record<string, unknown>,
  ) {}
  get(path: string) {
    return this.values[path];
  }
  async commit(changes: [string, unknown][]): Promise<SaveResult> {
    const patch = Object.fromEntries(changes);
    this.values = await api.put<Record<string, unknown>>(`/v1/modules/${encodeURIComponent(this.id)}/settings`, patch);
    return { saved: true };
  }
}

export async function moduleForm(id: string, canWrite: boolean, onSaved?: () => void): Promise<HTMLElement> {
  const enc = encodeURIComponent(id);
  const [schema, values] = await Promise.all([
    api.get<{ schema: Record<string, ModuleSetting>; locked?: Record<string, string> }>(`/v1/modules/${enc}/schema`),
    api.get<Record<string, unknown>>(`/v1/modules/${enc}/settings`),
  ]);
  const entries = Object.entries(schema.schema ?? {});
  if (!entries.length) return h("div.empty", icon("sliders"), h("span", t("ui-modules-no-settings")));
  const doc = new ModuleDoc(id, values);
  const specs = Object.fromEntries(entries.map(([k, s]) => [k, toSpec(s)]));
  const fields = new Map<string, HTMLElement>();
  const markMissing = () => {
    for (const [k, s] of entries) {
      const v = doc.values[k];
      fields.get(k)!.dataset.missing = String(Boolean(s.required) && (v === null || v === undefined || v === ""));
    }
  };
  const ctx = {
    schema: specs,
    doc: {
      get: (p: string) => doc.get(p),
      commit: async (c: [string, unknown][]) => {
        const r = await doc.commit(c);
        markMissing();
        onSaved?.();
        return r;
      },
    },
    // Set in .env: read-only with the variable name.
    locked: schema.locked ?? {},
    canWrite,
  };
  const el = h(
    "div.fields.module-fields",
    ...entries.map(([k, s]) => {
      const f = field(ctx, k, { label: k.replace(/_/g, " ") });
      if (s.required) f.querySelector(".fname")?.append(h("span.req", { title: t("ui-required") }, "*"));
      if (s.description) f.querySelector(".flabel")?.append(h("span.fdesc", s.description));
      fields.set(k, f);
      return f;
    }),
  );
  markMissing();
  return el;
}
