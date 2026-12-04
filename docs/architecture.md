# Architecture

## Processes

```
            ┌──────────────── oshi serve (launcher) ────────────────┐
            │  restarts the daemon, checks health after updates,    │
            │  restores the backup when a new version fails         │
            └───────────────┬───────────────────────────────────────┘
                            │ spawns
┌───────────────────────────▼───────────────────────────────┐
│ oshi daemon                                               │
│  oshi-api (axum, 127.0.0.1:7420)                          │
│  oshi-runtime: reply worker · life tick · background      │
│  oshi-modules supervisor ──┬── oshi-telegram (process)    │
│                            ├── webchat (process)          │
│                            └── ...                        │
└──────────────┬────────────────────────────────────────────┘
               │ HTTP (OpenAI-compatible)
         LLM server (llama.cpp, Ollama, vLLM, LM Studio, OpenRouter, ...)
```

Modules are separate processes. The supervisor gives each one `OSHI_API_URL`, a fresh module-level `OSHI_API_KEY`, `OSHI_MODULE_ID` and a data directory. A module calls `POST /v1/modules/hello`, opens `GET /v1/events` (WebSocket), forwards platform messages to `POST /v1/messages` and delivers `message_outbound` events.

The same HTTP server serves the web UI on one domain: chat at `/`, novel mode at `/novel`, settings at `/settings`, the API at `/v1`. Each part is the `[ui]` of an enabled module, and each of the three can also run on its own domain (`frontend.md`). A UI module without a process can list platforms (novel lists `novel`); while it is enabled they count as active, and its browser clients post and listen as signed-in users (`modules.md`). The UI is optional; the lite deployment runs without it. People sign in with a username and password; a login hands out an ordinary API key that expires (`api.md`).

The engine restarts in two cases only: the env file changed, or the software was updated. Settings changed in the UI apply live (`configuration.md`).

## Deployment

On bare metal, `oshi init` and `oshi serve`. For self-hosting, a Docker image and three compose files made for Dokploy: `docker-compose.yml` (engine with web chat, novel and settings), `docker-compose-lite.yml` (engine only) and `docker-compose-full.yml` (every module). See `deployment.md`. Status: design, not built yet.

## Data directory

Everything an instance owns lives under one directory (`$OSHI_HOME`, default `~/.local/share/oshi`), see `oshi_core::paths::DataPaths`:

```
.env                      env file on bare metal (OSHI_ENV_FILE); in Docker the container environment
oshi.toml                 settings saved by the UI, the API and the CLI
oshi.db                   SQLite: users, identities, chats, messages, memories, keys, logins, settings, incidents
cli.key                   owner key for the local CLI (0600)
character/personality.md  personality prompt, written by the owner
character/scenes/         novel mode locations, one <id>.toml each (novel.md)
memory/short.md           short memory note
memory/users/<id>.md      her notes about each user
memory/stances.json       stance ledger
media/<id>                photos and voice messages sent to her, her album photos, scene backgrounds
avatars/<id>/             uploaded avatars (Live2D, Spine): info.json and files/
runtimes/                 Cubism Core and other avatar runtimes, fetched or uploaded by the owner (never shipped)
prompts/engine/*.md       overrides for assets/prompts/engine
prompts/models/*.toml     overrides and additions for model profiles
modules/<id>/             installed versions (UI parts included), state.json, settings.json, data/
backups/                  pre-update backups
logs/                     engine and module logs; debug.db and debug-<date>.jsonl in debug mode (logs.md)
run/                      update marker, staged binaries, setup-code until the first login
bin/oshi                  Docker only: core binary written by the updater
```

## One reply, step by step

1. A module posts an `InboundMessage`. `Engine::receive` (`oshi-runtime/src/inbound.rs`) resolves the sender through `identities`, applies the unknown-user policy and the `chat` feature, stores the message (photos and voice messages are described and transcribed in a task first, `memory.md`) and computes a reply delay from the life simulation (`LifeSim::reply_delay`): seconds when she is online, minutes to hours when she is busy, until morning when she sleeps. Inside an availability window (she answered recently and is still at the phone) there is no delay, only the time to read it (`life.md`).
2. A `Reply` job goes into the scheduler. Jobs for the same chat merge; a promised `CheckBack` keeps its time and takes in the replies that arrive before it. The worker takes one ready job at a time, ordered by how much she likes the person (`Relationship::preference`) plus a waiting bonus. A job that waits for presence starts as soon as she comes online on that platform.
3. `run_turn` (`turn.rs`) decides, when she was not at the phone yet, whether she opens an availability window, answers once, or only says she is busy and queues a check-back (`LifeSim::pick_up`). It then syncs the chat session. On activation (no open session) it reads the unread messages plus at least `memory.fresh_context_messages` (3) earlier ones. While a session is open, everything said in the chat stays in context.
4. The stance pass rates the questions and claims in the newest message before she answers (see `stance.md`).
5. Related long memories are recalled, the prompt is assembled (`prompt.rs`, order in `prompts.md`) and the chat model streams the reply.
6. The watcher checks the stream as it arrives (loops, garbage, template tokens, length) and every tool call (auto-correction, duplicates, spam). Incidents trigger recovery: retry, flush the working context, truncate or abort.
7. The reply is stored with `Origin::Character`, split into chat bubbles where natural, and published as `message_outbound` with a typing delay.
8. Background jobs are queued: emotion appraisal, topic tracking, and memory consolidation every 20 messages.

In novel chats (`novel.md`) step 1 also checks that she is in the same scene as the user and awake. If not, the message is stored without a reply job and the receipt carries a notice; the reply comes when they meet. Otherwise the delay is a second or two. The prompt gets a "Where you are" section, and she has `go_to` and, with an avatar, `act`; `act` turns into an `animation` event sent right after her line.

## Loops inside the engine

- Reply worker (`turn::worker`): one turn at a time, so she never writes to two people at once.
- Life tick (`life::ticker`, every `life.tick_seconds`): emotion decay and loneliness, her activities starting, moving to their next part and ending (`activities.rs`), where she is in novel mode, online/offline per platform, goodbyes, spontaneous messages, session expiry, periodic state saves.
- Background worker (`background::worker`): appraisal, compaction, consolidation, embedding backfill. It waits while a reply is running so a single local GPU is not shared.

## Crate dependencies

`oshi-core` has no engine dependencies. The algorithm crates (`emotion`, `life`, `stance`) depend only on `oshi-core`. `oshi-memory` uses `store`, `llm` and `watcher`. `oshi-runtime` ties everything together; `oshi-api` exposes it; `oshi-cli` builds the binary. Modules depend only on `oshi-module-sdk` (which re-exports `oshi-core`).
