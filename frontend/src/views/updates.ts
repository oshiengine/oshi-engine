// Updates: core version, the release on offer, the two update switches,
// which modules can follow, and the backups.

import { ApiError, api } from "@shared/api";
import { copyText, expand, fill, h } from "@shared/dom";
import { fmtBytes, fmtDate, fmtDateTime, t } from "@shared/i18n";
import { act, badge, btn, card, empty, errorLine } from "../components/controls";
import { type SettingsCtx, field, loadSettings } from "../components/schemaForm";
import { ago } from "../components/time";
import { icon } from "../icons";
import { can } from "../session";
import { type ViewCtx, type ViewResult, panelTabs, viewHead } from "../view";

type Json = any;

const COMPAT_ICON: Record<string, [string, "ok" | "accent" | "info" | "warn"]> = {
  installed: ["check", "ok"],
  store: ["updateArrow", "accent"],
  linked: ["link", "info"],
  left_behind: ["alert", "warn"],
};

const STEPS = ["downloading", "restarting", "done"];

export async function updates(ctx: ViewCtx): Promise<ViewResult> {
  const s: SettingsCtx | null = can("settings:read") ? await loadSettings(can("settings:write")) : null;
  const coreHost = h("div.core");
  const compatHost = h("div.compat");
  const backupsHost = h("div.backups");
  const progress = h("div.upd-steps", { hidden: true });
  let info: Json = null;

  const paintProgress = (status: string, detail?: string) => {
    progress.hidden = false;
    const idx = STEPS.indexOf(status);
    fill(
      progress,
      ...STEPS.map((st, i) =>
        h(`div.upd-step${status === "failed" && i === Math.max(idx, 0) ? ".bad" : i < idx ? ".done" : i === idx ? ".cur" : ""}`, h("span.us-dot", icon(i < idx ? "check" : st === "downloading" ? "download" : st === "restarting" ? "power" : "check")), h("span", t(`ui-updates-step-${st}`))),
      ),
      status === "failed" ? h("div.err", icon("alert"), h("span", t("ui-updates-failed")), h("span.err-detail", detail ?? "")) : null,
    );
  };

  /** After a restart, waits for /health to report the new version, then reloads. */
  const waitForRestart = async (target: string) => {
    for (let i = 0; i < 120; i++) {
      await new Promise((r) => setTimeout(r, 2000));
      const hres = await api.publicGet<Json>("/health").catch(() => null);
      if (hres?.version === target) {
        paintProgress("done");
        setTimeout(() => location.reload(), 1200);
        return;
      }
    }
  };

  const apply = async (b: HTMLElement, confirm: boolean) => {
    const host = coreHost.querySelector<HTMLElement>(".apply-host")!;
    host.querySelector(".left-behind")?.remove();
    await act(b, async () => {
      try {
        const r = await api.post<Json>("/v1/updates/apply", confirm ? { confirm_left_behind: true } : {});
        paintProgress("downloading");
        b.setAttribute("disabled", "");
        waitForRestart(r.version);
      } catch (e) {
        if (e instanceof ApiError && e.status === 409 && info?.blocked_by?.length && !confirm) {
          const lb: HTMLElement = h(
            "div.left-behind",
            h("div.lb-h", icon("alert"), h("b", t("ui-updates-left-behind", { version: info.latest.version }))),
            ...info.blocked_by.map((m: Json) =>
              h("div.lb-row", icon("box"), h("b", m.module), h("span.mono.muted", m.installed), badge(t("ui-needs-core-range", { range: m.needs ?? "?" }), "warn", "lock"), h("span.grow"), badge(t("ui-updates-will-hold"), "muted", "pause")),
            ),
            h(
              "div.lb-actions",
              btn(t("ui-cancel"), "x", () => lb.remove(), { kind: "ghost" }),
              btn(t("ui-updates-apply-anyway"), "download", (ev) => apply(ev.currentTarget as HTMLElement, true), { kind: "danger" }),
            ),
          );
          host.append(lb);
          expand(lb);
          return;
        }
        throw e;
      }
    }, host);
  };

  const loadInfo = async (b?: HTMLElement) => {
    const run = async () => {
      info = await api.get<Json>("/v1/updates");
      const latest = info.latest;
      const notes = latest?.notes ? h("pre.notes", { hidden: true }, latest.notes) : null;
      const notesBtn = notes ? btn(t("ui-updates-notes"), "down", () => (notes.hidden = !notes.hidden), { kind: "quiet" }) : null;
      fill(
        coreHost,
        h(
          "div.ver-pair",
          h("div.ver", h("span.muted", t("ui-updates-current")), h("b.ver-n", info.current)),
          h("span.ver-arrow", icon("right")),
          latest
            ? h("div.ver.new", h("span.muted", t("ui-updates-latest")), h("b.ver-n", latest.version), latest.prerelease ? badge(t("ui-updates-prerelease"), "warn") : null, latest.published_at ? h("span.muted", fmtDate(latest.published_at)) : null)
            : h("div.ver.same", h("span.muted", t("ui-updates-latest")), h("b.ver-n", icon("check")), h("span.muted", t("ui-updates-up-to-date"))),
        ),
        h("div.apply-host", latest && can("system:update") ? btn(t("ui-updates-apply", { version: latest.version }), "download", (ev) => apply(ev.currentTarget as HTMLElement, false), { kind: "primary" }) : null, notesBtn, notes, progress),
        info.auto_waits_for?.length ? h("div.waits", icon("hourglass"), h("span", t("ui-updates-auto-waits")), ...info.auto_waits_for.map((m: string) => badge(m, "warn", "box"))) : null,
      );
      fill(
        compatHost,
        info.modules?.length
          ? info.modules.map((m: Json) => {
              const [ic, kind] = COMPAT_ICON[m.status] ?? ["box", "muted"];
              return h(
                `div.compat-row.st-${m.status}`,
                h(`span.c-ic.${kind}`, icon(ic)),
                h("b", m.module),
                h("span.mono.muted", m.installed),
                m.release ? h("span.mono", icon("right"), m.release) : null,
                h("span.grow"),
                badge(t(`ui-compat-${m.status.replace(/_/g, "-")}`), kind, undefined, m.error ?? m.needs ?? ""),
              );
            })
          : empty(latest ? t("ui-updates-no-modules") : t("ui-updates-compat-later"), "box"),
      );
    };
    try {
      if (b) await act(b, run, coreHost.parentElement ?? undefined);
      else await run();
    } catch (e) {
      fill(coreHost, h("div.ver-pair", h("div.ver", h("span.muted", t("ui-updates-current")), h("b.ver-n", (await api.publicGet<Json>("/health").catch(() => ({ version: "?" }))).version))), errorLine(e));
    }
  };

  // modules waiting for a newer core, from the store info
  const needsHost = h("div.needs");
  const loadNeeds = async () => {
    const res = await api.get<Json>("/v1/modules").catch(() => ({ installed: [] }));
    const rows = res.installed.filter((x: Json) => x.module.store?.needs_core || x.module.installed.held);
    fill(
      needsHost,
      rows.map((x: Json) => {
        const m = x.module;
        return h(
          "div.compat-row",
          h("span.c-ic.warn", icon(m.installed.held ? "pause" : "lock")),
          h("b", m.manifest.module.name || m.installed.id),
          h("span.mono.muted", m.installed.current),
          m.store?.needs_core ? h("span.mono", icon("right"), m.store.needs_core.version) : null,
          h("span.grow"),
          m.installed.held ? badge(t("ui-mod-held", { core: m.installed.held.core }), "warn", "pause") : null,
          m.store?.needs_core ? badge(t("ui-needs-core", { core: m.store.needs_core.core }), "warn", "lock", m.store.needs_core.engine) : null,
        );
      }),
    );
  };

  const loadBackups = async () => {
    try {
      const list = await api.get<Json[]>("/v1/updates/backups");
      fill(
        backupsHost,
        list.length
          ? list.map((b) => {
              const cmd = `oshi update restore ${b.path}`;
              const cp = btn(null, "copy", () => copyText(cmd, cp), { kind: "quiet", title: t("ui-updates-restore-copy") });
              return h(
                "div.backup-row",
                h("span.c-ic.info", icon("save")),
                h("div.br-main", h("div", h("b", b.version), " ", badge(b.label, "muted")), h("div.muted", { title: fmtDateTime(b.created_at) }, ago(b.created_at), " · ", fmtBytes(b.size_bytes))),
                h("code.br-path", { title: b.path }, icon("terminal"), cmd),
                cp,
              );
            })
          : empty(t("ui-updates-no-backups"), "save"),
      );
    } catch (e) {
      fill(backupsHost, errorLine(e));
    }
  };

  const checkBtn = btn(t("ui-updates-check"), "refresh", (ev) => loadInfo(ev.currentTarget as HTMLElement), { kind: "ghost" });
  await Promise.all([loadInfo(), loadBackups(), loadNeeds()]);

  ctx.on("update_status", (e) => {
    if (e.component !== "engine") return;
    paintProgress(String(e.status), e.detail ? String(e.detail) : undefined);
    if (e.status === "waiting") paintProgress("downloading");
  });

  const switches = s
    ? h(
        "div.switches",
        h("div.sw", h("span.sw-ic", icon("box")), field(s, "modules.auto_update", { label: t("ui-updates-modules-auto") })),
        h("div.sw", h("span.sw-ic", icon("power")), field(s, "updates.auto", { label: t("ui-updates-core-auto") })),
        h("div.sw", h("span.sw-ic", icon("globe")), field(s, "updates.channel")),
      )
    : empty(t("ui-error-forbidden"), "lock");

  const panels = h(
    "div.panels.upd-grid",
    h(
      "div.panel.stack",
      { "data-id": "core" },
      card(t("ui-updates-core"), { icon: "updates", cls: "core-card", actions: [checkBtn] }, coreHost),
      card(t("ui-updates-switches"), { icon: "sliders" }, switches),
    ),
    h("div.panel.stack", { "data-id": "modules" }, card(t("ui-updates-modules"), { icon: "modules", cls: "scroll" }, compatHost, needsHost)),
    h("div.panel", { "data-id": "backups" }, card(t("ui-updates-backups"), { icon: "save", cls: "fill scroll" }, backupsHost)),
  );
  const tabs = panelTabs(panels, [
    { id: "core", label: t("ui-updates-core"), icon: "updates" },
    { id: "modules", label: t("ui-updates-modules"), icon: "modules" },
    { id: "backups", label: t("ui-updates-backups"), icon: "save" },
  ], ctx.params[0]);
  return { el: h("div.view.updates", viewHead(t("ui-nav-updates"), "updates"), tabs, panels), update: () => undefined };
}
