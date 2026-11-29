# Frontend

One web UI, served by the engine on one domain. It has three parts:

| Part | Path | Built from |
|---|---|---|
| Chat | `/` | `webchat` module |
| Novel mode | `/novel` | `novel` module (Live2D runs inside it) |
| Settings | `/settings` | `frontend/` in this repository |

Chat, novel and settings can each be served on their own domain or subdomain instead (`OSHI_CHAT_URL`, `OSHI_NOVEL_URL`, `OSHI_SETTINGS_URL`, see `deployment.md`). A part on its own domain is served at that domain's root, still talks to the same API, and links to the other parts by their configured URLs. Each part must therefore work standalone: no shared global state between parts except the API session.

Modules that ship UI declare it in their manifest (`[ui]`: route, entry file, whether it can run on its own domain). The engine mounts it next to the others. Status: today only the settings UI exists, served from `<data>/ui` at `/ui`; the shared shell and module UI mounting are on the roadmap.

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

The settings part asks for an API key today and keeps it in `localStorage`. A login module with username and password is planned; its test login is `admin` / `admin`. On a fresh Docker install the settings part opens a one-time setup screen to create the owner login.
