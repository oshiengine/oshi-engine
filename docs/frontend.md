# Frontend

One web UI, served by the engine on one domain. It has three parts:

| Part | Path | Built from |
|---|---|---|
| Chat | `/` | `webchat` module |
| Novel mode | `/novel/` | `novel` module (her avatar is drawn inside it) |
| Settings | `/settings/` | `frontend/` in this repository, shipped as the `settings` module |

Chat, novel and settings can each be served on their own domain or subdomain instead (`OSHI_CHAT_URL`, `OSHI_NOVEL_URL`, `OSHI_SETTINGS_URL`, see `deployment.md`). A part on its own domain is served at that domain's root, still talks to the same API, and links to the other parts by their configured URLs. Each part must therefore work standalone: no shared global state between parts except the API session.

## Serving

Each part is a module with a `[ui]` section in its manifest: route, entry file, and whether it may run on its own domain (`modules.md`). The engine serves the enabled ones itself; the routes, headers and caching are in `api.md` (Web UI). A part's build must work at its route and at the root of its own domain without a rebuild, so:

- Build with relative asset paths (`base: "./"` in Vite).
- Route on the client with the hash (`#users`, `#memory/123`). Paths without a file extension fall back to `index.html`, but a part cannot know whether it sits at `/settings/` or `/`, so the hash is the reliable way.
- Call the API same-origin at `/v1/...` (an absolute path). The event stream is `ws(s)://<location.host>/v1/events`.
- Find the other parts with `GET /v1/ui` and link to their `url`.
- Content Security Policy: scripts and styles from the same origin only (inline styles are allowed, inline scripts are not), images from the same origin, `data:` and `blob:`, WebSocket to the same host. The novel part and the settings part (for the avatar preview) may also compile WebAssembly (`'wasm-unsafe-eval'`) for Cubism Core, which they load from `/v1/avatars/runtimes/cubism-core.js`.
- Files under `assets/` are cached for a year, so their names must carry a content hash (Vite does this). `index.html` is never cached.

The settings UI lives in `frontend/`. `npm run build` writes it to `modules/settings/ui/`, next to `modules/settings/oshi-module.toml`. For development, build once and link the module, so every later build shows up on reload:

```
cd frontend && npm ci && npm run build
oshi module install ./modules/settings --link
```

`npm run dev` serves it with hot reload on port 5173 and proxies `/v1` to the engine on 7420. The release builds the same files and packs them as `settings-<version>-any.tar.gz` for the store.

The novel part keeps its source in `modules/novel/web/`; its `npm run build` writes `modules/novel/ui/` (not in git). The chat part does the same from `modules/webchat/web/` into `modules/webchat/ui/`. `.github/scripts/build_uis.sh` builds `frontend/` and every `modules/*/web` that has a `package.json`, in CI and in the release. What the novel client reads and sends is in `novel.md`.

Everything the UI does goes through the public API, so anything in the UI can also be done with the CLI. `frontend/` is Vite + TypeScript with no framework.

## Shared code

Code that more than one part uses lives once in `web-shared/src/`, and each part imports it as `@shared/<file>`:

| File | Holds |
|---|---|
| `dom.ts`, `i18n.ts` | the `h()` builder and DOM helpers; Fluent strings and date and number formats |
| `api.ts`, `media.ts` | the API client and token, error texts; media files as blob URLs |
| `events.ts`, `clock.ts` | the event stream with backoff and pings; the engine clock estimate |
| `idle.ts` | `IdleWatch` (no key, tap, scroll, mouse move or focus for `client_idle_minutes`) and the idle veil |
| `theme.ts`, `popup.ts`, `parts.ts` | themes and the swatch picker; one open popover or sheet; links to the other parts |
| `icons.ts`, `face.ts` | the SVG icon builder (each part keeps its own icon paths); the mood face |
| `types.ts` | API shapes read by more than one part |
| `avatar/` | her avatar: runtime script loading (`runtime.ts`), the Live2D and Spine renderers (`live2d-render.ts`, `spine-render.ts`, each its own chunk), mounting by kind, touch and talk names (`view.ts`), API shapes (`types.ts`); used by the novel page and the settings preview |
| `tokens.css`, `base.css`, `controls.css` | tokens and the three themes; base rules; buttons, swatches, errors and emotion colours (settings and novel) |

The alias comes from `paths` in each part's `tsconfig.json`. Every `vite.config.ts` starts from `uiConfig()` in `web-shared/vite.ts`, which turns on `resolve.tsconfigPaths` and lets `npm run dev` serve the folder (`server.fs.allow`). The shared CSS is imported before the part's own `style.css`, so a part can override it. Shared files import no npm package, since each part has its own `node_modules`, with one exception: the Live2D renderer in `web-shared/src/avatar/` needs `pixi.js`, `@pixi/sound` and `untitled-pixi-live2d-engine`, so `web-shared/` has its own `package.json` with those three, and Node resolution finds them from there for every part that imports the renderer. Run `npm ci` in `web-shared/` before building the novel or settings part (`.github/scripts/build_uis.sh` does). What only one part uses stays in that part.

## Screen ratios

Every view is designed for two ratios first: 16:9 (desktop and TV) and 1:2 (phone in portrait). Neither is a squeezed version of the other. Other sizes fall between the two layouts; switch on aspect ratio (`@media (min-aspect-ratio: 1/1)`), not on width alone.

| View | 16:9 | 1:2 |
|---|---|---|
| Settings | icon rail on the left, content in columns using the full width, forms fit without page scroll | bottom tab bar, one column, primary actions in thumb reach |
| Chat | her card on the left (presence, local time, her photos, stickers, your account), the conversation in the rest | conversation full height, her status in a compact header, composer and its buttons at the bottom, menus as sheets |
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

`frontend/src/` holds the shell (`main.ts`), the event listeners per type (`events.ts`), the session (`session.ts`), its icons (`icons.ts`) and:

- `components/`: toggle, segmented control and tri-state feature switch, buttons with busy and done states, inline confirm, badges and chips, countdown and relative time, undoable delete, meters and the mood face, the day timeline and agenda, a text editor with saved state, the password field with its strength meter, popovers, and the forms built from a schema (`schemaForm.ts` for engine settings, `moduleForm.ts` for module settings).
- `views/`: one file per view.

| View | Hash | Shows |
|---|---|---|
| Overview | `#overview` | mood face and emotion bars, what she is doing with a countdown (inside an activity: its title, the part now and its parts bar), presence per platform, who is around (people online first, then by last seen, with a dot on the avatar and their apps tinted by state), connected modules with the failing ones in red and their reason (a link to the module), the reply queue with countdowns, recent watcher incidents, the day timeline with a now marker |
| Character | `#character`, `#character/week/<block>` | personality editor, profile form (`character.*` from the schema; the occupation section until a week is saved, then a summary of her blocks), day plan for any date (blocks of her week solid with a bar under them, filled in blocks hatched, her activities as brackets over the blocks they replace; a click opens what made the block), photo album. A switch in the header (a tab on 1:2) shows her week instead: the week grid next to the list of blocks, see below |
| Activities | `#activities`, `#activities/day/<date>` | the activity running now and the planned ones as cards: parts as a bar that fills with time (trips striped, free time hatched, a now marker), the part now with its countdown, when she leaves, who joins and where; move it with the date field, change its length, call it off or stop it with an inline confirm; tap a part to change its length or skip it. The add button opens a form with a live preview bar of the parts. Next to it her days as she lived them, one date at a time |
| Users | `#users/<id>` | people with role, a presence dot and their platforms tinted by state, pending users with approve and deny, one person's presence per platform (online, away, last seen) and where they said they were going, linked accounts, link codes, features, calendars (state, read now, remove, add one, also on a private address), relationship and her notes, a link to their contact card, and deleting with a choice between everything and keeping them as a contact |
| Contacts | `#contacts/<id>` | everyone she knows, users first and then the people of her life, with search and a filter; a card with who they are to her and the kind of contact, other names, how she knows them, birthday, where they live (a place or words), the apps she can reach them on or a line that there are none, when they last wrote and met, plans together, what they did lately and a user's calendar, the relationship (bars for users, sliders for her people), her notes and the memories tied to them with untie and delete; add someone with a name and who they are, delete people who are not users with undo; a new person from a conversation shows up live |
| Memory | `#memory` | short memory editor, long memory search with kind filters and a recall test, opinions with score bars and lock timers |
| Avatars | `#avatars/<id>` | her avatars with their kind and size, a drop zone (a zip, or a folder zipped in the browser) above the list; the avatar plays on a stage right after the import; name, "make it hers" and delete in the stage header; next to it what the rig holds: idle, talk and outfit choices, every motion, animation, expression and outfit as a button that plays it with a field to describe it for her, the touch areas (tap or stroke the stage to try them; a ring and a line say what played), what follows the pointer and a drag, the skeletons with order, offset, size, visibility and alpha, and the files that were left out. A missing runtime shows its license link and "Accept and download" above the stage. On 1:2 the three are tabs, and the stage stays pinned, smaller, above the list of what the rig holds |
| Models | `#models` | providers with status lights, the five model routes, the profiles in use |
| Modules | `#modules/<id>` | installed modules with status (and the reason when a running module's service refuses it), switches, update, rollback and remove, settings from the module schema, the store; an extension module shows what it adds (theme swatches, its stickers, attachment kinds) |
| Access | `#keys/<panel>` | web logins, invites for the web chat (with the sign-up switch), API keys |
| Updates | `#updates` | core version and release, the two update switches and channel, which modules follow the next core, backups |
| Messages | `#messages/<message>` | every message in and out, admins only (`logs.md`): filters at the top (text, person, app, chat, direction, hide engine notes, up to a date), a dense list grouped by day with her lines in the accent colour and engine notes dashed; a tap opens the chat around the message as a panel (16:9) or a sheet (1:2) with that message ringed |
| Watcher | `#watcher/<kind>` | incidents with a per-kind count, filterable |
| Debug | `#debug/<entry>` | owner only: the debug mode switch with what it records, space used against the cap, clear with a confirm step, kinds with counts, filters, the entries and one entry; a model request reads as the conversation the model saw, then the tools and the answer |
| Settings | `#settings/<section>` | every other setting by section, with search |

The 16:9 layout puts an icon rail on the left (views, then links to the other installed parts from `GET /v1/ui`, then theme and account at the bottom) and shows a view's panels side by side. The 1:2 layout has a bottom tab bar with four views and a "more" sheet for the rest, the parts, the theme and the account. Views with several panels get tabs at the top; list and detail views show the list first and the detail with a back button. Add buttons float above the tab bar.

Settings forms read `GET /v1/settings/schema`, `GET /v1/settings` and `GET /v1/settings/locked`. Each field saves on its own: the UI reads the current config, changes only that path, and sends the whole config back with `PUT /v1/settings`, one save at a time. `locked_ignored` and `restart_required` in the answer are shown on the field. The character profile uses the same form against `GET`/`PUT /v1/character/profile` (the route merges, so sending the whole profile back works too); module settings send only the changed key to `PUT /v1/modules/{id}/settings`. Secrets come back as `••••`; the field stays empty and keeps the stored value until something new is typed.

Live updates come from the event stream: `emotion_changed`, `presence`, `module_status`, `watcher_incident`, `update_status`, `user_presence` (the dot of that person pops when it changes) and `activity_changed` (the overview reloads her day; the Activities view reloads and the changed card pops). The queue is polled every 4 seconds; the message log every 5 seconds and the debug log every 2.5 seconds while they are open. A dot on the account avatar shows whether the stream is connected.

Her week (Character, `#character/week`) draws seven days of plans from `GET /v1/character/week/preview` as columns with hours down the side (on 1:2 one day at a time, with a row of day buttons above). Blocks of her week are solid with a coloured outline and their title, filled in time is hatched, her activities have a thick accent top edge. A block the skip roll left out, or that a holiday turned off, shows as a dashed outline where it would have been; one that gave time to another gets a yellow dashed outline and a warning tag. Today has a ring and a moving now line. Arrows and a date field move to other weeks.

Next to the grid (under it on 1:2) is the list of blocks with a switch and a trash button each; deleting uses the undo bar. A click on a block in the grid or the list opens its form in the same card; a click on a filled in stretch says what made it and offers "make this fixed", which opens a new block with its times. The add button shows the presets as tiles; a preset with one block opens the form filled in, shift work adds its three blocks at once. The form edits every field of a block (`life.md`, Her week): kind as icons, repeat as weekly, every few weeks, monthly or one day, the weekdays as chips, an hour strip under the times that marks a block running into the next day, commute and place, a phone slider and the window length, the prompt, the scene, the jitter and the skip chance. Under it a small week shows where the block lands with the changes, from `POST /v1/character/week/preview`, the other blocks dimmed. "Change one day" makes a one-day block from the open one and skips that date on it. Saves send the whole week (`api.md`, Her week); while no week is saved, the list says the blocks come from the occupation settings.

Invites (Access) are made for a new person or for someone she already knows (a user picker). The code and the sign-up link show once in a yellow box with copy buttons and the time left; "I copied it" closes it. The list shows each invite as open (countdown), used (by which login, when) or expired, and the open ones can be withdrawn with undo. An enum option label can depend on its field: `ui-opt-<field>-<option>` wins over `ui-opt-<option>` (`auth.signup` uses it).

## Chat part

`modules/webchat/web/` is Vite + TypeScript with no framework and no runtime dependency, on top of `web-shared/`. A messaging app with one contact: her.

| File | Does |
|---|---|
| `main.ts` | boot: strings, `GET /v1/ui`, sign-up mode, extensions, then sign-in or the chat |
| `auth.ts`, `forms.ts` | sign-in, sign-up, the invite code box, the password length ticks |
| `chat.ts` | the list, paging, her typing and bubbles, sending, approval polling |
| `bubbles.ts` | one message: text, photo, voice note, sticker, the state icon |
| `composer.ts` | text, staged photo, sticker panel, hold-to-record voice, notices |
| `her.ts` | monogram avatar, presence line, her local time |
| `account.ts`, `sheet.ts` | the account menu as a popover (16:9) or bottom sheet (1:2) |
| `ext.ts`, `theme.ts`, `media.ts` | extensions, extension themes, the lightbox |
| `calendar.ts` | calendars in the account menu: connected sources, adding one, what she knows, the link to her schedule |

What it reads and sends:

- Sign-in `POST /v1/auth/login`; sign-up `GET`/`POST /v1/auth/signup`. `#signup/<code>` opens sign-up with the code filled in. A browser that is already signed in gets a "continue as" button there too.
- Her name and time zone from `GET /v1/character/profile`; presence for `webchat` from `GET /v1/character/presence` and `presence` events.
- The chat id from `GET /v1/chats` (or the first receipt); history from `GET /v1/chats/{id}/messages?before=`, 50 at a time, loaded when the top comes near.
- `POST /v1/messages` with `platform: "webchat"` and an `external_id` per bubble, so a retry after a lost answer is a duplicate, not a second message. Photos and voice notes go to `POST /v1/media` first.
- Her bubbles from `message_outbound` events for her chat. Each waits `typing_ms` (at most 12 s) with the typing dots, then slides in; several queue up in order. `typing` events show the dots too.
- `GET /v1/ui/webchat/extensions` once at start. Without extensions the composer is text only. With them: theme CSS loads with a `<link>` and adds swatches to the picker; stickers add a sticker button and a grid; `image` adds the photo button, `audio` the mic.
- Media by id with the key (`GET /v1/media/{id}`), kept as blob URLs per id.
- `POST /v1/users/{me}/link-codes` for "link Telegram or another app", `POST /v1/auth/password`, `POST /v1/auth/logout`.
- With the `calendar` feature on (`user.features` in `GET /v1/auth/me`), a Calendars section: `GET`/`POST /v1/calendars`, `POST /v1/calendars/{id}/sync`, `DELETE /v1/calendars/{id}`, `GET /v1/calendars/events?days=7`, and `POST /v1/calendar/feeds` for her schedule (the old link is deleted first, so there is one at a time).
- Events with `mine=true` for owner and admin logins and `platform=webchat`, so the person counts as online while the page is in use; after a reconnect or coming back from idle the newest page is fetched again. The page sends `active` and `idle` frames (`api.md`, People online).

Themes set `--bubble-her`, `--bubble-me`, `--on-bubble-me` and `--chat-bg` besides the shared tokens; the built-in three define them too. A swatch in the picker is a small preview of the theme: background, her bubble, yours.

| Situation | What the user sees |
|---|---|
| Sending | your bubble slides in with a clock icon |
| Sent / seen | a single tick, then a double tick once she is typing or has answered |
| Failed | the bubble gets a red outline and an alert icon; a retry button sits next to it; the error shows above the input |
| Not delivered | the bubble fades and the receipt notice (feature off, away) shows above the input |
| She is typing | three dots in a bubble at the end of the list, and "typing…" in the presence line |
| Her message | it replaces the dots with a short slide from the left |
| Scrolled up | a round button with a down arrow and a count of new messages |
| Tab hidden | the count of her new messages in the page title |
| Waiting for approval | the input becomes a yellow card with an hourglass; it turns back into the input once an admin approves (checked every 15 s and when the tab comes back) |
| Photo picked | a thumbnail with a remove button above the input; the field asks for a caption; the button turns into send |
| Recording | the mic grows and turns red, a timer runs, arrows point to the trash; slide left to drop it, release to send; a short tap keeps it recording with a trash button and send |
| Link code | the code in large type with a copy button, the app links, a strip that runs out; when it does, the code fades and "new code" appears |
| Empty chat | her monogram, name and presence, and a wave button that says hi |
| Event stream down | the dot on your avatar turns grey |
| Idle | after `client_idle_minutes` without input the chat dims under a calm veil: a moon, "You are shown as away", what she sees, and "I'm back"; the dot on your avatar turns amber. Any key, tap or the button lifts it, focuses the input and fetches what came meanwhile |
| Calendar connected | a row with a green edge, the number of events and when it was read; what she now knows fills the list under it |
| Calendar not readable | the row has a red edge and the reason (private address, wrong password, no calendar there) |
| Removing a calendar | the trash turns into a check; a second tap within 3 s removes it and the row slides away |
| Her schedule link | the link with a copy button and "add to calendar app" (a `webcal://` link); a note that it shows only now |

Timestamps appear next to a bubble on hover, or on tap on touch screens. Day separators stay pinned at the top while their day scrolls past. A photo opens in a lightbox that grows from the thumbnail; her latest photos also sit in the side card on 16:9.

## Novel part

`modules/novel/web/` is Vite + TypeScript with no framework, like `frontend/`, on top of `web-shared/`. It has no runtime dependency of its own; the avatar renderers come from `web-shared/src/avatar/`, each in a chunk that loads only when her avatar is shown (Live2D: `pixi.js` 8 and `untitled-pixi-live2d-engine`, about 710 KB; Spine: about 9 KB, drawing with the Spine build the engine serves). The files, the avatar loading and what each screen shows are in `novel.md` (The novel UI part).

| Situation | What the user sees |
|---|---|
| She is elsewhere | a pill with her place and activity; a walk button on it when her scene is open to the user |
| Moving | the old background crossfades into the new one; she fades in or out in place |
| Her line | typed out at her typing pace; a tap shows the rest; an arrow when more lines wait |
| She cannot hear | the receipt notice appears above the input, with an hourglass |
| Move refused | the place card shakes and a red notice appears above the input |
| Sent | the line moves into the dialogue box under a "You" plate |
| Event stream down | the dot on the menu button turns grey; the state is fetched again on reconnect |
| Idle | after `client_idle_minutes` without input the scene dims under a veil: "You stepped away", that she will not notice you meanwhile, and "I'm back" with a walking figure. Any input lifts it and the state is fetched again |

Themes style the dialogue box, panels and menus; the scene keeps its own colours. On the part's own domain the menu links only to parts that have their own URL, since the paths of the main domain are not served there.

## Login

Logins are built into the engine (`api.md`, Logins). A part signs in with `POST /v1/auth/login` and keeps the returned token in `localStorage` under `oshi.key`, the same key an API key pasted by hand goes in. Parts on one domain share it. A part on its own domain has its own storage, so it signs in once more there. `GET /v1/auth/me` tells who is signed in and when the session ends; `POST /v1/auth/logout` signs out. A 401 means the session is over and the login screen comes back. A 429 means too many wrong passwords; the message says how long to wait.

The login screen has the username and password form on the left (on top in portrait) and the API key form beside it (folded under a button in portrait), with a terminal snippet of `oshi key create`. A 429 shows the wait with a countdown bar and keeps the button off until it runs out. The account button at the bottom of the rail (in the "more" sheet in portrait) shows who is signed in and until when, changes the password (`POST /v1/auth/password`) and signs out.

On first start no login exists and `GET /v1/auth/setup` answers `{"needed": true}`. The settings part then shows the setup screen: the setup code from the engine log (or `oshi init`), a username and a password of at least 8 characters. `POST /v1/auth/setup` creates the owner login and signs in. The screen has two numbered steps that turn green when filled, a code box that formats `XXXX-XXXX` while typing, a strength bar under the password, and terminal snippets showing where the code appears: the `oshi serve` log line, the `oshi init` output and `<data>/run/setup-code`.

The test login is `admin` / `admin` (owner). `oshi init --test-login` creates it, or `oshi login add admin --password admin --level owner` on a running engine. The API refuses passwords under 8 characters; only the CLI can set a short one, and it warns when it does.

Pasting an API key still works, for keys made with `oshi key create`.
