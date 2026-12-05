// Contacts: everyone she knows. Users and the people of her life share one
// list; a card shows who they are to her, how she feels about them, her
// notes, where they live, the apps she can reach them on, what they did
// together and the memories tied to them.

import { api, qs } from "@shared/api";
import { debounce, fill, flash, h, input } from "@shared/dom";
import { fmtDateTime, fmtNumber, t } from "@shared/i18n";
import { act, avatar, badge, btn, card, chip, empty, errorLine, formToggle, segmented } from "../components/controls";
import { textEditor } from "../components/editor";
import { meterRow } from "../components/meters";
import { platformIcon } from "../components/people";
import { ago } from "../components/time";
import { undoable } from "../components/undo";
import { icon } from "../icons";
import { can } from "../session";
import { type ViewCtx, type ViewResult, viewHead } from "../view";

type Json = any;
type Filter = "all" | "users" | "people";

const BOND = [
  ["affection", "ui-rel-affection", "emo-affection"],
  ["trust", "ui-rel-trust", "emo-trust"],
  ["familiarity", "ui-rel-familiarity", "fam"],
  ["irritation", "ui-rel-irritation", "emo-anger"],
] as const;

/** "user · admin", "her friend", "told by Ana". */
function kindBadge(k: Json): HTMLElement {
  if (k.user_id) return badge(t(`ui-role-${k.role ?? "member"}`), k.role === "owner" ? "accent" : "info", "user");
  if (k.learned_from) return badge(t("ui-contacts-told-by", { name: k.learned_from_name ?? "?" }), "muted", "message", t("ui-contacts-told-hint"));
  if (k.learned_from_contact) return badge(t("ui-contacts-told-by", { name: k.learned_from_name ?? "?" }), "muted", "message", t("ui-contacts-told-kept-hint"));
  return badge(t("ui-contacts-hers"), "accent", "heart", t("ui-contacts-hers-hint"));
}

/** One save-on-change text field with a tick when saved. */
function field(label: string, ic: string, value: string, opts: { placeholder?: string; disabled?: boolean; max?: number }, save: (v: string) => Promise<string>): HTMLElement {
  const box = input({ type: "text", value, placeholder: opts.placeholder ?? "", readonly: opts.disabled, maxlength: opts.max ? String(opts.max) : undefined });
  const state = h("span.fstatus", icon("check"));
  const row = h("label.ct-field", h("span.ct-lab", icon(ic), label), box, state);
  let cur = value;
  box.addEventListener("change", async () => {
    row.querySelector(".err")?.remove();
    row.dataset.state = "busy";
    try {
      cur = await save(box.value.trim());
      box.value = cur;
      row.dataset.state = "saved";
      flash(state, "pop");
    } catch (e) {
      box.value = cur;
      row.dataset.state = "error";
      flash(box, "shake");
      row.append(errorLine(e));
    }
  });
  return row;
}

async function detail(k: Json, places: Json[], profileMax: number | undefined, onChanged: (k: Json) => void, onDeleted: () => void): Promise<HTMLElement> {
  const id = k.id;
  const writable = can("users:write");
  const memWrite = can("memory:write");
  const patch = async (body: Json) => {
    const back = await api.patch<Json>(`/v1/contacts/${id}`, body);
    Object.assign(k, back);
    onChanged(k);
    return back;
  };

  // header: name, who they are to her, what kind of contact
  const name = input({ type: "text", value: k.name, class: "name-in", readonly: !writable });
  name.addEventListener("change", async () => {
    const v = name.value.trim();
    if (!v) {
      name.value = k.name;
      return flash(name, "shake");
    }
    try {
      await patch({ name: v });
      flash(name, "pop");
    } catch (e) {
      name.value = k.name;
      head.append(errorLine(e));
    }
  });
  const relation = field(t("ui-contacts-relation"), "heart", k.relation, { placeholder: t("ui-contacts-relation-hint"), disabled: !writable, max: 60 }, async (v) => (await patch({ relation: v })).relation);
  const del =
    writable && !k.user_id
      ? btn(null, "trash", () => {
          undoable(head, {
            label: t("ui-contacts-deleted", { name: k.name }),
            commit: (o) => api.del(`/v1/contacts/${id}`, o),
            onCommitted: onDeleted,
          });
        }, { kind: "quiet", title: t("ui-delete") })
      : null;
  const toUser = k.user_id ? h("a.btn.quiet", { href: `#users/${k.user_id}`, title: t("ui-contacts-open-user") }, icon("keys"), h("span", t("ui-contacts-open-user"))) : null;
  const head = h("div.ud-head", avatar(k.name, id), h("div.ud-name", name, h("div.ud-sub", kindBadge(k), relation)), h("span.grow"), toUser, del);

  // about them
  const aliases = h("div.chips.ct-aliases");
  const paintAliases = () => {
    const list: string[] = k.aliases ?? [];
    const add = writable ? input({ type: "text", placeholder: t("ui-contacts-alias-add"), class: "ct-alias-in", maxlength: "40" }) : null;
    add?.addEventListener("keydown", async (e) => {
      if (e.key !== "Enter") return;
      e.preventDefault();
      const v = add.value.trim();
      if (!v) return;
      try {
        await patch({ aliases: [...list, v] });
        paintAliases();
        (aliases.querySelector(".ct-alias-in") as HTMLInputElement | null)?.focus();
      } catch (err) {
        flash(add, "shake");
        aliases.append(errorLine(err));
      }
    });
    fill(
      aliases,
      ...list.map((a) =>
        chip(a, {
          onRemove: writable
            ? async () => {
                await patch({ aliases: list.filter((x) => x !== a) }).catch(() => undefined);
                paintAliases();
              }
            : undefined,
        }),
      ),
      add,
    );
  };
  paintAliases();

  // where they live: a place she knows, or words
  const homeSel = h(
    "select",
    { disabled: !writable },
    h("option", { value: "" }, t("ui-contacts-home-none")),
    ...places
      .filter((p) => !p.role || p.contact === id)
      .map((p) => h("option", { value: p.id, selected: k.home?.id === p.id }, p.name)),
  ) as HTMLSelectElement;
  const homeState = h("span.fstatus", icon("check"));
  const homeRow = h("label.ct-field", h("span.ct-lab", icon("pin"), t("ui-contacts-home")), h("span.sel", homeSel), homeState);
  const homeText = field(t("ui-contacts-home-text"), "globe", k.home_text, { placeholder: t("ui-contacts-home-text-hint"), disabled: !writable, max: 120 }, async (v) => (await patch({ home_text: v })).home_text);
  homeText.hidden = Boolean(k.home);
  homeSel.addEventListener("change", async () => {
    homeRow.querySelector(".err")?.remove();
    try {
      await patch({ home_place: homeSel.value || null });
      homeText.hidden = Boolean(homeSel.value);
      flash(homeState, "pop");
    } catch (e) {
      homeSel.value = k.home?.id ?? "";
      homeRow.append(errorLine(e));
    }
  });
  const placeLink = h("a.ct-maplink", { href: "#places", title: t("ui-nav-places") }, icon("map"));

  const about = card(
    t("ui-contacts-about"),
    { icon: "info" },
    h("div.ct-field", h("span.ct-lab", icon("user"), t("ui-contacts-aliases")), aliases),
    field(t("ui-contacts-how-met"), "spark", k.how_met, { placeholder: t("ui-contacts-how-met-hint"), disabled: !writable, max: 200 }, async (v) => (await patch({ how_met: v })).how_met),
    field(t("ui-contacts-birthday"), "calendar", k.birthday ?? "", { placeholder: "MM-DD", disabled: !writable, max: 10 }, async (v) => (await patch({ birthday: v || null })).birthday ?? ""),
    h("div.ct-home", homeRow, placeLink),
    homeText,
  );

  // apps: from linked accounts and logins, or a plain line that there are none
  const apps = card(
    t("ui-contacts-apps"),
    { icon: "send" },
    k.apps.length
      ? h("div.chips", ...k.apps.map((a: Json) => chip(a.account ? `${a.platform} · ${a.account}` : a.platform, { icon: platformIcon(a.platform) })))
      : h("div.ct-noapp", icon("lock"), h("span", t(k.user_id ? "ui-contacts-no-apps-user" : "ui-contacts-no-apps"))),
    h(
      "div.ct-seen",
      h("span", icon("message"), t("ui-contacts-last-talked"), " ", k.last_talked ? ago(k.last_talked.at) : h("span.muted", "—"), k.last_talked ? h("span.muted", ` · ${k.last_talked.how}`) : null),
      h("span", icon("eye"), t("ui-contacts-last-seen"), " ", k.last_seen ? ago(k.last_seen.at) : h("span.muted", "—"), k.last_seen ? h("span.muted", ` · ${k.last_seen.how === "novel" ? t("ui-contacts-in-person") : k.last_seen.how}`) : null),
    ),
  );

  // plans together, what they did lately, a user's own calendar
  const actRow = (a: Json) => h(`a.ct-act.s-${a.status}`, { href: `#activities/${a.id}` }, icon("flag"), h("span.grow", a.title), h("span.muted", fmtDateTime(a.start)));
  const together = card(
    t("ui-contacts-together"),
    { icon: "flag" },
    k.upcoming.length || k.recent.length || k.events.length
      ? h(
          "div.ct-acts",
          ...k.upcoming.map(actRow),
          k.recent.length ? h("div.sub-h", icon("clock"), t("ui-contacts-recent")) : null,
          ...k.recent.map(actRow),
          k.events.length ? h("div.sub-h", icon("calendar"), t("ui-contacts-their-calendar")) : null,
          ...k.events.map((e: Json) => h("div.ct-act", icon("calendar"), h("span.grow", e.title), h("span.muted", fmtDateTime(e.start)))),
        )
      : empty(t("ui-contacts-together-none"), "flag"),
  );

  // how she feels: bars that move by themselves for users, set by hand for
  // the people of her life
  const bond = k.bond;
  const relRows = BOND.map(([key, label, cls]) => {
    if (k.user_id || !writable) return meterRow(t(label), bond[key], cls);
    const out = h("output", fmtNumber(bond[key]));
    const r = input({ type: "range", min: "0", max: "1", step: "0.05", value: String(bond[key]) });
    const row = h(`label.ct-bond.${cls}`, { style: { "--v": String(bond[key]) } }, h("span", t(label)), r, out);
    r.addEventListener("input", () => {
      out.textContent = fmtNumber(Number(r.value));
      row.style.setProperty("--v", r.value);
    });
    r.addEventListener("change", async () => {
      try {
        await patch({ bond: { [key]: Number(r.value) } });
        flash(out, "pop");
      } catch (e) {
        r.value = String(k.bond[key]);
        row.append(errorLine(e));
      }
    });
    return row;
  });
  const rel = card(
    t("ui-users-relationship"),
    { icon: "heart" },
    h("div.rel", ...relRows, h("div.sub-h", icon("star"), h("span.grow"), h("span.muted", t("ui-rel-preference")), h("b", fmtNumber(k.preference)))),
    k.user_id ? h("p.muted.ct-hint", t("ui-contacts-bond-user")) : null,
  );

  // her notes
  const notes =
    k.notes === null
      ? empty(t("ui-error-forbidden"), "lock")
      : textEditor({
          value: k.notes,
          max: profileMax,
          readOnly: !memWrite || !writable,
          placeholder: t("ui-users-notes-empty"),
          save: async (text) => (await api.put<{ text: string }>(`/v1/contacts/${id}/notes`, { text })).text,
        }).el;

  // memories about them or tied to them
  const memList = h("div.mem-list.ct-mems");
  const memCard = card(t("ui-contacts-memories"), { icon: "memory", cls: "ct-mem-card" }, memList);
  if (can("memory:read")) {
    api
      .get<Json[]>(`/v1/contacts/${id}/memories?${qs({ limit: 50 })}`)
      .then((list) => {
        fill(
          memList,
          list.length
            ? list.map((m) => {
                const row: HTMLElement = h(
                  `div.mem-row.k-${m.kind}`,
                  h("div.mem-main", h("div.mem-text", m.content), h("div.mem-meta", h("span", icon("clock"), fmtDateTime(m.created_at)), m.linked ? h("span", icon("link"), t("ui-contacts-mem-linked")) : null)),
                  memWrite && m.linked
                    ? btn(null, "unlink", async (e) => {
                        await act(e.currentTarget as HTMLElement, async () => {
                          await api.del(`/v1/contacts/${id}/memories/${m.id}`);
                          row.remove();
                        });
                      }, { kind: "quiet", title: t("ui-contacts-mem-unlink") })
                    : null,
                  memWrite ? btn(null, "trash", () => undoable(row, { label: m.content, commit: (o) => api.del(`/v1/memory/${m.id}`, o) }), { kind: "quiet", title: t("ui-delete") }) : null,
                );
                return row;
              })
            : empty(t("ui-contacts-memories-none"), "memory"),
        );
      })
      .catch((e) => fill(memList, errorLine(e)));
  } else {
    fill(memList, empty(t("ui-error-forbidden"), "lock"));
  }

  return h(
    "div.ud",
    head,
    h("div.ud-cols", h("div.ud-col", about, apps, together), h("div.ud-col", rel, card(t("ui-users-notes"), { icon: "edit", cls: "grow-card" }, notes), memCard)),
  );
}

export async function contacts(ctx: ViewCtx): Promise<ViewResult> {
  let list = await api.get<Json[]>("/v1/contacts");
  const [places, profileMax] = await Promise.all([
    can("character:read") ? api.get<Json[]>("/v1/places").catch(() => []) : Promise.resolve([]),
    can("settings:read") ? api.get<Json>("/v1/settings").then((s) => s.memory?.profile_max_chars as number).catch(() => undefined) : Promise.resolve(undefined),
  ]);
  const listEl = h("div.ulist");
  const detailEl = h("div.udetail");
  const root = h("div.view.users.contacts");
  let selected: string | null = ctx.params[0] ?? null;
  let filter: Filter = "all";
  const q = input({ type: "search", placeholder: t("ui-contacts-search") });
  const count = h("span.count", String(list.length));

  const matches = (k: Json) => {
    if (filter === "users" && !k.user_id) return false;
    if (filter === "people" && k.user_id) return false;
    const s = q.value.trim().toLowerCase();
    if (!s) return true;
    return [k.name, ...(k.aliases ?? []), k.relation].some((x: string) => x?.toLowerCase().includes(s));
  };

  const paintList = () => {
    const shown = list.filter(matches);
    const item = (k: Json) =>
      h(
        `a.urow${k.id === selected ? ".sel" : ""}`,
        { href: `#contacts/${k.id}`, "data-id": k.id },
        h("span.av-wrap", avatar(k.name, k.id)),
        h(
          "span.urow-main",
          h("b", k.name),
          h("span.urow-sub", k.relation ? h("span.ct-rel", k.relation) : null, ...k.apps.map((a: Json) => h("span.pf", { title: a.platform }, icon(platformIcon(a.platform)))), k.user_id ? null : icon("heart")),
        ),
      );
    const users = shown.filter((k) => k.user_id);
    const people = shown.filter((k) => !k.user_id);
    fill(
      listEl,
      shown.length
        ? [
            users.length ? h("div.ugroup", h("div.sub-h", icon("users"), t("ui-contacts-group-users"), h("span.count", String(users.length))), ...users.map(item)) : null,
            people.length ? h("div.ugroup", h("div.sub-h", icon("heart"), t("ui-contacts-group-people"), h("span.count", String(people.length))), ...people.map(item)) : null,
          ]
        : empty(t("ui-contacts-none"), "search"),
    );
    count.textContent = String(list.length);
  };
  q.addEventListener("input", debounce(paintList, 120));
  const seg = segmented<Filter>(
    [
      { value: "all", label: t("ui-contacts-all") },
      { value: "users", label: t("ui-contacts-users") },
      { value: "people", label: t("ui-contacts-people") },
    ],
    "all",
    (v) => {
      filter = v;
      paintList();
    },
  );

  const showDetail = async (id: string | null) => {
    selected = id;
    root.dataset.detail = String(Boolean(id));
    paintList();
    if (!id) {
      fill(detailEl, empty(t("ui-users-pick"), "users"));
      return;
    }
    detailEl.dataset.state = "busy";
    try {
      const k = await api.get<Json>(`/v1/contacts/${id}`);
      const i = list.findIndex((x) => x.id === id);
      if (i >= 0) list[i] = k;
      const el = await detail(k, places, profileMax, (nk) => {
        const j = list.findIndex((x) => x.id === nk.id);
        if (j >= 0) list[j] = nk;
        paintList();
      }, () => {
        list = list.filter((x) => x.id !== id);
        ctx.go("contacts");
      });
      fill(detailEl, h("div.ud-back", btn(t("ui-back"), "left", () => ctx.go("contacts"), { kind: "quiet" })), el);
      if (!matchMedia("(prefers-reduced-motion: reduce)").matches) el.animate([{ opacity: 0, transform: "translateY(6px)" }, { opacity: 1, transform: "none" }], { duration: 180 });
    } catch (err) {
      fill(detailEl, errorLine(err));
    } finally {
      delete detailEl.dataset.state;
    }
  };

  // add someone from her life
  const addForm = h("form.uadd", { hidden: true });
  const addName = input({ type: "text", placeholder: t("ui-users-name"), required: true, maxlength: "40" });
  const addRel = input({ type: "text", placeholder: t("ui-contacts-relation-hint"), maxlength: "60" });
  const addBtn = h("button.btn.primary", { type: "submit" }, icon("plus"), h("span", t("ui-contacts-add"))) as HTMLButtonElement;
  addForm.append(addName, addRel, addBtn);
  addForm.addEventListener("submit", (ev) => {
    ev.preventDefault();
    if (!addName.value.trim()) return flash(addName, "shake");
    act(addBtn, async () => {
      const k = await api.post<Json>("/v1/contacts", { name: addName.value.trim(), relation: addRel.value.trim() });
      list.push(k);
      addName.value = "";
      addRel.value = "";
      addForm.hidden = true;
      filter = "all";
      seg.set("all");
      ctx.go(`contacts/${k.id}`);
      queueMicrotask(() => {
        const row = listEl.querySelector(`.urow[data-id="${k.id}"]`);
        if (row) flash(row as HTMLElement, "restored");
      });
    }, addForm);
  });
  const addToggle = can("users:write") ? formToggle(addForm, addName, t("ui-contacts-add")) : null;

  root.append(
    viewHead(t("ui-nav-contacts"), "heart", count),
    h("div.users-grid", h("aside.ucol", card(t("ui-contacts-list"), { icon: "heart", actions: [addToggle], cls: "fill scroll" }, addForm, h("div.ct-tools", q, seg), listEl)), detailEl),
  );
  await showDetail(selected ?? (matchMedia("(min-aspect-ratio: 1/1)").matches ? (list[0]?.id ?? null) : null));

  // Someone new after a conversation, or a change elsewhere: the list follows.
  ctx.on("contact_changed", async (ev: Json) => {
    if (ev.change === "deleted") {
      list = list.filter((x) => x.id !== ev.id);
      if (selected === ev.id) ctx.go("contacts");
      paintList();
      return;
    }
    const k = await api.get<Json>(`/v1/contacts/${ev.id}`).catch(() => null);
    if (!k) return;
    const i = list.findIndex((x) => x.id === k.id);
    if (i >= 0) list[i] = k;
    else list.push(k);
    paintList();
    const row = listEl.querySelector(`.urow[data-id="${k.id}"]`);
    if (row) flash(row as HTMLElement, "restored");
  });
  return {
    el: root,
    update: (params) => {
      showDetail(params[0] ?? null);
    },
  };
}
