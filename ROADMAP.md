# Roadmap

Modules are listed in build order. A checked box means the code is in the repository and builds; it does not mean the feature is finished.

Every milestone follows these rules:

- Settings apply live when saved in the settings UI. The engine restarts only when the env file changes or the software is updated.
- Every setting can also be set in the env file. `.env.example` lists all of them, most commented out, because the settings UI is the normal place to change them.
- The web UI runs on one domain. Chat, novel and settings can each move to their own domain or subdomain.
- Every UI view is designed for 16:9 and 1:2 first.
- Modules update automatically by default, and only to releases that support the running core. Core updates have their own switch.

## 0.1 Engine foundation

- [x] Cargo workspace, shared core types, config with defaults, data directory layout
- [x] SQLite storage with migrations
- [x] API keys with access levels (viewer, user, module, admin, owner) and scopes
- [x] Multiple users, platform identities, per-user feature switches, unknown-user policy
- [x] i18n with Fluent (English only)
- [x] OpenAI-compatible provider: chat, streaming, tool calls, embeddings, concurrency limit, retries
- [x] Model profiles with model-specific system prompts and quirks
- [x] Split memory: short memory file, vector long memory, user profiles, sanitizer
- [x] Memories stored with date, time and emotional state
- [x] Topic shift detection, compaction, background consolidation
- [x] Emotion state, appraisal, relationship tracking
- [x] Reply priority by preference, one conversation at a time
- [x] Simulated life: day plan, presence per platform, reply delays, goodbyes before going offline
- [x] Spontaneous messages with quiet hours and daily limits
- [x] Stance ledger with ratings from 0 to 10 and lock timers
- [x] Watcher: loops, artifacts, template leaks, tool auto-correction, identical-call block and flush, tool and compaction spam, memory rewrite guard
- [x] HTTP + WebSocket API
- [x] `oshi` CLI: init, serve, chat, status, doctor, users, keys, modules, memory, life, updates
- [x] Module manifests, store index, installer, supervisor, health check and rollback
- [x] Engine self-update with backup and automatic restore
- [x] Automatic update switches: `modules.auto_update` on by default, `updates.auto` (core) off by default
- [x] Module updates move only to releases whose `engine` range includes the running core
- [x] Core auto-update waits until every enabled module has a release for the new core; a manual core update lists the modules it would leave behind and disables them until a compatible release exists
- [x] Live settings everywhere: LLM providers and models, watcher, stance, modules, updates and logging apply on save without a restart (only `server.bind` is read at start)
- [x] Env file: `OSHI_<SECTION>__<KEY>` for every setting, `OSHI_ENV_FILE` on bare metal, env values win over `oshi.toml` and show as locked in the UI
- [x] `.env.example` with every setting, most lines commented out
- [x] Release pipeline: tagged builds for Linux x86_64 and aarch64, checksums, store index repository
- [x] End-to-end run against a real local model (Ollama, qwen2.5 3B) in the harness
- [x] Prompt and default tuning on 7B+ models; a long multi-day run with a manual clock

## 0.2 Telegram

- [x] Bot module: long polling, private and group chats, mentions and replies, typing indicator, ordered delivery
- [x] Photos and voice messages (download, describe with a vision model, transcribe)
- [x] Sending stickers and photos
- [x] Linking a Telegram account to an existing user from the chat (one-time code)

## 0.3 Settings UI

- [x] One UI shell served by the engine on one domain: chat at `/`, novel at `/novel`, settings at `/settings`, API at `/v1`
- [x] Chat, novel and settings can each be served on their own domain or subdomain (`OSHI_CHAT_URL`, `OSHI_NOVEL_URL`, `OSHI_SETTINGS_URL`), with CORS between the configured domains
- [x] Modules declare UI parts in their manifest (`[ui]`: route, entry, standalone)
- [ ] Layouts for 16:9 (icon rail, full-width columns) and 1:2 (bottom tabs, one column), switched on aspect ratio
- [ ] Overview: presence, mood, current activity, queue
- [ ] Character: personality editor, profile, day plan preview
- [ ] Users: features, linked accounts, relationship, profile notes
- [ ] Memory: short memory editor, long memory search and delete, stances with timers
- [ ] Models: providers, profiles, connection check
- [ ] Modules and store tab, module settings forms from the manifest schema
- [ ] API keys, updates and backups, watcher incidents
- [ ] Update switches for core and modules; modules waiting for a newer core shown as "needs core X"
- [ ] Settings set in the env file shown locked, with a marker that they come from `.env`
- [x] Logins built into the engine (username and password, test login admin/admin)
- [ ] First-start setup screen that creates the owner login
- [x] Dark, OLED and light themes (skeleton)

## 0.4 Novel mode

- [ ] Scenes: locations with a background image and a prompt describing the place
- [ ] Scene changes driven by the conversation (`scene_changed` events)
- [ ] Visual-novel message flow in the client
- [ ] Presence in the shared space: she appears only when she is in the same place as the user
- [ ] Live2D module: model loading, motions and expressions the LLM can trigger, synchronized start across clients (`animation` events on server time)
- [ ] Novel UI part at `/novel`, or on its own domain; scene layouts for 16:9 and 1:2

## 0.5 Web chat

- [ ] Chat UI part at `/` of the main domain, or on its own domain or subdomain
- [ ] Layouts for 1:2 portrait and 16:9
- [ ] Chat sub-modules (themes, stickers, attachments)
- [ ] User accounts mapped to engine users

## 0.6 Self-hosting on Dokploy

- [ ] Docker image `ghcr.io/oshiengine/oshi-engine` (stable, beta and version tags), data in the `/data` volume, launcher as entrypoint
- [ ] First-party modules bundled as a local store in the image; `OSHI_INSTALL_MODULES` picks what is installed on first start
- [ ] `docker-compose.yml` (default): engine with web chat, novel and settings
- [ ] `docker-compose-lite.yml`: engine only
- [ ] `docker-compose-full.yml`: engine with every module and the sidecar services they need
- [ ] Compose files that work in Dokploy as they are: `env_file: .env`, named volumes, domains added in the Dokploy UI
- [ ] Core self-update inside the container (`/data/bin/oshi`, newest binary wins) and image updates through redeploy, both with backup and rollback
- [ ] Release workflow publishes the image and the module tarballs; store index repository
- [ ] Dokploy template and a setup guide on the wiki

## 0.7 Browser and internet access

- [ ] Search and page reading tools behind the `browser` feature
- [ ] Rate limits and per-user permission

## 0.8 Calendar

- [ ] Connect a user's calendar (CalDAV, Google Calendar)
- [ ] She knows the user's plans and can follow up on them
- [ ] Her own schedule exported as a read-only calendar

## Later modules

- [ ] Discord bot
- [ ] WhatsApp
- [ ] LINE
- [ ] Phone number: calls and SMS through a real telephony provider, speech in and out
- [ ] Email: a real mailbox over IMAP and SMTP
- [ ] OpenAI-compatible API module so other apps can talk to her

## Providers

- [ ] Anthropic API
- [ ] Google Gemini API
- [ ] Claude, ChatGPT and Gemini subscriptions

## Engine follow-ups

- [ ] Image understanding for attachments
- [ ] Memory decay and periodic reflection (she thinks back over her week)
- [ ] Group chat dynamics: who she talks to first, when she stays quiet
- [ ] `oshi life preview`: simulate a week on a manual clock and print presence and initiatives
- [ ] More locales
- [ ] Optional TLS for bare-metal installs without a reverse proxy (Dokploy and Docker setups use Traefik)
