// Avatars: drop a rig, watch it play, try what it can do and describe it
// for her. One list, one stage, one panel of what the rig holds.

import { api } from "@shared/api";
import { Toucher } from "@shared/avatar/touch";
import type { ActiveAvatar, AvatarInfo, Skeleton } from "@shared/avatar/types";
import { type Mounted, animations, areas, kindOf, mount, skins, tracksFor } from "@shared/avatar/view";
import { debounce, fill, flash, h, input } from "@shared/dom";
import { fmtBytes, t } from "@shared/i18n";
import { act, badge, btn, card, confirmButton, empty, errorLine, segmented } from "../components/controls";
import { droppedUpload, pickedFolder } from "../components/zip";
import { icon } from "../icons";
import { can, levelAtLeast } from "../session";
import { type ViewCtx, type ViewResult, panelTabs, viewHead } from "../view";

interface Runtimes {
  cubism_core: { installed: boolean; license_url: string };
  cubism2: { installed: boolean; license_url: string };
  spine: { license_url: string; accepted: unknown; builds: { version: string; installed: unknown; needed: boolean }[] };
}

const KIND_ICON: Record<string, string> = { live2d: "character", spine: "spark", cubism2: "character" };

export async function avatars(ctx: ViewCtx): Promise<ViewResult> {
  const writable = can("character:write") && levelAtLeast("admin");
  const owner = levelAtLeast("owner");
  let list = await api.get<AvatarInfo[]>("/v1/avatars");
  let sel: string | null = ctx.params[0] ?? list.find((a) => a.active)?.id ?? list[0]?.id ?? null;
  let view: ActiveAvatar | null = null;
  let mounted: Mounted | null = null;
  let loadSeq = 0;

  // ---- the list ------------------------------------------------------------------
  const listEl = h("div.av-list");
  const paintList = () => {
    fill(
      listEl,
      ...list.map((a) =>
        h(
          "a.av-row",
          { href: `#avatars/${a.id}`, "aria-pressed": String(a.id === sel), "data-kind": kindOf(a) },
          h("span.av-k", icon(KIND_ICON[kindOf(a)] ?? "character")),
          h("span.av-main", h("b", a.name), h("small.muted", t(`ui-avatar-kind-${kindOf(a)}`), " · ", fmtBytes(a.size ?? 0))),
          a.active ? badge(t("ui-avatar-hers"), "accent", "heart") : null,
        ),
      ),
    );
    if (!list.length) listEl.append(empty(t("ui-avatar-none"), "character"));
  };

  // ---- drop zone -----------------------------------------------------------------
  const dropErr = h("div.av-drop-err");
  const folderPick = input({ type: "file", hidden: true }) as HTMLInputElement;
  folderPick.setAttribute("webkitdirectory", "");
  const zipPick = input({ type: "file", accept: ".zip,application/zip", hidden: true }) as HTMLInputElement;
  const drop = h(
    "div.av-drop",
    { tabindex: "0", role: "button", "aria-label": t("ui-avatar-drop") },
    icon("upload"),
    h("b", t("ui-avatar-drop")),
    h("small.muted", t("ui-avatar-drop-hint")),
    h(
      "div.av-drop-btns",
      btn(t("ui-avatar-pick-zip"), "box", () => zipPick.click(), { kind: "quiet" }),
      btn(t("ui-avatar-pick-folder"), "upload", () => folderPick.click(), { kind: "quiet" }),
    ),
    dropErr,
    folderPick,
    zipPick,
  );
  const upload = async (u: { body: Blob; name: string } | null) => {
    if (!u) return;
    drop.dataset.state = "busy";
    dropErr.replaceChildren();
    try {
      const a = await api.post<AvatarInfo>(`/v1/avatars?name=${encodeURIComponent(u.name)}`, undefined, { raw: u.body, contentType: "application/zip" });
      list = await api.get<AvatarInfo[]>("/v1/avatars");
      sel = a.id;
      history.replaceState(null, "", `#avatars/${a.id}`);
      paintList();
      flash(listEl.querySelector(`[href="#avatars/${a.id}"]`) ?? listEl, "rise");
      await select(a.id);
    } catch (e) {
      dropErr.replaceChildren(errorLine(e));
    } finally {
      delete drop.dataset.state;
      folderPick.value = "";
      zipPick.value = "";
    }
  };
  folderPick.addEventListener("change", async () => folderPick.files && upload(await pickedFolder(folderPick.files)));
  zipPick.addEventListener("change", () => {
    const f = zipPick.files?.[0];
    if (f) void upload({ body: f, name: f.name.replace(/\.zip$/i, "") });
  });
  for (const ev of ["dragenter", "dragover"]) {
    drop.addEventListener(ev, (e) => {
      e.preventDefault();
      drop.dataset.over = "true";
    });
  }
  drop.addEventListener("dragleave", () => delete drop.dataset.over);
  drop.addEventListener("drop", async (e) => {
    e.preventDefault();
    delete drop.dataset.over;
    if (e.dataTransfer) await upload(await droppedUpload(e.dataTransfer));
  });

  // ---- the stage -----------------------------------------------------------------
  const host = h("div.av-canvas");
  const stageMsg = h("div.av-stage-msg");
  const playing = h("div.av-playing", { "aria-live": "polite" });
  const stage = h("div.av-stage", host, playing, stageMsg);
  const say = (text: string, ic = "play") => {
    fill(playing, icon(ic), h("span", text));
    flash(playing, "rise");
  };
  new Toucher(
    stage,
    () => (mounted && view?.model ? { m: mounted, model: view.model } : null),
    (area, g, reacted) => say(reacted ? t("ui-avatar-touched", { area, gesture: g, anim: reacted }) : t("ui-avatar-touched-none", { area, gesture: g }), "wave"),
  );
  addEventListener("pointermove", (e) => mounted?.r.lookAt(e.clientX, e.clientY), { passive: true });
  const fit = () => mounted?.r.fit({ scale: 0.82, tall: stage.clientHeight > stage.clientWidth, cx: 0.5 }, true);
  new ResizeObserver(fit).observe(stage);

  // ---- what the rig holds ---------------------------------------------------------
  const side = h("div.av-side");
  const head = h("div.av-head");
  const runtimeBox = h("div.av-runtime");

  const patch = async (body: Record<string, unknown>) => {
    if (!sel) return;
    const a = await api.patch<AvatarInfo>(`/v1/avatars/${encodeURIComponent(sel)}`, body);
    list = list.map((x) => (x.id === a.id ? { ...a, active: x.active } : x));
    if (view) view.model = { ...a, active: view.model?.active };
    return a;
  };

  /** A name to play, with a text box to describe it for her. */
  const playRow = (name: string, kind: "motion" | "expression" | "skin", play: () => void, note: string | undefined, extra?: HTMLElement | null) => {
    const desc = input({ type: "text", value: note ?? "", placeholder: t("ui-avatar-note"), readonly: !writable, class: "av-note" });
    const state = h("span.fstatus");
    const save = debounce(async () => {
      const notes = { ...(view?.model?.notes ?? {}) };
      const v = desc.value.trim();
      if ((notes[name] ?? "") === v) return;
      if (v) notes[name] = v;
      else delete notes[name];
      state.dataset.state = "busy";
      try {
        await patch({ notes });
        state.dataset.state = "ok";
        fill(state, icon("check"));
      } catch (e) {
        state.dataset.state = "bad";
        fill(state, icon("alert"));
        state.title = String(e);
      }
    }, 600);
    desc.addEventListener("input", save);
    const playBtn = h("button.av-play", { type: "button", title: t("ui-avatar-play") }, icon(kind === "skin" ? "image" : kind === "expression" ? "spark" : "play"), h("span", name), extra ?? null);
    playBtn.addEventListener("click", () => {
      play();
      say(name, kind === "skin" ? "image" : "play");
      for (const b of side.querySelectorAll(".av-play[aria-pressed]")) b.removeAttribute("aria-pressed");
      playBtn.setAttribute("aria-pressed", "true");
    });
    return h("div.av-item", playBtn, desc, state);
  };

  const section = (title: string, ic: string, rows: HTMLElement[], hint?: string) =>
    rows.length ? h("section.av-sec", h("h3", icon(ic), h("span", title), h("small.count", String(rows.length))), hint ? h("p.muted.av-hint", hint) : null, ...rows) : null;

  const choice = (label: string, ic: string, options: string[], value: string | null | undefined, key: string, auto: string) => {
    const sel2 = h("select.av-choice", { disabled: !writable }) as HTMLSelectElement;
    sel2.append(h("option", { value: "" }, auto), ...options.map((o) => h("option", { value: o, selected: o === value }, o)));
    sel2.addEventListener("change", () => act(sel2, async () => {
      await patch({ [key]: sel2.value });
      await refreshView(false);
    }));
    return h("label.av-field", icon(ic), h("span", label), sel2);
  };

  const names = (label: string, ic: string, values: string[], key: "follow" | "drag", suggestions: string[]) => {
    const box = input({ type: "text", value: values.join(", "), placeholder: key === "follow" ? t("ui-avatar-follow-auto") : t("ui-avatar-drag-none"), readonly: !writable, list: `av-${key}` });
    const dl = h("datalist", { id: `av-${key}` }, ...suggestions.slice(0, 200).map((s) => h("option", { value: s })));
    box.addEventListener("change", () => act(box, async () => {
      const v = box.value.split(",").map((s) => s.trim()).filter(Boolean);
      await patch({ [key]: v });
      await refreshView(false);
    }));
    return h("label.av-field.wide", icon(ic), h("span", label), box, dl);
  };

  const skeletonRow = (s: Skeleton, all: Skeleton[]) => {
    const num = (v: number, step: string, min: string, max: string, key: "x" | "y" | "scale") => {
      const box = input({ type: "number", step, min, max, value: String(v), readonly: !writable, class: "av-num" });
      box.addEventListener("change", () => act(box, async () => {
        await patch({ skeletons: { [s.id]: { [key]: Number(box.value) } } });
        mounted?.spine?.arrange(view?.model?.skeletons ?? []);
      }));
      return box;
    };
    const up = btn(null, "up", () => act(up, async () => {
      await patch({ skeletons: { [s.id]: { order: Math.max(0, s.order - 1) } } });
      await refreshView(true);
    }), { title: t("ui-avatar-back"), attrs: { disabled: !writable || s.order === 0 } });
    const down = btn(null, "down", () => act(down, async () => {
      await patch({ skeletons: { [s.id]: { order: s.order + 1 } } });
      await refreshView(true);
    }), { title: t("ui-avatar-front"), attrs: { disabled: !writable || s.order === all.length - 1 } });
    const pma = segmented(
      [
        { value: true, label: t("ui-avatar-pma-on") },
        { value: false, label: t("ui-avatar-pma-off") },
      ],
      s.pma,
      (v) => act(runtimeBox, async () => {
        await patch({ skeletons: { [s.id]: { pma: v } } });
        await refreshView(true);
      }),
      { disabled: !writable },
    );
    const shown = h("button.av-eye", { type: "button", "aria-pressed": String(!s.hidden), title: t(s.hidden ? "ui-avatar-show" : "ui-avatar-hide"), disabled: !writable }, icon(s.hidden ? "minus" : "eye"));
    shown.addEventListener("click", () => act(shown, async () => {
      await patch({ skeletons: { [s.id]: { hidden: !s.hidden } } });
      await refreshView(true);
    }));
    return h(
      "div.av-skel",
      { "data-hidden": String(s.hidden) },
      h("div.av-skel-h", shown, h("b", s.id), badge(`Spine ${s.version}`, "muted"), s.binary ? badge(".skel", "muted") : badge(".json", "muted"), h("span.grow"), up, down),
      h(
        "div.av-skel-b",
        h("label", h("span", "x"), num(s.x, "0.01", "-2", "2", "x")),
        h("label", h("span", "y"), num(s.y, "0.01", "-2", "2", "y")),
        h("label", h("span", t("ui-avatar-size")), num(s.scale, "0.05", "0.05", "10", "scale")),
        h("div.av-pma", h("span", t("ui-avatar-pma"), " ", h("small.muted", t(`ui-avatar-pma-${s.pma_from}`))), pma),
      ),
    );
  };

  const paintSide = () => {
    const m = view?.model;
    if (!m) {
      fill(side, empty(t("ui-avatar-pick"), "character"));
      return;
    }
    const kind = kindOf(m);
    const notes = m.notes ?? {};
    const r = () => mounted?.r;
    const parts: (HTMLElement | null)[] = [];
    if (kind === "spine") {
      const all = animations(m);
      const pairs = new Set<string>();
      for (const a of all) {
        const base = a.replace(/_A$/, "");
        if (base !== a && all.includes(`${base}_M`)) pairs.add(base);
      }
      const shownNames = [...pairs, ...all.filter((a) => !pairs.has(a.replace(/_[AM]$/, "")))];
      parts.push(
        h(
          "div.av-fields",
          choice(t("ui-avatar-idle"), "loop", all, m.idle, "idle", t("ui-avatar-auto")),
          choice(t("ui-avatar-talk"), "message", shownNames, m.talk, "talk", t("ui-avatar-none-set")),
          skins(m).length > 1 ? choice(t("ui-avatar-skin"), "image", skins(m), m.skin, "skin", t("ui-avatar-default")) : null,
        ),
        section(
          t("ui-avatar-animations"),
          "play",
          shownNames.map((n) => playRow(n, "motion", () => r()?.tracks(tracksFor(m, n)), notes[n], pairs.has(n) ? h("small.av-x", { title: t("ui-avatar-pair") }, "A+M") : null)),
          (m.skeletons ?? []).some((s) => !s.rig) ? t("ui-avatar-reading") : t("ui-avatar-animations-hint"),
        ),
        skins(m).length > 1 ? section(t("ui-avatar-skins"), "image", skins(m).map((k) => playRow(k, "skin", () => r()?.skin(k), notes[k])), t("ui-avatar-skins-hint")) : null,
      );
    } else {
      parts.push(
        h("div.av-fields", choice(t("ui-avatar-idle"), "loop", m.motions.map((g) => g.group), m.idle, "idle", view?.idle_motion_group ?? "Idle")),
        section(
          t("ui-avatar-motions"),
          "play",
          m.motions.map((g) => playRow(g.group, "motion", () => r()?.motion(g.group, Math.floor(Math.random() * g.count)), notes[g.group], g.count > 1 ? h("small.av-x", `×${g.count}`) : null)),
          t("ui-avatar-animations-hint"),
        ),
        section(t("ui-avatar-expressions"), "spark", m.expressions.map((e) => playRow(e, "expression", () => r()?.expression(e), notes[e])), t("ui-avatar-expressions-hint")),
      );
    }
    const touch = areas(m);
    parts.push(
      section(
        t("ui-avatar-touch"),
        "wave",
        touch.map((a) => h("div.av-item.av-area", icon("wave"), h("span.mono", a))),
        touch.length ? t("ui-avatar-touch-hint") : undefined,
      ) ?? h("section.av-sec", h("h3", icon("wave"), h("span", t("ui-avatar-touch"))), h("p.muted.av-hint", t("ui-avatar-touch-none"))),
    );
    const bones = kind === "spine" ? [...new Set((m.skeletons ?? []).flatMap((s) => [...(s.rig?.bones ?? []), ...(s.rig?.ik ?? [])]))] : (mounted?.live2d?.parameters() ?? []);
    parts.push(
      h(
        "section.av-sec",
        h("h3", icon("eye"), h("span", t("ui-avatar-follow-title"))),
        kind === "spine" ? names(t("ui-avatar-follow"), "eye", m.follow ?? [], "follow", bones) : h("p.muted.av-hint", t("ui-avatar-follow-live2d")),
        names(t("ui-avatar-drag"), "sliders", m.drag ?? [], "drag", bones),
      ),
    );
    if (kind === "spine" && (m.skeletons ?? []).length) {
      const sk = [...(m.skeletons ?? [])].sort((a, b) => a.order - b.order);
      parts.push(section(t("ui-avatar-skeletons"), "box", sk.map((s) => skeletonRow(s, sk)), sk.length > 1 ? t("ui-avatar-skeletons-hint") : undefined));
    }
    if ((m.skipped ?? []).length) {
      parts.push(h("details.av-skipped", h("summary", icon("info"), t("ui-avatar-skipped", { n: m.skipped!.length })), h("ul", ...m.skipped!.slice(0, 200).map((s) => h("li.mono", s)))));
    }
    fill(side, ...parts);
  };

  const paintHead = () => {
    const m = view?.model;
    if (!m) {
      fill(head);
      return;
    }
    const name = input({ type: "text", value: m.name, readonly: !writable, class: "av-name", "aria-label": t("ui-avatar-name") });
    name.addEventListener("change", () => act(name, async () => {
      await patch({ name: name.value.trim() });
      paintList();
    }));
    const useBtn: HTMLElement = m.active
      ? badge(t("ui-avatar-hers"), "accent", "heart")
      : btn(t("ui-avatar-use"), "heart", (): unknown => act(useBtn, async () => {
          const cfg = await api.get<Record<string, any>>("/v1/settings");
          cfg.avatar = { ...(cfg.avatar ?? {}), model: m.id };
          await api.put("/v1/settings", cfg);
          list = list.map((x) => ({ ...x, active: x.id === m.id }));
          if (view?.model) view.model.active = true;
          paintList();
          paintHead();
        }), { kind: "primary", attrs: { disabled: !writable } });
    const del = writable
      ? confirmButton(t("ui-avatar-delete"), "trash", async () => {
          await api.del(`/v1/avatars/${encodeURIComponent(m.id)}`);
          list = list.filter((x) => x.id !== m.id);
          sel = list[0]?.id ?? null;
          history.replaceState(null, "", sel ? `#avatars/${sel}` : "#avatars");
          paintList();
          await select(sel);
        }, { kind: "danger" })
      : null;
    fill(head, h("span.av-k", { "data-kind": kindOf(m) }, icon(KIND_ICON[kindOf(m)] ?? "character")), name, h("span.grow"), useBtn, del);
  };

  // ---- runtimes ------------------------------------------------------------------
  const paintRuntime = async () => {
    const m = view?.model;
    fill(runtimeBox);
    if (!m || view?.runtime?.installed) return;
    const st = await api.get<Runtimes>("/v1/avatars/runtimes").catch(() => null);
    const spine = kindOf(m) === "spine";
    if (kindOf(m) === "cubism2") {
      // no official download any more: the owner uploads their copy
      const file = input({ type: "file", accept: ".js,text/javascript", hidden: true }) as HTMLInputElement;
      const up = btn(t("ui-avatar-upload-runtime"), "upload", () => file.click(), { kind: "primary", attrs: { disabled: !owner } });
      file.addEventListener("change", () => {
        const f = file.files?.[0];
        if (!f) return;
        void act(up, async () => {
          await api.putFile("/v1/avatars/runtimes/cubism2", f, "text/javascript");
          await refreshView(true);
        }, runtimeBox);
      });
      fill(
        runtimeBox,
        h(
          "div.av-rt",
          icon("upload"),
          h("div.grow", h("b", t("ui-avatar-runtime-cubism2")), h("small.muted", t("ui-avatar-runtime-cubism2-note"))),
          h("a.btn.quiet", { href: st?.cubism2.license_url ?? "https://www.live2d.com/en/sdk/license/", target: "_blank", rel: "noopener noreferrer" }, icon("external"), h("span", t("ui-avatar-license"))),
          owner ? up : h("small.muted", t("ui-avatar-runtime-owner")),
          file,
        ),
      );
      return;
    }
    const license = spine ? st?.spine.license_url : st?.cubism_core.license_url;
    const fetchBtn = btn(t("ui-avatar-accept-fetch"), "download", () => act(fetchBtn, async () => {
      if (spine) await api.post("/v1/avatars/runtimes/spine/fetch", { accept_license: true });
      else await api.post("/v1/avatars/runtimes/cubism-core/fetch", { accept_license: true });
      await refreshView(true);
    }, runtimeBox), { kind: "primary", attrs: { disabled: !owner } });
    const missing = (view?.runtime?.scripts ?? []).filter((s) => !s.installed).map((s) => s.id);
    fill(
      runtimeBox,
      h(
        "div.av-rt",
        icon("download"),
        h("div.grow", h("b", t(spine ? "ui-avatar-runtime-spine" : "ui-avatar-runtime-core", { list: missing.join(", ") })), h("small.muted", t(spine ? "ui-avatar-runtime-spine-note" : "ui-avatar-runtime-core-note"))),
        license ? h("a.btn.quiet", { href: license, target: "_blank", rel: "noopener noreferrer" }, icon("external"), h("span", t("ui-avatar-license"))) : null,
        owner ? fetchBtn : h("small.muted", t("ui-avatar-runtime-owner")),
      ),
    );
  };

  // ---- loading -------------------------------------------------------------------
  /** The preview of one avatar; `active` comes beside the model. */
  const fetchView = async (id: string) => {
    const v = await api.get<ActiveAvatar & { active?: boolean }>(`/v1/avatars/${encodeURIComponent(id)}/view`);
    if (v.model) v.model.active = Boolean(v.active);
    return v;
  };

  const refreshView = async (reload: boolean) => {
    if (!sel) return;
    view = await fetchView(sel);
    if (reload) await draw();
    paintHead();
    paintSide();
    await paintRuntime();
  };

  const draw = async () => {
    const seq = ++loadSeq;
    const v = view;
    stage.dataset.state = "busy";
    fill(stageMsg);
    if (!v?.model || !v.runtime?.installed || !v.url || !v.base_url) {
      delete stage.dataset.state;
      mounted?.r.destroy();
      mounted = null;
      if (v?.model) fill(stageMsg, icon("download"), h("span", t("ui-avatar-needs-runtime")));
      return;
    }
    try {
      const m = await mount(host, { model: v.model, url: v.url, base_url: v.base_url, idle: v.idle_motion_group, scripts: v.runtime.scripts }, mounted);
      if (seq !== loadSeq) return;
      mounted = m;
      m.r.run(true);
      fit();
      flash(host, "rise");
      // names of binary skeletons come from the runtime
      if (m.spine && (v.model.skeletons ?? []).some((s) => !s.rig) && writable) {
        const a = await api.put<AvatarInfo>(`/v1/avatars/${encodeURIComponent(v.model.id)}/rig`, { skeletons: m.spine.rigs() });
        if (view?.model?.id === a.id) {
          view.model = { ...a, active: view.model.active };
          list = list.map((x) => (x.id === a.id ? { ...a, active: x.active } : x));
          paintSide();
          paintHead();
        }
      }
    } catch (e) {
      if (seq === loadSeq) fill(stageMsg, errorLine(e));
    } finally {
      if (seq === loadSeq) delete stage.dataset.state;
    }
  };

  const select = async (id: string | null) => {
    sel = id;
    paintList();
    if (!id) {
      view = null;
      mounted?.r.destroy();
      mounted = null;
      fill(stageMsg, icon("upload"), h("span", t("ui-avatar-start")));
      paintHead();
      paintSide();
      fill(runtimeBox);
      return;
    }
    try {
      view = await fetchView(id);
    } catch (e) {
      fill(stageMsg, errorLine(e));
      return;
    }
    paintHead();
    paintSide();
    await paintRuntime();
    await draw();
    paintSide();
  };

  ctx.on("avatar_changed", () => void api.get<AvatarInfo[]>("/v1/avatars").then((l) => {
    list = l;
    paintList();
  }));
  ctx.cleanup(() => {
    loadSeq++;
    mounted?.r.destroy();
    mounted = null;
  });

  const panels = h(
    "div.panels.av-grid",
    h("div.panel", { "data-id": "list" }, card(t("ui-avatar-list"), { icon: "character", cls: "scroll" }, writable ? drop : null, listEl)),
    h("div.panel.av-center", { "data-id": "stage" }, h("div.card.av-stage-card", head, runtimeBox, stage)),
    h("div.panel", { "data-id": "rig" }, card(t("ui-avatar-rig"), { icon: "sliders", cls: "scroll" }, side)),
  );
  const tabs = panelTabs(
    panels,
    [
      { id: "list", label: t("ui-avatar-list"), icon: "character" },
      { id: "stage", label: t("ui-avatar-preview"), icon: "play" },
      { id: "rig", label: t("ui-avatar-rig"), icon: "sliders" },
    ],
    sel ? "stage" : "list",
  );
  paintList();
  void select(sel);
  return {
    el: h("div.view.avatars", viewHead(t("ui-nav-avatars"), "spark", h("a.btn.quiet", { href: "#settings/avatar" }, icon("settings"), h("span", t("ui-avatar-settings")))), tabs, panels),
    update: (p) => {
      if (p[0] && p[0] !== sel) {
        void select(p[0]);
        tabs.querySelector<HTMLElement>('[data-id="stage"]')?.click();
      }
    },
  };
}
