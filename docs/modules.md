# Modules

A module is a separate program the engine installs, starts and updates. Platforms (Telegram, Discord, web chat), novel mode, Live2D, browser access and calendars are all modules. A module can also extend another one, e.g. Live2D runs inside novel mode.

## Manifest

Each module has an `oshi-module.toml` at its root. See `modules/telegram/oshi-module.toml`.

```toml
[module]
id = "telegram"                 # a-z, 0-9, dashes
name = "Telegram"
version = "0.1.0"
kind = "platform"               # platform | tool | ui | novel | other
description = "..."
engine = ">=0.1.0"              # core versions this release can run on
platforms = ["telegram"]
scopes = ["status:read", "chat:send", "events:subscribe", "users:read"]

[entry]
command = "oshi-telegram"       # looked up in the module dir, next to `oshi`, then PATH
args = []

[settings.bot_token]
type = "string"
secret = true
required = true
description = "Bot token from @BotFather."

[settings.mode]                 # optional: allowed values and bounds
type = "string"
enum = ["fast", "slow"]
default = "fast"
```

Setting types are `string`, `integer`, `number`, `boolean`, `array` and `object`. `enum` lists the allowed values and `min` / `max` bound numbers; the settings form uses both, and values outside them are refused.

### UI parts

A module with a web UI part (chat, novel, settings) adds a `[ui]` section, and the engine serves its files (`api.md`, Web UI):

```toml
[ui]
route = "/novel"                # "/", "/novel", "/settings" or "/<module id>"
entry = "ui/index.html"         # the part's index.html, relative, inside a subdirectory
standalone = true               # may be served at the root of its own domain (OSHI_NOVEL_URL)
```

The directory holding `entry` is the part's root: `ui/assets/app.js` is served at `/novel/assets/app.js`. Nothing else in the module directory is reachable. The route says which part it is: `/` is chat (`server.chat_url`), `/novel` is novel (`novel_url`), `/settings` is settings (`settings_url`); other UI modules use their own id and have no own domain. `v1`, `health`, `ui` and `assets` cannot be used as ids for a route. Install and enable refuse a module whose `entry` file is missing, so build the UI first. One route has one module: a second module for a taken route installs disabled and cannot be enabled until the first one is disabled.

`[entry]` is optional. A module without it has no process: it counts as healthy right after install or enable, the supervisor never starts anything, and its status is `active` while enabled. The settings UI and novel mode are such modules (`modules/settings`, `modules/novel`). A module may also have both a process and a UI part.

A UI-only module can list `platforms` in `[module]`, like `platforms = ["novel"]`. It never says hello, so while it is enabled those platforms count as active, as if a module had connected with them: presence, initiative and `send_message` see them. The browser clients of the part act as users. They sign in, post with `POST /v1/messages` on that platform (the key's user is the sender; admins bound to a user post as themselves too) and read `/v1/events`, where a user key gets the `message_outbound` addressed to its user, `typing` in its own chats, `presence`, and the `scene_changed` and `animation` sent to it. Platform names are lowercase letters, digits, `_` and `-`. The web chat (`modules/webchat`) works the same way with `webchat`. On a client platform a signed-in user has one private chat; whatever chat and sender the client sends are replaced.

### Extensions

A module can add to another module's UI part instead of having its own. It has an `[extension]` section and usually no `[entry]` or `[ui]` (`[ui]` and `[extension]` together are refused):

```toml
[extension]
extends = "webchat"             # id of the UI module it adds to
files = "assets"                # directory clients may load files from
attachments = ["image", "audio"] # what people can send from the part

[[extension.themes]]
id = "sakura"                   # lowercase letters, digits, -
name = "Sakura"
css = "assets/sakura.css"       # sets the part's tokens under [data-theme="sakura"]
scheme = "light"                # dark | light

[[extension.stickers]]
emoji = "😂"                    # she picks stickers by emoji
file = "assets/laugh.svg"       # svg, png, webp or gif
```

Theme and sticker files must be inside `files`, and install refuses an extension whose listed files are missing. Only the `files` directory is served, at `/v1/ui/<part module>/ext/<extension id>/<path>`, without a key, and only styles, images and fonts (`css`, `svg`, `png`, `jpg`, `jpeg`, `gif`, `webp`, `avif`, `woff`, `woff2`, `ttf`, `otf`), with `Content-Security-Policy: sandbox`. `GET /v1/ui/<part module>/extensions` lists the enabled extensions with URLs; the part loads them at start.

Extensions also decide what the platform can do. Stickers make `send_sticker` available to her there, with their emoji; `image` lets people send photos and lets her send album photos (`send_photo`); `audio` lets people send voice messages and audio files. Without an extension the web chat is text only, and files of other kinds are dropped from messages. The first-party extensions are `webchat-themes`, `webchat-stickers` and `webchat-attachments`.

Settings are edited with `oshi module config <id> <key> <value>` or the UI form generated from this schema, and stored in `modules/<id>/settings.json` (0600). The module reads them from `GET /v1/modules/self/settings` and gets `module_settings_changed` when they change.

## Lifecycle

1. The supervisor mints a fresh module-level API key (older keys of that module are revoked) and starts the command in its own process group, with a cleared environment: PATH, HOME, locale, TZ, RUST_LOG, proxy and certificate variables, the manifest `env`, then `OSHI_API_URL`, `OSHI_API_KEY`, `OSHI_MODULE_ID` and `OSHI_MODULE_DATA`. Output is appended to `logs/module-<id>.log`.
2. The module opens `GET /v1/events` and calls `POST /v1/modules/hello` with its platforms, tools, features and what it can send (see below). A module counts as healthy after hello. When a process starts or stops, the engine forgets its earlier hello and any failing state it reported, so an old connection never makes a new version look healthy. A failing state (`POST /v1/modules/self/health`) does not count against the health check of an install or update: it is about the service, not the code.
3. If it exits, it is restarted with backoff that doubles up to five minutes and resets after ten minutes of uptime. After five crashes in ten minutes it is marked failed.
4. Stopping sends TERM to the process group, waits five seconds, then kills it.

## On disk

```
modules/<id>/state.json       installed version, previous version, enabled, source, last error, hold
modules/<id>/settings.json    settings (0600)
modules/<id>/data/            OSHI_MODULE_DATA, kept across updates
modules/<id>/<version>/       current and previous version only
modules/.staging/             downloads in progress
```

Leftover `.partial`, `.staging` and `.old` directories are removed when the engine starts. Linked dev modules (`--link`) run from their source directory and have no version directories, so they cannot be rolled back.

## Settings rules

- A fresh install is enabled unless a required setting is missing; then it is installed disabled with "configure required settings: ...". Enabling it before the settings are set fails with the same message.
- Sending `"••••"` for a secret keeps the stored value; `null` resets a key to its default.
- Saving settings restarts an enabled module.
- An update that adds a required setting is refused while the module is enabled.

## Store, updates and rollback

The store is a JSON index (`modules.registry_url`, also `file://` or a plain path for an offline store):

```json
{"version": 1, "modules": [{"id": "telegram", "name": "Telegram", "kind": "platform", "description": "...",
  "releases": [{"version": "0.1.0", "engine": ">=0.1.0", "published_at": "2026-11-29T00:00:00Z",
    "artifacts": [{"target": "x86_64-linux", "url": "telegram-0.1.0-x86_64-linux.tar.gz", "sha256": "..."}]}]}]}
```

Targets are `<arch>-<os>` (`x86_64-linux`); `any` matches every machine (script modules). Relative URLs resolve against the index URL; a remote index cannot point to local files. Prereleases are offered only to prerelease engines or modules. The tarball has `oshi-module.toml` at its root or inside one top-level directory. `oshi module search`, `oshi module install <id>` and the UI store tab read the index. For development, `oshi module install ./path --link` runs a module in place.

`modules.auto_update` is on by default. Each release states the core versions it runs on (`engine`), and an update only ever moves to a release whose range includes the running core. If the newest release needs a newer core, the module stays on its newest compatible release until the core is updated (`updates.md`). Module updates restart only that module, never the engine.

`GET /v1/modules` adds `store` to each store install: `compatible` (newest release for this core), `needs_core` (`{"version", "engine", "core"}`, the newest release that needs a newer core) and `error` when the index could not be read within 10 seconds. `oshi module list` prints the same as "update X available" and "X needs core Y".

A core update can leave a module without a compatible release. The module is then held: disabled, with `"held": {"core", "since"}` in `state.json` and status `held`, until a module update check finds a release for the running core and enables it again (`updates.md`). Disabling a held module drops the hold.

`modules.*` settings apply when saved: the next store lookup, install and health check use the new `registry_url` and `health_timeout_secs`, and a running module uses the new `restart_backoff_secs` from its next crash on. Modules already installed keep updating from the store they were installed from.

First-party modules live in `modules/`: `telegram`, `browser` (`browser.md`), `settings`, `novel`, `webchat` and its extensions `webchat-themes`, `webchat-stickers`, `webchat-attachments`. The Docker image bundles them in a local store, and `OSHI_INSTALL_MODULES` picks which ones are installed on first start (`deployment.md`).

An install or update downloads the tarball, verifies the checksum, extracts it next to the current version (absolute paths, `..`, escaping links and device files are rejected; setuid bits are stripped), validates the manifest (id, version, engine requirement, `[ui]` entry), then starts the new version and waits for hello. A module without `[entry]` skips the start and the wait. If it does not become healthy within `modules.health_timeout_secs`, the new version is stopped and removed, the previous one is started again and `last_error` records why. The previous version is kept so `oshi module rollback <id>` works.

## Writing one

Use `oshi-module-sdk`:

```rust
let client = ModuleClient::from_env()?;
// Retries until the engine answers and the closure accepts the settings.
let settings: MySettings = client.wait_for_settings(|s: &MySettings| !s.token.is_empty()).await;
let hello = ModuleHello { module_id: client.module_id().into(), version: "0.1.0".into(),
    platforms: vec!["myplatform".into()], tools: vec![], features: vec![],
    capabilities: vec!["photos".into()], stickers: vec![],
    link_url: Some("https://example.com/link?code={code}".into()) };
client.run(hello, |env| async move { /* handle env.event */ }).await;
```

Hello fields besides platforms, tools and features:

- `capabilities`: what the platform can deliver besides text. `photos` lets her send album photos, `stickers` lets her send stickers. The `send_photo` and `send_sticker` tools are offered only in chats on a platform whose module declares them. `presence` says the module reports who is online there (below); she then sees online, away and last seen on that platform.
- `stickers`: the emoji she can pick from when `stickers` is set. The tool lists the first 50.
- `link_url`: a link that opens the platform chat with a link code, with `{code}` where the code goes. The Telegram module sends `https://t.me/<bot>?start={code}` and turns `/start <code>` into `/link <code>`. `POST /v1/users/{id}/link-codes` fills it in for each connected module.

- Forward platform messages with `client.send(&InboundMessage { .. })`. Set `external_id` so retries are deduplicated, and `addressed = false` for group messages that do not mention her.
- Photos, voice messages and audio: upload the bytes with `client.upload_media(bytes, mime, name)` first and put the returned id in `Attachment::media_id`. The engine checks the type itself, describes photos and transcribes audio. For voice messages, put the length in `description` (`"12 s"`). Only the module that uploaded a file can attach it, once.
- Deliver `message_outbound` events in order per chat. Show the typing indicator for `typing_ms` first. An outbound message can carry attachments, always on the last bubble of a reply, and its `text` can be empty when she only sends a sticker or a photo: `{"kind": "image", "media_id": ...}` is an album photo (download it with `client.download_media(id)`), `{"kind": "sticker", "name": "😂"}` is a sticker picked by emoji.
- Send the text of `/link <code>` as an ordinary message. The receipt's `notice` asks the person to confirm with a yes, which they send as their next message; show it to them. Show every notice whose receipt has `answer: true`, since it answers what the person just did.
- Send `/help` as an ordinary message too; the engine answers with the command list in the `notice`. If the platform has a command menu, fill it from `client.commands()` (`GET /v1/commands`) at start. The Telegram module sets it with `setMyCommands` for private chats, the only place it shows notices.
- Show `presence` as an online status if the platform supports it.
- If the platform tells bots whether people are online (Discord does, Telegram does not), declare `presence` and call `client.report_user_presence(platform, external_id, UserState::Online, None)` when an account changes state (`Online`, `Idle`, `Offline`, with the last activity time when the platform gives one). The engine drops what a module reported when it disconnects. Without it, people count as online for 5 minutes after they write (`api.md`, People online).
- When the service refuses the module while it runs (its token is in use elsewhere, its password was changed), report it with `client.report_health(ModuleHealth::failing(reason::TOKEN_CONFLICT, detail))`, keep retrying with a backoff, and send `ModuleHealth::ok()` once it works. `oshi status`, `oshi doctor`, `oshi module list` and the settings UI show the reason; the engine forgets it when the process stops. The SDK keeps the last report and sends it again after each reconnect. Use a code from `oshi_core::module::reason` so the engine can show it in the reader's language; other codes show `detail` as is (`api.md`, Modules and updates). The Telegram module reports `token_conflict` when `getUpdates` answers 409 because another process polls with the same bot token, `webhook_set` when the 409 says a webhook is set, and `auth_failed` on 401. It polls again after 10 s, doubling up to 2 minutes. Two instances take turns, so a poll can work between two conflicts; the conflict counts as over after 5 minutes without one.
- Tools: declare them in hello; answer `tool_invoke` events with `client.tool_result(..)` within 30 seconds.
- Features: declare per-user switches in hello (e.g. `("calendar", false)`); the engine filters tools by them.
- Use the real service API. Do not ship mock backends.

Modules are separate processes and can be written in any language that speaks HTTP and WebSocket; the SDK is a convenience.

A UI-only module is a manifest and built files. `modules/settings` has `[ui]` and no `[entry]`; `npm run build` in `frontend/` writes the files to `modules/settings/ui/`, and the release packs both as `settings-<version>-any.tar.gz`. Other UI modules keep their source in `modules/<id>/web/` (with a `package.json` whose `build` writes `../ui/`); `.github/scripts/build_uis.sh` builds `frontend/` and every `modules/*/web`, and the packaging leaves `web/` out. `ui/` is a build output and is not in git. For development, `oshi module install ./modules/settings --link` serves the build in place, so a new `npm run build` shows up on the next reload.
