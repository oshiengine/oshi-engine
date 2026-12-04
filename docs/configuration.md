# Configuration

Every key has a default (`crates/oshi-core/src/config.rs`) and a type hint for the settings form (`crates/oshi-core/src/config_schema.rs`, served at `GET /v1/settings/schema`). A new key needs an entry in both, an env line in `.env.example` and a line here. A setting can come from three places, highest first:

1. The environment: the process environment, then the env file. `.env.example` lists every setting; most lines are commented out.
2. `oshi.toml` in the data directory. The settings UI, `PUT /v1/settings` and the CLI write here.
3. The built-in default.

`oshi config show` prints the effective config and lists the settings that come from env. `oshi doctor` reports the env file and any `OSHI_*` name that is not a setting. The code is in `crates/oshi-core/src/env.rs`.

## When a restart is needed

Only in two cases:

- the env file (or the container environment) changed. On bare metal the daemon checks the env file every 3 seconds and restarts itself when it changes. In Docker the values come from the container environment, so redeploy;
- the software was updated. The launcher restarts on its own after an update.

Everything saved in the settings UI applies live. The only setting read at start is `server.bind`: when a save changes it, `PUT /v1/settings` answers `restart_required: true`.

What a save does to work that is already running:

- `llm`: the models are rebuilt and swapped in. A reply being written finishes on the old model. A provider whose settings did not change keeps its client, so `max_concurrency` still counts every request. A setup that cannot be built, such as an unknown provider kind or a bad URL, is refused and nothing is written.
- `llm.embedding`: memories embedded with another model, or with another `dimensions`, drop out of vector search and are embedded again in the background. Vectors from two models are never compared.
- `llm.vision`, `llm.transcription`: the next photo or voice message uses the new model. Removing one leaves photos as `[photo]` and voice messages untranscribed.
- `media`: the next upload checks the new size limit; the next hourly pass uses the new retention.
- `avatar`: the next `GET /v1/avatars/active` returns the new avatar and settings, and the next turn offers `act` with its motions or animations. Open novel pages hear `avatar_changed` and load it again. `max_model_mb` applies to the next upload, `touch_cooldown_seconds` to the next touch.
- `watcher`: new checks use the new limits at once, open chats included. Incidents and correction stats stay.
- `stance`: new ratings use the new lock times. Opinions that are already locked keep their end time.
- `character`: her plan, presence, availability windows and novel scene follow at once. `character.week` is saved whole: the list in a save replaces the one before, and the routes in `api.md` (Her week) change one block by sending the whole list.
- `life.activity_history_days`: the next cleanup, every four hours of life ticks, uses the new value.
- `life.events`, `life.events_per_week`, `life.max_events_per_week`: the next roll uses them. A roll already made today stays; events already planned stay too.
- `logging`: the level and the log file switch at once. `RUST_LOG`, when set, wins over `logging.level`. `logging.debug` turns debug mode on or off at once (owner only, `logs.md`); `debug_days` and `debug_max_mb` apply at the writer's next check and at the hourly pass of the life tick.
- `server`: CORS, `serve_ui` and the UI domains read the config on every request.
- `auth`: the next login gets the new session length; the failed-login limits apply to the next attempt. Sessions already handed out keep their expiry.
- `modules`, `updates`: handed to the module manager and the updater.

## Locked settings

A setting that comes from env is locked. Saves never write an env value into `oshi.toml`: the file keeps its own value for that key, or gets none, so removing the variable later brings the file value back. A save that tries to change a locked value keeps the env value and lists the path:

```json
{"saved": true, "restart_required": false, "locked_ignored": ["llm.chat.model"]}
```

`GET /v1/settings/locked` (`settings:read`) returns the locked paths with the variable behind each one. The settings UI shows them with a marker that they come from `.env`:

```json
{"locked": {"llm.chat.model": "OSHI_LLM__CHAT__MODEL", "server.public_url": "OSHI_PUBLIC_URL"}}
```

A save writes only the keys that changed and leaves the rest of `oshi.toml` as it was. The engine keeps the file it read at start, so edit `oshi.toml` by hand only while the engine is stopped.

## Env names

`OSHI_` + the TOML path in capitals, with `__` between levels. Single underscores stay part of a key name. Map keys such as provider names are lowercased, so give providers names made of lowercase letters, digits and `_`.

| TOML | Env |
|---|---|
| `llm.chat.model` | `OSHI_LLM__CHAT__MODEL` |
| `llm.providers.local.base_url` | `OSHI_LLM__PROVIDERS__LOCAL__BASE_URL` |
| `llm.providers.open_router.api_key` | `OSHI_LLM__PROVIDERS__OPEN_ROUTER__API_KEY` |
| `character.occupation.start` | `OSHI_CHARACTER__OCCUPATION__START` |
| `life.user_quiet_hours` | `OSHI_LIFE__USER_QUIET_HOURS=[23, 8]` |
| `life.events_per_week` | `OSHI_LIFE__EVENTS_PER_WEEK=2.0` |
| `character.week` | `OSHI_CHARACTER__WEEK=[{ id = "job", title = "at the office", kind = "work", start = "09:00", end = "17:30" }]` |

Values are read as TOML when they parse (numbers, booleans, arrays, inline tables) and as text otherwise. A list such as `character.week` is one value: set from env, the whole week is locked. A text setting keeps `1234` or `09:00` as text. One variable sets one key: `OSHI_EMOTION__BASELINE__JOY=0.5` changes `joy` and keeps the other default baseline values. An inline table, such as `OSHI_LLM__EMBEDDING={ provider = "local", model = "nomic-embed-text" }`, sets the whole table and locks every key in it.

An `OSHI_*` name that is not a setting is logged and ignored. A value that does not fit its setting stops the start with an error that names the variable. Values of keys ending in `api_key`, `token` or `password` are masked in the UI and the API.

Deployment settings also have short names. When both forms are set, the long one wins.

| Env | Same as | Notes |
|---|---|---|
| `OSHI_BIND` | `server.bind` | read at start only |
| `OSHI_PUBLIC_URL` | `server.public_url` | main domain of the UI and API |
| `OSHI_CHAT_URL`, `OSHI_NOVEL_URL`, `OSHI_SETTINGS_URL` | `server.chat_url`, `server.novel_url`, `server.settings_url` | optional separate domains for those parts of the UI (`deployment.md`) |

Sections that were renamed keep their old names for compatibility: `[live2d]` in `oshi.toml` and `OSHI_LIVE2D__*` set `avatar.*`, and a `PUT /v1/settings` body with `live2d` is read as `avatar`. The next save writes `[avatar]`. When an old and a new env name set the same path, the new one wins.

These variables are not settings and are never locked:

| Env | Notes |
|---|---|
| `OSHI_HOME` | data directory |
| `OSHI_ENV_FILE` | env file, default `<data>/.env`. Read from the process environment only |
| `OSHI_INSTALL_MODULES` | modules installed from the bundled store on first start, comma separated or `all`, each once per data directory |
| `OSHI_BUNDLED_STORE` | store index shipped with the engine; the Docker image sets `/opt/oshi/store/index.json` |
| `OSHI_AUTO_INIT` | `1`: `oshi serve` creates an instance in an empty data directory. The Docker image sets it |
| `OSHI_CORE_DIR` | directory the launcher runs the engine binary from, so core updates work when the shipped binary is read-only. The Docker image sets `/data/bin` |
| `OSHI_IMAGE_TAG` | image tag the compose files pull |
| `OSHI_MODULE_<ID>__<KEY>` | module settings, locked in the module's form (`deployment.md`) |
| `OSHI_URL`, `OSHI_KEY` | CLI: API address and key of a running engine |
| `OSHI_API_URL`, `OSHI_API_KEY`, `OSHI_MODULE_ID`, `OSHI_MODULE_DATA` | set by the supervisor for module processes |
| `OSHI_LIVE_*` | harness live tests |
| `RUST_LOG` | log filter; wins over `logging.level` |

## Env file

On bare metal the engine reads the env file named by `OSHI_ENV_FILE`, default `<data>/.env`. A missing file is fine. One `KEY=VALUE` per line; `#` starts a comment line, and in an unquoted value a `#` after a space starts a comment too. An `export ` prefix is allowed. Values can be in single quotes (taken as written) or double quotes (`\n`, `\t`, `\"` and `\\` work). A malformed line stops the start with its line number.

Variables already in the process environment win over the file. The engine reads the file into memory and does not change its own environment; `api_key_env` looks in both.

## Keys

```toml
[server]
bind = "127.0.0.1:7420"          # read at start only; loopback unless a reverse proxy is in front
public_url = "https://oshi.example.com"
chat_url = ""                    # optional separate domains for parts of the UI
novel_url = ""
settings_url = ""
cors_origins = []                # more browser origins; the UI domains above are always allowed, "*" allows any
serve_ui = true                  # serve module UI parts: chat at /, novel at /novel, settings at /settings

[locale]
default = "en"

[llm.providers.local]
kind = "openai-compatible"       # anthropic and google are planned
base_url = "http://127.0.0.1:8080/v1"
api_key_env = "OPENROUTER_API_KEY"   # process env or env file; or api_key = "..."
timeout_secs = 180
max_concurrency = 1              # 1 for a single local GPU
headers = { "X-Title" = "Oshi" } # optional extra HTTP headers

[llm.chat]
provider = "local"
model = "qwen3-14b"
profile = "qwen"                 # optional, detected from the model name
temperature = 0.8
max_output_tokens = 1024
context_window = 16384

[llm.background]                 # optional, defaults to llm.chat
provider = "local"
model = "qwen3-4b"

[llm.embedding]                  # optional; without it recall uses keywords
provider = "local"
model = "nomic-embed-text"
dimensions = 768                 # optional; longer vectors are cut to this size

[llm.vision]                     # optional; describes photos sent to her, same keys as llm.chat
provider = "openrouter"
model = "google/gemini-2.5-flash-lite"

[llm.transcription]              # optional; voice messages, POST {base_url}/audio/transcriptions
provider = "openrouter"
model = "openai/whisper-1"       # whisper-1 on OpenAI, the loaded model on whisper.cpp
language = "it"                  # optional hint; detected when unset

[character]
name = "Oshi"
timezone = "Europe/Rome"
age = 24                         # or birth_date = "2002-05-14"
gender = "female"                # optional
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

[[character.week]]               # her week, one table per block, edited in the Character view (life.md, Her week)
id = "job"                       # without any, the occupation above plans her days
title = "at the office"
kind = "work"                    # an activity of the plan: work, study, exercise, social, hobby, free, sleep, ...
shape = "fixed"                  # fixed | classes | flexible
days = ["Mon", "Tue", "Wed", "Thu", "Fri"]
every_weeks = 1                  # 2: every other week, counted from week_of
# week_of = "2026-12-07"
nth = 0                          # 1 to 5: that one of the month; -1: the last
# from = "2027-01-11"            # a date range, or date = "2027-01-16" for one day
# until = "2027-01-22"
skip_dates = []                  # days it does not happen
start = "09:00"
end = "17:30"                    # at or before start: the next day
commute_before = 30
commute_after = 30
# place = "office"               # a place id; commute_from_place = true works the commute out from it
phone = 0.3                      # how often she checks the phone, 0..1
window = "normal"                # short | normal | long availability windows
break_label = "lunch break"      # a break in the middle of five hours or more; "" for none
prompt = "You are at work. Keep answers short."
# scene = "office"               # novel mode scene she is in
jitter_minutes = 5
skip_chance = 0.03
on_holidays = false
enabled = true

[character.travel]               # how she gets around, see travel.md
bike = false
car = false
motorbike = false                # a motorbike or a scooter
transit_pass = true              # public transport is her usual way; walking, transit and taxis are always there

[users]
unknown_users = "ignore"         # ignore | pending | guest
default_features = { browser = false }
guest_features = ["chat"]
client_idle_minutes = 10         # an open web chat or novel page goes idle after this long without input (OSHI_USERS__CLIENT_IDLE_MINUTES)

[auth]                           # username and password logins of the web UI
session_days = 30                # how long a login stays signed in
max_failed_logins = 10           # per username and per client address...
failed_login_window_minutes = 15 # ...within this window, then 429 until it passes
signup = "invite"                # web chat sign-up: off, invite or open
invite_days = 7                  # how long an invite code works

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

[calendar]                       # see calendar.md; each person also needs the `calendar` feature
enabled = true
sync_minutes = 30                # minutes between two reads of one calendar
days_ahead = 30                  # days of events kept ahead...
days_back = 2                    # ...and behind
prompt_hours = 72                # hours ahead she sees in a chat
max_in_prompt = 8                # entries at most in the prompt
follow_ups = true                # she asks how something went (counts as writing first)
follow_up_delay_minutes = 45     # after the end
follow_up_window_hours = 6       # no longer asks after this
follow_up_repeating = false      # also ask about repeating events
her_feed = "full"                # her schedule for calendar apps: off | busy | full
feed_days = 30
fetch_timeout_secs = 20

[travel]                         # places and travel times, see travel.md; each person also needs the `travel` feature
enabled = true                   # false: no lookups; real trips are guessed from the distance
router_url = "https://api.transitous.org"   # a MOTIS 2 server; Transitous is free for non-commercial use
allow_private = false            # let router_url be on a private address (your own MOTIS)
max_requests_per_day = 300       # lookups per day, all together; Transitous asks to stay under about 720
fetch_timeout_secs = 15
cache_days = 14                  # days a looked-up route is kept
map_tiles_url = "https://tile.openstreetmap.org/{z}/{x}/{y}.png"   # map in the settings UI; empty: no map
novel_min_minutes = 2            # novel mode trips shorter than this take no time

[media]
max_upload_mb = 25               # largest file for POST /v1/media and the album
retention_days = 30              # uploaded files older than this are removed; album photos stay; 0 keeps all

[avatar]                         # novel mode, see novel.md; [live2d] is its old name and still read
# model = "hiyori"               # active avatar id from GET /v1/avatars; unset: none
scale = 1.0                      # 0.1..5; 1 fits the avatar to the scene height
idle_motion_group = "Idle"       # Live2D idle group unless the avatar names one; not offered to her
emotion_expressions = {}         # e.g. { joy = "smile", anger = "angry" }
max_model_mb = 100               # largest avatar, unpacked
core_url = "https://cubism.live2d.com/sdk-web/cubismcore/live2dcubismcore.min.js"
touch_cooldown_seconds = 20      # 0..3600; a touch reaches her at most this often per person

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
activity_history_days = 90       # her past activities are kept this long; 0 keeps them all
events = true                    # now and then she plans an event of her own (life.md, Her own events)
events_per_week = 2.0            # on average at sociability 0.5; more when she is sociable (0 to 14)
max_events_per_week = 4          # events she plans at most in seven days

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
debug = false                    # debug mode: prompts, answers, tool calls, her decisions (owner only)
debug_days = 7                   # debug entries older than this go
debug_max_mb = 100               # the debug table and the debug files each keep at most this much
```

## Per-user features

Features are switches checked per user: `chat`, `initiative`, `memory`, `stance`, `novel`, `avatar`, `browser`, `calendar`, `attachments`, `travel`, `activities`, plus any a module declares. `attachments` covers reading photos and voice messages and the `send_sticker` and `send_photo` tools. `travel` gives her the `travel_time` tool and is off by default, since each call may ask an outside server. `activities` (on by default) lets her plan, start and change her activities in private chats with that person; `activity_history` is offered wherever it is on (`life.md`, Activities). `novel` lets the user into novel mode and gives her `go_to` there; `avatar` adds her model and the `act` tool on top. `live2d` is its old name: overrides, `users.default_features` and `users.guest_features` that use it still count, and setting it stores `avatar`. Resolution order: the user's override, `users.default_features`, then the built-in or module default. Guests get only `users.guest_features`.

```
oshi user feature <id> initiative off
oshi user feature <id> browser on
oshi user feature <id> browser default
```
