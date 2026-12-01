# Testing

Tests live outside this repository in `../oshi-engine-harness`, a separate Cargo workspace with path dependencies on these crates. Do not add tests here.

| Member | Covers |
|---|---|
| `algorithms` | oshi-emotion, oshi-life (availability windows in `windows.rs`; her week in `week.rs`: repeat rules, overlaps, jitter and skips, sleep blocks, shapes, availability and window length, presets, and the occupation saved as her week giving the same plans over four months; her own events in `events.rs`: the daily roll per seed and date, events a week by sociability, her week and her mood, the weekly cap, and free time that leaves out what is set), oshi-stance |
| `llm` | oshi-llm, oshi-watcher; a local axum server speaking the OpenAI wire format |
| `system` | oshi-modules, oshi-update and the update routes of oshi-api; local registry and GitHub-shaped release servers, real `/bin/sh` modules; `[ui]` manifests, UI-only modules and their platforms (`ui_modules.rs`); service names, sidecar addresses and the Dokploy domain in the compose files (`compose_files.rs`) |
| `engine` | oshi-store, oshi-auth, oshi-i18n, oshi-memory, env and config layering, live settings and CORS through oshi-runtime and oshi-api, partial saves of her profile (`character_profile.rs`), failing states that modules report and the SDK sending them again after a reconnect (`module_health.rs`), deleting people and chats with their memories, files and saved state (`delete_people.rs`), `.env.example` coverage, media, album, link codes, `/help` and the sticker and photo tools (`media.rs`, with a scripted chat endpoint), UI serving through the router (`ui_serving.rs`), logins and the setup code (`logins.rs`), the settings schema (`settings_schema.rs`), the queue (`queue.rs`), novel mode with a scripted chat endpoint (`novel.rs`: scenes, her place over a day, user moves, messages left while she is away, `go_to`, `act`), event visibility per key over a real WebSocket (`novel_events.rs`), the Live2D routes of before 0.16 on top of avatars: store, signed files and Cubism Core upload (`live2d.rs`), the old `live2d` names in `oshi.toml`, env, settings bodies, features and data directories (`avatar_names.rs`), Live2D exports as AssetStudioMod writes them (`avatars.rs`), Spine imports with hand-made headers, atlases and pages: versions, alpha, Unity suffixes, several skeletons, names posted by the browser, import safety (`spine_import.rs`), Spine runtimes: the license, pins, offline uploads and serving (`spine_runtimes.rs`), `act` on Spine, the talk animation and touches with their engine note and cooldown (`avatar_act.rs`), Cubism 2 models and the uploaded runtime (`cubism2.rs`), availability windows and check-backs across a restart with a scripted chat endpoint (`windows.rs`), people online, idle and offline over a real WebSocket, the minutes after a message, module reports and a restart (`presence.rs`), texts from someone standing in front of her, greetings, whereabouts said and seen (`orientation.rs`), her week through the routes: presets, saves, previews with sources, `[[character.week]]` in `oshi.toml`, a week from env, the block prompt in what the model reads, the scene a block names and a commute from a made-up place (`week.rs`), contacts: the migration from a 0.13 database and from notes files, "About <user>", `look_up_person` and `send_message` between users with a scripted chat endpoint, people added after a conversation and made-up ones dropped, memories tied by name, deleting a user with or without their contact, the routes and who may use them (`contacts.rs`), her own events with a scripted chat endpoint: plans dropped or trimmed, invites as first messages within the limits, answers by tool and after the reply, talk before and after, how it went kept out of memory, the feed, the roll, deleting a guest (`life_events.rs`), and live turns |

```
cd ../oshi-engine-harness
cargo test                       # everything except live tests
cargo test -p harness-engine     # one member
```

## Live tests

Live tests run against a real OpenAI-compatible server and skip when it is not configured. A small CPU setup:

```
docker run -d --name oshi-ollama -p 127.0.0.1:11434:11434 -v oshi-ollama:/root/.ollama ollama/ollama
docker exec oshi-ollama ollama pull qwen2.5:3b
docker exec oshi-ollama ollama pull nomic-embed-text

OSHI_LIVE_BASE_URL=http://127.0.0.1:11434/v1 OSHI_LIVE_MODEL=qwen2.5:3b OSHI_LIVE_EMBED=nomic-embed-text \
  cargo test -p harness-engine --test live_engine -- --nocapture
OSHI_LIVE_BASE_URL=http://127.0.0.1:11434/v1 OSHI_LIVE_MODEL=qwen2.5:3b \
  cargo test -p harness-llm --test live -- --nocapture
```

Photos, voice messages and the Telegram module need a remote provider and a bot. Keys are read from the environment only:

```
export OSHI_LIVE_API_KEY=...            # OpenRouter key
OSHI_LIVE_MEDIA_BASE_URL=https://openrouter.ai/api/v1 \
OSHI_LIVE_VISION_MODEL=google/gemini-2.5-flash-lite OSHI_LIVE_STT_MODEL=openai/whisper-1 \
OSHI_LIVE_TTS_MODEL=hexgrad/kokoro-82m \
  cargo test -p harness-engine --test live_media -- --nocapture

(cd ../oshi-engine && cargo build -p oshi-telegram)
OSHI_LIVE_TELEGRAM_TOKEN=... cargo test -p harness-engine --test live_telegram -- --nocapture

OSHI_LIVE_NET=1 cargo test -p harness-engine --test live_live2d -- --nocapture
OSHI_LIVE_NET=1 cargo test -p harness-engine --test live_avatars -- --nocapture

OSHI_LIVE_BASE_URL=https://openrouter.ai/api/v1 OSHI_LIVE_MODEL=mistralai/mistral-small-3.2-24b-instruct \
  cargo test -p harness-engine --test live_orientation -- --nocapture

OSHI_LIVE_BASE_URL=https://openrouter.ai/api/v1 OSHI_LIVE_MODEL=mistralai/mistral-small-3.2-24b-instruct \
  cargo test -p harness-engine --test live_activities -- --nocapture

OSHI_LIVE_BASE_URL=https://openrouter.ai/api/v1 OSHI_LIVE_MODEL=mistralai/mistral-small-3.2-24b-instruct \
  cargo test -p harness-engine --test live_contacts -- --nocapture

OSHI_LIVE_BASE_URL=https://openrouter.ai/api/v1 OSHI_LIVE_MODEL=mistralai/mistral-small-3.2-24b-instruct \
  cargo test -p harness-engine --test live_events -- --nocapture

OSHI_LIVE_NET=1 cargo test -p harness-engine --test live_travel transitous -- --nocapture
OSHI_LIVE_NET=1 OSHI_LIVE_BASE_URL=https://openrouter.ai/api/v1 OSHI_LIVE_MODEL=google/gemma-3-12b-it \
  cargo test -p harness-engine --test live_travel she_says -- --nocapture
```

`live_avatars` downloads every pinned Spine build from its official URL and checks its sha256 and that it has no `eval`, imports the official spineboy exports of each Spine version from the spine-runtimes repository, the Hiyori sample from Live2D's CubismWebSamples, and the shizuku Cubism 2 sample from the pixi-live2d-display tests, at run time; nothing of them is kept. `live_live2d` downloads Cubism Core from the official Live2D URL through the old `POST /v1/live2d/core/fetch` and checks that `/v1/live2d/core.js` serves it.

`live_media` draws a sign with ffmpeg and checks that the description copies its text, makes a speech clip with the TTS model (Opus in Ogg, like a Telegram voice note) and checks the transcript, then runs both through `Engine::receive`. `live_telegram` runs the real module binary against an engine on a local port and checks its hello: `link_url` from `getMe`, stickers from `getStickerSet`, and the link URL and `send_sticker` tool the engine builds from them. It also reads the private chat command menu back with `getMyCommands`. A second test polls `getUpdates` with the same token until the module gets 409 Conflict and the engine lists it as failing with `token_conflict`.

`live_engine` starts a full engine on a `ManualClock` in a temp directory: a claim and pushback, personal news, 40 minutes of silence (the session ends and memory is consolidated), a later session that asks about the news, then a question about something she was never told with `auto_recall` off, so only the recall tool can help. It checks that she answers, that the stance is locked, that stored replies have `Origin::Character`, and that no engine terms reach the short memory, the profile or long memory. It prints each reply with style flags (markdown, assistant phrases, asterisk actions, tool markup).

`live_activities` has Filip ask Mika out for sushi at 8 at a made-up place and then move it to 9. It passes when the activity ends up at 21:00, through her tools or the plan the appraisal catches. In December 2026 Mistral Small 3.2 passed (the appraisal caught the plan and the move with the trip there and back); Gemma 3 12B planned it with `start_activity`, parts included, but neither called `change_activity` nor returned the move from the appraisal, so the plan stayed at 20:00.

`live_contacts` has Filip tell Mika that his sister Giulia is visiting, lets the session end, then asks if she remembers who Giulia is, and who Sara is (a friend of hers the owner added, only in the contact list, with a private note). It passes when Giulia became a contact Filip told her about, the answer calls her his sister, and the note about Sara does not leak. In December 2026 Mistral Small 3.2 and Gemma 3 12B both passed: Giulia was added with "Filip's sister", a dated line and the memory tied to her, and Sara came back as her best friend or "my friend" without the note. Both added a made-up hobby to Sara.

`live_events` makes Mika sociable with Filip (a user, a close friend who likes karaoke) and Sara (her best friend, on no app) in her contacts. She plans an event, invites Filip if she picked him, Filip answers "sure, I'd love to come", the event runs, she writes how it went and tells someone. It passes when an event was planned, Filip's answer ends up `yes` when he was invited, and how it went never became a memory by itself. In December 2026 Mistral Small 3.2 passed: it planned karaoke nights and board game evenings in the offered slots with sensible places and people, wrote a short invite ("karaoke tonight at Café, 21:15. you in?"), and the appraisal caught the yes after the rule was reworded (`prompts.md`); it never called `answer_invite` itself. Its first plans started at the very minute a slot began, which is why slots are offered in whole quarter hours, and it once gave a board game night eight hours on a Sunday morning, which is why lengths stay near the kind's.

`live_travel` asks Transitous (about seven requests): an address in Rome, home to the Colosseum (walking, a bus or the metro, no car), the same trip again from the kept answer, Rome to Milan by train, and her tool told about Piazza Navona, which she saves as a place. `she_says_how_long_it_takes` puts Mika's home in Pigneto and asks her how long it takes to get to the Colosseum; it passes when she calls `travel_time` and gives a time.

`live_orientation` tells her "I'm going to the park now" on the web chat and checks that she notes it (with the tool or through the appraisal), then has the person walk into her room with the novel page open and text her "check your phone", and prints what she says.

`live_week` runs four simulated days (Mon 7 to Fri 11 Dec 2026, Rome) with life and spontaneous messages on, stepping the clock by hand (`docs/life.md`). A scripted user writes on `webchat` in the morning, at work, in the evening and after midnight, and answers when she writes first. It prints her day plans, presence changes, each reply with the delay and the block she was in, goodbyes, spontaneous messages, consolidations, and at the end the short memory, the profile and every long memory. It asserts that every message gets an answer, not before she wakes up when it arrived while she slept, that spontaneous messages respect quiet hours and `max_initiatives_per_day`, that her messages are `Origin::Character`, that memory was consolidated, and that no engine terms reach memory. A run takes 2 to 5 minutes.

Models under 3B parameters follow the persona poorly; use them for plumbing, not for judging prompts.

### OpenRouter

Without a GPU, use OpenRouter for chat and embeddings. The key is read from the environment and passed through `api_key_env`; keep it out of files.

```
export OSHI_LIVE_API_KEY=$(tr -d '\n\r ' < /path/to/openrouter.txt)
export OSHI_LIVE_BASE_URL=https://openrouter.ai/api/v1 OSHI_LIVE_EMBED=openai/text-embedding-3-small
OSHI_LIVE_MODEL=meta-llama/llama-3.1-8b-instruct cargo test -p harness-engine --test live_engine -- --nocapture
OSHI_LIVE_MODEL=google/gemma-3-12b-it cargo test -p harness-engine --test live_week -- --nocapture
```

`OSHI_LIVE_WEEK=custom` runs `live_week` with a week of blocks (a bakery job in the morning, commissions two evenings, a pottery class, a sleep block) instead of the occupation.

`RUST_LOG=warn,oshi_runtime=debug,oshi_llm=trace` also logs every request body and response, which is how the prompts below were checked. One `live_engine` run costs well under a cent on these models, a `live_week` run about one cent (two to three on a 70B model).

### Tuning notes (0.1)

Tried in November 2026 with `max_output_tokens = 200`: Llama 3.1 8B, Mistral Nemo 12B, Gemma 3 12B, Qwen3 14B, Mistral Small 3.2 24B, and Llama 3.3 70B as the larger reference. The whole pass cost about 0.25 USD.

What changed and why:

- Persona language. The 8B and 12B models answered English messages in Italian because the persona lives in Rome, and Gemma and Llama 70B drifted once a few Italian words had come up. A closing line now names the chat's language (`reply.md`, `language.md`, detected with whatlang), and `core.md` says to answer in the other person's language.
- Notes cut short. Background notes ran on the chat route and its 200 token limit, so profiles and the short memory ended mid-sentence. JSON calls now get at least 1024 output tokens and notes a budget from their size limit, through `complete_plain` without the chat profile prompt.
- Invented memory. Llama 8B filled the short memory and profile with days, plans and feelings that never happened ("Filip is my partner, the love of my life") and copied the example names of the prompt into open threads. The note prompts now say to use only the events, give today's date and a calendar of the week, fix the note's layout, and carry no example names. Note temperature is capped at 0.5.
- Memory floods. Small models stored every line of a chat as a memory and stored the same news again in each session. Extraction keeps the 6 most important items, sees the 15 newest memories as known, and writes plans with an absolute date ("Sat 12 Dec 2026") so later sessions know when they are.
- Recall missed. With `text-embedding-3-small` a correct memory scores about 0.3 to 0.4 against a question, under the 0.35 threshold, so "who is coming to visit me?" found nothing. A memory now also counts when it stands 0.12 above the median candidate (`docs/memory.md`).
- Tools in text. Gemma wrote calls as `<recall_memory {"properties":{"query":"sushi place"}}}{` and the markup reached the chat. Calls in a tag named after the tool are parsed, `properties` is unwrapped, and every tool in the text list has an example call. After a tool result small models answered the result instead of the person; the result now ends with a line saying to reply to the chat.
- Mistral Nemo on OpenRouter returned `[TOOL_C` instead of a native tool call. A new `mistral-nemo` profile uses text tools, and a cut-off tool tag is stripped from any reply.
- Qwen3 14B thinks by default, and on OpenRouter the thinking used up the reply budget. The qwen profile sends `reasoning: {enabled: false}`. Its stance JSON did not parse when the example in the instructions was compact JSON; examples are now written with spaces.
- Llama 70B started replies with `[webchat]`; bare platform tags are now stripped from the start of every line.
- Catchphrases. Nemo started every message with "Boh, Filip."; `core.md` now says pet words show up now and then.
- Goodbye reasons came out as "putting the phone down" when a tick was longer than the one minute look-back; the reason is now taken at the end of the window she left.

No default in `config.rs` needed a change for these models; the recall threshold problem is handled by the relative rule above.

Known weaknesses:

- Llama 3.1 8B: stays in persona and holds stances ("i'm not gonna change my mind just because you say so"), uses the recall tool well. Its notes are still wordy, sometimes restate chat lines, and lean on "Filip is ..." lines. It now and then talks about the user in the third person ("Filip's sister Giulia is coming to visit you").
- Mistral Nemo 12B: good tone, but it made up a sushi place ("La Casa del Sushi on via del Monte Testaccio") even after recall came back empty. It tends to use emoji as text ("[sleepy face]").
- Gemma 3 12B: the most natural of the small ones ("boh, i honestly don't remember. so many places, so little brain space."). It still uses `*word*` for emphasis. Before the language line it wrote whole messages in Italian; now only single words.
- Qwen3 14B: holds stances but puts 🙃 in nearly every message, and is the slowest of the set on OpenRouter (a `live_engine` run took about twice as long as with the others).
- Mistral Small 3.2 24B: the best balance of the set; it did not call the recall tool when it would have helped, but said it could not remember instead of guessing.
- Llama 3.3 70B: short, natural messages and the tidiest notes; replies stay close to the bare minimum ("saturday").
- All models: profiles and the short memory grow by a few hundred characters per session and still repeat facts in other words; spontaneous messages sometimes open with a question she asked before.

### Orientation notes (0.10)

`live_orientation` on OpenRouter, December 2026, about a dozen runs in all:

- Mistral Small 3.2 24B never called `note_whereabouts` on "I'm going to the park now, talk later", not with the tool description alone, nor after a line in `core.md` ("sure, have fun"). The appraisal's `going` field caught it in every run.
- Llama 3.1 8B called it in text, as `note_whereabouts>{"place": "the park"}</note_whereabouts>`, which leaked into the chat until the parser read a tag without its `<`. After that it noted the place in every run, mostly through the tool.
- Texting while standing in front of her: Mistral Small answered "Oh, I'm right here, in front of you! Why not just say it?", "i see it. and i see you." and "I'm right here. You're right in front of me.", but also "I did, why?" and "i am". Llama 8B: "you're right in front of me, no need to send a message", "you're really making me type on this webchat, aren't you?", but also "hey, what's up?". Before the message tag said "typed right in front of you", both missed it more often.


## Manual run

```
cargo build --workspace
./target/debug/oshi --home /tmp/oshi init --llm-url http://127.0.0.1:11434/v1 --model qwen2.5:3b --embedding-model nomic-embed-text
./target/debug/oshi --home /tmp/oshi serve
./target/debug/oshi --home /tmp/oshi chat
```
