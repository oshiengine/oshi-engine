// Places: where she lives and works, people's homes, made-up places on a
// board, and a box to try what her travel tool would say.

import { api, qs } from "@shared/api";
import { debounce, fill, flash, h, input, wide } from "@shared/dom";
import { fmtNumber, t } from "@shared/i18n";
import { act, badge, btn, card, chip, confirmButton, empty, errorLine, segmented } from "../components/controls";
import { type MapEl, type Pin, board, fmtDistance, tileMap, walkMinutes } from "../components/map";
import { icon } from "../icons";
import { can } from "../session";
import { type ViewCtx, type ViewResult, panelTabs, viewHead } from "../view";

type Kind = "real" | "fictional";
type Role = "home" | "work" | null;

interface Place {
  id: string;
  name: string;
  kind: Kind;
  role?: Role;
  /** Whose home it is: a contact id. */
  contact?: string | null;
  address?: string;
  lat?: number;
  lon?: number;
  x?: number;
  y?: number;
  learned?: boolean;
  scenes?: string[];
}

interface Scene {
  id: string;
  name: string;
  place?: string | null;
  [k: string]: unknown;
}

interface Usage {
  enabled: boolean;
  router_url: string | null;
  requests_today: number;
  max_requests_per_day: number;
  map_tiles_url: string | null;
  attribution: { name: string; url: string }[];
}

const MODE_ICON: Record<string, string> = { walk: "walk", bike: "bike", motorbike: "motorbike", car: "car", transit: "transit", taxi: "taxi" };
const NEW = "__new";

function scenePayload(s: Scene, place: string | null) {
  const b: Record<string, unknown> = { ...s, place };
  delete b.background_url;
  delete b.background_night_url;
  return b;
}

export async function places(ctx: ViewCtx): Promise<ViewResult> {
  const writable = can("character:write");
  const [list0, scenes0, people, usage0] = await Promise.all([
    api.get<Place[]>("/v1/places"),
    api.get<Scene[]>("/v1/scenes").catch(() => [] as Scene[]),
    can("users:read") ? api.get<any[]>("/v1/contacts").catch(() => []) : Promise.resolve([]),
    api.get<Usage>("/v1/travel"),
  ]);
  let list = list0;
  let scenes = scenes0;
  let usage = usage0;
  const userName = new Map<string, string>(people.map((k: any) => [k.id, k.name]));
  let sel: string | null = ctx.params[0] ?? list[0]?.id ?? null;
  let draft: Place | null = null;
  let world: Kind = list.find((p) => p.id === sel)?.kind ?? (list.some((p) => p.kind === "real") || !list.length ? "real" : "fictional");

  // ---- usage chip -----------------------------------------------------------
  const usageChip = h("span.usage-chip");
  const paintUsage = () =>
    fill(
      usageChip,
      usage.router_url
        ? chip(t("ui-places-lookups", { n: usage.requests_today, max: usage.max_requests_per_day }), { icon: "route", title: usage.router_url })
        : chip(t("ui-places-lookups-off"), { icon: "offline", title: t("ui-places-lookups-off-hint") }),
    );
  paintUsage();

  // ---- list -----------------------------------------------------------------
  const listEl = h("div.pl-list");
  const roleBadge = (p: Place) =>
    p.role === "home" && p.contact
      ? badge(t("ui-places-their-home", { name: userName.get(p.contact) ?? "?" }), "info", "user")
      : p.role === "home"
        ? badge(t("ui-places-role-home"), "accent", "heart")
        : p.role === "work"
          ? badge(t("ui-places-role-work"), "accent", "work")
          : p.learned
            ? badge(t("ui-places-learned"), "muted", "spark", t("ui-places-learned-hint"))
            : null;
  const paintList = () => {
    const groups: [string, Place[]][] = [
      [t("ui-places-group-hers"), list.filter((p) => p.role && !p.contact)],
      [t("ui-places-group-people"), list.filter((p) => p.contact)],
      [t("ui-places-group-other"), list.filter((p) => !p.role && !p.contact && !p.learned)],
      [t("ui-places-group-learned"), list.filter((p) => p.learned && !p.role && !p.contact)],
    ];
    fill(
      listEl,
      list.length
        ? groups
            .filter(([, g]) => g.length)
            .map(([title, g]) =>
              h(
                "div.pl-group",
                h("h3", title),
                ...g.map((p) => {
                  const row = h(
                    "button.pl-row",
                    { type: "button", "aria-pressed": String(p.id === sel), "data-kind": p.kind },
                    h("span.pl-k", { title: t(`ui-places-kind-${p.kind}`) }, icon(p.kind === "real" ? "globe" : "board")),
                    h(
                      "span.pl-main",
                      h("b", p.name),
                      h("span.muted", p.kind === "real" ? p.address || `${fmtNumber(p.lat ?? 0, 4)}, ${fmtNumber(p.lon ?? 0, 4)}` : `${fmtDistance(Math.hypot(p.x ?? 0, p.y ?? 0))} ${t("ui-places-from-centre")}`),
                    ),
                    roleBadge(p),
                    p.scenes?.length ? chip(String(p.scenes.length), { icon: "novel", title: t("ui-places-scenes-here") }) : null,
                  );
                  row.addEventListener("click", () => select(p.id));
                  return row;
                }),
              ),
            )
        : empty(t("ui-places-none"), "pin"),
    );
  };

  // ---- map and board --------------------------------------------------------
  const pinOf = (p: Place): Pin | null => {
    const a = p.kind === "real" ? p.lat : p.x;
    const b = p.kind === "real" ? p.lon : p.y;
    if (a === undefined || b === undefined || a === null || b === null) return null;
    return { id: p.id, label: p.name, a, b, cls: [p.role && !p.contact ? "role" : "", p.id === NEW ? "draft" : "", p.learned ? "learned" : ""].filter(Boolean).join(".") || undefined };
  };
  const pinsFor = (k: Kind) => {
    const all = list.filter((p) => p.kind === k && p.id !== draft?.id);
    if (draft && draft.kind === k) all.push(draft);
    return all.map(pinOf).filter((p): p is Pin => !!p);
  };
  const tiles = usage.map_tiles_url;
  const realMap: MapEl | null = tiles
    ? tileMap(tiles, {
        onSelect: (id) => select(id),
        onPick: (lat, lon) => {
          if (!draft || draft.kind !== "real" || !writable) return;
          draft.lat = Number(lat.toFixed(6));
          draft.lon = Number(lon.toFixed(6));
          paintMap();
          paintEditor();
        },
      })
    : null;
  const boardMap = board({
    onSelect: (id) => select(id),
    onPick: (x, y) => {
      if (!draft || draft.kind !== "fictional" || !writable) return;
      draft.x = x;
      draft.y = y;
      paintMap();
      paintEditor();
    },
    onMove: async (id, x, y) => {
      if (!writable) return;
      // Dragging a place picks it and saves where it went.
      if (draft?.id !== id) select(id, false);
      if (!draft) return;
      draft.x = x;
      draft.y = y;
      if (id === NEW) return paintEditor();
      await save(false).catch((e) => editor.append(errorLine(e)));
      paintEditor();
    },
    lines: (from, to) => {
      const d = Math.hypot(to.a - from.a, to.b - from.b);
      return t("ui-places-walk-line", { d: fmtDistance(d), m: walkMinutes(d) });
    },
  });
  const noMap = h("div.map.none", empty(t("ui-places-no-map"), "map"));
  const canvas = h("div.pl-canvas");
  const worldSeg = segmented<Kind>(
    [
      { value: "real", icon: "globe", label: t("ui-places-kind-real") },
      { value: "fictional", icon: "board", label: t("ui-places-kind-fictional") },
    ],
    world,
    (v) => {
      world = v;
      paintMap(true);
    },
  );
  const hint = h("div.pl-hint");
  const paintMap = (refit = false) => {
    const m = world === "real" ? realMap : boardMap;
    fill(canvas, m ? m.el : noMap);
    worldSeg.set(world);
    if (!m) return;
    const selId = draft?.id ?? sel;
    m.setPins(pinsFor(world), selId);
    if (refit) requestAnimationFrame(() => {
      const p = draft ?? list.find((x) => x.id === sel);
      const pin = p && p.kind === world ? pinOf(p) : null;
      if (pin && world === "real") m.center(pin.a, pin.b, 15);
      else m.fit();
    });
    const writableDraft = writable && draft && draft.kind === world;
    hint.textContent = writableDraft ? t(world === "real" ? "ui-places-hint-map" : "ui-places-hint-board") : t("ui-places-hint-select");
  };

  // ---- editor ---------------------------------------------------------------
  const editor = h("div.pl-edit");
  const peopleSelect = (cur: string | null | undefined, onChange: (v: string | null) => void) => {
    const s = h(
      "select",
      h("option", { value: "" }, t("ui-places-hers")),
      ...people.map((k: any) => h("option", { value: k.id, selected: k.id === cur }, k.name)),
    ) as HTMLSelectElement;
    s.addEventListener("change", () => onChange(s.value || null));
    return h("span.sel", icon("user"), s);
  };
  const addressSearch = () => {
    const q = input({ type: "search", placeholder: t("ui-places-search"), value: draft?.address ?? "" });
    const found = h("div.pl-found");
    const run = async () => {
      if (!q.value.trim() || !usage.router_url) return;
      found.dataset.state = "busy";
      try {
        const res = await api.get<any[]>(`/v1/travel/geocode${qs({ q: q.value.trim() })}`);
        usage.requests_today += 1;
        paintUsage();
        fill(
          found,
          res.length
            ? res.slice(0, 6).map((m) => {
                const b = h("button.pl-hit", { type: "button" }, icon(m.kind === "STOP" ? "transit" : "pin"), h("span", m.address));
                b.addEventListener("click", () => {
                  if (!draft) return;
                  draft.lat = m.lat;
                  draft.lon = m.lon;
                  draft.address = m.address;
                  if (!draft.name.trim()) draft.name = m.name;
                  fill(found);
                  paintEditor();
                  paintMap(true);
                });
                return b;
              })
            : empty(t("ui-places-nothing-found"), "search"),
        );
      } catch (e) {
        fill(found, errorLine(e));
      } finally {
        delete found.dataset.state;
      }
    };
    q.addEventListener("keydown", (e) => e.key === "Enter" && run());
    q.addEventListener("input", () => {
      if (draft) draft.address = q.value;
    });
    const go = btn(null, "search", run, { kind: "primary", title: t("ui-places-search-go") });
    go.disabled = !usage.router_url;
    return h("div.pl-search", h("div.row", h("span.lead.grow", icon("pin"), q), go), found);
  };
  const scenesHere = (p: Place) => {
    const here = scenes.filter((s) => s.place === p.id);
    const others = scenes.filter((s) => s.place !== p.id);
    const add = h("select", h("option", { value: "" }, t("ui-places-add-scene")), ...others.map((s) => h("option", { value: s.id }, s.name + (s.place ? ` (${list.find((x) => x.id === s.place)?.name ?? s.place})` : "")))) as HTMLSelectElement;
    const setPlace = async (s: Scene, place: string | null) => {
      const back = await api.put<Scene>(`/v1/scenes/${s.id}`, scenePayload(s, place));
      scenes = scenes.map((x) => (x.id === s.id ? { ...x, ...back } : x));
      list = list.map((x) => ({ ...x, scenes: scenes.filter((sc) => sc.place === x.id).map((sc) => sc.id) }));
      paintList();
      paintEditor();
    };
    add.addEventListener("change", () => {
      const s = scenes.find((x) => x.id === add.value);
      if (s) setPlace(s, p.id).catch((e) => editor.append(errorLine(e)));
    });
    return h(
      "div.pl-scenes",
      h("span.muted", icon("novel"), t("ui-places-scenes-here")),
      ...here.map((s) => chip(s.name, { icon: "novel", onRemove: writable ? () => setPlace(s, null).catch((e) => editor.append(errorLine(e))) : undefined })),
      writable && others.length && p.id !== NEW ? h("span.sel", icon("plus"), add) : null,
      !here.length && !writable ? h("span.muted", "–") : null,
    );
  };
  const save = async (repaint = true) => {
    if (!draft) return;
    const body = { ...draft, id: draft.id === NEW ? undefined : draft.id, role: draft.role ?? null, contact: draft.role === "home" ? (draft.contact ?? null) : null };
    delete (body as any).user;
    delete (body as any).scenes;
    const back = draft.id === NEW ? await api.post<Place>("/v1/places", body) : await api.put<Place>(`/v1/places/${draft.id}`, body);
    list = await api.get<Place[]>("/v1/places");
    sel = back.id;
    draft = { ...back };
    history.replaceState(null, "", `#places/${back.id}`);
    paintList();
    paintNames();
    if (repaint) {
      paintEditor();
      paintMap();
    }
    const row = listEl.querySelector<HTMLElement>('.pl-row[aria-pressed="true"]');
    if (row) flash(row, "restored");
  };
  const paintEditor = () => {
    const p = draft;
    if (!p) return fill(editor, empty(t("ui-places-pick"), "pin"));
    const name = input({ type: "text", value: p.name, placeholder: t("ui-places-name"), readonly: !writable });
    name.addEventListener("input", () => (p.name = name.value));
    const role = segmented<string>(
      [
        { value: "", label: t("ui-places-role-none") },
        { value: "home", icon: "heart", label: t("ui-places-role-home") },
        { value: "work", icon: "work", label: t("ui-places-role-work") },
      ],
      p.role ?? "",
      (v) => {
        p.role = (v || null) as Role;
        if (p.role !== "home") p.contact = null;
        paintEditor();
      },
      { disabled: !writable },
    );
    const where =
      p.kind === "real"
        ? h(
            "div.pl-where",
            writable ? addressSearch() : h("span", icon("pin"), p.address ?? ""),
            p.lat !== undefined && p.lat !== null ? h("span.muted.pl-coords", `${fmtNumber(p.lat, 5)}, ${fmtNumber(p.lon ?? 0, 5)}`, " ", h("a", { href: `https://www.openstreetmap.org/?mlat=${p.lat}&mlon=${p.lon}#map=17/${p.lat}/${p.lon}`, target: "_blank", rel: "noopener" }, icon("external"))) : h("span.muted", t("ui-places-hint-map")),
          )
        : h("div.pl-where", p.x !== undefined && p.x !== null ? h("span.muted", `x ${Math.round(p.x)} m · y ${Math.round(p.y ?? 0)} m`) : h("span.muted", t("ui-places-hint-board")));
    const saveBtn = btn(p.id === NEW ? t("ui-places-add") : t("ui-save"), "check", () => act(saveBtn, () => save(), editor), { kind: "primary" });
    const cancel = p.id === NEW ? btn(t("ui-cancel"), "undo", () => select(list[0]?.id ?? null), { kind: "quiet" }) : null;
    const del =
      p.id !== NEW && writable
        ? confirmButton(t("ui-delete"), "trash", async () => {
            await api.del(`/v1/places/${p.id}`);
            list = list.filter((x) => x.id !== p.id);
            scenes = scenes.map((s) => (s.place === p.id ? { ...s, place: null } : s));
            select(list[0]?.id ?? null);
          }, { kind: "danger" })
        : null;
    fill(
      editor,
      h("div.pl-name", h("span.pl-k", icon(p.kind === "real" ? "globe" : "board")), h("span.lead.grow", icon("edit"), name)),
      where,
      h("div.pl-role", role, p.role === "home" && people.length ? peopleSelect(p.contact, (v) => (p.contact = v)) : null),
      p.id !== NEW ? scenesHere(p) : null,
      writable ? h("div.row-end", del, cancel, saveBtn) : null,
    );
  };

  const select = (id: string | null, refit = true) => {
    sel = id;
    const p = list.find((x) => x.id === id);
    draft = p ? { ...p } : null;
    if (p) world = p.kind;
    if (id) history.replaceState(null, "", `#places/${id}`);
    paintList();
    paintEditor();
    paintMap(refit);
  };
  const startNew = (kind: Kind) => {
    sel = null;
    world = kind;
    draft = { id: NEW, name: "", kind, role: list.some((p) => p.role === "home" && !p.contact) ? null : "home" };
    if (kind === "fictional") {
      draft.x = 0;
      draft.y = 0;
    }
    paintList();
    paintEditor();
    paintMap();
    editor.querySelector<HTMLInputElement>("input")?.focus();
    if (!wide()) tabs.querySelector<HTMLElement>('[data-id="where"]')?.click();
  };

  // ---- try a route ----------------------------------------------------------
  const fromSel = h("select", h("option", { value: "" }, t("ui-places-from-now"))) as HTMLSelectElement;
  const toIn = input({ type: "text", placeholder: t("ui-places-to"), list: "pl-names" });
  const names = h("datalist", { id: "pl-names" });
  const paintNames = () => {
    fill(fromSel, h("option", { value: "" }, t("ui-places-from-now")), ...list.map((p) => h("option", { value: p.id }, p.name)));
    fill(names, ...list.map((p) => h("option", { value: p.name })));
  };
  let who: "her" | "on_foot" = "her";
  const whoSeg = segmented<"her" | "on_foot">(
    [
      { value: "her", icon: "heart", label: t("ui-places-as-her") },
      { value: "on_foot", icon: "walk", label: t("ui-places-on-foot") },
    ],
    who,
    (v) => {
      who = v;
      if (toIn.value.trim()) run();
    },
  );
  const out = h("div.pl-route");
  const run = async () => {
    if (!toIn.value.trim()) return flash(toIn, "shake");
    out.dataset.state = "busy";
    try {
      const j = await api.post<any>("/v1/travel/route", { from: fromSel.value || null, to: toIn.value.trim(), means: who });
      usage = await api.get<Usage>("/v1/travel");
      paintUsage();
      const max = Math.max(...j.options.map((o: any) => o.minutes), 1);
      const opt = (o: any) =>
        h(
          `div.pl-opt${o.mode === j.pick ? ".picked" : ""}`,
          { style: { "--w": `${Math.max(4, (Math.log1p(o.minutes) / Math.log1p(max)) * 100)}%` } },
          h("span.pl-mode", { title: t(`ui-travel-mode-${o.mode}`) }, icon(MODE_ICON[o.mode] ?? "route")),
          h(
            "div.pl-opt-main",
            h("div.pl-opt-top", h("b", t(`ui-travel-mode-${o.mode}`)), h("span.pl-min", minutes(o.minutes)), o.mode === j.pick ? badge(t("ui-places-she-picks"), "accent", "heart") : null),
            h("div.pl-bar"),
            o.transit
              ? h("div.muted.pl-line", icon("transit"), [o.transit.line, o.transit.main_line].filter(Boolean).join(" → "), o.transit.from_stop ? ` · ${o.transit.from_stop}` : "", ` · ${t("ui-places-changes", { n: o.transit.changes })}`)
              : null,
          ),
        );
      const src = j.source === "router" ? badge(t("ui-places-src-router"), "ok", "route") : j.source === "board" ? badge(t("ui-places-src-board"), "info", "board") : badge(t("ui-places-src-estimate"), "warn", "alert", t("ui-places-src-estimate-hint"));
      fill(
        out,
        h("div.pl-route-h", h("span", icon("pin"), j.from.name), icon("right"), h("span", icon("pin"), j.to.name), h("span.muted", fmtDistance(j.straight_m)), src),
        j.options.length ? j.options.map(opt) : empty(t("ui-places-no-way"), "alert"),
        h("details.pl-text", h("summary", icon("message"), t("ui-places-she-reads")), h("pre", j.text)),
        j.source === "router" ? attribution() : null,
      );
    } catch (e) {
      fill(out, errorLine(e));
    } finally {
      delete out.dataset.state;
    }
  };
  toIn.addEventListener("keydown", (e) => e.key === "Enter" && run());
  fromSel.addEventListener("change", debounce(() => toIn.value.trim() && run(), 50));
  const minutes = (m: number) => (m < 60 ? t("ui-travel-min", { n: m }) : m < 1440 ? t("ui-travel-h-min", { h: Math.floor(m / 60), m: m % 60 }) : t("ui-travel-days", { d: Math.floor(m / 1440), h: Math.floor((m % 1440) / 60) }));
  const attribution = () =>
    h(
      "div.pl-attr.muted",
      ...usage.attribution.flatMap((a, i) => [i ? " · " : "", h("a", { href: a.url, target: "_blank", rel: "noopener" }, a.name)]),
    );
  const goBtn = btn(null, "right", () => act(goBtn, run, out), { kind: "primary", title: t("ui-places-try") });

  // ---- layout ---------------------------------------------------------------
  const addReal = writable ? btn(t("ui-places-kind-real"), "plus", () => startNew("real"), { kind: "primary", title: t("ui-places-new-real"), attrs: { class: "pl-add" } }) : null;
  const addBoard = writable ? btn(t("ui-places-kind-fictional"), "plus", () => startNew("fictional"), { kind: "ghost", title: t("ui-places-new-fictional"), attrs: { class: "pl-add" } }) : null;
  const panels = h(
    "div.panels.pl-grid",
    h("div.panel", { "data-id": "list" }, card(t("ui-places-list"), { icon: "pin", cls: "fill scroll", actions: [addReal, addBoard] }, listEl)),
    h("div.panel", { "data-id": "where" }, card(t("ui-places-where"), { icon: "map", cls: "fill pl-where-card", actions: [worldSeg] }, canvas, hint, editor)),
    h(
      "div.panel",
      { "data-id": "route" },
      card(
        t("ui-places-try"),
        { icon: "route", cls: "fill scroll" },
        h("div.pl-ask", h("span.sel", icon("pin"), fromSel), h("div.row", h("span.lead.grow", icon("right"), toIn), goBtn), whoSeg, names),
        out,
        h("p.muted.pl-note", t("ui-places-try-note")),
      ),
    ),
  );
  const tabs = panelTabs(
    panels,
    [
      { id: "list", label: t("ui-places-list"), icon: "pin" },
      { id: "where", label: t("ui-places-where"), icon: "map" },
      { id: "route", label: t("ui-places-try"), icon: "route" },
    ],
    ctx.params[0] ? "where" : "list",
  );
  paintNames();
  select(sel);
  const reload = async () => {
    [list, scenes] = await Promise.all([api.get<Place[]>("/v1/places"), api.get<Scene[]>("/v1/scenes").catch(() => scenes)]);
    paintList();
    paintNames();
    if (draft?.id !== NEW) select(sel && list.some((p) => p.id === sel) ? sel : (list[0]?.id ?? null));
  };
  return {
    el: h("div.view.places", viewHead(t("ui-nav-places"), "pin", usageChip), tabs, panels),
    update: (params) => {
      if (params[0] && params[0] !== sel && list.some((p) => p.id === params[0])) select(params[0]);
      else if (!params[0]) reload();
    },
  };
}
