// Character: personality, profile, day plan and photo album.

import { api, qs } from "@shared/api";
import { fill, flash, h, input } from "@shared/dom";
import { fmtBytes, t } from "@shared/i18n";
import { mediaUrl } from "@shared/media";
import { act, btn, card, chip, empty, errorLine, segmented } from "../components/controls";
import { textEditor } from "../components/editor";
import { ConfigDoc, type FormCtx, type Schema, field, section } from "../components/schemaForm";
import { type Block, type Plan, agenda, planLegend, timeline } from "../components/timeline";
import { undoable } from "../components/undo";
import { icon } from "../icons";
import { can } from "../session";
import { type ViewCtx, type ViewResult, panelTabs, viewHead } from "../view";
import { weekEditor, weekSummary } from "./week";

type Json = any;

function isoDay(d: Date): string {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

function shiftDay(day: string, n: number): string {
  const d = new Date(`${day}T12:00:00`);
  d.setDate(d.getDate() + n);
  return isoDay(d);
}

/** "HH:MM" of an instant in `tz`. */
function hhmm(iso: string, tz: string): string {
  return new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZone: tz }).format(new Date(iso));
}

async function dayPlan(onDateChange: (day: string, today: boolean) => void, initial?: string, onPick?: (b: Block, plan: Plan) => void) {
  const host = h("div.day-body");
  const date = input({ type: "date" });
  const today = h("button.btn.quiet", { type: "button", title: t("ui-today") }, icon("calendar"), h("span", t("ui-today")));
  let todayIso = "";
  const load = async (day?: string) => {
    host.dataset.state = "busy";
    try {
      const res = await api.get<{ plan: Plan }>(`/v1/character/life${qs({ date: day })}`);
      if (!day) todayIso = res.plan.date;
      date.value = res.plan.date;
      today.hidden = res.plan.date === todayIso;
      const actHref = can("users:read") ? `#activities/day/${res.plan.date}` : undefined;
      const pick = onPick ? (b: Block) => onPick(b, res.plan) : undefined;
      fill(host, timeline(res.plan, { compact: false, actHref, onPick: pick }), planLegend(), agenda(res.plan, { actHref, onPick: pick }));
      onDateChange(res.plan.date, res.plan.date === todayIso);
    } catch (e) {
      fill(host, errorLine(e));
    } finally {
      delete host.dataset.state;
    }
  };
  date.addEventListener("change", () => date.value && load(date.value));
  today.addEventListener("click", () => load());
  const prev = btn(null, "left", () => load(shiftDay(date.value, -1)), { title: t("ui-prev-day") });
  const next = btn(null, "right", () => load(shiftDay(date.value, 1)), { title: t("ui-next-day") });
  await load();
  if (initial && initial !== todayIso) await load(initial);
  return { el: h("div.day", h("div.day-nav", prev, h("span.lead", icon("calendar"), date), next, today), host), reload: () => load(date.value) };
}

function albumTile(p: Json, writable: boolean, onRemoved: () => void): HTMLElement {
  const img = h("img", { alt: p.description, loading: "lazy" }) as HTMLImageElement;
  mediaUrl(p.media_id).then(
    (u) => (img.src = u),
    () => img.replaceWith(h("span.img-missing", icon("image"))),
  );
  const desc = h("textarea.al-desc", { rows: "3", readonly: !writable, placeholder: t("ui-album-description") }) as HTMLTextAreaElement;
  desc.value = p.description;
  const tags = input({ type: "text", value: (p.tags ?? []).join(", "), placeholder: t("ui-album-tags"), readonly: !writable, class: "al-tags" });
  const state = h("span.fstatus", icon("check"));
  const tile = h("figure.al-tile", h("div.al-img", img), h("figcaption", desc, h("div.al-meta", icon("spark"), tags, state)));
  const save = async () => {
    const d = desc.value.trim();
    const tg = tags.value.split(",").map((s) => s.trim()).filter(Boolean);
    if (d === p.description && tg.join(",") === (p.tags ?? []).join(",")) return;
    if (!d) {
      desc.value = p.description;
      return flash(desc, "shake");
    }
    tile.querySelector(".err")?.remove();
    tile.dataset.state = "busy";
    try {
      const back = await api.patch<Json>(`/v1/character/album/${p.id}`, { description: d, tags: tg });
      Object.assign(p, back);
      tile.dataset.state = "saved";
      flash(state, "pop");
    } catch (e) {
      tile.dataset.state = "error";
      tile.append(errorLine(e));
    }
  };
  desc.addEventListener("change", save);
  tags.addEventListener("change", save);
  desc.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      desc.blur();
    }
  });
  if (writable) {
    const del = btn(null, "trash", () => undoable(tile, { label: p.description, commit: (o) => api.del(`/v1/character/album/${p.id}`, o), onCommitted: onRemoved }), {
      kind: "quiet",
      title: t("ui-delete"),
      attrs: { class: "al-del" },
    });
    tile.querySelector(".al-img")!.append(del, h("span.al-size", fmtBytes(p.size)));
  }
  return tile;
}

function albumAdd(onAdded: (p: Json) => void): HTMLElement {
  const file = input({ type: "file", accept: "image/*", hidden: true });
  const preview = h("div.al-img.drop", icon("upload"), h("span", t("ui-album-pick")));
  const desc = h("textarea.al-desc", { rows: "3", placeholder: t("ui-album-description") }) as HTMLTextAreaElement;
  const tags = input({ type: "text", placeholder: t("ui-album-tags"), class: "al-tags" });
  const add = h("button.btn.primary", { type: "button", disabled: true }, icon("plus"), h("span", t("ui-album-add"))) as HTMLButtonElement;
  const tile = h("figure.al-tile.al-new", preview, h("figcaption", desc, h("div.al-meta", icon("spark"), tags), add), file);
  let chosen: File | null = null;
  const ready = () => (add.disabled = !(chosen && desc.value.trim()));
  const pick = (f: File | undefined) => {
    if (!f || !f.type.startsWith("image/")) return flash(preview, "shake");
    chosen = f;
    const url = URL.createObjectURL(f);
    fill(preview, h("img", { src: url, alt: "" }));
    preview.classList.add("has");
    tile.dataset.ready = "true";
    desc.focus();
    ready();
  };
  preview.addEventListener("click", () => file.click());
  file.addEventListener("change", () => pick(file.files?.[0]));
  preview.addEventListener("dragover", (e) => {
    e.preventDefault();
    preview.classList.add("over");
  });
  preview.addEventListener("dragleave", () => preview.classList.remove("over"));
  preview.addEventListener("drop", (e) => {
    e.preventDefault();
    preview.classList.remove("over");
    pick(e.dataTransfer?.files?.[0]);
  });
  desc.addEventListener("input", ready);
  add.addEventListener("click", () =>
    act(add, async () => {
      const p = await api.upload<Json>(
        `/v1/character/album${qs({ description: desc.value.trim(), tags: tags.value, name: chosen!.name })}`,
        chosen!,
      );
      chosen = null;
      desc.value = "";
      tags.value = "";
      file.value = "";
      fill(preview, icon("upload"), h("span", t("ui-album-pick")));
      preview.classList.remove("has");
      delete tile.dataset.ready;
      ready();
      onAdded(p);
    }, tile),
  );
  return tile;
}

export async function character(ctx: ViewCtx): Promise<ViewResult> {
  const writable = can("character:write");
  const [pers, schema, locked, album] = await Promise.all([
    api.get<{ text: string }>("/v1/character/personality"),
    can("settings:read") ? api.get<{ fields: Schema }>("/v1/settings/schema").then((s) => s.fields) : Promise.resolve({} as Schema),
    can("settings:read") ? api.get<{ locked: Record<string, string> }>("/v1/settings/locked").then((l) => l.locked) : Promise.resolve({}),
    api.get<Json[]>("/v1/character/album").catch(() => [] as Json[]),
  ]);

  // personality
  const ed = textEditor({
    value: pers.text,
    readOnly: !writable,
    cls: "tall",
    save: async (text) => {
      await api.put("/v1/character/personality", { text });
    },
  });

  // profile
  const doc = await new ConfigDoc("/v1/character/profile", "character").load();
  const fctx: FormCtx = { schema, doc, locked, canWrite: writable };
  const order = ["name", "timezone", "age", "birth_date", "gender", "chronotype", "sociability", "stubbornness", "volatility", "hobbies", "preferred_platforms", "seed"];
  // her week: the occupation stands for her first block until a week is saved
  const summaryHost = h("div.wk-sumhost");
  const occupation = Object.keys(schema).length ? section(fctx, "character.occupation") : null;
  const paintSummary = async () => {
    const w = await api.get<{ blocks: Json[]; custom: boolean; locked: string | null }>("/v1/character/week").catch(() => null);
    if (!w) return fill(summaryHost);
    fill(summaryHost, weekSummary(w, () => ctx.go("character/week")));
    if (occupation) occupation.hidden = w.custom;
  };
  const profile = Object.keys(schema).length
    ? h(
        "div.profile",
        h("div.fields", ...order.filter((k) => schema[`character.${k}`]).map((k) => field(fctx, `character.${k}`))),
        summaryHost,
        occupation,
        section(fctx, "character.travel"),
      )
    : empty(t("ui-error-forbidden"), "lock");

  // day plan; a saved profile changes her schedule
  // another date goes into the hash so a reload keeps it
  const day = await dayPlan(
    (d, today) => {
      if (!location.hash.startsWith("#character") || location.hash.startsWith("#character/week")) return;
      if (!today) history.replaceState(null, "", `#character/day/${d}`);
      else if (location.hash.startsWith("#character/day/")) history.replaceState(null, "", "#character/day");
    },
    ctx.params[0] === "day" ? ctx.params[1] : undefined,
    // a block of her day opens what made it in the week editor
    (b, plan) => {
      if (b.planned) return ctx.go(`activities/day/${plan.date}`);
      ctx.go(b.fixed ? `character/week/${b.fixed.id}` : `character/week/at/${plan.date}/${hhmm(b.start, plan.timezone)}`);
    },
  );

  // the week editor; its own saves need no second reload of the grid
  let weekSaving = false;
  const week = await weekEditor({
    writable,
    onSaved: async () => {
      weekSaving = true;
      await doc.load().finally(() => (weekSaving = false));
      paintSummary();
    },
    onPath: (p) => {
      if (location.hash.startsWith("#character/week")) history.replaceState(null, "", `#character/week${p.length ? `/${p.join("/")}` : ""}`);
    },
  });
  await paintSummary();
  doc.onChange(() => {
    day.reload();
    if (!weekSaving) week.reload();
  });

  // album
  const grid = h("div.album");
  const count = h("span.count", String(album.length));
  const recount = () => (count.textContent = String(grid.querySelectorAll(".al-tile:not(.al-new)").length));
  const tiles = album.map((p) => albumTile(p, writable, recount));
  grid.append(...(writable ? [albumAdd((p) => {
    const tl = albumTile(p, writable, recount);
    grid.children[0].after(tl);
    flash(tl, "restored");
    recount();
  })] : []), ...tiles);
  if (!album.length && !writable) grid.append(empty(t("ui-album-empty"), "image"));

  const panels = h(
    "div.panels.char-grid",
    h("div.panel", { "data-id": "personality" }, card(t("ui-character-personality"), { icon: "edit", cls: "fill" }, ed.el)),
    h("div.panel", { "data-id": "profile" }, card(t("ui-character-profile"), { icon: "character", cls: "fill scroll" }, profile)),
    h("div.panel.wk-panel", { "data-id": "week" }, week.el),
    h(
      "div.panel.stack",
      { "data-id": "day" },
      card(t("ui-character-day"), { icon: "calendar", cls: "scroll day-card" }, day.el),
      card(t("ui-character-album"), { icon: "image", cls: "scroll album-card", actions: [count] }, grid),
    ),
  );
  const first = ctx.params[0] === "day" || ctx.params[0] === "album" ? "day" : (ctx.params[0] ?? "personality");
  const tabs = panelTabs(
    panels,
    [
      { id: "personality", label: t("ui-character-personality"), icon: "edit" },
      { id: "profile", label: t("ui-character-profile"), icon: "character" },
      { id: "week", label: t("ui-character-week"), icon: "loop" },
      { id: "day", label: t("ui-character-day-album"), icon: "calendar" },
    ],
    first,
  );
  // 16:9: her panels or the week editor, picked in the header
  const setMode = (m: "her" | "week") => {
    panels.dataset.mode = m;
    modeSeg.set(m);
    const tab = tabs.querySelector<HTMLElement>(`[data-id="${m === "week" ? "week" : panels.dataset.panel === "week" ? "profile" : panels.dataset.panel}"]`);
    if (tab && tab.getAttribute("aria-selected") !== "true") tab.click();
  };
  const modeSeg = segmented(
    [
      { value: "her" as const, icon: "character", label: t("ui-character-her") },
      { value: "week" as const, icon: "loop", label: t("ui-character-week") },
    ],
    first === "week" ? "week" : "her",
    (m) => {
      setMode(m);
      history.replaceState(null, "", m === "week" ? "#character/week" : "#character");
    },
    { cls: "char-mode" },
  );
  // portrait tabs pick the mode too
  tabs.addEventListener("click", () => {
    const m = panels.dataset.panel === "week" ? "week" : "her";
    if (panels.dataset.mode !== m) {
      panels.dataset.mode = m;
      modeSeg.set(m);
      history.replaceState(null, "", m === "week" ? "#character/week" : `#character/${panels.dataset.panel}`);
    }
  });
  panels.dataset.mode = first === "week" ? "week" : "her";
  if (first === "week") week.show(ctx.params.slice(1));
  const root = h(
    "div.view.character",
    viewHead(t("ui-nav-character"), "character", modeSeg, chip(String(doc.get("character.name") ?? ""), { icon: "heart" })),
    tabs,
    panels,
  );
  return {
    el: root,
    update: (p) => {
      if (p[0] === "week") {
        setMode("week");
        week.show(p.slice(1));
      } else if (!p[0]) {
        setMode("her");
      } else if (p[0] === "day" || p[0] === "album" || p[0] === "profile" || p[0] === "personality") {
        setMode("her");
        tabs.querySelector<HTMLElement>(`[data-id="${p[0] === "album" ? "day" : p[0]}"]`)?.click();
      }
    },
  };
}
