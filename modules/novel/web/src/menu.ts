// Corner menu (the other parts, theme, sign out) and the small Live2D
// hint an owner sees while Cubism Core or a model is missing.

import { api, errorText } from "@shared/api";
import { flash, h } from "@shared/dom";
import { t } from "@shared/i18n";
import { linkableParts } from "@shared/parts";
import { closePopup, popup } from "@shared/popup";
import { themePicker } from "@shared/theme";
import type { Me, UiInfo } from "@shared/types";
import { icon } from "./icons";
import type { ActiveModel } from "./types";

const LICENSE_URL = "https://www.live2d.com/eula/live2d-proprietary-software-license-agreement_en.html";

/** A small panel under its button in the top corner. */
function popover(anchor: HTMLElement, content: HTMLElement, cls = "") {
  popup(anchor, () => {
    const el = h(`div.pop${cls ? `.${cls}` : ""}`, { role: "dialog" }, content);
    document.body.append(el);
    const r = anchor.getBoundingClientRect();
    el.style.top = `${r.bottom + 8}px`;
    el.style.right = `${Math.max(8, innerWidth - r.right)}px`;
    return { el, remove: () => el.remove() };
  });
}

const PART_ICON: Record<string, string> = { chat: "chat", settings: "settings", novel: "novel" };

function partLabel(id: string, module: string): string {
  return id === "chat" || id === "novel" || id === "settings" ? t(`novel-part-${id}`) : module;
}

export function settingsUrl(ui: UiInfo | null, hash = ""): string | null {
  const p = linkableParts(ui, "novel").find((x) => x.id === "settings");
  return p ? `${p.url}${hash}` : null;
}

export function menuButton(me: Me, ui: UiInfo | null, onLogout: () => void): { el: HTMLElement; setLive: (on: boolean) => void } {
  const who = me.login?.username ?? me.user?.display_name ?? me.name;
  const live = h("span.live", { "data-on": "false" });
  const btn = h("button.menu-btn", { type: "button", title: t("novel-menu"), "aria-label": t("novel-menu"), "aria-expanded": "false" }, icon("menu"), live);
  btn.addEventListener("click", () => {
    const parts = linkableParts(ui, "novel");
    const out = h("button.btn.danger.wide", { type: "button" }, icon("logout"), h("span", t("ui-logout")));
    out.addEventListener("click", () => {
      closePopup();
      onLogout();
    });
    popover(
      btn,
      h(
        "div.menu",
        h("div.menu-who", h("span.avatar", (who[0] ?? "?").toUpperCase()), h("div", h("b", who), h("small", t(`ui-level-${me.level}`)))),
        parts.length ? h("nav.menu-parts", ...parts.map((p) => h("a.part-link", { href: p.url }, icon(PART_ICON[p.id] ?? "part"), h("span", partLabel(p.id, p.module)), icon("external", "ext")))) : null,
        themePicker(),
        out,
      ),
      "menu-pop",
    );
  });
  return {
    el: btn,
    setLive: (on) => {
      live.dataset.on = String(on);
      btn.title = on ? t("novel-menu") : t("novel-reconnecting");
    },
  };
}

/** Owner and admin only: Core missing, or no model chosen. Hidden otherwise. */
export function live2dHint(onFetched: () => void): { el: HTMLElement; update: (me: Me, ui: UiInfo | null, info: ActiveModel | null) => void } {
  const el = h("button.l2d-hint", { type: "button", hidden: true, "aria-expanded": "false" });
  let state: { me: Me; ui: UiInfo | null; info: ActiveModel | null } | null = null;
  el.addEventListener("click", () => {
    if (!state?.info) return;
    const { ui, info } = state;
    const settings = settingsUrl(ui, "#settings/avatar");
    const settingsLink = settings ? h("a.btn.ghost", { href: settings }, icon("settings"), h("span", t("novel-live2d-settings")), icon("external", "ext")) : null;
    if (!info.core.installed) {
      const errs = h("div.errs");
      const fetchBtn = h("button.btn.primary", { type: "button" }, icon("download"), h("span", t("novel-live2d-fetch"))) as HTMLButtonElement;
      fetchBtn.addEventListener("click", async () => {
        fetchBtn.disabled = true;
        fetchBtn.dataset.state = "busy";
        try {
          await api.post("/v1/avatars/runtimes/cubism-core/fetch", { accept_license: true });
          fetchBtn.dataset.state = "done";
          closePopup();
          onFetched();
        } catch (e) {
          delete fetchBtn.dataset.state;
          fetchBtn.disabled = false;
          flash(fetchBtn, "shake");
          errs.replaceChildren(h("div.err", icon("alert"), h("span", errorText(e))));
        }
      });
      const license = h("a.btn.quiet", { href: LICENSE_URL, target: "_blank", rel: "noopener noreferrer" }, icon("external"), h("span", t("novel-live2d-license")));
      // the engine knows the current license link
      api.get<{ license_url?: string }>("/v1/avatars/runtimes/cubism-core").then(
        (c) => c.license_url && license.setAttribute("href", c.license_url),
        () => undefined,
      );
      popover(
        el,
        h("div.l2d-pop", h("div.l2d-pop-h", icon("spark"), h("b", t("novel-live2d-core"))), h("div.l2d-pop-row", license, fetchBtn), errs, settingsLink),
        "l2d-pop-w",
      );
    } else {
      popover(el, h("div.l2d-pop", h("div.l2d-pop-h", icon("spark"), h("b", t("novel-live2d-no-model"))), settingsLink), "l2d-pop-w");
    }
  });
  return {
    el,
    update(me, ui, info) {
      state = { me, ui, info };
      const admin = me.level === "admin" || me.level === "owner";
      const missing = info && info.enabled && (!info.core.installed || !info.model);
      el.hidden = !(admin && missing);
      if (el.hidden) return;
      el.title = info!.core.installed ? t("novel-live2d-no-model") : t("novel-live2d-core");
      el.replaceChildren(icon("spark"), icon(info!.core.installed ? "settings" : "download", "sub"));
    },
  };
}
