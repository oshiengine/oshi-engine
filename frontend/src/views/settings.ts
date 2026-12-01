// Every setting, by section, drawn from the schema. Fields save on their own.

import { debounce, fill, h, input } from "@shared/dom";
import { t } from "@shared/i18n";
import { btn, card, empty } from "../components/controls";
import { type SettingsCtx, childrenOf, field, labelFor, loadSettings, same, section } from "../components/schemaForm";
import { icon } from "../icons";
import { can } from "../session";
import { type ViewCtx, type ViewResult, viewHead } from "../view";

const SECTION_ICON: Record<string, string> = {
  server: "session",
  locale: "globe",
  llm: "models",
  character: "character",
  users: "users",
  auth: "lock",
  memory: "memory",
  media: "image",
  calendar: "calendar",
  travel: "route",
  live2d: "character",
  emotion: "heart",
  life: "calendar",
  stance: "spark",
  watcher: "watcher",
  modules: "modules",
  updates: "updates",
  logging: "terminal",
};

/** Sections edited in their own view. */
const ELSEWHERE: Record<string, string> = { llm: "models", character: "character/profile" };

const ORDER = ["server", "auth", "users", "memory", "calendar", "travel", "media", "live2d", "emotion", "life", "stance", "watcher", "modules", "updates", "logging", "locale", "llm", "character"];

export async function settings(ctx: ViewCtx): Promise<ViewResult> {
  const s: SettingsCtx = await loadSettings(can("settings:write"));
  const top = childrenOf(s.schema, "").filter((k) => s.schema[k].type === "section");
  const sections = [...ORDER.filter((k) => top.includes(k)), ...top.filter((k) => !ORDER.includes(k))];
  let current = sections.includes(ctx.params[0] ?? "") ? ctx.params[0] : sections[0];

  const leafPaths = (prefix: string): string[] =>
    Object.keys(s.schema).filter((k) => k.startsWith(`${prefix}.`) && !k.includes("*") && !["section", "map"].includes(s.schema[k].type));

  const nav = h("nav.set-nav");
  const paintNav = () => {
    fill(
      nav,
      ...sections.map((name) => {
        const leaves = leafPaths(name);
        const locked = Object.keys(s.locked).filter((p) => p === name || p.startsWith(`${name}.`)).length;
        const changed = leaves.filter((p) => s.schema[p].default !== undefined && !same(s.doc.get(p), s.schema[p].default)).length;
        return h(
          `a.set-sec${name === current ? ".sel" : ""}`,
          { href: `#settings/${name}` },
          icon(SECTION_ICON[name] ?? "settings"),
          h("span.grow", labelFor(name, name)),
          changed ? h("span.set-changed", { title: t("ui-settings-changed", { n: changed }) }, String(changed)) : null,
          locked ? h("span.set-locked", { title: t("ui-settings-locked", { n: locked }) }, icon("lock"), String(locked)) : null,
          ELSEWHERE[name] ? icon("external", "elsewhere") : null,
        );
      }),
    );
  };

  const body = h("div.set-body");
  const paintBody = () => {
    const name = current;
    if (ELSEWHERE[name]) {
      fill(
        body,
        card(labelFor(name, name), { icon: SECTION_ICON[name] }, h("a.btn.primary.goto", { href: `#${ELSEWHERE[name]}` }, icon(SECTION_ICON[name]), h("span", t("ui-settings-open", { view: labelFor(name, name) })), icon("right"))),
      );
      return;
    }
    fill(body, h("div.set-sec-body", section(s, name, { flat: true })));
  };

  const search = input({ type: "search", placeholder: t("ui-settings-search") });
  const results = h("div.set-results");
  search.addEventListener(
    "input",
    debounce(() => {
      const q = search.value.trim().toLowerCase();
      root.dataset.searching = String(Boolean(q));
      if (!q) return fill(results);
      const hits = Object.keys(s.schema).filter((p) => {
        if (p.includes("*") || ["section"].includes(s.schema[p].type) || p.startsWith("llm.") || p.startsWith("character.")) return false;
        return p.toLowerCase().includes(q) || labelFor(p, p).toLowerCase().includes(q);
      });
      fill(
        results,
        hits.length
          ? h("div.fields", ...hits.slice(0, 40).map((p) => {
              const f = field(s, p);
              f.querySelector(".fname")?.prepend(h("span.crumb", labelFor(p.split(".")[0], p.split(".")[0]), icon("right")));
              return f;
            }))
          : empty(t("ui-settings-no-match"), "search"),
      );
    }, 200),
  );

  const off = s.doc.onChange(paintNav);
  ctx.cleanup(() => off());
  paintNav();
  paintBody();

  const back = btn(t("ui-back"), "left", () => ctx.go("settings"), { kind: "quiet", attrs: { class: "set-back" } });
  const root = h(
    "div.view.settings",
    viewHead(t("ui-nav-settings"), "settings", h("span.lead.set-search", icon("search"), search)),
    h("div.set-grid", h("aside.set-aside", nav), h("div.set-main", back, results, body)),
  );
  root.dataset.picked = String(Boolean(ctx.params[0]));
  return {
    el: root,
    update: (p) => {
      if (p[0] && sections.includes(p[0])) current = p[0];
      root.dataset.picked = String(Boolean(p[0]));
      paintNav();
      paintBody();
      body.scrollTop = 0;
    },
  };
}
