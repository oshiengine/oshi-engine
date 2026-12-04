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
- [x] Layouts for 16:9 (icon rail, full-width columns) and 1:2 (bottom tabs, one column), switched on aspect ratio
- [x] Overview: presence, mood, current activity, queue
- [x] Character: personality editor, profile, day plan preview
- [x] Users: features, linked accounts, relationship, profile notes
- [x] Memory: short memory editor, long memory search and delete, stances with timers
- [x] Models: providers, profiles, connection check
- [x] Modules and store tab, module settings forms from the manifest schema
- [x] API keys, updates and backups, watcher incidents
- [x] Update switches for core and modules; modules waiting for a newer core shown as "needs core X"
- [x] Settings set in the env file shown locked, with a marker that they come from `.env`
- [x] Logins built into the engine (username and password, test login admin/admin)
- [x] First-start setup screen that creates the owner login
- [x] Dark, OLED and light themes

## 0.4 Novel mode

- [x] Scenes: locations with a background image and a prompt describing the place
- [x] Scene changes driven by the conversation (`scene_changed` events)
- [x] Visual-novel message flow in the client
- [x] Presence in the shared space: she appears only when she is in the same place as the user
- [x] Live2D module: model loading, motions and expressions the LLM can trigger, synchronized start across clients (`animation` events on server time)
- [x] Novel UI part at `/novel`, or on its own domain; scene layouts for 16:9 and 1:2

## 0.5 Web chat

- [x] Chat UI part at `/` of the main domain, or on its own domain or subdomain
- [x] Layouts for 1:2 portrait and 16:9
- [x] Chat sub-modules (themes, stickers, attachments)
- [x] User accounts mapped to engine users

## 0.6 Self-hosting on Dokploy

- [x] Docker image `ghcr.io/oshiengine/oshi-engine` (stable, beta and version tags), data in the `/data` volume, launcher as entrypoint
- [x] First-party modules bundled as a local store in the image; `OSHI_INSTALL_MODULES` picks what is installed on first start
- [x] `docker-compose.yml` (default): engine with web chat, novel and settings
- [x] `docker-compose-lite.yml`: engine only
- [x] `docker-compose-full.yml`: engine with every module and the sidecar services they need
- [x] Compose files that work in Dokploy as they are: `env_file: .env`, named volumes, domains added in the Dokploy UI
- [x] Core self-update inside the container (`/data/bin/oshi`, newest binary wins) and image updates through redeploy, both with backup and rollback
- [x] Release workflow publishes the image and the module tarballs; store index repository
- [x] Dokploy template and a setup guide on the wiki

## 0.7 Browser and internet access

- [x] Search and page reading tools behind the `browser` feature
- [x] Rate limits and per-user permission

## 0.8 Calendar

- [x] Connect a user's calendar (CalDAV, Google Calendar)
- [x] She knows the user's plans and can follow up on them
- [x] Her own schedule exported as a read-only calendar

## 0.9 Availability windows

When she picks up the phone, reads the messages and decides to answer, she stays at the phone for a while.

- [x] Deciding to answer opens an availability window. Inside it there is no reply delay, only the time it takes to type, because the phone is already in her hand
- [x] The length of the window follows how available she is at that moment: hours on a free evening, a single message during a quick look at work, or no window at all when she can only say she is busy and will check later
- [x] "I'll check later" is a promise she keeps: she comes back to the chat when her availability allows, and a new window opens from there

## 0.10 Orientation

She keeps a coherent picture of where the user is and whether they are around.

- [x] The user's online status is tracked, so when she checks her phone she can see whether the user is online
- [x] Novel mode: she sees the user when they are in the same scene, and recognizes a message sent from the phone while the user is standing in front of her
- [x] Novel mode: when the user says they are going to a certain place, she remembers it
- [x] The novel and chat pages time out: a user who forgets the page open goes idle

## 0.11 Travel

- [x] Travel tool: she works out how long it takes to get from one place to another
- [x] Real places, with routes from OpenStreetMap data
- [x] Fictional places made by the user, connected to the novel mode scenes
- [x] She can pick any available way to travel, on foot included

## 0.12 Activities

- [x] Activity tool: she starts an activity with a timer, and sets its length when she calls the tool, based on the kind of activity
- [x] She is told what activity she is doing at the moment
- [x] Used whenever she or the user decides to do something extra
- [x] Sub-activities inside an activity, with free time between them. Sushi at 8 is a 2 hour activity: 20 minutes walking there, 5 minutes choosing from the menu, 1 hour eating, 20 minutes walking back home
- [x] Activities and sub-activities can be changed or cancelled on the fly
- [x] A history of activities, so she can look back at what she did during the day

## 0.13 Custom day plan

The owner shapes her week instead of picking one occupation. What is left open is still generated, the same way for a given seed and date.

- [x] Her week is a list of blocks edited in the settings UI. Each block has a title, the days it repeats on, a start and end time, a commute before and after it when there is one, her availability (how often she checks the phone and how long her availability windows last), and a prompt she reads while she is in it
- [x] Presets to start from: full-time job, part-time job, side hustle, school or university, shift work, gym, classes, family time, free time, sleep. A preset fills in every field and the owner changes what they want
- [x] Several at once: a part-time job in the morning and a side hustle in the evening, classes twice a week
- [x] Repeats beyond every week: every other week, the first Monday of the month, a date range such as an exam period or a holiday, and one-off changes for a single day
- [x] A little randomness per block, so the times move by a few minutes from day to day and a block can be skipped now and then
- [x] Each block can name the novel mode scene she is in, instead of matching scenes by activity
- [x] The generator fills the rest around the fixed blocks: sleep, meals, chores, evenings out
- [x] The week preview in the Character view shows fixed and generated blocks apart, and a click on a block opens it for editing
- [x] The current `character.occupation` settings become her first block, so existing installs keep the same week

## 0.14 Contact list

She has a contact for every person she knows: the users of the engine, and people who exist only in her life, like friends, family and coworkers.

- [x] Each contact holds what she thinks of the person, the relationship, the memories tied to them, the apps she can reach them on, and where they live
- [x] The relationship values and her notes about each user (`memory/users/<id>.md`) move into the contact, with nothing lost on the way
- [x] Apps come from the accounts linked to the user. People who are not users have no app, so she can talk about them and plan with them but cannot write to them
- [x] She can look people up while she talks (who is this, when did we last see each other) and the list is updated after conversations, like the profiles today
- [x] The owner sees and edits the contacts in the settings UI, and can add the people of her life by hand

## 0.15 Random events

- [x] Now and then the engine asks the model to put an event in her calendar. How often depends on how active her social life is (`sociability`, her mood, how busy her week already is), and the roll comes from the seed and the date like the rest of her life
- [x] The event fits around her day plan and shows up in her schedule and in her calendar feed
- [x] For a social event she may invite people from her contact list. A user is invited on one of the apps she has for them and can say yes or no; the answer goes in the event
- [x] She talks about her events before and after they happen, and what happened there becomes a memory

## 0.16 Avatars from games

Her model in novel mode can be a Live2D or a Spine rig taken from a gacha game, imported as the extractor wrote it and shown without setup. Most of the games people take rigs from use Spine: NIKKE, Blue Archive, Brown Dust 2, Last Origin, and Azur Lane for its dynamic skins and chibis. Live2D covers Azur Lane's Live2D skins, MementoMori, Path to Nowhere and Reverse: 1999.

- [x] Live2D becomes one kind of avatar. Settings, the feature switch, routes, events and CLI get `avatar` names; the `live2d` names keep working
- [x] Spine import: a zip or a dropped folder with `.skel` or `.json`, `.atlas` and its texture pages. Unity suffixes (`.skel.bytes`, `.atlas.txt`, `.asset`) are stripped and files are recognised by their content
- [x] The Spine version comes from the skeleton (binary header or `skeleton.spine`), premultiplied alpha from the atlas (`pma:`; for 3.x atlases a guess the owner can flip in the preview)
- [x] One avatar can hold several skeletons drawn in order: a Blue Archive memorial lobby with its background, Azur Lane's `_T`, `_B` and `_M` parts
- [x] Spine 3.6 to 4.2, each version played by its own official `spine-webgl` build, because Spine data only loads in a runtime with the same major and minor version. Newer versions are added when games move to them
- [x] The Spine runtime is never shipped. The owner accepts the Spine Runtimes License once, and the engine downloads the builds the imported avatars need and serves them, like Cubism Core
- [x] `act` on Spine rigs: animations instead of motion groups, played on their track (Blue Archive pairs `_A` and `_M` animations on two tracks), skins as outfits. Idle and talk animations are found by name and can be changed
- [x] Her mouth moves while she speaks: the talk animation or mouth slot on Spine, the lip sync parameters on Live2D
- [x] Live2D exports from AssetStudioMod (`model3.json` with `motion3.json`) import as they are. Azur Lane and MementoMori keep their motions as Unity AnimationClips, which that export converts
- [x] Touch: tap and head-pat areas from the rig (Live2D hit areas, Spine bounding boxes and touch or pat animations). The rig reacts, and she is told what the user did
- [x] Head and eyes follow the pointer on both kinds. Parameters or bones the owner marks follow a drag, for rigs like Azur Lane's skins with full parameter control
- [x] Preview in the settings UI: the avatar plays right after the import, with its animations, expressions and touch areas to try and to describe for her
- [x] Cubism 2 models (`.moc`, `.model.json`) through the legacy Live2D runtime, with the runtime file uploaded by the owner. None of the games above needs it

The engine does not decrypt game files. NIKKE (part of its bundles), Path to Nowhere and Reverse: 1999 encrypt or pack their assets, so their rigs have to be extracted with community tools first.

## 0.17 Logs and debugging

- [x] Message log: every message in and out, on every platform and for every user, in one list in the settings UI, filtered by user, platform and chat
- [x] Debug mode, off by default: logs everything the engine does (prompts, model answers, tool calls, life and scheduler decisions, the delays it rolls), readable in the settings UI and in the log file. Keys and passwords stay masked

## Reliability

- [ ] Watcher: slow responses. A model call that goes over a set time to its first token or to its end is recorded as an incident
- [ ] Fallback model in the settings for each model route (chat, background, vision, transcription), used when the provider fails after its retries or answers too slowly. Each switch to the fallback shows up as a watcher incident

## Privacy

- [ ] Privacy policy page, served by the engine and linked from every UI part and the sign-in card. The owner edits the text, starting from a template that lists what is stored and which providers receive it
- [ ] GDPR: each person can download everything held about them (messages, memories, profile, calendar data) and delete it; consent is asked before anything optional is recorded; retention periods for each kind of data, debug logs and replays included
- [ ] User experience tracking, off by default: mouse movements, clicks, scrolling and session replays from the web UI parts, kept on the owner's server to help improve the platform. When it is on, people are asked for consent first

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
- [ ] Many chat messages in a row while she is offline give a chance that she picks up the phone to check. The chance is rolled once; if it fails, more messages do not roll it again. Today each message rolls its own reply delay and the earliest one wins, so more messages make her answer sooner

## Fixes

General problems and bugs found while testing the app by hand. Not tied to a milestone.

- [x] Two engines polling the same Telegram bot token split the messages between them without telling anyone. Telegram answers `getUpdates` with 409 Conflict, the module only logs a warning every 10 seconds and keeps reporting itself connected, so each message lands on whichever instance polled first. Detect the 409, mark the module as failing with "another instance is using this bot token", and show it in `oshi status`, `oshi doctor` and the settings overview
- [x] `PUT /v1/character/profile` replaces the whole profile, and `CharacterProfile` has `#[serde(default)]`, so any field missing from the body is silently reset to its default (time zone `UTC`, name `Oshi`, age 24). Reject incomplete bodies, or make the route a merge
- [x] Deleting a user leaves their chats and messages behind with `user_id` set to null. They still show in `GET /v1/chats` and can still reach her memory, and there is no `DELETE /v1/chats/{id}`. Delete a user's private chats with them, and add a route to delete a chat
- [x] The compose service is called `engine`. Dokploy puts every routed service on the shared `dokploy-network`, where the bare service name becomes a DNS alias other stacks can resolve by mistake. Rename it to `oshi-engine` in the three compose files and the Dokploy template