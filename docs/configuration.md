# Configuration

Every key has a default (`crates/oshi-core/src/config.rs`). A setting can come from three places, highest first:

1. The env file and process environment. `.env.example` lists every setting; most lines are commented out.
2. `oshi.toml` in the data directory. The settings UI, `PUT /v1/settings` and the CLI write here.
3. The built-in default.

`oshi config show` prints the effective config.

## When a restart is needed

Only in two cases:

- the env file (or the container environment) changed;
- the software was updated. The launcher restarts on its own after an update.

Everything changed in the settings UI applies live, LLM providers and models included. A setting that comes from the env file shows as locked in the UI with a marker saying where it is set, so nobody edits a value that the next start would override.

Status: env loading and the locked markers are planned. Today `PUT /v1/settings` applies the `character`, `life`, `emotion`, `memory` and `users` sections live; `server`, `llm`, `watcher`, `stance`, `modules`, `updates` and `logging` still answer `restart_required: true`. See `ROADMAP.md`.

## Env names

`OSHI_` + the TOML path in capitals, with `__` between levels. Single underscores stay part of a key name.

| TOML | Env |
|---|---|
| `llm.chat.model` | `OSHI_LLM__CHAT__MODEL` |
| `llm.providers.local.base_url` | `OSHI_LLM__PROVIDERS__LOCAL__BASE_URL` |
| `character.occupation.start` | `OSHI_CHARACTER__OCCUPATION__START` |
| `life.user_quiet_hours` | `OSHI_LIFE__USER_QUIET_HOURS=[23, 8]` |

Values are read as TOML values when they parse (numbers, booleans, arrays) and as strings otherwise. Values of keys ending in `api_key`, `token` or `password` are masked in the UI and the API.

Deployment settings also have short names:

| Env | Same as | Notes |
|---|---|---|
| `OSHI_BIND` | `server.bind` | env only: it is read when the process starts |
| `OSHI_PUBLIC_URL` | `server.public_url` | main domain of the UI and API |
| `OSHI_CHAT_URL`, `OSHI_NOVEL_URL`, `OSHI_SETTINGS_URL` | `server.chat_url`, `server.novel_url`, `server.settings_url` | optional separate domains for those parts of the UI (`deployment.md`) |
| `OSHI_HOME` | | data directory, env only |
| `OSHI_ENV_FILE` | | env file read on bare metal, default `<data>/.env`. Variables already in the environment win over the file |
| `OSHI_INSTALL_MODULES` | | Docker: modules installed from the bundled store on first start |

## Keys

```toml
[server]
bind = "127.0.0.1:7420"          # env only (OSHI_BIND); loopback unless a reverse proxy is in front
public_url = "https://oshi.example.com"
chat_url = ""                    # planned: optional separate domains for parts of the UI
novel_url = ""
settings_url = ""
cors_origins = []                # the configured UI domains are always allowed (planned)
serve_ui = true                  # today: <data>/ui at /ui; planned: one UI at /, /novel and /settings

[locale]
default = "en"

[llm.providers.local]
kind = "openai-compatible"       # anthropic and google are planned
base_url = "http://127.0.0.1:8080/v1"
api_key_env = "OPENROUTER_API_KEY"   # or api_key = "..."
timeout_secs = 180
max_concurrency = 1              # 1 for a single local GPU

[llm.chat]
provider = "local"
model = "qwen3-14b"
profile = "qwen"                 # optional, detected from the model name
temperature = 0.8
context_window = 16384

[llm.background]                 # optional, defaults to llm.chat
provider = "local"
model = "qwen3-4b"

[llm.embedding]                  # optional; without it recall uses keywords
provider = "local"
model = "nomic-embed-text"

[character]
name = "Oshi"
timezone = "Europe/Rome"
age = 24                         # or birth_date = "2002-05-14"
chronotype = "intermediate"      # early | intermediate | night
sociability = 0.6                # 0..1
stubbornness = 0.5               # 0..1, scales stance lock time
volatility = 0.5                 # 0..1, scales emotional reactions
preferred_platforms = ["telegram", "webchat"]
hobbies = ["drawing", "rhythm games"]
seed = 1                         # change to reshuffle her habits

[character.occupation]
kind = "office"                  # student | office | remote | shift | freelance | creative | unemployed
title = "graphic designer"
work_days = ["Mon", "Tue", "Wed", "Thu", "Fri"]
start = "09:00"
end = "17:30"
commute_minutes = 30
phone_at_work = 0.3

[users]
unknown_users = "ignore"         # ignore | pending | guest
default_features = { browser = false }
guest_features = ["chat"]

[memory]
fresh_context_messages = 3
short_memory_max_chars = 6000
profile_max_chars = 4000
recall_top_k = 5
recall_min_score = 0.35
auto_recall = true
topic_shift_threshold = 0.42
topic_window = 3
session_idle_minutes = 30
context_budget_ratio = 0.7
keep_after_compaction = 4

[emotion]
half_life_minutes = 90
appraisal = true                 # LLM appraisal after each exchange; false uses a word list
baseline = { joy = 0.3, trust = 0.3 }

[life]
enabled = true
tick_seconds = 60
initiative = true
min_initiative_gap_minutes = 120
max_initiatives_per_day = 4
user_quiet_hours = [23, 8]
goodbye_grace_seconds = 90
always_online = ["terminal"]

[stance]
enabled = true
base_lock_minutes = 240
min_lock_minutes = 20
max_lock_hours = 336
match_threshold = 0.8
max_in_prompt = 6

[watcher]
enabled = true
identical_call_flush_at = 3
max_tool_calls_per_turn = 8
max_compactions_per_hour = 6
min_compaction_interval_secs = 120
max_reply_chars = 4000
repetition_ngram = 6
repetition_limit = 3
artifact_ratio = 0.3
autocorrect_tools = true
tool_name_similarity = 0.75
max_retries = 2

[modules]
registry_url = "https://raw.githubusercontent.com/oshiengine/oshi-modules/main/index.json"
auto_update = true               # modules update on their own, only to releases this core can run
health_timeout_secs = 30
restart_backoff_secs = 5

[updates]
channel = "stable"               # stable | beta
auto = false                     # core updates wait for the owner unless turned on
check_interval_hours = 12
github_repo = "oshiengine/oshi-engine"
keep_backups = 3
health_timeout_secs = 60

[logging]
level = "info"
file = true
```

## Per-user features

Features are switches checked per user: `chat`, `initiative`, `memory`, `stance`, `novel`, `live2d`, `browser`, `calendar`, `attachments`, plus any a module declares. Resolution order: the user's override, `users.default_features`, then the built-in or module default. Guests get only `users.guest_features`.

```
oshi user feature <id> initiative off
oshi user feature <id> browser on
oshi user feature <id> browser default
```
