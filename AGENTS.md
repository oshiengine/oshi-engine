# AGENTS.md

Notes for coding agents working on this repository. Read this file first, then the relevant page in `docs/`.

## What this is

Oshi Engine is a self-hosted backend that runs one LLM character as if she were a person: she has a daily schedule, moods, opinions she sticks to, and one shared memory across every app she is reachable on. The engine is a Rust workspace. Platforms (Telegram, web chat, novel mode, ...) are separate module processes that talk to the engine over its HTTP and WebSocket API. The settings UI in `frontend/` is optional; everything can be done with the `oshi` CLI.

## Layout

```
crates/
  oshi-core        shared types, config, ids, events, paths, prompt templates
  oshi-store       SQLite (users, chats, messages, memories, keys, settings)
  oshi-auth        API keys, access levels, scopes
  oshi-i18n        Fluent strings from locales/
  oshi-llm         provider traits, OpenAI-compatible client, model profiles
  oshi-memory      short memory file, vector long memory, user profiles, sanitizer, topic tracker
  oshi-emotion     emotion dynamics, appraisal, relationship updates
  oshi-life        simulated day, presence, reply delays, initiative
  oshi-calendar    iCalendar, repeating events, CalDAV, her schedule as a feed
  oshi-travel      places, distances, estimates, MOTIS answers, which way she takes
  oshi-stance      stance ledger (anti-agreeableness)
  oshi-watcher     guardrails: loops, artifacts, tool call fixing, duplicate calls, compaction spam
  oshi-modules     module manifests, store registry, installer, supervisor
  oshi-update      engine self-update, backups, rollback
  oshi-runtime     the engine: scheduler, turns, prompt assembly, background jobs, life tick
  oshi-api         axum REST + WebSocket API
  oshi-module-sdk  client library for module authors
  oshi-cli         the `oshi` binary
modules/telegram   first platform module
modules/browser    web search and page reading tools
assets/prompts     engine prompt templates and model profiles (embedded at build time)
locales/en         Fluent files for CLI, engine and UI strings
modules/settings   settings UI module (manifest; `npm run build` in frontend/ fills ui/)
frontend/          settings UI source (Vite + TypeScript)
web-shared/        helpers, API types and CSS that every web UI imports as @shared/...
docs/              documentation for agents and contributors
```

## Rules

- Tests and harnesses live outside the repository, in `../oshi-engine-harness` (a separate Cargo workspace with path dependencies on these crates). Do not add `#[cfg(test)]` modules or `tests/` directories here.
- Every user-facing string goes through `oshi-i18n` and `locales/`. Prompts for the model are not localized; they live in `assets/prompts/`.
- Nothing produced by the engine may reach memory. Engine text is stored with `Origin::Engine` or `Role::System`, and memory writers only see messages where `StoredMessage::is_memorable()` is true. Model output passes through `oshi_memory::sanitize` before it is stored. Keep both layers when changing memory code.
- Time-dependent algorithms take `now` as a parameter and never call `Utc::now()` themselves. The engine reads time through `oshi_core::time::Clock`.
- The life simulation must stay deterministic for a given seed and date. Use `oshi_core::rng::SplitMix64`, not `rand`.
- Integrations use the real service API (the real Telegram Bot API, a real OpenAI-compatible server). No mock implementations in the repo.
- New settings must apply live when saved from the settings UI. A restart is only allowed for env file changes and software updates. Every setting also gets an env name (`docs/configuration.md`) and a commented line in `.env.example`.
- Every UI view is designed for 16:9 and 1:2 first (`docs/frontend.md`).
- `unsafe` is forbidden in the workspace.
- Keep code comments short and plain.
- Do not add AI co-author trailers to commits.

## Commands

```
cargo build --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cd ../oshi-engine-harness && cargo test          # tests
cargo run -p oshi-cli -- init --home /tmp/oshi    # throwaway instance
cargo run -p oshi-cli -- serve --home /tmp/oshi
```

`oshi init` creates the owner user and an owner API key in `<home>/cli.key`. Test logins for the settings UI are `admin` / `admin` when the UI login module is used.

## Where to look

| Task | Start in |
|---|---|
| How a reply is produced | `docs/architecture.md`, `crates/oshi-runtime/src/turn.rs` |
| Prompt text and order | `docs/prompts.md`, `assets/prompts/`, `crates/oshi-runtime/src/prompt.rs` |
| Providers and model profiles | `docs/llm.md`, `crates/oshi-llm` |
| Tests and live runs | `docs/testing.md`, `../oshi-engine-harness` |
| Memory | `docs/memory.md`, `crates/oshi-memory` |
| Schedule, presence, spontaneous messages | `docs/life.md`, `crates/oshi-life` |
| Her week: blocks the owner sets, presets, repeat rules, the occupation as her first block | `docs/life.md` (Her week), `crates/oshi-core/src/week.rs`, `crates/oshi-life/src/plan.rs`, `crates/oshi-runtime/src/week.rs`, `crates/oshi-api/src/routes/week.rs`, `frontend/src/views/week.ts` |
| Contacts: everyone she knows, her notes, look_up_person, people added after conversations | `docs/memory.md` (Contacts), `docs/api.md` (Contacts), `crates/oshi-store/src/contacts.rs`, `crates/oshi-runtime/src/contacts.rs`, `crates/oshi-api/src/routes/contacts.rs`, `frontend/src/views/contacts.ts` |
| Her activities: plans on top of the day, parts, history | `docs/life.md` (Activities), `crates/oshi-life/src/planned.rs`, `crates/oshi-runtime/src/activities.rs`, `crates/oshi-api/src/routes/activities.rs`, `frontend/src/views/activities.ts` |
| Her own events: the daily roll, free time, invites and answers, how it went | `docs/life.md` (Her own events), `crates/oshi-life/src/events.rs`, `crates/oshi-runtime/src/life_events.rs`, `crates/oshi-store/src/life_events.rs`, `crates/oshi-api/src/routes/life_events.rs`, `frontend/src/views/activities.ts` |
| Opinions and pushback | `docs/stance.md`, `crates/oshi-stance` |
| Novel mode: scenes, positions | `docs/novel.md`, `crates/oshi-runtime/src/novel.rs`, `scenes.rs`, `crates/oshi-api/src/routes/novel.rs`, `modules/novel` |
| Avatars: Live2D and Spine import, runtimes, `act`, touch, the preview | `docs/novel.md` (Avatars), `crates/oshi-runtime/src/avatar/`, `crates/oshi-api/src/routes/avatars.rs`, `modules/novel/web/src/avatar.ts` |
| Guardrails | `docs/watcher.md`, `crates/oshi-watcher` |
| Message log, debug mode, masking, debug caps | `docs/logs.md`, `crates/oshi-core/src/debug.rs`, `crates/oshi-runtime/src/debug.rs`, `crates/oshi-llm/src/traced.rs`, `crates/oshi-store/src/debug_log.rs`, `crates/oshi-api/src/routes/logs.rs`, `frontend/src/views/messages.ts`, `debug.ts` |
| Web search and page reading | `docs/browser.md`, `modules/browser` |
| Calendars, follow-ups, her schedule feed | `docs/calendar.md`, `crates/oshi-calendar`, `crates/oshi-runtime/src/calendar.rs` |
| Places, travel times, trips between scenes | `docs/travel.md`, `crates/oshi-travel`, `crates/oshi-runtime/src/travel.rs`, `frontend/src/views/places.ts` |
| Whether people are online, idle pages, where people went | `docs/api.md` (People online), `docs/novel.md` (Who she sees, Where they went), `crates/oshi-runtime/src/user_presence.rs`, `whereabouts.rs`, `web-shared/src/idle.ts` |
| Writing a module | `docs/modules.md`, `crates/oshi-module-sdk`, `modules/telegram` |
| Web UI serving, logins, first-start setup | `docs/frontend.md`, `crates/oshi-api/src/ui.rs`, `crates/oshi-api/src/routes/auth.rs`, `modules/settings` |
| API routes and events | `docs/api.md`, `crates/oshi-api/src/routes` |
| Updates and backups | `docs/updates.md` |
| Docker, Dokploy, env file, UI domains | `docs/deployment.md`, `docker/`, `docker-compose*.yml`, `dokploy/` |
| Config keys | `docs/configuration.md`, `crates/oshi-core/src/config.rs` |
| UI conventions, shared web code | `docs/frontend.md`, `web-shared/` |

Planned work is in `ROADMAP.md`. Public documentation goes to the GitHub wiki, not to `docs/`.
