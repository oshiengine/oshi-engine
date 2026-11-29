# Roadmap

Modules are listed in build order. A checked box means the code is in the repository and builds; it does not mean the feature is finished.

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
- [ ] Release pipeline: tagged builds for Linux x86_64 and aarch64, checksums, store index repository
- [x] End-to-end run against a real local model (Ollama, qwen2.5 3B) in the harness
- [ ] Prompt and default tuning on 7B+ models; a long multi-day run with a manual clock

## 0.2 Telegram

- [x] Bot module: long polling, private and group chats, mentions and replies, typing indicator, ordered delivery
- [ ] Photos and voice messages (download, describe with a vision model, transcribe)
- [ ] Sending stickers and photos
- [ ] Linking a Telegram account to an existing user from the chat (one-time code)

## 0.3 Settings UI

- [ ] Overview: presence, mood, current activity, queue
- [ ] Character: personality editor, profile, day plan preview
- [ ] Users: features, linked accounts, relationship, profile notes
- [ ] Memory: short memory editor, long memory search and delete, stances with timers
- [ ] Models: providers, profiles, connection check
- [ ] Modules and store tab, module settings forms from the manifest schema
- [ ] API keys, updates and backups, watcher incidents
- [ ] Login module (username and password, test login admin/admin)
- [ ] Dark, OLED and light themes

## 0.4 Novel mode

- [ ] Scenes: locations with a background image and a prompt describing the place
- [ ] Scene changes driven by the conversation (`scene_changed` events)
- [ ] Visual-novel message flow in the client
- [ ] Presence in the shared space: she appears only when she is in the same place as the user
- [ ] Live2D module: model loading, motions and expressions the LLM can trigger, synchronized start across clients (`animation` events on server time)

## 0.5 Web chat

- [ ] Chat module with its own HTTP server, custom domain or subdomain
- [ ] Optimized for 1:2 portrait screens
- [ ] Chat sub-modules (themes, stickers, attachments)
- [ ] User accounts mapped to engine users

## 0.6 Browser and internet access

- [ ] Search and page reading tools behind the `browser` feature
- [ ] Rate limits and per-user permission

## 0.7 Calendar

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
- [ ] Optional TLS and a built-in reverse proxy for the web chat domain
