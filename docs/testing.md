# Testing

Tests live outside this repository in `../oshi-engine-harness`, a separate Cargo workspace with path dependencies on these crates. Do not add tests here.

| Member | Covers |
|---|---|
| `algorithms` | oshi-emotion, oshi-life, oshi-stance |
| `llm` | oshi-llm, oshi-watcher; a local axum server speaking the OpenAI wire format |
| `system` | oshi-modules, oshi-update and the update routes of oshi-api; local registry and GitHub-shaped release servers, real `/bin/sh` modules |
| `engine` | oshi-store, oshi-auth, oshi-i18n, oshi-memory, env and config layering, live settings and CORS through oshi-runtime and oshi-api, `.env.example` coverage, and live turns |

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

`live_engine` starts a full engine in a temp directory, sends a claim and then pushback, and checks that she answers, that the stance stays locked, that stored replies have `Origin::Character`, and that no engine terms reach the short memory or the user profile. Models under 3B parameters follow the persona poorly; use them for plumbing, not for judging prompts.

## Manual run

```
cargo build --workspace
./target/debug/oshi --home /tmp/oshi init --llm-url http://127.0.0.1:11434/v1 --model qwen2.5:3b --embedding-model nomic-embed-text
./target/debug/oshi --home /tmp/oshi serve
./target/debug/oshi --home /tmp/oshi chat
```
