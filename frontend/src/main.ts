import "./style.css";
import { ApiError, api, setToken, token } from "./api";
import { h } from "./dom";
import { loadLocale, t } from "./i18n";
import * as views from "./views";

type Theme = "dark" | "oled" | "light";
const THEMES: Theme[] = ["dark", "oled", "light"];
const THEME_ICON: Record<Theme, string> = { dark: "◐", oled: "●", light: "○" };

const pages: { id: string; icon: string; label: string; render: () => Promise<HTMLElement> }[] = [
  { id: "overview", icon: "◉", label: "ui-nav-overview", render: views.overview },
  { id: "character", icon: "✎", label: "ui-nav-character", render: views.character },
  { id: "users", icon: "☺", label: "ui-nav-users", render: views.users },
  { id: "memory", icon: "❖", label: "ui-nav-memory", render: views.memory },
  { id: "modules", icon: "▦", label: "ui-nav-modules", render: views.modules },
  { id: "keys", icon: "⚷", label: "ui-nav-keys", render: views.keys },
  { id: "watcher", icon: "⚠", label: "ui-nav-watcher", render: views.watcher },
];

function applyTheme(theme: Theme) {
  document.documentElement.dataset.theme = theme;
  localStorage.setItem("oshi.theme", theme);
}

function loginView(app: HTMLElement) {
  const input = h("input", { type: "password", placeholder: t("ui-login-key"), autocomplete: "off" }) as HTMLInputElement;
  const error = h("div.muted");
  const form = h(
    "form",
    h("div.big", t("ui-app-name")),
    input,
    error,
    h("button.btn", { type: "submit" }, t("ui-login")),
  );
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    setToken(input.value.trim());
    try {
      await api.get("/v1/status");
      render(app, "overview");
    } catch (err) {
      setToken(null);
      error.textContent = err instanceof Error ? err.message : String(err);
    }
  });
  app.replaceChildren(h("div.login", form));
  input.focus();
}

async function render(app: HTMLElement, current: string) {
  const theme = (localStorage.getItem("oshi.theme") as Theme) || "dark";
  const themeBtn = h("button", { title: t("ui-theme"), type: "button" }, THEME_ICON[theme]);
  themeBtn.addEventListener("click", () => {
    const next = THEMES[(THEMES.indexOf((document.documentElement.dataset.theme as Theme) ?? "dark") + 1) % THEMES.length];
    applyTheme(next);
    themeBtn.textContent = THEME_ICON[next];
  });
  const rail = h(
    "nav.rail",
    ...pages.map((p) => {
      const b = h("button", { title: t(p.label), "aria-current": p.id === current ? "page" : false, type: "button" }, p.icon);
      b.addEventListener("click", () => {
        location.hash = p.id;
      });
      return b;
    }),
    h("div.spacer"),
    themeBtn,
  );
  const main = h("main", h("div.muted", t("ui-loading")));
  app.replaceChildren(rail, main);
  const page = pages.find((p) => p.id === current) ?? pages[0];
  try {
    main.replaceChildren(await page.render());
  } catch (err) {
    if (err instanceof ApiError && err.status === 401) {
      setToken(null);
      loginView(app);
      return;
    }
    main.replaceChildren(h("div.card", err instanceof Error ? err.message : String(err)));
  }
}

async function start() {
  applyTheme((localStorage.getItem("oshi.theme") as Theme) || "dark");
  await loadLocale(navigator.language.split("-")[0] || "en").catch(() => undefined);
  const app = document.getElementById("app")!;
  const route = () => (token() ? render(app, location.hash.slice(1) || "overview") : loginView(app));
  window.addEventListener("hashchange", route);
  await route();
}

start();
