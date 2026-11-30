// Models: providers with a status light each, the model routes and the
// profiles in use. Editing goes through the settings form for `llm.*`.

import { api } from "@shared/api";
import { debounce, fill, flash, h, input } from "@shared/dom";
import { fmtNumber, t } from "@shared/i18n";
import { act, badge, btn, card, dot, empty, errorLine } from "../components/controls";
import { type SettingsCtx, loadSettings, section } from "../components/schemaForm";
import { undoable } from "../components/undo";
import { icon } from "../icons";
import { can } from "../session";
import { type ViewCtx, type ViewResult, panelTabs, viewHead } from "../view";

type Json = any;

const ROUTES = ["chat", "background", "embedding", "vision", "transcription"];
const ROUTE_ICON: Record<string, string> = { chat: "chat", background: "memory", embedding: "search", vision: "image", transcription: "wave" };

export async function models(ctx: ViewCtx): Promise<ViewResult> {
  const s: SettingsCtx = await loadSettings(can("settings:write"));
  const lights = new Map<string, HTMLElement>();
  let checks: Record<string, { ok: boolean; error?: string }> = {};
  let checking = false;

  const light = (name: string) => {
    const r = checks[name];
    const el = dot(checking && !r ? "warn" : r ? (r.ok ? "ok" : "bad") : "off", r ? (r.ok ? t("ui-models-ok") : (r.error ?? t("ui-models-fail"))) : t("ui-models-unchecked"));
    el.classList.add("light");
    if (checking && !r) el.classList.add("checking");
    return el;
  };
  const paintLights = () => {
    for (const [name, host] of lights) fill(host, light(name), checks[name] && !checks[name].ok ? h("span.light-err", checks[name].error ?? "") : null);
  };

  const checkBtn = btn(t("ui-models-check"), "refresh", () => runCheck(), { kind: "primary" });
  const runCheck = async () => {
    checking = true;
    checks = {};
    paintLights();
    checkBtn.dataset.state = "busy";
    checkBtn.setAttribute("disabled", "");
    try {
      const res = await api.get<{ providers: Json[] }>("/v1/models/check");
      for (const p of res.providers) checks[p.provider] = { ok: p.ok, error: p.error };
    } catch (e) {
      checkBtn.parentElement?.append(errorLine(e));
      delete checkBtn.dataset.state;
    } finally {
      checking = false;
      checkBtn.removeAttribute("disabled");
      paintLights();
    }
  };

  // providers
  const provHost = h("div.prov-list");
  const providerNames = () => Object.keys((s.doc.get("llm.providers") as object) ?? {});
  const paintProviders = () => {
    lights.clear();
    fill(
      provHost,
      providerNames().map((name) => {
        const lh = h("span.light-host");
        lights.set(name, lh);
        const used = ROUTES.filter((r) => (s.doc.get(`llm.${r}`) as Json)?.provider === name);
        const del =
          s.canWrite && !used.length
            ? btn(null, "trash", () => undoable(box, { label: name, commit: () => s.doc.commit([[`llm.providers.${name}`, undefined]]), onCommitted: () => providersChanged() }), { kind: "quiet", title: t("ui-delete") })
            : null;
        const box: HTMLElement = h(
          "div.prov",
          h("header.prov-h", lh, h("b", name), h("span.grow"), ...used.map((r) => h("span.route-tag", { title: t(`ui-models-route-${r}`) }, icon(ROUTE_ICON[r]))), del),
          section(s, `llm.providers.${name}`, { flat: true }),
        );
        return box;
      }),
      providerNames().length ? null : empty(t("ui-models-no-providers"), "models"),
    );
    paintLights();
  };
  const addName = input({ type: "text", placeholder: t("ui-models-provider-name"), class: "mono", pattern: "[a-z0-9_]+" });
  const addBtn = btn(t("ui-models-add-provider"), "plus", () => {
    const n = addName.value.trim().toLowerCase();
    if (!/^[a-z0-9_]+$/.test(n) || providerNames().includes(n)) return flash(addName, "shake");
    act(addBtn, async () => {
      await s.doc.commit([[`llm.providers.${n}`, { kind: "openai-compatible", base_url: "http://127.0.0.1:8080/v1", api_key: null, api_key_env: null, headers: {}, timeout_secs: 180, max_concurrency: 1 }]]);
      addName.value = "";
      providersChanged();
    }, addRow);
  }, { kind: "ghost" });
  const addRow = h("div.prov-add", h("span.lead.grow", icon("plus"), addName), addBtn);
  addName.addEventListener("keydown", (e) => e.key === "Enter" && addBtn.click());

  // routes
  const routesHost = h("div.routes");
  const paintRoutes = () => {
    const chat = s.doc.get("llm.chat") as Json;
    fill(
      routesHost,
      ROUTES.map((r) => {
        const sec = section(s, `llm.${r}`, { title: t(`ui-models-route-${r}`), seed: () => ({ provider: chat.provider, model: r === "embedding" || r === "transcription" ? "" : chat.model }) });
        sec.classList.add("route", `route-${r}`);
        sec.querySelector(".group-h")?.prepend(icon(ROUTE_ICON[r]));
        return sec;
      }),
    );
  };

  // profiles
  const profHost = h("div.profiles");
  const paintProfiles = async () => {
    try {
      const p = await api.get<Json>("/v1/models/profiles");
      const cp = p.chat.profile ?? {};
      const flag = (on: boolean, label: string) => h(`span.flag${on ? ".on" : ""}`, icon(on ? "check" : "x"), label);
      const prompt = h("pre.sys-prompt", { hidden: true }, cp.system_prompt ?? "");
      const showPrompt = btn(t("ui-models-system-prompt"), "down", () => {
        prompt.hidden = !prompt.hidden;
        showPrompt.classList.toggle("open", !prompt.hidden);
      }, { kind: "quiet" });
      fill(
        profHost,
        h(
          "div.prof",
          h("header.prof-h", icon("chat"), h("b", cp.name ?? cp.id ?? "–"), badge(cp.id ?? "", "accent"), h("span.grow"), h("span.mono.muted", `${p.chat.provider}/${p.chat.model}`)),
          h(
            "div.prof-nums",
            h("div", h("span.muted", t("ui-set-llm-chat-context-window")), h("b", fmtNumber(cp.context_window ?? 0))),
            h("div", h("span.muted", t("ui-set-llm-chat-max-output-tokens")), h("b", fmtNumber(cp.max_output_tokens ?? 0))),
            h("div", h("span.muted", t("ui-set-llm-chat-temperature")), h("b", cp.temperature === null || cp.temperature === undefined ? "–" : fmtNumber(cp.temperature))),
          ),
          h(
            "div.flags",
            flag(Boolean(cp.native_tools), t("ui-models-native-tools")),
            flag(Boolean(cp.json_mode), t("ui-models-json-mode")),
            flag(Boolean(cp.system_role), t("ui-models-system-role")),
            flag(Boolean(cp.strip_thinking), t("ui-models-strip-thinking")),
          ),
          showPrompt,
          prompt,
        ),
        h("div.prof.small", h("header.prof-h", icon("memory"), h("b", t("ui-models-route-background")), badge(p.background.profile ?? "", "muted"), h("span.grow"), h("span.mono.muted", `${p.background.provider}/${p.background.model}`))),
        h(
          "div.prof.small",
          h(
            "header.prof-h",
            icon("search"),
            h("b", t("ui-models-route-embedding")),
            h("span.grow"),
            p.embedding ? h("span.mono.muted", `${p.embedding.model}${p.embedding.dimensions ? ` · ${p.embedding.dimensions}d` : ""}`) : badge(t("ui-models-keywords"), "warn", "search"),
          ),
        ),
      );
    } catch (e) {
      fill(profHost, errorLine(e));
    }
  };

  let lastNames = providerNames().join(",");
  const providersChanged = () => {
    lastNames = providerNames().join(",");
    paintProviders();
    paintRoutes();
  };
  const refreshLater = debounce(() => {
    paintProfiles();
    runCheck();
  }, 600);
  const off = s.doc.onChange(() => {
    if (providerNames().join(",") !== lastNames) providersChanged();
    refreshLater();
  });
  ctx.cleanup(() => off());

  paintProviders();
  paintRoutes();
  await paintProfiles();
  runCheck();

  const panels = h(
    "div.panels.models-grid",
    h("div.panel", { "data-id": "providers" }, card(t("ui-models-providers"), { icon: "globe", cls: "fill scroll", actions: [checkBtn] }, provHost, s.canWrite ? addRow : null)),
    h("div.panel", { "data-id": "routes" }, card(t("ui-models-routes"), { icon: "models", cls: "fill scroll" }, routesHost)),
    h("div.panel", { "data-id": "profiles" }, card(t("ui-models-profiles"), { icon: "sliders", cls: "fill scroll" }, profHost)),
  );
  const tabs = panelTabs(panels, [
    { id: "providers", label: t("ui-models-providers"), icon: "globe" },
    { id: "routes", label: t("ui-models-routes"), icon: "models" },
    { id: "profiles", label: t("ui-models-profiles"), icon: "sliders" },
  ], ctx.params[0]);
  return { el: h("div.view.models", viewHead(t("ui-nav-models"), "models"), tabs, panels), update: () => undefined };
}
