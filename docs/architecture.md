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

## Data directory

Everything an instance owns lives under one directory (`$OSHI_HOME`, default `~/.local/share/oshi`), see `oshi_core::paths::DataPaths`:

```
oshi.toml                 config
oshi.db                   SQLite: users, identities, chats, messages, memories, keys, settings, incidents
cli.key                   owner key for the local CLI (0600)
character/personality.md  personality prompt, written by the owner
character/scenes/         novel mode locations
memory/short.md           short memory note
memory/users/<id>.md      her notes about each user
memory/stances.json       stance ledger
prompts/engine/*.md       overrides for assets/prompts/engine
prompts/models/*.toml     overrides and additions for model profiles
modules/<id>/             installed versions, state.json, settings.json, data/
backups/                  pre-update backups
logs/                     engine and module logs
run/                      update marker, staged binaries
```

## One reply, step by step

1. A module posts an `InboundMessage`. `Engine::receive` (`oshi-runtime/src/inbound.rs`) resolves the sender through `identities`, applies the unknown-user policy and the `chat` feature, stores the message and computes a reply delay from the life simulation (`LifeSim::reply_delay`): seconds when she is online, minutes to hours when she is busy, until morning when she sleeps.
2. A `Reply` job goes into the scheduler. Jobs for the same chat merge. The worker takes one ready job at a time, ordered by how much she likes the person (`Relationship::preference`) plus a waiting bonus. A job that waits for presence starts as soon as she comes online on that platform.
3. `run_turn` (`turn.rs`) syncs the chat session. On activation (no open session) it reads the unread messages plus at least `memory.fresh_context_messages` (3) earlier ones. While a session is open, everything said in the chat stays in context.
4. The stance pass rates the questions and claims in the newest message before she answers (see `stance.md`).
5. Related long memories are recalled, the prompt is assembled (`prompt.rs`, order in `prompts.md`) and the chat model streams the reply.
6. The watcher checks the stream as it arrives (loops, garbage, template tokens, length) and every tool call (auto-correction, duplicates, spam). Incidents trigger recovery: retry, flush the working context, truncate or abort.
7. The reply is stored with `Origin::Character`, split into chat bubbles where natural, and published as `message_outbound` with a typing delay.
8. Background jobs are queued: emotion appraisal, topic tracking, and memory consolidation every 20 messages.

## Loops inside the engine

- Reply worker (`turn::worker`): one turn at a time, so she never writes to two people at once.
- Life tick (`life::ticker`, every `life.tick_seconds`): emotion decay and loneliness, online/offline per platform, goodbyes, spontaneous messages, session expiry, periodic state saves.
- Background worker (`background::worker`): appraisal, compaction, consolidation, embedding backfill. It waits while a reply is running so a single local GPU is not shared.

## Crate dependencies

`oshi-core` has no engine dependencies. The algorithm crates (`emotion`, `life`, `stance`) depend only on `oshi-core`. `oshi-memory` uses `store`, `llm` and `watcher`. `oshi-runtime` ties everything together; `oshi-api` exposes it; `oshi-cli` builds the binary. Modules depend only on `oshi-module-sdk` (which re-exports `oshi-core`).
