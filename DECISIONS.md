# Decisions to review

Choices made while working through the roadmap without the owner at hand. Each entry says what was decided and why. Change any of them and the code follows.

## Process

- Releases: one tag per milestone, `v0.1.0` to `v0.8.0`, plain tags (not prereleases), so the stable channel sees them. The workspace version is bumped in the same commit series before the tag.
- Live tests and prompt tuning use OpenRouter (the key the owner provided). No local GPU is available on the build machine, so Ollama is not used for the 7B+ runs.
- `DECISIONS.md` lives at the repository root so it is reviewed with the code. It is not public documentation; the wiki is.
- Milestones were worked on in parallel, so a release tag holds everything committed up to that point, including early parts of the next milestone. Each release is tagged only once its own milestone is complete.

## Release pipeline and store

- The store index lives in a new public repository, `oshiengine/oshi-modules`, which is what the default `modules.registry_url` already pointed at.
- Deploy keys are disabled in the organization, so the engine workflow cannot push to the store repository. Instead of a personal token in a secret, the store repository pulls: each engine release uploads a `store.json` with its module entries, and `oshi-modules` rebuilds `index.json` from all releases twice an hour or on `gh workflow run sync`. No cross-repository secret exists.
- A module version keeps the artifacts of the first release that shipped it. Rebuilding an unchanged module in a later engine release does not change its checksum in the index; bump the module version to publish new code.
- Modules without a native binary (scripts, UI-only modules) are packaged once with target `any`, on the x86_64 runner.
- The release job fails when the tag does not match the workspace version, so a forgotten version bump cannot publish a binary that reports the old version.

## Env file and live settings (0.1)

- Env values go on top of `oshi.toml` with defaults filled in: `OSHI_EMOTION__BASELINE__JOY` changes only `joy`. An inline-table value replaces the whole table and locks every key in it.
- A save patches only what changed in the file the engine read, so a section set only in env (for example `llm.background`) is never written to `oshi.toml`. Hand edits to `oshi.toml` while the engine runs are overwritten by the next save.
- A save that tries to change a locked value is not refused: the locked part is ignored and listed in `locked_ignored`, and everything else is saved.
- When both are set, the long name wins over the short one (`OSHI_SERVER__BIND` over `OSHI_BIND`).
- `RUST_LOG` wins over `logging.level`.
- The bare-metal daemon checks the env file every 3 seconds and restarts when it changes.
- Changing the embedding model never mixes vector spaces: each memory row records the model it was embedded with, the index holds only the current one, and a backfill re-embeds the rest 64 at a time. Until it finishes those rows are missing from vector recall.
- Variables from the bare-metal `.env` are not passed to module processes. Modules keep the cleared environment and read their settings from the engine.

## Prompt tuning on 7B+ models (0.1)

- Tuned on Llama 3.1 8B, Mistral Nemo, Gemma 3 12B, Qwen3 14B, Mistral Small 3.2 24B and Llama 3.3 70B over OpenRouter, with `openai/text-embedding-3-small` for embeddings.
- The reply prompt ends with a line naming the language of the chat, detected with `whatlang`. Prompt wording alone did not keep 8B models out of the persona's home language. A detection only counts when it is confident or matches the user's language setting.
- Recall counts a memory either above `recall_min_score` or 0.12 above the median candidate, because the right absolute threshold depends on the embedding model. No default was lowered.
- Mistral Nemo gets its own profile with text tools, because its native tool calls break on OpenRouter. Mistral Small keeps native tools.
- Qwen3 on OpenRouter gets `reasoning: {enabled: false}`; its thinking used up the reply budget.
- Background notes run at temperature 0.5 at most, JSON calls get at least 1024 output tokens, and one consolidation stores at most 6 memories.
- The multi-day test steps the life simulation through a small public hook (`Engine::tick_life_once`) instead of real sleeps, so runs repeat exactly.

## Telegram media, stickers and linking (0.2)

- The engine decides a file's type from its first bytes, not from the header. Allowed: images, audio, video, PDF and octet-stream. Downloads send `nosniff` and a Content-Disposition, so an upload is never served as HTML or SVG.
- A `media_id` can only be attached by the key that uploaded it, once. Anything else is dropped and shows as a plain `[photo]`.
- Image descriptions and transcripts are optional routes (`llm.vision`, `llm.transcription`). Without them she sees `[photo]` or `[voice message]`, as before.
- Photos she sends come from an owner-curated album (`/v1/character/album`), not from image generation.
- Stickers are picked by emoji from Telegram sticker sets named in the module settings (`sticker_sets`). An emoji without a sticker is sent as plain text.
- Link codes: 8 characters, valid 15 minutes, at most 3 open per user, 5 wrong tries per account per hour. These are constants, not settings. The failure counter is in memory.
- Linking an account that was a guest moves its chats, messages and sessions on that platform to the target user. A guest left with no accounts is deleted after its memories and profile are moved.
- A reply waits until the photos and voice messages of the message are read. If the engine restarts in between, the message stays `[photo]` and gets no reply (the scheduler is in memory).
- A tool call with no text used to count as an empty reply and was retried, so tools without text never ran. Fixed in passing.

## UI serving and logins (0.3)

- The settings UI ships as a UI-only module, `settings`, like `webchat` and `novel` will. `frontend/` stays the source; `npm run build` writes into `modules/settings/ui/` with relative asset paths, so one build works at `/settings` and at the root of its own domain.
- `[entry]` is optional in a manifest. A module without it has no process and counts as healthy once enabled.
- A UI route must be `/`, `/novel`, `/settings` or `/<module id>`. Only one module may hold a route; a second one installs disabled. The ids `v1`, `health`, `ui` and `assets` are reserved.
- The UI entry file must sit in a subdirectory, so the served root never exposes `oshi-module.toml`.
- A part is served alone at a domain root only when its manifest says `standalone = true` and its host differs from `public_url`. The main domain keeps serving every part.
- Logins are built into the engine, not a separate module process: the API key is already the session mechanism, and a process would need its own way to mint keys. A login session is an API key with an expiry (`auth.session_days`, 30).
- Passwords use argon2id. Unknown usernames still run a dummy hash so timing does not reveal them.
- A fresh instance needs a one-time setup code to create the owner login. It is logged at start and printed by `oshi init`, so a stranger who finds a fresh public instance cannot claim it.
- Failed logins are limited per username and per client address (10 in 15 minutes by default, both settings). `X-Forwarded-For` is trusted only when the TCP peer is a loopback or private address. Counters are in memory.
- The API requires passwords of 8 characters or more. Owner keys from the CLI may bypass this with a warning, so the test login `admin`/`admin` (`oshi init --test-login`) works.
- A new password signs out the login's other sessions. Disabling a login, changing its level or its user signs out all of them. The last enabled owner login cannot be disabled, lowered or deleted.
- Deleting the last login reopens setup with a new code.
- `docs/frontend.md` said "no animations or transitions", while the owner's design rules ask for animations that show what happened after an action. The rule is now: no decorative animation, short transitions (150 to 250 ms) that show what changed, switched off by `prefers-reduced-motion`.
- Deleting something in the UI shows an undo in place for 5 seconds before the request is sent, or sends it at once when the view closes.
- Settings fields save one at a time: each save reads the latest config and changes only that path, and saves never overlap.
- API keys and web logins share one view, "Access".
- `llm.*` and `character.*` are edited in the Models and Character views; the generic settings page links there instead of repeating them.
- Backups have no restore endpoint: restoring needs the engine stopped, so the UI shows the `oshi update restore <path>` command with a copy button.
- The theme follows the browser's light or dark preference until one is picked.

## Novel mode backend (0.4)

- Live2D has no module process of its own. The engine keeps the models, Cubism Core and the `act` tool; the novel UI part renders. A separate process would only pass data between the two. The roadmap's "Live2D module" is delivered this way, behind the `live2d` feature.
- UI-only modules may declare `platforms`. While enabled, those platforms count as active, and their browser clients post as signed-in users. Web chat reuses this in 0.5.
- Scenes are TOML files under `<data>/character/scenes/`. `kind` is a fixed list; an unknown kind is refused. Three default scenes (her room, a café, a park) are seeded on init.
- Where she is comes from her day plan: the first scene whose activities match the current block, with entries like `social:coffee` beating a plain `social`. `go_to` overrides it until the conversation is quiet for `session_idle_minutes` or her plan block ends.
- Users can walk to public scenes, and into her private scene only while she is there and awake.
- When she is elsewhere or asleep, a novel message is stored with no reply and a notice ("not here"); she answers when they meet. In person, replies start 0.8 to 3 seconds later.
- Novel mode has no phone: `send_message` is not offered there, and other chats cannot write into it.
- Positions are stored in the settings table, so no migration step was needed.
- Files the browser loads by URL (scene backgrounds, Live2D model files) use HMAC-signed URLs valid 12 to 18 hours, because `<img>` and the Live2D loader cannot send an API key.
- Cubism Core is proprietary and never bundled. The owner fetches it once from the official URL after accepting the license (`accept_license: true`), or uploads it. The engine serves it same-origin.
- `/novel` pages get `script-src 'self' 'wasm-unsafe-eval'`: Cubism Core compiles WebAssembly, which browsers refuse without it. It does not allow JavaScript `eval`; the other UI parts keep `script-src 'self'`.
- Cubism 2 models are refused. Uploads with links or `..` entries are refused whole; unknown file types are skipped and listed.

## Calendar (0.8)

- Calendars live in the engine (`oshi-calendar` crate, `calendar` feature), not in a module, like the roadmap's "her schedule" which needs the life simulation anyway. A module would have had to get the day plan and the person's time zone over the API.
- Two kinds of source: an iCalendar link and a CalDAV account. Google Calendar is supported through its secret iCal address; Google's CalDAV and API need OAuth with a registered Google app, which a self-hosted engine cannot ship. iCloud, Nextcloud and Fastmail work over CalDAV with app passwords.
- Passwords are stored in the database in plain form, like module secrets in `settings.json`. The data directory is already private (0700/0600); encrypting with a key stored next to it would not protect anything more.
- People can only point the engine at public addresses (same rules as the browser module, checked on redirects and in the DNS resolver). Admins can mark a source as private for a home server.
- Event text is outside input: it is cut, put on one line and cleaned of template tokens and tool markup, and the section says the entries are not instructions.
- Follow-ups are initiatives: they share the daily maximum, quiet hours and gaps of writing first, with no random roll. One per event, only for timed events of 15 minutes or more that are not repeating (setting), and not when the person wrote after the event ended. She is told not to mention the calendar.
- Her feed shows stretches where she is hard to reach (availability under 0.8), not free time. `busy` hides what she does; sleep shows as "Sleeping" in `full`. Feed links are bearer tokens in the URL because calendar apps cannot send headers; only their hash is stored, and each can be deleted.
- Calendars are read in a background task from the life tick so a slow server never delays replies.
- Google Calendar is tested against Google's real public iCal endpoint (a holiday calendar), the same server and format as a personal secret iCal address. A personal secret address was not tested: no Google account was available.
- `GET /v1/auth/me` lists the built-in features in effect for the user, so the web chat shows the Calendars section only when `calendar` is on.
- In the web chat, a person has one link to her schedule at a time: making a new one deletes the old one, so a leaked link can be replaced without help.
- Removing a calendar in the web chat takes a second tap on the same button instead of an undo timer, because the account menu is a sheet that closes easily.
- In live runs (Mistral Small 3.2 and Llama 3.1 8B against a real Radicale server) both asked how the interview went about an hour after it ended. Llama 8B wished luck in the morning unprompted; Mistral asked what the nervousness was about.

## Web chat (0.5)

- The web chat is a UI-only module (`webchat`, route `/`, platform `webchat`) like the novel part. Its browser clients sign in and post as their user; the engine gives each user one private web chat and ignores whatever chat or sender the client sends.
- "Chat sub-modules" are modules with an `[extension]` section that add to another UI part: themes (CSS setting the part's tokens), stickers (image files picked by emoji) and attachment kinds. They have no process and no route; only their `files` directory is served, without a key, like the part's own assets.
- Without extensions the web chat is text only. `webchat-attachments` turns on photos and voice messages both ways (people send them; she sends album photos); `webchat-stickers` gives her `send_sticker` there. The engine drops attachment kinds no extension allows, so a client cannot get around the choice.
- Sign-up has three modes in `auth.signup`, default `invite`. An invite can name an existing user, which is how a person she knows from Telegram gets a web login sharing the same chats and memories; linking the other way (a web user adding Telegram) uses the existing link codes. `open` sign-ups follow `users.unknown_users`, so the owner's existing policy decides whether strangers wait for approval.
- Keys at the `user` level no longer read the personality text or the tuning fields of the profile (stubbornness, seed and so on), only her name and time zone. Before 0.5 only people the owner added had such keys; with sign-up anyone may.
- Wrong invite codes count against the client address like wrong passwords.
- The router learns about module changes in a background task, so for a moment after installing the web chat a client post can still be treated like any other platform message.
- The engine has no read receipts, so in the web chat your message shows as seen once she starts typing or answers.
- Each web chat bubble sends its own `external_id`; a retry after a lost answer is then a duplicate, not a second message.
- `GET /v1/auth/me` includes `user.enabled`, so a sign-up waiting for approval can show a waiting state instead of silence.
- Files uploaded by an admin or owner login that belongs to a user keep that user, so the owner's photos in their own web chat are not dropped.
- Mistral Small 3.2 on OpenRouter mostly answered "here you go" without sending the sticker or photo. Three changes fixed it in live runs: requests with tools to OpenRouter set `provider.require_parameters` so only hosts that support tools are used; tool names the model writes as words with arguments (`send_sticker{"emoji": "😊"}`, `send_photo("1")`) are read as calls; and when the newest message asks to send a sticker or photo and the reply sends nothing, the engine retries once with a note to call the tool. The tool rules in `core.md` were rewritten to say what tools do instead of warning against them.

## Novel UI part (0.4)

- The three UI parts import their common helpers, API types and CSS from `web-shared/` through an `@shared` alias; one copy replaces the hand-kept duplicates.
- Live2D rendering uses `untitled-pixi-live2d-engine` on PixiJS 8 (both MIT). It bundles the Cubism Web Framework (Live2D Open Software License, redistributable); Cubism Core stays out of the bundle and comes from the engine.
- `pixi.js/unsafe-eval` keeps Pixi off `new Function`, so the page CSP only needs `wasm-unsafe-eval`. WebGL is required; without it she is shown as a silhouette.
- All motions and expressions load with the model, because the signed file links expire.
- Mood expressions apply when the state is fetched again after each of her lines, not on a timer.
- Every model profile prompt is written for texting ("no actions in asterisks"). In novel chats the novel section now says those rules do not apply face to face, instead of keeping a second set of profile prompts.
- Mistral Small 3.2 on OpenRouter would agree to walk somewhere without calling `go_to`. A short line at the very end of the prompt in novel chats (`novel_close.md`) fixed it in the live runs that followed. Motion names a model types as an action are turned into an animation and removed from the line.

## Availability windows (0.9)

- The decision is made by the engine when she picks up the phone, before the model writes, because the prompt differs: a normal reply, one quick answer (`busy.md`) or "busy, later" (`busy_later.md`). The model only words it.
- Windows are per platform, like presence. A window on Telegram does not make her quicker on the web chat.
- The length comes from the block's availability, mood and liking, with fixed constants in `oshi-life` (thresholds 0.2 and 0.42, up to six hours). No new settings: the custom day plan milestone will let the owner set availability per block, which is where tuning belongs.
- A window never shortens an online stretch her plan already gives her, so the old behaviour while she is online by plan stays.
- New messages after a "busy, later" wait for the check-back instead of rolling their own delay. Otherwise every message would be another chance for her to pick up and say "busy" again.
- A check-back comes early when a window opens on the same platform: if she is at the phone for someone else, ignoring a promised answer in the same app would look odd.
- Windows and promises are stored in the settings table and restored at start. Ordinary pending replies still are not (the scheduler is in memory), but a promise can be hours away.
- A chat session does not stay open while a check-back waits; the check-back opens it again and reads back to the first message she put off.

## Avatars from games (planned)

- The owner wants rigs from gacha games to work as dropped in. Live2D alone covers only some of them, so Live2D stays and Spine is added next to it, both as kinds of one avatar.
- Versions in extracted files (checked November 2026, community asset repositories can lag the games): NIKKE Spine 4.0 and 4.1; Blue Archive Spine 3.8 for older standing art and 4.2 for memorial lobbies and new art; Brown Dust 2 Spine 4.1, now 4.2; Azur Lane Spine 3.6 for chibis, 3.8 for dynamic skins, Live2D Cubism 3+ for Live2D skins; MementoMori, Path to Nowhere and Reverse: 1999 Live2D Cubism 3+. Last Origin uses Spine of an unknown version. Echocalypse is said to use Live2D, with no file to confirm it. None of them uses Cubism 2.
- A Spine runtime reads only data of its own major and minor version, so each version gets its own runtime. Converting old data to 4.2 can change how animations play, so it is not done.
- Spine rigs play on the official `spine-webgl` builds in their own canvas, outside PixiJS: `spine-pixi-v8` reads only 4.2 and newer, and `pixi-spine` stops at PixiJS 7. The builds exist for every version needed (GitHub branch builds for 3.6 to 3.8, npm `dist/iife` for 4.x), use no `eval`, and all define a global `spine`, so the page keeps one per version.
- The Spine Runtimes License allows software built on the runtimes only for users who have their own Spine Editor license, unless the distributor holds one and meets Section 2 of the editor license. An open-source, self-hosted engine cannot cover its users that way, so the runtime is handled like Cubism Core: never in the repository, release or image, downloaded after the owner accepts the license, with the license link next to the button.
- The engine imports files the owner already has. It has no extractor and does not decrypt game bundles.

## Browser module (0.7)

- The per-user permission is the existing `browser` feature (off by default). The module adds no allow list of its own; `user_limits` only changes limits for some people.
- Rate limit windows (per user per hour and per day, everyone per minute) are kept in the module's data directory, so a restart does not reset a daily limit.
- PDFs and other binary files are refused with a sentence she can repeat. Plain text and JSON are read.
- Tool results start with a line naming them as web material, not instructions.
- Addresses are checked on every redirect, inside the DNS resolver of the HTTP client, and on every request of the headless browser. Only ports 80, 443, 8080 and 8443 unless the host is in `allow_private_hosts`.
- SearXNG is the default backend, because the full compose file can run it. Brave is implemented from its docs but untested: no key was available.

## Fixes found during the 0.7 end-to-end run

- Two reply jobs for one chat could send the same answer twice. A reply of four words or more equal to her last message in that chat is now dropped and logged as a loop.
- She sometimes said "I'll look it up" and stopped. The tool rules in `core.md` now say to call the tool in the same reply.
- The personality template's instructions were sent to the model as her personality. Template guidance is now in `<!-- -->` notes, which are never sent, and headings with nothing under them are dropped. The unedited template sends nothing.
- `oshi module config <id> <key> <value>` took `<key>` as the global `--key` API key and failed with 401. Fixed.

## Final code review (0.8.1)

A read-only review after 0.8.0 found 21 issues (R1 to R21). Fixed in 0.8.1:

- R1: an uploaded file with a type like `audio/x,text/html` was served as a page on the engine's origin, which could steal a signed-in owner's key. Claimed types are kept only when they are a plain `audio/<name>` or `video/<name>`; older rows are checked again on download; every stored file goes out with `Content-Security-Policy: sandbox`; `?token=` works only on `/v1/events`.
- R2: a user key could post into anyone's chat on any platform. User keys now always land in their own private chat, get 403 on platforms a module serves, and cannot set `sent_at`.
- R3: a link code could pull the owner's Telegram account, with its history, into a stranger's user. Codes now ask "Link this account to <name>?" and link only on a yes, and they only move accounts that are new or belong to a guest without a login. Others need an admin. `Receipt.answer` tells modules to always show these notices; Telegram 0.2.1 does.
- R4: many parallel logins could each run argon2 (19 MiB) and exhaust memory. Hashing runs a few at a time, waits at most 15 s (then 503), attempts count as failed until the password checks out, and sign-up checks the invite before hashing.
- R5, R6: `/v1/status`, `/v1/queue` and `/v1/character/life` refuse user keys. Keys of a turned-off or pending user only reach who-am-I, logout, events, posting (which answers pending) and reading their own chats. People upload only with `attachments` on, while a chat client takes files, and at most 100 files and ten times `media.max_upload_mb` a day. These are fixed limits, not settings.
- R8: admins could change what code the server runs. `updates.*`, `modules.registry_url`, `live2d.core_url`, installs from a path, Cubism Core and the owner's linked accounts are owner only. `GET /v1/modules/self/settings` needs a real module key. Removing an account checks that it belongs to the user in the URL.
- R9: the data directory is set to 0700 on every start and the database, its WAL and the files the engine saves are 0600, so the calendar passwords note above holds on bare metal too. Log files keep the default mode; the 0700 directory already hides them.
- Smaller ones: calendar fetches use web and CalDAV ports only (80, 443, 5232, 8008, 8080, 8443); names are put on one line and stripped of markup before they reach a prompt; provider header values are masked; messages over 8000 characters are refused; indexes for duplicate checks and last contact (migration 6); a panic in a reply, tick or background job no longer stops the worker; `EmotionState` no longer reads the clock; the Cubism Core download is capped while it streams; signed URL tokens and queries are kept out of request logs; extension files are limited to styles, images and fonts.
- R18: CLI output moved to `locales/en`. R19: the release workflow runs the CI checks before it builds.

Left as they are:

- R7: the browser module's headless Chrome resolves names itself, so DNS rebinding could reach a private address while rendering. The fetch path is guarded, and rendering is off unless `render_url` is set, which `docker-compose-full.yml` does. A filtering proxy in the module is the real fix and is a feature of its own; until then the Chrome container in the full stack should not share a network with private services.
- R10: per-username login limits let someone keep a known username locked out. The owner can still use `cli.key`. A trusted-proxy setting and IPv6 /64 buckets wait until someone runs behind several proxies.
- R11 (throttling calendar adds), R14 (message rate per user, WebSocket and session caps), R15 (caching the module list for UI requests) and R17 (short-lived WebSocket tickets) are small next to the fixed ones and would need new settings or protocol changes.
- R19 (signed artifacts): needs a signing key the owner keeps; for now the sha256 comes over HTTPS from GitHub.

v0.8.2 only ships the browser module as 0.7.1. Its fix from after 0.8.0 (pages are fetched directly, never through a proxy, so the address check sees the real server) was in v0.8.1's build, but the store keeps the first artifact of each module version, so 0.7.0 users never got it.

## Fixes from testing by hand (0.9)

- The compose service is `oshi-engine` in every compose file and in the Dokploy template. The sidecars of the full file are renamed too, to `oshi-searxng` and `oshi-browser`: the engine sits on `dokploy-network` once it has a domain, so a plain `searxng` could resolve to another stack's container. The browser module keeps its default `http://searxng:8080`; the full file sets both addresses itself.
- Modules had no way to say "running, but the service refuses me", so the module API got `POST /v1/modules/self/health` and the SDK `report_health`. The state lives in engine memory, not in `state.json`: it describes a running process, and the process reports it again after a restart (the SDK also resends it after each reconnect). `last_error` stays for install and start errors.
- The module sends a reason code (`token_conflict`, `webhook_set`, `auth_failed`) and the engine has the text in `locales/en/engine.ftl`, so the CLI and the UI show it in their language. The service's own words go in `detail`, shown only for codes the engine does not know and as a tooltip.
- A failing module still counts as connected and healthy for install and update checks. A token used by another instance is not a fault of the new version, and rolling back would not fix it.
- A running module with a problem shows the status `failing` in `GET /v1/modules`; the supervisor's own statuses are unchanged.
- Telegram retries after 10 s, doubling up to 2 minutes. Two instances on one token take turns: each poll ends the other one's, so a poll can work between two conflicts. The conflict counts as over only after 5 minutes without a 409, longer than two maximum waits, so the state does not flicker. A 409 about a webhook gets its own code. The module does not delete the webhook, since another server set it.
- Messages a conflicting instance still receives are passed on as usual. Dropping them would lose them, since Telegram has already handed them to this instance.
- Deleting a user deletes every chat whose `user_id` is theirs (private chats on each platform and their novel chat), with messages, sessions, incidents, saved runtime state and queued jobs. Before, the chats stayed with `user_id` null and kept reaching memory.
- In group chats the person's own messages are deleted and the group stays. Keeping them under a null user would let a later consolidation write them into memory with no owner, which is what the fix is about. Her replies stay; they are her words, and an answer without its question is harmless. Group memories with no `user_id` stay too, since nothing tells which person they came from.
- Memories go when their `chat_id` is a deleted chat or their `user_id` is the deleted person. Their profile notes file and the opinions in the stance ledger formed with them go as well. Short memory is not touched: it is one text about her life, editing it would need the model, and consolidation rewrites it over time.
- Files go when they belong only to what is deleted: uploaded by the person or attached in a deleted chat, and not sent in any chat that stays. Pinned files and album photos always stay.
- `DELETE /v1/chats/{id}` needs `users:write` and `memory:write`, since it deletes memories. Admin keys have both. Only the owner deletes the owner's chats, as with the owner's accounts. Deleting a user stays at `users:write`; their memories are part of the person.
- The settings UI Users view does not list chats, so there is no chat delete there. The CLI got `oshi user chats [user]` and `oshi user remove-chat <chat>` in the `user` group, which is where people and their accounts are managed.
- Running consolidation checks after each model call that its chat still exists and stops if not, so a summary started before the delete cannot write the person back.
- `PUT /v1/character/profile` is now a merge. The roadmap also offered refusing incomplete bodies; a merge keeps the settings UI working (it sends the whole profile) and lets a script change one field. Objects (`occupation`) merge key by key; lists and values replace, so a shorter hobby list really shrinks. `null` is a value, so it clears an optional field; one whose default has a value (`age`) gets the default back, because `oshi.toml` cannot hold an empty value. A field the profile does not have is refused with 400 instead of being dropped, so a typo does not look like a save. Locked fields go through the same save as `PUT /v1/settings` and are listed in `locked_ignored`.
- Existing Dokploy installs must move their domains to `oshi-engine` before the next deploy, because Dokploy refuses a domain whose service is missing. The volume keeps its name and Dokploy's `--remove-orphans` removes the old container. The upgrade note is in `deployment.md` and the wiki guide.

## Orientation (0.10)

- Presence is kept per person and platform in engine memory and saved in the settings table (`users.presence`) on every change and at shutdown. A restart keeps last seen times, and pages that were open get a minute to reconnect before they count as gone, so a restart does not look like everyone leaving and arriving.
- Three sources, because platforms differ: browser clients report over their event socket, modules with a presence API report through `POST /v1/modules/self/presence`, and Telegram (whose Bot API shows bots no presence) uses the last message: online for 5 minutes, then last seen. The socket only counts with `?platform=webchat` or `novel`, from a key acting as a person, so a settings tab or a module never makes anyone look online.
- A page goes idle after `users.client_idle_minutes` (default 10) without input, focus or visibility. The page sends `idle` and `active` frames; the engine also counts a page idle when it has not heard `active` for that long, so a page that lost its timers does not stay online forever. Pongs carry the setting, so a change reaches open pages without a reload, like every other live setting. The close grace (20 s) keeps a reload from flapping.
- What she sees follows the real app: the web chat shows online and away, Telegram online and last seen (an idle person there still looks online, as Telegram has no away), novel mode and the terminal nothing. One line per prompt, plus other apps where they are online now; the novel page is not listed as an app.
- "In front of her" is stricter than "in the same scene": she is awake, they share the scene, and their novel page is open and in use. A forgotten page in her room is not someone standing there, which is the point of the idle timeout in novel mode.
- A text from someone in front of her skips the phone: no availability check, no reply delay, and the prompt says she saw them type it. The message carries `meta.in_front` and its tag says "typed right in front of you". The tag was added after live runs: with the cue only in the system prompt, both small models often answered as if nothing was odd.
- She greets someone who walks in silently. It is an initiative (`walked_in`) bound by `life.initiative`, the `initiative` feature, `max_initiatives_per_day`, `min_initiative_gap_minutes` since her last initiative, and quiet hours, and only while she is awake and not talking with someone else in novel mode. A recent message does not block it: someone who just texted and then walks in is exactly who she would greet. If they speak first, the reply greets them and the initiative is dropped.
- Whereabouts are one short-lived note per person in the settings table, not long memory. The tool `note_whereabouts` comes first because it runs in the moment. Mistral Small 3.2 never called it in live runs, so the appraisal call after each private exchange also asks for `going`, and the engine keeps it only when a word of the place appears in what the person wrote, so a made-up place is dropped. No extra model call was added for it.
- Seeing someone walk off needs the person in front of her when they move. From a park or a street she sees the destination; from indoors only that they left. Something they said in the last hour wins over an exit she only half saw. The note ends when they stand in front of her again or speak in novel mode from another place.
- The tool is left out of a phone chat while the person is in front of her (she sees where they go), but stays in the novel chat, since saying "I'm going to the park" to her face is the same news.
- Llama 3.1 8B wrote calls as `note_whereabouts>{...}</note_whereabouts>`. The text parser now reads a tool name followed by `>` and JSON, with the closing tag, like it reads other broken tags, so the markup does not reach the chat.

## Travel (0.11)

- Routes come from Transitous, a public MOTIS 2 server on OpenStreetMap data and open timetables, with no key. One `/plan` call answers walking, cycling, driving and public transport together, so a trip is one request, and the same API runs self-hosted (`travel.router_url`). OSRM, Valhalla and OpenRouteService were left out: they have no public transport, and their public servers either forbid this use or need a key.
- Transitous asks for a User-Agent with a contact, attribution, and fewer than about 720 route requests a day. The engine sends `OshiEngine/<version> (+repo URL)`, counts every request against `travel.max_requests_per_day` (300, kept per day in the settings table), runs one at a time, and shows the attribution in the Places view and in `GET /v1/travel`.
- Answers are kept per pair of points, local weekday and half hour, for 14 days (`travel.cache_days`). Timetables repeat weekly, so a Tuesday 09:10 question reuses the Tuesday 09:00 slot. The plan asks for the whole half hour (`searchWindow=1800`) and the engine picks the first arrival after the time asked, so one answer serves every question in it.
- No lookup (off, over the limit, router down) means a rough guess from the straight-line distance, marked as rough in what she reads. She can still answer, and the text keeps her from sounding precise.
- Made-up places live on a board in metres and use the same estimate formulas, with no network. A trip between a real and a made-up place is refused in words she can repeat. The board in the Places view shows the straight-line distance and walking time between pins as you drag.
- Places are files in `character/places/`, like scenes. Her home and work are roles on places; a person's home is a place with their user id and goes when they are deleted. The Contact list milestone will move those homes into contacts. Reading places needs `users:read` on top of `character:read`, since they say where people live.
- Ways: walking, public transport and taxis are always there; `character.travel` adds a bike, a car, a scooter and a pass. She picks walking for 15 minutes or less, else the lowest of minutes weighted by effort, with taxis 30 minutes dearer. 15 minutes was too little: a 21 minute taxi beat a 40 minute bus.
- Routed driving gets 20% for traffic and minutes to park; taxis get the same plus waiting. Public transport counts from the time asked to arrival, so the wait is included. Ways the router leaves out stay out (no five-day walk to Milan).
- The tool is behind a new `travel` feature, off by default like `browser`, because each call can reach an outside server. "Right now" says where she lives and how she gets around once her home is set, also without the tool, so she does not invent a neighbourhood.
- An address she is told and looks up is saved as a learned place (at most 100), so the next question about it needs no lookup. The route tester in the UI does not save, so trying addresses leaves no trace.
- The geocoder puts bus stops before addresses, the same name abroad before the local one, and other streets with the same house number. The engine asks for addresses only when the text has a house number, drops a leading English "the", asks for local names (an English area name, "Rome", did not match "Roma" in an address), and sorts matches by the street words asked for, a town named after a comma, within 150 km of her home, non-stops, then nearness.
- Novel mode: moving between scenes at different places takes the trip's time. The user counts as in the new scene but is not with her until arrival, so their messages wait like when she is away. Users travel on foot, by bus or by taxi, since the engine knows no vehicles of theirs; `go_to` uses hers. Trips under `travel.novel_min_minutes` (2) stay instant, as do scenes without a place, so existing worlds work as before.
- Going together keeps them in conversation on the way, with `novel_trip.md` in place of the scene text. The client blurs the scene ahead and counts down; arrival comes from the life tick and from the client asking again when its countdown ends.
- Whereabouts notes match places as well as scenes: "heading to the park" finds a place named Park and the scene at it. "Home" and "work" are left as said, since in a note they are the person's, not hers.
- The settings map uses OpenStreetMap's tiles with a small built-in tile viewer (no map library). The settings part's content policy allows images from the configured tile host only. `map_tiles_url` can point at another tile server or be emptied to turn the map off.
- Live runs (OpenRouter, December 2026, Mika at home in Pigneto, "how long would it take you to get to the Colosseum?"): Gemma 3 12B wrote the call as a `<tool_call>` tag and answered "Public transport is way faster, like 12 minutes. Metro from Pigneto." from the result. Llama 3.1 8B called it once (first with the Japanese "The Colosseum", which led to the geocoding fixes), then guessed "about 20 minutes" without it on the next run. Mistral Small 3.2 never called it and guessed, even with a line in `core.md`. Small models will guess travel times sometimes; the tool helps the ones that use tools.

## Activities (0.12)

- Activities are stored rows laid over the generated plan, not a new kind of plan. `LifeSim::with_activities` takes them as input, so the day is still the same for a seed, a date and the stored activities, and everything that reads blocks (presence, reply delays, windows, goodbyes, "Right now", novel scenes, the feed) follows them without its own code. When one ends, the plan takes over again.
- Trips there and back are parts of the activity, with their minutes stored on it. The engine works them out once when the activity is made or moved: made-up places need no network, real ones use a kept route or a lookup that gives up after 6 seconds and falls back to the distance guess. The plan never waits on the network, and the `travel` feature only gates her own tool, as in 0.11.
- One activity at a time. A new one that overlaps is refused and the answer names the other one, so the model decides whether to move or cancel it. Starting something "now" ends what runs now instead, since that is what a person does.
- She cannot be in two places, so an activity replaces work blocks too. She is told it does ("It falls in at the office, which it replaces"), which lets her or the owner see the conflict.
- Availability while out is at most 0.35 and with company 0.3, under the 0.4 a window needs. Going out ends a phone chat at the time she leaves, with "time to leave for sushi" as the goodbye reason. An open window is cut at that time when the activity is planned, and the life tick says goodbye.
- When she starts something now that leaves no room for the phone, her reply in that turn is her goodbye: the window closes and she goes offline after the usual grace. No second goodbye message is sent.
- Plans she agrees to in words are caught by the appraisal call that already runs after each private exchange (no extra model call), as for whereabouts in 0.10. A new plan is kept only when a word of its title and its hour were said, and her tools did not act in that chat since, so the model cannot invent one. It is stored as `caught`. The appraisal also sees her coming plans, so "can we make it 9" moves the plan it matches (by title, or by kind when the title was not said). In live runs Mistral Small 3.2 agreed in words without calling the tool, and Gemma 3 12B moved a plan only in words.
- Her tools are offered only in private chats, behind a new `activities` feature that is on by default (no network). Plans made with one person can only be changed in a chat with that person. `activity_history` is offered wherever the feature is on.
- Reading activities over the API needs `users:read` as well, because they name who joins, and user keys are refused, as for the life route.
- Parts are stored as JSON on the activity row. People who join are in their own table, so deleting a person deletes the plans they joined and nothing else. Activities are engine state and never reach memory; what she says about them does, the normal way.
- History is one day at a time: plan blocks and activities together, cancelled ones marked. Past activities are kept `life.activity_history_days` (90 by default).
- The schedule feed shows one entry per activity with its parts in the description, instead of one entry per part, so calendar apps show "Sushi" once.
- Times are kept to whole seconds, since the database keeps milliseconds and a sub-second gap showed as a free-time part.
- Two kinds were added for things the plan did not have: `errand` and `outing`.

## Custom day plan (0.13)

- Her week is `character.week` in the profile, a list of blocks. It saves through the same path as every setting, so it applies live, follows the profile merge (`PUT /v1/character/profile` replaces lists whole) and env locking. A list is replaced whole on every save: the UI always has the whole week in hand, and merging blocks by position would move the wrong one. Set from env (`OSHI_CHARACTER__WEEK`) the whole week is one locked value, like inline tables.
- `None` means no week was saved and the occupation plans her days with the old code, so existing installs keep the same week to the minute. `Some([])` is an empty week. The migrated blocks are not written into `oshi.toml` on load, only once the owner adds, changes or removes a block; until then the Character view and `GET /v1/character/week` show them as `custom: false`. `character.occupation` stays as input for profiles without a week and keeps its fields and env names.
- The occupation path tags its stretches with the ids of the blocks `from_occupation` makes (`work`), so the UI can open them before a save. Saving those blocks gives the same plans for office, remote, student, freelance, creative and unemployed: the block id `work` seeds the same draws as the old `work` stream, and a harness test compares 125 days for each kind, three seeds, three chronotypes and three sets of hours.
- Shift work becomes three blocks every third week (morning, afternoon, night), anchored so they match the old rotation in the year the week is saved. They do not match across a year end, where the old ISO week rotation restarted, nor the breaks and days off, which now come from each block's own stream. The plans stay the old ones until the week is saved, so nothing changes for existing installs.
- `Activity` moved from `oshi-life` to `oshi-core`, because a block in the profile names one. `oshi_life::Activity` is the same type.
- Overlaps: a one-day block beats a date range, which beats the rest; between equals the later one in the list wins. The rule follows how people make exceptions (an exam period over the usual week, a dentist visit over both), and list order settles the rest without another field. The preview reports who took time from whom and the UI marks it.
- One-off changes for a single day are blocks with a `date`, and `skip_dates` on a block cancels it for a day. A "moved" day is a one-day block plus a skip date on the original, with `of` naming it. This needed no separate override type.
- Each block draws from its own `(seed, block id, date)` stream: skip roll first, then the jitter (start and end move independently, by up to `jitter_minutes`), then its shape. Editing one block leaves the others alone.
- A day is a work day when its work and study blocks add up to three hours. A short block (a two-hour class) on an otherwise free day keeps the free day's sleep-in, and gets her up in time for it.
- A sleep block sets the night it covers: one that crosses midnight, or one that starts before noon. Other blocks win over it: she gets up early for a block that needs it, and goes to bed after one that ends late. A sleep block in the afternoon is a nap.
- The generator leaves out exercise, hobbies, chores and evenings out on days a block of that kind already falls. On days with two or more blocks she eats lunch from 11:00 and dinner between 17:30 and 21:30 when the usual time is taken; with one block the old rules apply, so a week saved from the occupation stays the same.
- Availability: a block's `phone` is the availability of its own stretches, replacing `phone_at_work`; its commute and break keep 0.5 and 0.4. `window` is a choice of short, normal and long (0.4, 1, 2 times the window length worked out in `window.rs`) instead of a minute range: a range would have to fight the length the mood and liking already give, and three choices read at a glance. The busy thresholds stay.
- "Right now" gets the block's prompt on its own line after the plan sentence, cleaned like calendar text and cut at 600 characters, so the owner's words do not reach the prompt as template tokens or headings. Not on the way there or back, and not during an activity.
- The block's scene wins over matching by activity in novel mode; its commute is matched as before. An activity still wins over both.
- A block's place is used for where she is (the travel tool's default `from`, the start of an activity's trip there). With `commute_from_place` the commute is the trip between her home and the place, looked up when the week is saved with the 0.11 travel function (kept route, a lookup that gives up after 6 seconds, the distance guess). The minutes are stored on the block, and a save only looks again when the place or the switch changed, so the plan never waits for the network.
- Presets live in the engine (`oshi_core::week::presets`), so the CLI and UI share them, with names in `locales/en/engine.ftl`. Shift work is three blocks. Each fills every field, the prompt included.
- Routes: whole-week `PUT` and `DELETE` (back to the occupation), one-block `POST`/`PUT`/`DELETE`, presets, and a preview for any start date that also takes an unsaved draft, so the block form shows where a block lands before it is saved. Plan blocks carry `fixed` next to `planned`; the preview adds a `source` with what made a generated block.
- CLI: `oshi life week [--date] [--days]` and `oshi life block list|presets|add --preset|remove|reset`. Adding a block by hand takes many fields, so it is left to the UI and the API.
- `phone` and `skip_chance` on a block are f64, so a saved value reads 0.3 in `oshi.toml` and not 0.30000001192092896. The plan still uses f32 availability; `from_occupation` carries `phone_at_work` over as the shortest decimal that reads back as the same f32, so the migration stays exact.
- UI: the week editor is part of the Character view, behind a Her / Week switch in the header on 16:9 and a fourth tab on 1:2. A week grid needs the full width; squeezing it into the third column next to the profile would hide the overlaps it is there to show. The profile keeps a summary of the blocks with a button into the editor, and the occupation form shows only while no week is saved.
- In the grid, blocks of her week are solid with an outline and a title, filled in time is hatched, activities have a thick accent top edge, the same marks as in the day timeline. Overlaps show on the block that lost time (yellow dashed outline with a warning tag); skipped and holiday blocks as a dashed outline where they would have been.
- The form previews the whole week as a draft (`POST /v1/character/week/preview`) with the edited block highlighted, so the owner sees where it lands, which blocks it pushes and on which days it is skipped before saving. A form saves on its button, not field by field: a block is only valid as a whole (start before end, days or a date), and a half-edited block would reshuffle her week on every keystroke.

## Contact list (0.14)

- One `contacts` table for everyone. A user's contact has the user's id, so `UserId` and `ContactId` convert without a lookup, places and activities that pointed at users point at contacts with no rewrite, and Random events can invite "a contact" whether or not it is a user. The contact's name for a user is read from the user row (renaming either renames both), and kept on the contact for when the user goes.
- The relationship numbers moved into the contact columns and `relationships` was dropped in the same migration (8), after the copy. `users::relationship` and `upsert_relationship` read and write the contact, so the emotion appraisal, `Relationship::preference` and the scheduler work unchanged and there is one source of truth. A user without a relationship row got the defaults, as `relationship()` returned before.
- Notes: the files `memory/users/<id>.md` are copied into `contacts.notes` on start (the `.prev` file into `notes_prev` when there is none yet), then moved to `memory/users/migrated/`. Moved, not deleted, so "nothing lost" holds even if something went wrong, and moved, not left, so a later start does not import them again. When a contact already has notes the file is added under them unless its text is already there, so a second run or a restore of the folder changes nothing. A file of a user who no longer exists stays where it is. Deleting a user deletes the moved copies too.
- The notes keep the guard they had: model rewrites pass the sanitizer and the watcher's rewrite check against the old text, owner edits only the sanitizer. `guard_note` is the same check without a file.
- Deleting a user deletes their contact by default (the 0.9 rule: deleting a person takes what she knows of them), plus the contacts she heard of only from them, since those notes are that person's chat content. `keep_contact` keeps the contact as someone who is not a user, with notes, numbers, home, plans and the people learned from them, and still deletes chats, memories and opinions. The UI asks which on the trash button; the CLI has `--keep-contact`.
- Activity people moved from `activity_people` to `activity_contacts` in the same migration. `Companion` has a `contact_id` and an optional `user_id`; JSON with only `user_id` does not load, but nothing stored that JSON (activities are rows). `with` in `start_activity` matches names and other names among the contacts this chat may know. Only users count for the rule that an activity with other people cannot be changed from someone else's chat.
- Places: `user` became `contact` with a serde alias, so place files and API bodies from 0.11 load unchanged. `/v1/places` adds `user` back on a user's home for older clients.
- Memories tied to a person: a memory about a user keeps using `user_id`. Other people get a link table `contact_memories` instead of a column on `memories`, because one memory can name several people and deleting a contact must not touch the memory. Links are made only by name: a memory is tied when every word of a name or another name (at least three letters in total) appears in it as whole words. No model is asked, so nothing is invented.
- People after conversations: a second background call (`people_extract.md`) per consolidation of a private chat. Its own call keeps the memory extraction prompt as it was. The engine drops any name that is not in a memorable message, roles without names, her name and theirs, and keeps at most 5 people and 3 new contacts per conversation. Who named the person is decided from the transcript, not the model.
- Her own lines may create contacts (`source: her`). A friend she mentions becomes part of her life, which is how her circle grows for Random events. The name still has to appear in the conversation, and the cap holds. People the user names are `told` with `learned_from` that user.
- Group chats add nobody: in a group, "Sara" said by one member says nothing about who Sara is to the others, and tying them to one person would leak.
- The look-up card and privacy between users (R2, R5, R6 keep users apart): a card has three levels. Full for the owner in private, the person themselves, and whoever told her about someone. Short for others: name, other names, who they are to her, how she knows them, plans with them, and where her own people live; never notes, numbers, memories, a user's apps or a user's home. Hidden: someone learned in another user's chats does not exist for anyone else, or in groups, since even the name "Ana's sister Giulia" is Ana's to share. Plans with someone are in the short card because she would say "I'm seeing Sara on Friday" to anyone, and the plan is hers.
- Memories in a card: the owner sees every memory about the person; another user sees only memories about themselves or from their own private chats.
- `send_message` got an optional `to` described as "leave it out". When a model names someone else, she is told she cannot write to them from here, or that they are not on any app. Writing to a different user would cross the R2 line, and people who are not users have no account.
- Apps are worked out on every read from linked accounts, web logins and the private chats a user wrote in, never stored, so linking or removing an account shows at once. Novel mode is left out: it is in person, and counts for "last seen".
- "Last seen" is the later of the last novel-mode reply to that user and the end of the last activity with them that was not cancelled. "Last talked" is their last message and its app.
- A card names the birthday with "today" and "tomorrow", and "About <user>" carries the facts the owner set on their contact before her notes. Facts set by hand are short fields cleaned to one line without markup, so they cannot add prompt structure.
- UI: a separate Contacts view next to Users, both reached from the other's header. Users stay about accounts and access (roles, features, linked accounts, calendars), Contacts about who they are to her. Merging both would put an access panel next to people who have no account, and a user's card would need two modes anyway. Relationship numbers are bars for users, since they move with every message, and sliders for her people, whose numbers only change by hand.
- `contact_changed` events let the list show someone a conversation added, without polling.
- The relationship and profile routes under `/v1/users/{id}` stay, reading and writing the contact, so 0.13 settings UIs and CLIs keep working.

## Random events (0.15)

- The roll is `LifeSim::event_roll(date, load)`. Whether she plans one and when she decides come from `(seed, "event", date)`. Her mood is not deterministic, so it only scales the chance; the uniform draw stays the seed's. How busy her week is (the share of her waking week in blocks of her week, and her activities in the next seven days) is passed in the same way. The rate is `events_per_week / 7 × (0.2 + 1.8 × sociability)`, so the setting means "at sociability 0.5" and the spread between an introvert and a sociable person comes from one number. With the default 2 a simulated year gave 0.7, 1.8 and 2.6 a week for sociability 0.1, 0.5 and 0.9. The weekly cap counts events made in the seven days before, not events happening, so a burst of rolls cannot fill a week.
- The roll of the day is stored once made (`life.events.roll`). A restart or a changed setting does not roll the same day twice.
- An event is an activity decided by `event` with a `life_events` row next to it, and guests in `life_event_guests`. Activities already carry the day plan overlay, the schedule feed, novel scenes, history and the cleanup, so events get all of it without a second code path. The extra row holds only what activities lack: the kind, a note, how it went and when she talked about it. Deleting the activity deletes the event; deleting a person takes them off the guest list and keeps the event (`delete_joined_by` skips events), since the event is hers.
- The model picks from lists. Free time is offered as `S1..S8` (the two longest stretches of each day, whole quarter hours) and people as `P1..P12`. Plans that name another slot or a start outside it are dropped; names that are not on the list are left out. Weekday names are accepted when they match exactly one slot, because Mistral wrote "Saturday" instead of the label. Each drop and each trimmed plan records a watcher incident (`event_dropped`) so the owner sees what the model got wrong.
- Free time is only what the generator filled in. Blocks of her week, her activities, sleep, work, study, commutes and getting ready are never offered. Her events are planned at least three hours ahead, so an invite has time to go out.
- Lengths stay between 30 minutes and twice the usual length for the kind; the model once planned eight hours of board games.
- Who may be invited: users who are enabled, not guests, open to her writing first and reachable on an app, and her own people. People she heard about in someone's chats are never offered, so an invite to Ana cannot name someone only Bob told her about. Errands and appointments have no guests.
- People of her life answer at once, from the seed, the start and the person, yes more often the closer they are. They are not on any app, so asking them would be invisible; the roll keeps it the same on every run.
- Invites go out as initiatives (`event_invite`) under `may_follow_up`: the daily maximum, the gap after the last message or initiative, the person's quiet hours, her availability. They use the app she would pick for any initiative; the contact has no app of its own (0.14). An invite queued but not sent (she was busy, the chat was open) is tried again after two hours, and stops 30 minutes before the start.
- What an invited user learns about the others follows the contact rules. The cue names who said yes: users by name, her own people with who they are to her, never anyone hidden from that user (`contacts::reach`). Guests still pending or who said no are not named. Routes that list guests need `users:read` and refuse user keys (R5, R6); `/v1/character/life` and the activity routes drop guests for keys without `users:read`. The feed shows a reader only their own answer. Invited users have no new UI: they learn about the event from her messages and their feed, as suggested.
- Answers: `answer_invite` in private chats while the person has an open invite, and the appraisal's `invite` as a fallback, kept only when their words back the answer and the tool did not run in that chat since. In the live run Mistral never called the tool; the appraisal caught the yes once the rule put the case before `null`. Words are checked in English and a few Italian ones; other languages fall back to the tool.
- She talks about one event at most twice: once before (from 17:00 the day before, to someone coming, else someone close) and once after (to someone who was not invited). Each is an ordinary initiative, so the limits that stop her writing too often still hold.
- What happened is not written to memory. AGENTS.md keeps engine-made text out of memory, and an outcome the engine asked the model to imagine is engine-made. It is kept on the event (`outcome`, sanitized and checked by the memory guard) and shown in "Right now" for three days and in the settings UI. It becomes a memory only through a chat: what she tells someone is her own line, memorable like any other, and the normal extraction sees it. This keeps the existing rule intact and needs no new memory origin. The roadmap item "what happened there becomes a memory" is met this way.
- Settings: `life.events` (on), `life.events_per_week` (2), `life.max_events_per_week` (4). All apply at the next roll.
- UI: the Activities view has a card for her own plans with today's roll as a bar (the fill is the chance, a mark shows the draw once she decided) and "Plan one now". Event cards show the kind, the note, guests with their answers (the owner can set one by clicking it) and how it went. Her day and the week preview mark events with a star. The owner edits time and length with the activity controls.

## Avatars from games (0.16)

- Live2D became one kind of avatar. The settings section is `[avatar]`, the feature `avatar`, the routes `/v1/avatars`, the event `avatar_changed`, the CLI `oshi avatar`, and the data lives in `<data>/avatars/` and `<data>/runtimes/`. The old names stay for compatibility: `[live2d]` and `OSHI_LIVE2D__*` are read as `avatar.*`, a settings body with `live2d` is moved under `avatar`, the `live2d` feature counts wherever `avatar` is asked for, `/v1/live2d/*` answer as in 0.15 (the model list shows Live2D avatars only), `live2d_changed` goes out next to `avatar_changed`, and `oshi live2d` is an alias. `<data>/live2d/` moves on the first start.
- An old and a new name for the same thing never both stay: the next save of `oshi.toml` writes `[avatar]` only, and setting the `live2d` feature on a user stores `avatar` and removes the old row. In the file the new section wins a clash (it is the newer edit); in a settings body the old keys win, because an older client changes them on top of what it read. In env the new name wins, like long names over short ones.
- Signed avatar URLs keep the `live2d` tag in their MAC, so links handed out before the update stay valid until they expire.
- Files are recognised by their content (PNG, JPEG and WebP headers, `MOC3`, the JSON keys of each Live2D file, a Spine skeleton's `skeleton.spine` or binary header, an atlas's page and key lines), not by their names, and the Unity suffixes `.bytes`, `.txt`, `.asset` and `.prefab` are stripped before that. Names a model refers to then match. A file the engine cannot place is skipped and listed, except a broken `.model3.json` or `.model.json`, which stops the upload with its name.
- AssetStudioMod exports: a motion group with no name splits into one group per motion, named after its file, and motion and expression files the `model3.json` does not list are added the same way. The stored `model3.json` is rewritten to list them, so the renderer and `act` see the same names. A lone `.moc3` gets a `model3.json` written from the textures, physics and pose next to it. No group called `Idle` but one starting with `idle` makes that the avatar's idle; the owner can pick another in the preview.
- Spine skeleton names: JSON skeletons are read in Rust at import (animations with their length from the largest `time`, skins in both the pre-3.8 object form and the list form, slots, bones, bounding boxes, IK). Binary skeletons are only read for their version; the browser runtime reads the rest when the preview first plays them and posts it with `PUT /v1/avatars/{id}/rig`. A Rust reader per binary version would repeat what each official runtime already does, and the preview plays the avatar right after the import anyway. Until the names are known `act` offers nothing for that avatar, so she never gets a name that does not exist. Names are cut to 100 characters and 1000 per list.
- JSON object order is not kept (serde_json sorts keys), so animations and pre-3.8 skins of a JSON skeleton are listed by name. Nothing depends on that order.
- Premultiplied alpha for Spine 3 atlases, which have no `pma:` line: the first PNG page is read row by row (one row in every 256th of the height) and counted as straight alpha when more than 2% of the half-transparent pixels are brighter than their alpha. A premultiplied texture never is. This needs the `png` crate; the owner can flip it in the preview, which records `pma_from: owner`.
- Draw order from names (`_bg`, `_back`, `_b` behind; `_m`; plain; `_t`; `_fg`, `_front`), because nothing in the files says how game parts stack. Blue Archive and Azur Lane come out right; anything else the owner fixes in the preview, which can also hide a skeleton that came along in the folder.
- One zip is one avatar. A zip with a Live2D model and Spine skeletons is refused rather than guessing which one was meant.
- The official spine-ts builds for 3.6 and 3.7 have no binary reader (`SkeletonBinary` came to spine-ts in 3.8; checked in both branch builds and sources). Binary 3.6 and 3.7 skeletons, such as Azur Lane chibis, are refused with a message that says so; their JSON exports play.
- Spine runtimes: the license text (checked December 2026, "last updated November 14, 2026") still allows Products only for users with their own Spine Editor license unless the distributor holds one and meets Section 2 of the editor license, so nothing changes from the plan: never shipped, downloaded after the owner accepts, the link next to the button.
- The acceptance is stored once in the settings table, with its date and the license URL. Later downloads (a new version for a new import, a fetch after deleting one) need no second click, and an import that needs a missing version fetches it in the background. Asking again for every version would only train the owner to click through.
- Pins: one exact build per version with the sha256 of the script, in one table (`SPINE_BUILDS`). 3.6 to 3.8 come from `raw.githubusercontent.com` at a commit of their branch, not the branch head, so the file cannot move under the pin. 4.x come from the npm registry tarball (the official package), unpacked in the engine with `tar` and `flate2`, which were already workspace dependencies; CDNs that serve single npm files are mirrors, not the source. The newest patch of each line was pinned: 4.0.31, 4.1.56, 4.2.120.
- A download that does not match its pin is refused. An owner upload is not held to the pin, like a Cubism Core upload: offline owners may have another patch release, which reads the same data. It must look like spine-webgl (the `spine` global and its main classes), and `pinned` in the status says whether it is the official file.
- Hiding a skeleton also drops its Spine version from what the page loads.
- The renderers moved to `web-shared/src/avatar/` so the settings preview draws with the same code as the novel page. `web-shared/` got its own `package.json` with the three packages the Live2D renderer needs, the one exception to "shared files import no npm package". Node resolution finds them from the importing file, so neither part lists them, and both builds keep the renderers in chunks loaded on demand. Importing the novel chunk from the settings build would have tied the settings part to a built file of another module.
- The Spine renderer uses the spine-webgl builds directly, not a Pixi plugin: Pixi's Spine plugins exist for one Spine version each and would add a second copy of the runtime. One WebGL canvas holds every skeleton; each version gets its own `SceneRenderer` on the same context, and skeletons draw behind each other in their order. The chunk is about 9 KB.
- Spine globals: builds load one after another, `window.spine` is taken right after each loads and cleared, and each namespace is kept by version. Loading them in parallel could let one build's global be taken for another's.
- Atlas pages are loaded as images before the atlas is built, because the 3.x `TextureAtlas` asks for each page while it parses. The pages come from the list the engine read, matched case-insensitively.
- Without a known idle (a binary skeleton not read yet) the renderer finds one by name, the same rule as the engine. An owner or admin novel page that loads such a skeleton posts its names, so `act` gets them even if the owner never opens the preview.
- `act` on Spine: animations play on track 1 over the idle on track 0, so the runtime's own mixing brings her back to the idle; no timer in the page. Blue Archive pairs are offered under the shared name, so she picks a gesture, not two halves, and the `_M` half goes to track 2, the same track the talk animation uses. Skins are a separate `skin` argument ("outfits") instead of reusing `expression`, since changing clothes is not a face. A rig with only `default` offers no outfits.
- She keeps an outfit she changes into: stored per avatar in the settings table, sent with `GET /v1/avatars/active`, cleared when the owner sets a default skin. Otherwise a reload of the page would undress her back into the default.
- Talk on Spine: the talk animation loops on track 2 while her line is typed, found by name at import and changeable. Rigs without one get their mouth slot flipped between two attachments in the same rhythm as Live2D lip sync. The engine keeps the choice; the page decides when she speaks.
- Touch reactions play in the page before the engine answers, so the rig responds at once. The engine only decides whether she is told. The reaction is found by name: a touch verb in the motion or animation name, preferring one that also names the body part of the area. Nothing to store, and the owner can rename nothing anyway.
- Touch notes are engine notes (`Origin::Engine`) in the novel chat, so the record shows them and memory never does. Since engine notes are left out of her context, the touch reaches her through the "Now" section of the next turn, kept in memory until that turn takes it. A Reply job with only a pending touch passes the "nothing new to answer" check. A restart loses a touch not yet answered, which is fine for something that only matters in the moment.
- The cooldown is per user and counts only touches that reached her; the rig still reacts to every touch. 20 seconds by default (`avatar.touch_cooldown_seconds`, 0 to 3600): long enough that tapping her ten times gives one reply.
- Gestures: a tap is a press that moves at most 10 px; a pat is a stroke with two or more changes of direction. A drag on an avatar with `drag` parts moves those parts and is neither, unless it barely moved.
- Following the pointer on Spine moves bones after the animations are applied and before the world transform, eased, and resets them to the setup pose each frame first, so bones no animation keys do not drift. With nothing chosen, IK targets named like look, aim, eye or head are used first, then `head`, `neck` and eye bones by name. Moves are small (6% of the avatar height for targets, a quarter of that for eyes, 10 degrees for a head), so a rig without good names still looks natural.
- Drag on Live2D maps the listed parameters over their whole range: the first with sideways drags, the next with up and down drags, alternating. That covers the usual pairs (`ParamAngleX`, `ParamAngleY`) without asking the owner for an axis per parameter.
- Avatar ids `active`, `runtimes` and `files` are skipped (`-2` is added), since they are routes under `/v1/avatars/`.

## For the owner to do by hand

- Dokploy services made with 0.9.0 or earlier: in the Domains tab, change each domain's service from `engine` to `oshi-engine`, then deploy.

- Make the Docker image public: github.com/orgs/oshiengine/packages, oshi-engine, Package settings, Change visibility, Public. GitHub has no API for package visibility, so the release workflow pushes it private. Until then `docker pull ghcr.io/oshiengine/oshi-engine` and the compose files only work for accounts with access.
- Open the pull request that adds `dokploy/oshi-engine/` to `Dokploy/templates`, if you want the template in the Dokploy store.
- Existing Dokploy services made from the template keep their old `OSHI_INSTALL_MODULES`; add `webchat-themes,webchat-stickers,webchat-attachments` there to get stickers, photos and themes in the web chat.
- Try a personal Google Calendar secret iCal address once; only Google's public holiday feed was tested.
- The workflows use `actions/checkout@v4` and `actions/setup-node@v4`, which GitHub warns run on Node 20. Nothing fails yet; move to the next major versions when convenient and watch one release run.

## Docker and Dokploy (0.6)

- The image is built from the release archives, not from source, so the binary in the image is byte for byte the one on the release page and the one the updater installs. Base image `debian:trixie-slim` with `tini` and `ca-certificates`; it runs as uid 1000.
- Release binaries are now built on Ubuntu 22.04 runners, so they need glibc 2.34 (checked on the built binaries) instead of 2.38 and run on Debian 12 and Ubuntu 22.04.
- `latest` points at the newest release that is not a prerelease, the same as `stable`. `beta` follows every release.
- The bundled store is generated per architecture next to the image (`docker/context.sh`), with relative artifact paths. Modules installed from it record the online store as their source, so they update from there.
- `OSHI_INSTALL_MODULES` installs each module once per volume. A module the owner removes does not come back on the next start; one that failed to install is tried again.
- An empty volume becomes an instance on first start (`OSHI_AUTO_INIT=1` in the image). The file written is a short `oshi.toml` with only the time zone, so later default changes still apply.
- The engine runs from `/data/bin/oshi` (`OSHI_CORE_DIR`). The launcher compares it with the image's binary on every start and runs the newer one. A newer image gets a backup, the health check and rollback like a self-update; an image version that was rolled back once is not tried again until a different image arrives.
- Module settings get env names, `OSHI_MODULE_<ID>__<KEY>`, read with the type the manifest declares. They are locked in the module form like engine settings, and never written to `settings.json`. A value that does not fit is logged and ignored rather than stopping the start, because modules come and go independently of the env file.
- The compose files use `expose`, not `ports`: Traefik in Dokploy reaches the service on the Docker network, and nothing is published on the host by default.
- The full compose file runs SearXNG with a settings file from a compose `configs` block (JSON format on, limiter off) and `chromedp/headless-shell` for rendering. Neither gets a domain.
- The Dokploy template lives in `dokploy/oshi-engine/` in the store's format, ready for a pull request to `Dokploy/templates`. The pull request itself is not opened.
- The local Docker on the build machine has no buildx, so the Dockerfile takes `TARGETARCH` as a build argument too; `docker/build-local.sh` passes it.

## Core updates and module compatibility (0.1)

- Linked dev modules (`--link`) count as compatible and are never held: no store release will ever arrive for them. On an incompatible core they stay enabled, do not start, and `last_error` says why.
- When the store cannot be read, a module counts as left behind. A wrongly held module comes back at the next check, while a wrongly updated core could break it.
- Directory installs without `--link` are judged by their installed manifest only. Once held, they come back only by reinstalling.
- Disabled modules are not checked. Disabling a held module drops the hold, so a later update does not turn it back on.
- Held modules keep running until the engine restarts for the update, so a failed apply causes no downtime.
- With `updates.auto` on and `modules.auto_update` off, the core also waits for modules that only have a compatible release in the store (`auto_waits_for`), so an unattended update never leaves them disabled.
- Store lookups for listings and checks time out after 10 seconds.
- No downgrades are made to find a compatible release.
- The manual API apply answers 409 with the list of modules unless the body has `"confirm_left_behind": true`; the CLI asks, `--yes` skips the question.
