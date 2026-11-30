# Frontend

One web UI, served by the engine on one domain. It has three parts:

| Part | Path | Built from |
|---|---|---|
| Chat | `/` | `webchat` module |
| Novel mode | `/novel/` | `novel` module (Live2D runs inside it) |
| Settings | `/settings/` | `frontend/` in this repository, shipped as the `settings` module |

Chat, novel and settings can each be served on their own domain or subdomain instead (`OSHI_CHAT_URL`, `OSHI_NOVEL_URL`, `OSHI_SETTINGS_URL`, see `deployment.md`). A part on its own domain is served at that domain's root, still talks to the same API, and links to the other parts by their configured URLs. Each part must therefore work standalone: no shared global state between parts except the API session.

## Serving

Each part is a module with a `[ui]` section in its manifest: route, entry file, and whether it may run on its own domain (`modules.md`). The engine serves the enabled ones itself; the routes, headers and caching are in `api.md` (Web UI). A part's build must work at its route and at the root of its own domain without a rebuild, so:

- Build with relative asset paths (`base: "./"` in Vite).
- Route on the client with the hash (`#users`, `#memory/123`). Paths without a file extension fall back to `index.html`, but a part cannot know whether it sits at `/settings/` or `/`, so the hash is the reliable way.
- Call the API same-origin at `/v1/...` (an absolute path). The event stream is `ws(s)://<location.host>/v1/events`.
- Find the other parts with `GET /v1/ui` and link to their `url`.
- Content Security Policy: scripts and styles from the same origin only (inline styles are allowed, inline scripts are not), images from the same origin, `data:` and `blob:`, WebSocket to the same host.
- Files under `assets/` are cached for a year, so their names must carry a content hash (Vite does this). `index.html` is never cached.

The settings UI lives in `frontend/`. `npm run build` writes it to `modules/settings/ui/`, next to `modules/settings/oshi-module.toml`. For development, build once and link the module, so every later build shows up on reload:

```
cd frontend && npm ci && npm run build
oshi module install ./modules/settings --link
```

`npm run dev` serves it with hot reload on port 5173 and proxies `/v1` to the engine on 7420. The release builds the same files and packs them as `settings-<version>-any.tar.gz` for the store.

Everything the UI does goes through the public API, so anything in the UI can also be done with the CLI. `frontend/` is Vite + TypeScript with no framework.

## Screen ratios

Every view is designed for two ratios first: 16:9 (desktop and TV) and 1:2 (phone in portrait). Neither is a squeezed version of the other. Other sizes fall between the two layouts; switch on aspect ratio (`@media (min-aspect-ratio: 1/1)`), not on width alone.

| View | 16:9 | 1:2 |
|---|---|---|
| Settings | icon rail on the left, content in columns using the full width, forms fit without page scroll | bottom tab bar, one column, primary actions in thumb reach |
| Chat | conversation plus a side panel with her presence, mood and day | conversation full height, her status in the header |
| Novel | scene full width, dialogue box along the bottom, character beside it | scene cropped to portrait, character centered, dialogue in the lower third |

Use the whole space. No centered narrow column on wide screens, no decorative hero blocks.

## Look

- Minimal, rounded (radius tokens `--r-s`, `--r-m`, `--r-l`), modern system font stack.
- No animations or transitions.
- Three themes from the same tokens: `dark`, `oled` (pure black background, for OLED screens), `light`. The theme is stored in `localStorage` and set as `data-theme` on `<html>`. Each part reads the same key, so the theme carries over between parts on the same domain.

## Behaviour

- Every control shows what it does with an icon or a preview, not with help text.
- After an action the result is visible in place: a saved field shows its saved state, a deleted row offers undo in the same spot.
- Follow-up actions sit next to the thing they act on, so the eyes do not travel.
- A setting that comes from the env file is shown locked, with a marker that it is set in `.env` (see `configuration.md`). Settings never ask for a restart; changes apply when saved.
- Every string comes from `GET /v1/i18n/{locale}` (`locales/<lang>/ui.ftl`). No hard-coded text.

## Login

Logins are built into the engine (`api.md`, Logins). A part signs in with `POST /v1/auth/login` and keeps the returned token in `localStorage` under `oshi.key`, the same key an API key pasted by hand goes in. Parts on one domain share it. A part on its own domain has its own storage, so it signs in once more there. `GET /v1/auth/me` tells who is signed in and when the session ends; `POST /v1/auth/logout` signs out. A 401 means the session is over and the login screen comes back. A 429 means too many wrong passwords; the message says how long to wait.

On first start no login exists and `GET /v1/auth/setup` answers `{"needed": true}`. The settings part then shows the setup screen: the setup code from the engine log (or `oshi init`), a username and a password of at least 8 characters. `POST /v1/auth/setup` creates the owner login and signs in.

The test login is `admin` / `admin` (owner). `oshi init --test-login` creates it, or `oshi login add admin --password admin --level owner` on a running engine. The API refuses passwords under 8 characters; only the CLI can set a short one, and it warns when it does.

Pasting an API key still works, for keys made with `oshi key create`.
