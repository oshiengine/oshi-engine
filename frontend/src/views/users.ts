// Users: people she knows, their linked accounts, features, how she feels
// about them and her notes on them.

import { api } from "@shared/api";
import { copyText, expand, fill, flash, h, input } from "@shared/dom";
import { fmtNumber, has, t } from "@shared/i18n";
import { closePopup } from "@shared/popup";
import { calendarsCard } from "../components/calendars";
import { type PlatformState, applyEvent, avatarDot, platformIcon, platformMark, presenceRows, whereLine } from "../components/people";
import { act, avatar, badge, btn, card, chip, empty, errorLine, formToggle, segmented, toggle, tristate } from "../components/controls";
import { textEditor } from "../components/editor";
import { meterRow } from "../components/meters";
import { ago, countdown } from "../components/time";
import { openPopover } from "../components/popover";
import { undoable } from "../components/undo";
import { icon } from "../icons";
import { can, me } from "../session";
import { type ViewCtx, type ViewResult, viewHead } from "../view";

type Json = any;

const ROLES = ["guest", "member", "admin", "owner"];

function featureLabel(f: string): string {
  return has(`ui-feature-name-${f}`) ? t(`ui-feature-name-${f}`) : f;
}

/** Platforms of the row: linked accounts and anywhere she has seen them. */
function platformsOf(e: Json): string[] {
  const out: string[] = e.identities.map((i: Json) => i.platform);
  for (const p of (e.presence ?? []) as PlatformState[]) if (!out.includes(p.platform)) out.push(p.platform);
  return out;
}

function isPending(u: Json): boolean {
  return !u.enabled && u.role === "guest";
}

/** The code big, a timer bar to expiry, and one button per platform link. */
function linkPanel(userId: string, onClose: () => void): HTMLElement {
  const panel = h("div.link-panel", { "data-state": "busy" });
  const load = async () => {
    panel.dataset.state = "busy";
    try {
      const lc = await api.post<Json>(`/v1/users/${userId}/link-codes`);
      const total = new Date(lc.expires_at).getTime() - Date.now();
      const cmd = `/link ${lc.code}`;
      const copyCode = btn(null, "copy", () => copyText(lc.code, copyCode), { title: t("ui-copy") });
      const copyCmd = btn(null, "copy", () => copyText(cmd, copyCmd), { title: t("ui-copy"), kind: "quiet" });
      const links = Object.entries(lc.links as Record<string, string>);
      fill(
        panel,
        h("div.lp-top", icon("link"), h("b", t("ui-users-link-title")), h("span.grow"), btn(null, "x", onClose, { kind: "quiet", title: t("ui-close") })),
        h("div.lp-code", h("span.code-big", ...[...lc.code].map((c, i) => h(`span${i === 4 ? ".gap" : ""}`, c))), copyCode),
        countdown(lc.expires_at, {
          total,
          cls: "lp-cd",
          onDone: () => {
            panel.dataset.state = "expired";
          },
        }),
        h(
          "div.lp-links",
          ...links.map(([p, url]) => {
            const cp = btn(null, "copy", () => copyText(url, cp), { kind: "quiet", title: t("ui-copy") });
            return h("div.lp-link", h("a.btn.primary", { href: url, target: "_blank", rel: "noopener" }, icon(platformIcon(p)), h("span", p), icon("external")), cp);
          }),
          h("div.lp-link.cmd", icon("send"), h("code", cmd), copyCmd),
        ),
        h("div.lp-expired", icon("hourglass"), h("span", t("ui-users-link-expired")), btn(t("ui-users-link-new"), "refresh", load, { kind: "primary" })),
      );
      panel.dataset.state = "ok";
    } catch (e) {
      fill(panel, errorLine(e), btn(null, "x", onClose, { kind: "quiet" }));
      panel.dataset.state = "error";
    }
  };
  load();
  return panel;
}

async function detail(entry: Json, ctx: ViewCtx, profileMax: number | undefined, onChanged: (u?: Json) => void, onDeleted: () => void, presHost: HTMLElement): Promise<HTMLElement> {
  const u = entry.user;
  const id = u.id;
  const writable = can("users:write");
  const owner = u.role === "owner";
  const [features, rel, profile, one] = await Promise.all([
    api.get<Json[]>(`/v1/users/${id}/features`),
    api.get<Json>(`/v1/users/${id}/relationship`).catch(() => null),
    can("memory:read") ? api.get<{ text: string }>(`/v1/users/${id}/profile`).catch(() => null) : Promise.resolve(null),
    api.get<Json>(`/v1/users/${id}`).catch(() => null),
  ]);
  if (one?.presence) entry.presence = one.presence;
  entry.whereabouts = one?.whereabouts ?? null;
  paintPresence(entry, presHost);

  // header
  const name = input({ type: "text", value: u.display_name, class: "name-in", readonly: !writable });
  name.addEventListener("change", async () => {
    const v = name.value.trim();
    if (!v) {
      name.value = u.display_name;
      return flash(name, "shake");
    }
    try {
      Object.assign(u, await api.patch<Json>(`/v1/users/${id}`, { display_name: v }));
      flash(name, "pop");
      onChanged(u);
    } catch (e) {
      name.value = u.display_name;
      head.append(errorLine(e));
    }
  });
  const roleSeg = segmented(
    ROLES.map((r) => ({ value: r, label: t(`ui-role-${r}`) })),
    u.role,
    async (r) => {
      head.querySelector(":scope > .err")?.remove();
      try {
        Object.assign(u, await api.patch<Json>(`/v1/users/${id}`, { role: r }));
        onChanged(u);
      } catch (e) {
        roleSeg.set(u.role);
        flash(roleSeg, "shake");
        head.append(errorLine(e));
      }
    },
    { disabled: !writable || (owner && me?.level !== "owner") },
  );
  const enabled = toggle(u.enabled, async (on) => {
    Object.assign(u, await api.patch<Json>(`/v1/users/${id}`, { enabled: on }));
    onChanged(u);
  }, { disabled: !writable || owner, label: t("ui-users-enabled") });
  // Two ways to go: everything, or the account only, keeping her contact.
  const remove = (keep: boolean) => {
    closePopup();
    undoable(head, {
      label: t(keep ? "ui-users-deleted-kept" : "ui-users-deleted", { name: u.display_name }),
      commit: (o) => api.del(`/v1/users/${id}${keep ? "?keep_contact=true" : ""}`, o),
      onCommitted: onDeleted,
    });
  };
  const del: HTMLElement | null =
    writable && !owner
      ? btn(null, "trash", () => {
          openPopover(
            del!,
            h(
              "div.del-choice",
              h("button.btn.danger", { type: "button", onclick: () => remove(false) }, icon("trash"), h("span", t("ui-users-delete-all"))),
              h("p.muted", t("ui-users-delete-all-hint")),
              h("button.btn", { type: "button", onclick: () => remove(true) }, icon("heart"), h("span", t("ui-users-delete-keep"))),
              h("p.muted", t("ui-users-delete-keep-hint")),
            ),
          );
        }, { kind: "quiet", title: t("ui-delete") })
      : null;
  const toContact = h("a.btn.quiet", { href: `#contacts/${id}`, title: t("ui-users-contact") }, icon("heart"), h("span", t("ui-users-contact")));
  const head = h(
    "div.ud-head",
    avatar(u.display_name, id),
    h("div.ud-name", name, h("div.ud-sub", roleSeg)),
    h("span.grow"),
    toContact,
    h("label.ud-en", icon("power"), enabled),
    del,
  );
  if (isPending(u)) {
    head.append(
      h(
        "div.pending-bar",
        icon("hourglass"),
        h("span", t("ui-users-pending")),
        btn(t("ui-users-approve"), "check", async (e) => {
          await act(e.currentTarget as HTMLElement, async () => {
            Object.assign(u, await api.patch<Json>(`/v1/users/${id}`, { enabled: true }));
            enabled.set(true);
            onChanged(u);
            head.querySelector(".pending-bar")?.remove();
          });
        }, { kind: "primary" }),
      ),
    );
  }

  // linked accounts
  const accounts = h("div.chips.accounts");
  const paintAccounts = () =>
    fill(
      accounts,
      entry.identities.length
        ? entry.identities.map((i: Json) => {
            const c = chip(`${i.platform} · ${i.username ? `@${i.username}` : (i.display_name ?? i.external_id)}`, {
              icon: platformIcon(i.platform),
              title: `${i.platform}:${i.external_id}`,
              cls: "acct",
              onRemove: writable
                ? () =>
                    undoable(c, {
                      label: `${i.platform} · ${i.username ? `@${i.username}` : (i.display_name ?? i.external_id)}`,
                      commit: (o) => api.del(`/v1/users/${id}/identities/${encodeURIComponent(i.platform)}/${encodeURIComponent(i.external_id)}`, o),
                      onCommitted: () => {
                        entry.identities = entry.identities.filter((x: Json) => x !== i);
                        onChanged();
                      },
                    })
                : undefined,
            });
            return c;
          })
        : h("span.muted", t("ui-users-no-accounts")),
    );
  paintAccounts();
  const linkHost = h("div.link-host");
  const linkBtn = writable || me?.user_id === id
    ? btn(t("ui-users-link"), "link", () => {
        linkBtn!.hidden = true;
        const p = linkPanel(id, () => {
          p.remove();
          linkBtn!.hidden = false;
        });
        fill(linkHost, p);
        expand(p);
      }, { kind: "primary" })
    : null;

  // features
  const featList = h(
    "div.feat-list",
    ...features.map((f) =>
      h(
        "div.feat-row",
        h("span.feat-name", featureLabel(f.feature)),
        tristate(f.overridden ? f.enabled : null, f.enabled, async (v) => {
          const r = await api.put<Json>(`/v1/users/${id}/features/${encodeURIComponent(f.feature)}`, { enabled: v });
          f.overridden = v !== null;
          f.enabled = r.enabled;
          return r.enabled;
        }, { disabled: !writable }),
      ),
    ),
  );

  // relationship
  let relEl: HTMLElement = empty(t("ui-error-forbidden"), "lock");
  if (rel) {
    const r = rel.relationship;
    const biasVal = h("output.bias-v", fmtNumber(r.priority_bias));
    const bias = input({ type: "range", min: "-1", max: "1", step: "0.05", value: String(r.priority_bias), disabled: !writable });
    const biasState = h("span.fstatus", icon("check"));
    const biasRow = h("div.bias", { style: { "--b": String(r.priority_bias) } }, icon("minus"), h("span.bias-track", bias), icon("plus"), biasVal, biasState);
    bias.addEventListener("input", () => {
      biasVal.textContent = fmtNumber(Number(bias.value));
      biasRow.style.setProperty("--b", bias.value);
    });
    bias.addEventListener("change", async () => {
      biasRow.querySelector(".err")?.remove();
      biasRow.dataset.state = "busy";
      try {
        const back = await api.patch<Json>(`/v1/users/${id}/relationship`, { priority_bias: Number(bias.value) });
        bias.value = String(back.priority_bias);
        biasRow.dataset.state = "saved";
        flash(biasState, "pop");
      } catch (e) {
        bias.value = String(r.priority_bias);
        biasRow.dataset.state = "error";
        biasRow.append(errorLine(e));
      }
    });
    relEl = h(
      "div.rel",
      meterRow(t("ui-rel-affection"), r.affection, "emo-affection"),
      meterRow(t("ui-rel-trust"), r.trust, "emo-trust"),
      meterRow(t("ui-rel-familiarity"), r.familiarity, "fam"),
      meterRow(t("ui-rel-irritation"), r.irritation, "emo-anger"),
      h("div.sub-h", icon("star"), t("ui-rel-priority"), h("span.grow"), h("span.muted", t("ui-rel-preference")), h("b", fmtNumber(rel.preference))),
      biasRow,
      h("div.muted.rel-last", icon("clock"), t("ui-rel-last"), " ", ago(r.last_interaction_at)),
    );
  }

  // notes
  const notes = profile
    ? textEditor({
        value: profile.text,
        max: profileMax,
        readOnly: !can("memory:write"),
        placeholder: t("ui-users-notes-empty"),
        save: async (text) => (await api.put<{ text: string }>(`/v1/users/${id}/profile`, { text })).text,
      }).el
    : empty(t("ui-error-forbidden"), "lock");

  const calOn = features.some((f: Json) => f.feature === "calendar" && f.enabled);
  const calendars = await calendarsCard(id, calOn);

  void ctx;
  return h(
    "div.ud",
    head,
    h(
      "div.ud-cols",
      h(
        "div.ud-col",
        card(t("ui-users-presence"), { icon: "online", cls: "ppl-card" }, presHost),
        card(t("ui-users-identities"), { icon: "link", actions: [linkBtn] }, accounts, linkHost),
        card(t("ui-users-features"), { icon: "sliders", cls: "feat-card" }, h("div.tri-legend", icon("x"), h("span", t("ui-feature-default")), icon("check")), featList),
        calendars,
      ),
      h("div.ud-col", card(t("ui-users-relationship"), { icon: "heart" }, relEl), card(t("ui-users-notes"), { icon: "edit", cls: "grow-card" }, notes)),
    ),
  );
}

/** The detail's presence card: one row per platform, and where they went. */
function paintPresence(entry: Json, host: HTMLElement) {
  fill(host, presenceRows((entry.presence ?? []) as PlatformState[]), whereLine(entry.whereabouts));
}

export async function users(ctx: ViewCtx): Promise<ViewResult> {
  let list = await api.get<Json[]>("/v1/users");
  const profileMax = can("settings:read")
    ? await api.get<Json>("/v1/settings").then((s) => s.memory?.profile_max_chars as number).catch(() => undefined)
    : undefined;
  const listEl = h("div.ulist");
  const detailEl = h("div.udetail");
  const presHost = h("div.ppl-host");
  const root = h("div.view.users");
  let selected: string | null = ctx.params[0] ?? null;

  const paintList = () => {
    const pending = list.filter((e) => isPending(e.user));
    const others = list.filter((e) => !isPending(e.user));
    const item = (e: Json) => {
      const u = e.user;
      const pres = (e.presence ?? []) as PlatformState[];
      const row = h(
        `a.urow${u.id === selected ? ".sel" : ""}${u.enabled ? "" : ".off"}`,
        { href: `#users/${u.id}`, "data-id": u.id },
        h("span.av-wrap", avatar(u.display_name, u.id), avatarDot(pres)),
        h(
          "span.urow-main",
          h("b", u.display_name),
          h(
            "span.urow-sub",
            badge(t(`ui-role-${u.role}`), u.role === "owner" ? "accent" : u.role === "admin" ? "info" : "muted"),
            ...platformsOf(e).map((p) => platformMark(p, pres.find((x) => x.platform === p))),
          ),
        ),
      );
      if (isPending(u) && can("users:write")) {
        const approve = btn(null, "check", async (ev) => {
          ev.preventDefault();
          await act(approve, async () => {
            Object.assign(u, await api.patch<Json>(`/v1/users/${u.id}`, { enabled: true }));
            paintList();
          }, row);
        }, { kind: "primary", title: t("ui-users-approve") });
        const deny = btn(null, "x", (ev) => {
          ev.preventDefault();
          undoable(row, {
            label: t("ui-users-denied", { name: u.display_name }),
            commit: (o) => api.del(`/v1/users/${u.id}`, o),
            onCommitted: () => {
              list = list.filter((x) => x !== e);
              if (selected === u.id) ctx.go("users");
            },
          });
        }, { kind: "danger", title: t("ui-users-deny") });
        row.append(h("span.urow-act", approve, deny));
      }
      return row;
    };
    fill(
      listEl,
      pending.length ? h("div.ugroup.pending", h("div.sub-h", icon("hourglass"), t("ui-users-waiting"), h("span.count", String(pending.length))), ...pending.map(item)) : null,
      h("div.ugroup", ...others.map(item)),
    );
  };

  const showDetail = async (id: string | null) => {
    selected = id;
    root.dataset.detail = String(Boolean(id));
    paintList();
    if (!id) {
      fill(detailEl, empty(t("ui-users-pick"), "users"));
      return;
    }
    const e = list.find((x) => x.user.id === id);
    if (!e) {
      fill(detailEl, empty(t("ui-error-not-found"), "users"));
      return;
    }
    detailEl.dataset.state = "busy";
    try {
      const el = await detail(e, ctx, profileMax, (nu) => {
        if (nu) e.user = nu;
        paintList();
      }, () => {
        list = list.filter((x) => x !== e);
        ctx.go("users");
      }, presHost);
      fill(detailEl, h("div.ud-back", btn(t("ui-back"), "left", () => ctx.go("users"), { kind: "quiet" })), el);
      if (!matchMedia("(prefers-reduced-motion: reduce)").matches) el.animate([{ opacity: 0, transform: "translateY(6px)" }, { opacity: 1, transform: "none" }], { duration: 180 });
    } catch (err) {
      fill(detailEl, errorLine(err));
    } finally {
      delete detailEl.dataset.state;
    }
  };

  // add user
  const addForm = h("form.uadd", { hidden: true });
  const addName = input({ type: "text", placeholder: t("ui-users-name"), required: true });
  const addRole = segmented(["member", "admin"].map((r) => ({ value: r, label: t(`ui-role-${r}`) })), "member", () => undefined);
  const addBtn = h("button.btn.primary", { type: "submit" }, icon("plus"), h("span", t("ui-users-add"))) as HTMLButtonElement;
  addForm.append(addName, addRole, addBtn);
  addForm.addEventListener("submit", (ev) => {
    ev.preventDefault();
    if (!addName.value.trim()) return flash(addName, "shake");
    act(addBtn, async () => {
      const u = await api.post<Json>("/v1/users", { display_name: addName.value.trim(), role: addRole.value() });
      list.push({ user: u, identities: [], features: [] });
      addName.value = "";
      addForm.hidden = true;
      ctx.go(`users/${u.id}`);
    }, addForm);
  });
  const addToggle = can("users:write") ? formToggle(addForm, addName, t("ui-users-add")) : null;

  root.append(
    viewHead(t("ui-nav-users"), "users", h("span.count", String(list.length))),
    h("div.users-grid", h("aside.ucol", card(t("ui-users-list"), { icon: "users", actions: [addToggle], cls: "fill scroll" }, addForm, listEl)), detailEl),
  );
  await showDetail(selected ?? (matchMedia("(min-aspect-ratio: 1/1)").matches ? (list.find((e) => e.user.role === "owner")?.user.id ?? null) : null));

  // Someone came online, went idle or left: the row and the open card follow.
  ctx.on("user_presence", (ev) => {
    const e = list.find((x) => x.user.id === ev.user_id);
    if (!e) return;
    e.presence = applyEvent(e.presence ?? [], ev as unknown as PlatformState);
    paintList();
    const dot = listEl.querySelector(`.urow[data-id="${e.user.id}"] .pres-dot`);
    if (dot) flash(dot as HTMLElement, "pop");
    if (selected === e.user.id) {
      // Back in front of her or in a new place: the note may be over.
      void api
        .get<Json>(`/v1/users/${e.user.id}`)
        .then((one) => (e.whereabouts = one.whereabouts ?? null))
        .catch(() => undefined)
        .finally(() => paintPresence(e, presHost));
    }
  });
  return {
    el: root,
    update: (params) => {
      showDetail(params[0] ?? null);
    },
  };
}
