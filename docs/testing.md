# Testing

Tests live outside this repository in `../oshi-engine-harness`, a separate Cargo workspace with path dependencies on these crates. Do not add tests here.

| Member | Covers |
|---|---|
| `algorithms` | oshi-emotion, oshi-life, oshi-stance |
| `llm` | oshi-llm, oshi-watcher; a local axum server speaking the OpenAI wire format |
| `system` | oshi-modules, oshi-update and the update routes of oshi-api; local registry and GitHub-shaped release servers, real `/bin/sh` modules; `[ui]` manifests and UI-only modules (`ui_modules.rs`) |
| `engine` | oshi-store, oshi-auth, oshi-i18n, oshi-memory, env and config layering, live settings and CORS through oshi-runtime and oshi-api, `.env.example` coverage, media, album, link codes and the sticker and photo tools (`media.rs`, with a scripted chat endpoint), UI serving through the router (`ui_serving.rs`), logins and the setup code (`logins.rs`), the settings schema (`settings_schema.rs`), the queue (`queue.rs`), and live turns |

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
```

`live_media` draws a sign with ffmpeg and checks that the description copies its text, makes a speech clip with the TTS model (Opus in Ogg, like a Telegram voice note) and checks the transcript, then runs both through `Engine::receive`. `live_telegram` runs the real module binary against an engine on a local port and checks its hello: `link_url` from `getMe`, stickers from `getStickerSet`, and the link URL and `send_sticker` tool the engine builds from them.

`live_engine` starts a full engine in a temp directory, sends a claim and then pushback, and checks that she answers, that the stance stays locked, that stored replies have `Origin::Character`, and that no engine terms reach the short memory or the user profile. Models under 3B parameters follow the persona poorly; use them for plumbing, not for judging prompts.

## Manual run

```
cargo build --workspace
./target/debug/oshi --home /tmp/oshi init --llm-url http://127.0.0.1:11434/v1 --model qwen2.5:3b --embedding-model nomic-embed-text
./target/debug/oshi --home /tmp/oshi serve
./target/debug/oshi --home /tmp/oshi chat
```
