import "@shared/tokens.css";
import "@shared/base.css";
import "./style.css";
import { ApiError, api, errorText, setToken, setUnauthorizedHandler, token } from "@shared/api";
import { loadLocale, t } from "@shared/i18n";
import { forgetMedia } from "@shared/media";
import type { Me, UiInfo } from "@shared/types";
import { authScreen, blocked, setupFirst } from "./auth";
import { ChatView } from "./chat";
import { loadExtensions } from "./ext";
import { applyTheme, storedTheme } from "./theme";
import type { Chat, Presence, Session, SignupInfo } from "./types";

const app = document.getElementById("app")!;
let ui: UiInfo | null = null;
let signup: SignupInfo = { mode: "off", min_password: 8 };
let view: ChatView | null = null;

function show(el: HTMLElement, cls: string) {
  app.className = cls;
  app.replaceChildren(el);
}

function endChat() {
  view?.stop();
  view = null;
  forgetMedia();
}

/** `#signup/<code>` from an invite link. */
function inviteCode(): string | null {
  const m = /^#signup(?:\/([A-Za-z0-9-]*))?$/.exec(location.hash);
  return m ? (m[1] ?? "") : null;
}

function clearHash() {
  if (location.hash) history.replaceState(null, "", location.pathname + location.search);
}

async function logout() {
  await api.post("/v1/auth/logout").catch(() => undefined);
  setToken(null);
  endChat();
  showAuth(null);
}

function showAuth(current: Me | null) {
  endChat();
  document.title = t("chat-title");
  const code = inviteCode();
  show(
    authScreen({
      ui,
      signup,
      code: code || null,
      current,
      onDone: (s: Session) => {
        clearHash();
        void enter(Boolean(s.pending));
      },
      onContinue: () => {
        clearHash();
        void enter();
      },
    }),
    "auth-page",
  );
  if (code !== null && signup.mode !== "off") app.querySelector(".auth")?.setAttribute("data-show", "up");
}

function showBlocked(text: string, retry?: () => void) {
  endChat();
  show(blocked(text, () => void logout(), retry), "auth-page");
}

/** The webchat chat of this user, if one exists yet. */
async function findChat(me: Me): Promise<string | null> {
  const list = await api.get<Chat[]>("/v1/chats").catch(() => [] as Chat[]);
  const mine = list.filter((c) => c.platform === "webchat" && c.user_id === me.user_id);
  mine.sort((a, b) => Date.parse(b.last_message_at ?? "0") - Date.parse(a.last_message_at ?? "0"));
  return mine[0]?.id ?? null;
}

async function enter(justPending = false) {
  let me: Me;
  try {
    me = await api.get<Me>("/v1/auth/me");
  } catch (e) {
    if (e instanceof ApiError && e.status === 401) return;
    return showBlocked(errorText(e), () => void enter(justPending));
  }
  if (!me.user_id) return showBlocked(t("chat-no-user"));
  if (inviteCode() !== null) return showAuth(me);
  const [profile, presence, chatId] = await Promise.all([
    api.get<{ name: string; timezone?: string | null }>("/v1/character/profile").catch(() => ({ name: "", timezone: null })),
    api.get<Presence[]>("/v1/character/presence").catch(() => [] as Presence[]),
    findChat(me),
  ]);
  endChat();
  view = new ChatView({
    me,
    ui,
    name: profile.name || t("chat-her"),
    timezone: profile.timezone ?? null,
    presence: presence.find((p) => p.platform === "webchat") ?? null,
    chatId,
    pending: justPending || me.user?.enabled === false,
    onLogout: () => void logout(),
  });
  show(view.el, "chat-page");
}

async function boot() {
  void applyTheme(storedTheme());
  const lang = (navigator.language || "en").split("-")[0];
  const [, uiInfo, su] = await Promise.all([
    loadLocale(lang).catch(() => undefined),
    api.publicGet<UiInfo>("/v1/ui").catch(() => null),
    api.publicGet<SignupInfo>("/v1/auth/signup").catch(() => signup),
    loadExtensions(),
  ]);
  ui = uiInfo;
  signup = su;
  await applyTheme(storedTheme());
  setUnauthorizedHandler(() => {
    setToken(null);
    showAuth(null);
  });
  addEventListener("hashchange", () => {
    if (inviteCode() === null || app.querySelector(".auth")) return;
    if (token()) void enter();
    else showAuth(null);
  });
  if (token()) return enter();
  const setup = await api.publicGet<{ needed: boolean }>("/v1/auth/setup").catch(() => ({ needed: false }));
  if (setup.needed) return show(setupFirst(ui), "auth-page");
  showAuth(null);
}

void boot();
