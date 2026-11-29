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
```

Modules with a web UI part (chat, novel, settings) add a `[ui]` section. Planned, not read yet:

```toml
[ui]
route = "/novel"                # path on the main domain
entry = "ui/index.html"         # built files inside the module
standalone = true               # can be served on its own domain (OSHI_NOVEL_URL)
```

Settings are edited with `oshi module config <id> <key> <value>` or the UI form generated from this schema, and stored in `modules/<id>/settings.json` (0600). The module reads them from `GET /v1/modules/self/settings` and gets `module_settings_changed` when they change.

## Lifecycle

1. The supervisor mints a fresh module-level API key (older keys of that module are revoked) and starts the command in its own process group, with a cleared environment: PATH, HOME, locale, TZ, RUST_LOG, proxy and certificate variables, the manifest `env`, then `OSHI_API_URL`, `OSHI_API_KEY`, `OSHI_MODULE_ID` and `OSHI_MODULE_DATA`. Output is appended to `logs/module-<id>.log`.
2. The module opens `GET /v1/events` and calls `POST /v1/modules/hello` with its platforms, tools and features. A module counts as healthy after hello. When a process starts or stops, the engine forgets its earlier hello, so an old connection never makes a new version look healthy.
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

The Docker image bundles first-party modules in a local store, and `OSHI_INSTALL_MODULES` picks which ones are installed on first start (`deployment.md`).

An install or update downloads the tarball, verifies the checksum, extracts it next to the current version (absolute paths, `..`, escaping links and device files are rejected; setuid bits are stripped), validates the manifest (id, version, engine requirement), then starts the new version and waits for hello. If it does not become healthy within `modules.health_timeout_secs`, the new version is stopped and removed, the previous one is started again and `last_error` records why. The previous version is kept so `oshi module rollback <id>` works.

## Writing one

Use `oshi-module-sdk`:

```rust
let client = ModuleClient::from_env()?;
let settings: MySettings = client.settings().await?;
let hello = ModuleHello { module_id: client.module_id().into(), version: "0.1.0".into(),
    platforms: vec!["myplatform".into()], tools: vec![], features: vec![] };
client.run(hello, |env| async move { /* handle env.event */ }).await;
```

- Forward platform messages with `client.send(&InboundMessage { .. })`. Set `external_id` so retries are deduplicated, and `addressed = false` for group messages that do not mention her.
- Deliver `message_outbound` events in order per chat. Show the typing indicator for `typing_ms` first.
- Show `presence` as an online status if the platform supports it.
- Tools: declare them in hello; answer `tool_invoke` events with `client.tool_result(..)` within 30 seconds.
- Features: declare per-user switches in hello (e.g. `("calendar", false)`); the engine filters tools by them.
- Use the real service API. Do not ship mock backends.

Modules are separate processes and can be written in any language that speaks HTTP and WebSocket; the SDK is a convenience.
