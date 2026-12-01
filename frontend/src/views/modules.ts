// Modules: what is installed, its settings, and the store.

import { api, qs } from "@shared/api";
import { debounce, fill, flash, h, input } from "@shared/dom";
import { t } from "@shared/i18n";
import { act, badge, btn, card, confirmButton, dot, empty, errorLine, moduleProblemText, toggle } from "../components/controls";
import { moduleForm } from "../components/moduleForm";
import { icon } from "../icons";
import { can } from "../session";
import { type ViewCtx, type ViewResult, panelTabs, viewHead } from "../view";

type Json = any;

const KIND_ICON: Record<string, string> = { platform: "chat", tool: "malformed_tool_call", ui: "part", novel: "novel", other: "box" };

export function semverCmp(a: string, b: string): number {
  const pa = a.split("-")[0].split(".").map(Number);
  const pb = b.split("-")[0].split(".").map(Number);
  for (let i = 0; i < 3; i++) if ((pa[i] ?? 0) !== (pb[i] ?? 0)) return (pa[i] ?? 0) - (pb[i] ?? 0);
  return a.includes("-") === b.includes("-") ? 0 : a.includes("-") ? -1 : 1;
}

/** Lowest core version a range like ">=0.4.0, <0.6" accepts. */
export function minCore(range: string): string | null {
  const m = /(?:>=|\^|~|=)?\s*(\d+\.\d+(?:\.\d+)?)/.exec(range ?? "");
  return m ? m[1] : null;
}

function statusDot(status: string): HTMLElement {
  const s = ["running", "active"].includes(status)
    ? "ok"
    : ["starting", "held"].includes(status)
      ? "warn"
      : ["disabled", "stopped"].includes(status)
        ? "off"
        : "bad";
  return dot(s, t(`ui-mod-status-${status.replace(/_/g, "-")}`));
}

function updateAvailable(m: Json): string | null {
  const c = m.store?.compatible;
  return c && semverCmp(c, m.installed.current) > 0 ? c : null;
}

/** URL the engine serves an extension file at: `/v1/ui/<part>/ext/<module>/<path in files>`. */
function extFileUrl(m: Json, file: string): string {
  const ext = m.manifest.extension;
  const base = String(ext.files ?? "").replace(/\/+$/, "");
  const rel = base && file.startsWith(`${base}/`) ? file.slice(base.length + 1) : file;
  return `/v1/ui/${encodeURIComponent(ext.extends)}/ext/${encodeURIComponent(m.installed.id)}/${rel.split("/").map(encodeURIComponent).join("/")}`;
}

const ATTACH_ICON: Record<string, string> = { image: "image", audio: "mic" };

/** Small counts for the list: themes, stickers, attachment kinds. */
function extSummary(m: Json): HTMLElement | null {
  const ext = m.manifest.extension;
  if (!ext) return null;
  return h(
    "span.ext-sum",
    { title: t("ui-ext-adds-to", { part: ext.extends }) },
    ext.themes?.length ? h("span", icon("palette"), String(ext.themes.length)) : null,
    ext.stickers?.length ? h("span", icon("sticker"), String(ext.stickers.length)) : null,
    ...(ext.attachments ?? []).map((a: string) => h("span", icon(ATTACH_ICON[a] ?? "box"))),
  );
}

/** What an extension module adds: theme swatches, the stickers, attachment kinds. */
function extAdds(m: Json): HTMLElement | null {
  const ext = m.manifest.extension;
  if (!ext) return null;
  const lines: HTMLElement[] = [h("div.ext-line", icon("part"), h("span", t("ui-ext-adds-to", { part: ext.extends })))];
  if (ext.themes?.length) {
    // Theme CSS stays inside a shadow root so it cannot restyle this page.
    const host = h("span.ext-themes");
    const root = host.attachShadow({ mode: "open" });
    // a constructed sheet, since the page's CSP blocks <style> elements
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(
      ":host{display:inline-flex;flex-wrap:wrap;gap:6px}.sw{display:inline-flex;align-items:center;gap:6px;padding:3px 10px 3px 3px;border-radius:999px;background:var(--raised,#8882);color:var(--text,inherit);font:12.5px system-ui,sans-serif}.sw i{width:22px;height:22px;border-radius:50%;background:linear-gradient(135deg,var(--bubble-her,#ccc) 0 50%,var(--bubble-me,#888) 50%);box-shadow:0 0 0 1px var(--line,#8884)}",
    );
    root.adoptedStyleSheets = [sheet];
    for (const th of ext.themes) {
      root.append(h("link", { rel: "stylesheet", href: extFileUrl(m, th.css) }));
      root.append(h("span.sw", { "data-theme": th.id, title: `${th.name || th.id} · ${th.scheme}` }, h("i"), th.name || th.id));
    }
    lines.push(h("div.ext-line", icon("palette"), host));
  }
  if (ext.stickers?.length) {
    lines.push(
      h(
        "div.ext-line",
        icon("sticker"),
        h("span.count", String(ext.stickers.length)),
        h("span.ext-stickers", ...ext.stickers.slice(0, 16).map((s: Json) => h("img", { src: extFileUrl(m, s.file), alt: s.emoji, title: s.emoji, loading: "lazy" }))),
      ),
    );
  }
  if (ext.attachments?.length) {
    lines.push(h("div.ext-line", ...ext.attachments.map((a: string) => badge(t(`ui-ext-attach-${a}`), "info", ATTACH_ICON[a] ?? "box"))));
  }
  return h("div.ext-adds", ...lines);
}

function modBadges(m: Json): HTMLElement[] {
  const out: HTMLElement[] = [];
  if (m.installed.held) out.push(badge(t("ui-mod-held", { core: m.installed.held.core }), "warn", "pause"));
  if (m.store?.needs_core) out.push(badge(t("ui-needs-core", { core: m.store.needs_core.core }), "warn", "lock", `${m.store.needs_core.version} · ${m.store.needs_core.engine}`));
  const up = updateAvailable(m);
  if (up) out.push(badge(up, "accent", "updateArrow", t("ui-mod-update-to", { version: up })));
  if (m.installed.source?.link) out.push(badge(t("ui-mod-linked"), "info", "link"));
  if (m.missing_settings?.length) out.push(badge(t("ui-mod-configure"), "bad", "sliders"));
  if (m.store?.error) out.push(badge(t("ui-mod-store-error"), "bad", "offline", m.store.error));
  return out;
}

export async function modules(ctx: ViewCtx): Promise<ViewResult> {
  const manage = can("modules:manage");
  let list: Json[] = [];
  let selected: string | null = ctx.params[0] ?? null;
  const listEl = h("div.mod-list");
  const detailEl = h("div.mod-detail");
  const root = h("div.view.modules");

  const load = async () => {
    const res = await api.get<Json>("/v1/modules");
    list = res.installed;
  };

  const paintList = () => {
    fill(
      listEl,
      list.length
        ? list.map(({ module: m, connected }) => {
            const id = m.installed.id;
            const tg = toggle(m.installed.enabled, async (on) => {
              await api.post(`/v1/modules/${encodeURIComponent(id)}/${on ? "enable" : "disable"}`);
              await refresh(id !== selected);
            }, { disabled: !manage, label: t("ui-mod-enabled") });
            return h(
              `div.mod-row${id === selected ? ".sel" : ""}`,
              h(
                "a.mod-main",
                { href: `#modules/${id}` },
                statusDot(m.status),
                h("span.mod-ic", icon(m.manifest.extension ? "puzzle" : (KIND_ICON[m.manifest.module.kind] ?? "box"))),
                h("span.mod-name", h("b", m.manifest.module.name || id), h("span.muted.mono", `${m.installed.current}`), connected ? h("span.conn", { title: t("ui-mod-connected") }, icon("online")) : null),
                h("span.mod-badges", extSummary(m), ...modBadges(m)),
              ),
              tg,
            );
          })
        : empty(t("ui-modules-none"), "box"),
    );
  };

  let headHost: HTMLElement | null = null;
  const paintDetail = async (formToo = true) => {
    root.dataset.detail = String(Boolean(selected));
    const entry = list.find((x) => x.module.installed.id === selected);
    if (!entry) {
      headHost = null;
      fill(detailEl, empty(t("ui-modules-pick"), "modules"));
      return;
    }
    if (!formToo && headHost?.isConnected) {
      fill(headHost, headCard(entry.module, entry.failing));
      return;
    }
    const m = entry.module;
    const settingsHost = h("div.mod-settings", h("div.muted", t("ui-loading")));
    headHost = h("div.mod-head", headCard(m, entry.failing));
    fill(
      detailEl,
      h("div.ud-back", btn(t("ui-back"), "left", () => ctx.go("modules"), { kind: "quiet" })),
      headHost,
      card(t("ui-mod-settings"), { icon: "sliders", cls: "grow-card scroll" }, settingsHost),
    );
    try {
      fill(settingsHost, await moduleForm(m.installed.id, manage, () => refresh(false)));
    } catch (e) {
      fill(settingsHost, errorLine(e));
    }
  };

  const headCard = (m: Json, failing?: Json): HTMLElement => {
    const id = m.installed.id;
    const enc = encodeURIComponent(id);
    const up = updateAvailable(m);
    const actions = h("div.mod-actions");
    if (manage && (up || m.installed.held)) {
      const ub = btn(up ? t("ui-mod-update-to", { version: up }) : t("ui-mod-check-update"), "updateArrow", () =>
        act(ub, async () => {
          const r = await api.post<Json>(`/v1/modules/${enc}/update`);
          await refresh();
          if (r.resumed) flash(listEl, "restored");
        }, actions),
      { kind: "primary" });
      actions.append(ub);
    }
    if (manage && m.installed.previous && !m.installed.source?.link) {
      const rb = btn(t("ui-mod-rollback", { version: m.installed.previous }), "rollback", () => act(rb, async () => {
        await api.post(`/v1/modules/${enc}/rollback`);
        await refresh();
      }, actions));
      actions.append(rb);
    }
    if (manage) {
      actions.append(
        confirmButton(t("ui-mod-remove"), "trash", async () => {
          await api.del(`/v1/modules/${enc}`);
          selected = null;
          ctx.go("modules");
          await refresh();
        }, { confirmLabel: t("ui-mod-remove-confirm", { name: m.manifest.module.name || id }) }),
      );
    }
    const ui = m.manifest.ui;
    const part = ui ? h("a.btn.ghost", { href: ui.route === "/" ? "/" : `${ui.route}/`, target: "_blank", rel: "noopener" }, icon("external"), h("span", ui.route)) : null;
    return card(
        m.manifest.module.name || id,
        { icon: m.manifest.extension ? "puzzle" : (KIND_ICON[m.manifest.module.kind] ?? "box"), cls: "mod-card", actions: [statusDot(m.status), h("span.muted", t(`ui-mod-status-${m.status.replace(/_/g, "-")}`))] },
        h("p.mod-desc", m.manifest.module.description),
        h(
          "div.mod-facts",
          h("span", icon("box"), h("span.mono", `${id} ${m.installed.current}`)),
          h("span", { title: t("ui-mod-engine") }, icon("lock"), h("span.mono", m.manifest.module.engine)),
          m.installed.source?.kind ? h("span", icon(m.installed.source.link ? "link" : "download"), t(`ui-mod-source-${m.installed.source.kind}`)) : null,
          ...(m.manifest.module.platforms ?? []).map((p: string) => h("span", icon("chat"), p)),
          part,
        ),
        extAdds(m),
        h("div.mod-badges", ...modBadges(m)),
        failing ? h("div.err", { title: failing.detail ?? "" }, icon("alert"), h("span.err-detail", moduleProblemText(failing))) : null,
        m.installed.last_error && !m.missing_settings?.length ? h("div.err", icon("alert"), h("span.err-detail", m.installed.last_error)) : null,
        actions,
      );
  };

  const refresh = async (detail = true) => {
    await load();
    paintList();
    await paintDetail(detail);
  };

  // store
  const storeList = h("div.store-list");
  const q = input({ type: "search", placeholder: t("ui-store-search") });
  const loadStore = async () => {
    storeList.dataset.state = "busy";
    try {
      const entries = await api.get<Json[]>(`/v1/store${qs({ q: q.value.trim() })}`);
      fill(
        storeList,
        entries.length
          ? entries.map((e) => {
              const sm = e.module;
              const newest = [...(sm.releases ?? [])].sort((a: Json, b: Json) => semverCmp(b.version, a.version))[0];
              const needs = !e.compatible && newest ? minCore(newest.engine) : null;
              const actionHost = h("span.store-act");
              if (e.installed) {
                actionHost.append(
                  e.latest && semverCmp(e.latest, e.installed) > 0
                    ? badge(e.latest, "accent", "updateArrow")
                    : badge(t("ui-store-installed"), "ok", "check"),
                );
              } else if (!e.latest) {
                actionHost.append(badge(needs ? t("ui-needs-core", { core: needs }) : t("ui-store-no-build"), "warn", "lock", newest?.engine));
              } else if (manage) {
                const ib = h("button.btn.primary.install", { type: "button" }, icon("download", "i-idle"), icon("hourglass", "i-busy"), icon("check", "i-done"), h("span", t("ui-store-install"))) as HTMLButtonElement;
                ib.addEventListener("click", async () => {
                  ib.querySelector("span")!.textContent = t("ui-store-installing");
                  const ok = await act(ib, async () => {
                    await api.post("/v1/modules/install", { id: sm.id });
                    await refresh(false);
                  }, actionHost);
                  if (ok) {
                    ib.dataset.state = "done";
                    ib.disabled = true;
                    ib.querySelector("span")!.textContent = t("ui-store-installed");
                  } else ib.querySelector("span")!.textContent = t("ui-store-install");
                });
                actionHost.append(ib);
                if (needs) actionHost.append(badge(t("ui-needs-core", { core: needs }), "warn", "lock", newest?.engine));
              }
              return h(
                "div.store-row",
                h("span.mod-ic", icon(KIND_ICON[sm.kind] ?? "box")),
                h("div.store-main", h("div", h("b", sm.name || sm.id), " ", h("span.mono.muted", e.latest ?? newest?.version ?? "")), h("div.muted", sm.description)),
                actionHost,
              );
            })
          : empty(t("ui-store-empty"), "store"),
      );
    } catch (e) {
      fill(storeList, errorLine(e));
    } finally {
      delete storeList.dataset.state;
    }
  };
  q.addEventListener("input", debounce(loadStore, 350));

  await load();
  paintList();
  await paintDetail();
  loadStore();
  ctx.on("module_status", () => refresh(false));

  const panels = h(
    "div.panels.mod-grid",
    h("div.panel.mod-col", { "data-id": "installed" }, card(t("ui-modules-installed"), { icon: "modules", cls: "fill scroll", actions: [h("span.count", String(list.length))] }, listEl), detailEl),
    h("div.panel", { "data-id": "store" }, card(t("ui-nav-store"), { icon: "store", cls: "fill scroll" }, h("div.mem-tools", h("span.lead.grow", icon("search"), q)), storeList)),
  );
  const tabs = panelTabs(panels, [
    { id: "installed", label: t("ui-modules-installed"), icon: "modules" },
    { id: "store", label: t("ui-nav-store"), icon: "store" },
  ], ctx.params[0] === "store" ? "store" : "installed");
  root.append(viewHead(t("ui-nav-modules"), "modules"), tabs, panels);
  return {
    el: root,
    update: (params) => {
      selected = params[0] && params[0] !== "store" ? params[0] : null;
      paintList();
      paintDetail();
    },
  };
}
