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
- Content Security Policy: scripts and styles from the same origin only (inline styles are allowed, inline scripts are not), images from the same origin, `data:` and `blob:`, WebSocket to the same host. The novel part may also compile WebAssembly (`'wasm-unsafe-eval'`) for Cubism Core, which it loads from `/v1/live2d/core.js`.
- Files under `assets/` are cached for a year, so their names must carry a content hash (Vite does this). `index.html` is never cached.

The settings UI lives in `frontend/`. `npm run build` writes it to `modules/settings/ui/`, next to `modules/settings/oshi-module.toml`. For development, build once and link the module, so every later build shows up on reload:

```
cd frontend && npm ci && npm run build
oshi module install ./modules/settings --link
```

`npm run dev` serves it with hot reload on port 5173 and proxies `/v1` to the engine on 7420. The release builds the same files and packs them as `settings-<version>-any.tar.gz` for the store.

The novel part keeps its source in `modules/novel/web/`; its `npm run build` writes `modules/novel/ui/` (not in git). `.github/scripts/build_uis.sh` builds `frontend/` and every `modules/*/web` that has a `package.json`, in CI and in the release. What the novel client reads and sends is in `novel.md`.

Everything the UI does goes through the public API, so anything in the UI can also be done with the CLI. `frontend/` is Vite + TypeScript with no framework.

## Screen ratios

Every view is designed for two ratios first: 16:9 (desktop and TV) and 1:2 (phone in portrait). Neither is a squeezed version of the other. Other sizes fall between the two layouts; switch on aspect ratio (`@media (min-aspect-ratio: 1/1)`), not on width alone.

| View | 16:9 | 1:2 |
|---|---|---|
| Settings | icon rail on the left, content in columns using the full width, forms fit without page scroll | bottom tab bar, one column, primary actions in thumb reach |
| Chat | conversation plus a side panel with her presence, mood and day | conversation full height, her status in the header |
| Novel | scene full width, character centered, dialogue box across the bottom third; places and backlog in a side panel that the stage makes room for | scene cropped to portrait, character larger, dialogue at the bottom in thumb reach; places and backlog as bottom sheets |

Use the whole space. No centered narrow column on wide screens, no decorative hero blocks.

## Look

- Minimal, rounded (radius tokens `--r-s`, `--r-m`, `--r-l`), modern system font stack.
- No decorative animation. Short transitions (150 to 250 ms) that show what changed are wanted: a deleted row collapsing, a saved check fading in, a toggle knob sliding, a bar growing to its new value. Nothing loops. `prefers-reduced-motion` turns them all off.
- Three themes from the same tokens: `dark`, `oled` (pure black background, for OLED screens), `light`. The theme is stored in `localStorage` under `oshi.theme` and set as `data-theme` on `<html>`. Each part reads the same key, so the theme carries over between parts on the same domain. Without a stored choice the browser's light or dark preference picks one.

## Behaviour

- Every control shows what it does with an icon or a preview, not with help text.
- After an action the result is visible in place: a saved field shows its saved state, a deleted row offers undo in the same spot.
- Follow-up actions sit next to the thing they act on, so the eyes do not travel.
- A setting that comes from the env file is shown locked, with a marker that it is set in `.env` (see `configuration.md`). Changes apply when saved; only `server.bind` asks for a restart.
- Every string comes from `GET /v1/i18n/{locale}` (`locales/<lang>/ui.ftl`). No hard-coded text. `ui-locale` in that file is the tag used for dates and numbers, so they match the language of the strings.

For each screen, the design answers four questions without words: what can I do here, what happens if I do it, what changed after I did it, and how do I go back. In the settings UI that means:

| Situation | What the user sees |
|---|---|
| Field saved | a green check pops in next to the field and fades; a dot on the label marks a value that differs from the default, with a reset arrow next to it |
| Field refused | the field shakes, turns red, shows the error under it; switches and pickers jump back, typed values stay with a revert button |
| Set in `.env` | the field is read-only with a lock badge; hovering shows the variable name |
| Needs a restart | only `server.bind`; a restart badge on the label and a notice under the field after saving |
| Delete | the row turns into an undo bar with a shrinking strip; the `DELETE` goes out when the strip runs out, or at once when leaving the view |
| Switch | the knob moves at once and slides back if the engine refuses |
| Busy | the control dims while the request runs |
| Live data | countdowns tick every second; a now marker moves along the day timeline |

## Settings part

`frontend/src/` holds the shell (`main.ts`), the API client (`api.ts`, including the event stream and media blobs), small helpers (`dom.ts`, `i18n.ts`, `theme.ts`, `icons.ts`) and:

- `components/`: toggle, segmented control and tri-state feature switch, buttons with busy and done states, inline confirm, badges and chips, countdown and relative time, undoable delete, meters and the mood face, the day timeline and agenda, a text editor with saved state, the password field with its strength meter, popovers, and the forms built from a schema (`schemaForm.ts` for engine settings, `moduleForm.ts` for module settings).
- `views/`: one file per view.

| View | Hash | Shows |
|---|---|---|
| Overview | `#overview` | mood face and emotion bars, what she is doing with a countdown, presence per platform, connected modules, the reply queue with countdowns, recent watcher incidents, the day timeline with a now marker |
| Character | `#character` | personality editor, profile form (`character.*` from the schema), day plan for any date, photo album |
| Users | `#users/<id>` | people with role and linked platforms, pending users with approve and deny, one person's linked accounts, link codes, features, relationship and her notes |
| Memory | `#memory` | short memory editor, long memory search with kind filters and a recall test, opinions with score bars and lock timers |
| Models | `#models` | providers with status lights, the five model routes, the profiles in use |
| Modules | `#modules/<id>` | installed modules with status, switches, update, rollback and remove, settings from the module schema, the store |
| Access | `#keys` | web logins and API keys |
| Updates | `#updates` | core version and release, the two update switches and channel, which modules follow the next core, backups |
| Watcher | `#watcher/<kind>` | incidents with a per-kind count, filterable |
| Settings | `#settings/<section>` | every other setting by section, with search |

The 16:9 layout puts an icon rail on the left (views, then links to the other installed parts from `GET /v1/ui`, then theme and account at the bottom) and shows a view's panels side by side. The 1:2 layout has a bottom tab bar with four views and a "more" sheet for the rest, the parts, the theme and the account. Views with several panels get tabs at the top; list and detail views show the list first and the detail with a back button. Add buttons float above the tab bar.

Settings forms read `GET /v1/settings/schema`, `GET /v1/settings` and `GET /v1/settings/locked`. Each field saves on its own: the UI reads the current config, changes only that path, and sends the whole config back with `PUT /v1/settings`, one save at a time. `locked_ignored` and `restart_required` in the answer are shown on the field. The character profile uses the same form against `GET`/`PUT /v1/character/profile`; module settings send only the changed key to `PUT /v1/modules/{id}/settings`. Secrets come back as `••••`; the field stays empty and keeps the stored value until something new is typed.

Live updates come from the event stream: `emotion_changed`, `presence`, `module_status`, `watcher_incident` and `update_status`. The queue is polled every 4 seconds. A dot on the account avatar shows whether the stream is connected.

## Novel part

`modules/novel/web/` is Vite + TypeScript with no framework, like `frontend/`. It copies the few helpers it needs instead of importing from `frontend/`, so either build works alone in CI. Its only runtime dependencies are `pixi.js` 8, `@pixi/sound` (a peer of the Live2D library) and `untitled-pixi-live2d-engine`, all in a chunk that loads only when her model is shown. The files, the Live2D loading and what each screen shows are in `novel.md` (The novel UI part).

| Situation | What the user sees |
|---|---|
| She is elsewhere | a pill with her place and activity; a walk button on it when her scene is open to the user |
| Moving | the old background crossfades into the new one; she fades in or out in place |
| Her line | typed out at her typing pace; a tap shows the rest; an arrow when more lines wait |
| She cannot hear | the receipt notice appears above the input, with an hourglass |
| Move refused | the place card shakes and a red notice appears above the input |
| Sent | the line moves into the dialogue box under a "You" plate |
| Event stream down | the dot on the menu button turns grey; the state is fetched again on reconnect |

Themes style the dialogue box, panels and menus; the scene keeps its own colours. On the part's own domain the menu links only to parts that have their own URL, since the paths of the main domain are not served there.

## Login

Logins are built into the engine (`api.md`, Logins). A part signs in with `POST /v1/auth/login` and keeps the returned token in `localStorage` under `oshi.key`, the same key an API key pasted by hand goes in. Parts on one domain share it. A part on its own domain has its own storage, so it signs in once more there. `GET /v1/auth/me` tells who is signed in and when the session ends; `POST /v1/auth/logout` signs out. A 401 means the session is over and the login screen comes back. A 429 means too many wrong passwords; the message says how long to wait.

The login screen has the username and password form on the left (on top in portrait) and the API key form beside it (folded under a button in portrait), with a terminal snippet of `oshi key create`. A 429 shows the wait with a countdown bar and keeps the button off until it runs out. The account button at the bottom of the rail (in the "more" sheet in portrait) shows who is signed in and until when, changes the password (`POST /v1/auth/password`) and signs out.

On first start no login exists and `GET /v1/auth/setup` answers `{"needed": true}`. The settings part then shows the setup screen: the setup code from the engine log (or `oshi init`), a username and a password of at least 8 characters. `POST /v1/auth/setup` creates the owner login and signs in. The screen has two numbered steps that turn green when filled, a code box that formats `XXXX-XXXX` while typing, a strength bar under the password, and terminal snippets showing where the code appears: the `oshi serve` log line, the `oshi init` output and `<data>/run/setup-code`.

The test login is `admin` / `admin` (owner). `oshi init --test-login` creates it, or `oshi login add admin --password admin --level owner` on a running engine. The API refuses passwords under 8 characters; only the CLI can set a short one, and it warns when it does.

Pasting an API key still works, for keys made with `oshi key create`.
