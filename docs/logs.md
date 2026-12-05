# Logs and debugging

Two tools for the owner to see what happened: the message log, which lists every message in and out, and debug mode, which records what the engine did and why.

## Message log

The `messages` table already holds every message, so the log is a query over it (`oshi_store::chats::log`): all chats, newest first, joined with the chat and the names of the sender and of the person of a private chat. `GET /v1/logs/messages` serves it to admins and the owner whose key has `chat:read`; the settings UI shows it in Messages, the CLI as `oshi log messages`.

Each row has a `direction`. `in` is a message someone wrote to her, `out` is hers, and `engine` is a row the engine made: notes such as "Ana patted your head.", notices and system text (`Origin::Engine` or `Role::System`). Engine rows are listed with a dashed mark, and `hide_engine=true` leaves them out.

Filters: `user` (their messages anywhere, and her lines in their private chats), `platform`, `chat`, `direction`, `hide_engine`, `q` (text, `%` and `_` taken literally), `from` and `to`. Paging uses message ids: `before` for older pages, `after` for what came since a message. An `after` page lists the messages right after it, newest first, so a viewer that polls never skips a burst. `more` says whether there is another page. An index on `(created_at, id)` (migration 10) keeps both directions fast.

Access follows what admins can already read. Admins read every chat with `GET /v1/chats/{id}/messages`, the owner's included; only deleting the owner's chats is owner only. So the log shows the owner's chats to admins too.

The Messages view puts filters at the top and a dense list under them: time, app, who, the group when it is one, and the text. A tap opens the chat around that message, a panel on 16:9 and a sheet on 1:2, with the message ringed and buttons to load earlier and later lines, open the person, or filter the list to that chat. Her replies arrive as `message_outbound` events; incoming lines are picked up by polling `after` every five seconds, since there is no event for them.

## Debug mode

`logging.debug` (off by default, `OSHI_LOGGING__DEBUG`) makes the engine write structured entries about what it does. It records everyone's messages and prompts, so only the owner can turn it on: in `PUT /v1/settings` it is an owner-only path like `updates.*`, and `PUT /v1/debug` and every debug route refuse other keys. Turning it on or off applies at once and is saved like any setting.

An entry has an id, the time from the engine clock, a `kind`, the user id and chat id when it is about someone, a one-line `summary` and a JSON `body`. Kinds are `<group>.<what>`:

| Kind | Written when | Body |
|---|---|---|
| `llm.request` | a chat, background or vision request ends, fails, or is cut off by the watcher | route, provider, model, the messages as sent (images named with their size), tools, sampling parameters, the answer with tool calls and finish reason, duration, time to first token, token counts, the job it ran for |
| `llm.retry` | the provider is called again after a network error, 429 or 5xx | path, attempt, error, wait |
| `llm.transcribe` | a voice message is transcribed | model, size, language, transcript |
| `tool.call` | a tool runs in a turn | name, owner, arguments sent and after the watcher's fixes, corrections, result, duration |
| `scheduler.queued` / `merged` | a job is queued or merged into a waiting one | kind, why, priority, wait, and what the delay came from: the roll, online or not, her block and mood, the relationship |
| `scheduler.started` / `finished` | the worker takes a job and when it ends | the job, how long it waited, the outcome |
| `life.window` | she picks up the phone | stays until, one message, or busy; seed, her block and mood |
| `life.presence` | she goes online or offline on an app | until, her planned state, the window |
| `life.initiative` | she decides to write first | reason, probability, roll, hazard per hour |
| `life.day` / `life.block` | the first life tick of her day | her day plan; the blocks of her week with where the jitter put them and which ones the skip roll or a holiday left out |
| `life.activity` | an activity is added, changed, starts, moves to its next part, or ends | the activity and the blocks of her day it takes over |
| `life.event_roll` / `event_plan` | the daily event roll and the planning after it | chance, draw, cap, load; the planned or dropped event |
| `watcher.incident` / `recovery` | the watcher finds something and decides what to do | incident, attempt, plan, the text it judged |
| `background.job` | a background job ends | job, outcome, duration |
| `people.presence` | someone goes online, idle or offline on an app | the presence row |
| `people.contacts` | people are named in a finished conversation | the drafts and what she already knew |
| `travel.lookup` | a route is looked up or taken from what she keeps | from, to, slot, whether it was kept; the router URL and time |
| `avatar.touch` | someone touches her avatar | area, gesture, cooldown or reaction |
| `message.inbound` | a message arrives | platform, chat kind, whether it was addressed, attachments |
| `debug.state` | debug mode is turned on | the caps |

### Who an entry is about

Work for one chat runs in a debug scope (`oshi_core::debug::scoped`): a turn, a background job, the attachment pass. Entries made inside it without ids of their own take the scope's, so a model request carries the user and chat of the turn it served. A reply job learns its person from the chat. The ids are what a later per-person delete and per-kind retention work on.

### Cost when off

Every call site asks `DebugLog::when_on()` first, so nothing is built or cloned while debug mode is off. The model wrapper passes calls straight through. When it is on, entries go into a bounded channel (4096) and a writer thread stores them in batches. A full channel drops the entry and counts it (`dropped` in the status) instead of slowing a reply.

### Where entries are kept

The table lives in its own database, `logs/debug.db`, so a large debug log never grows `oshi.db`, its backups or its lock, and deleted entries give their space back (`auto_vacuum = INCREMENTAL`). The writer also appends each entry as a JSON line to `logs/debug-<date>.jsonl`, so they can be read without the engine running. A day's file starts a new part (`debug-<date>.2.jsonl`, ...) at an eighth of the size cap, so the oldest part can go without losing the whole day.

Caps: entries older than `logging.debug_days` (7) go, and while the table or the files take more than `logging.debug_max_mb` (100) the oldest go first, down to nine tenths of the cap. The writer checks every 500 entries, and the life tick once an hour, so old entries leave even while debug mode is off. `DELETE /v1/debug/entries` removes everything. Deleting a chat or a user removes the entries with their ids from the table and rewrites the files without them.

### Masking

One function masks every entry before it is stored, and the table and the file get the same masked entry (`oshi_runtime::debug::mask_entry`). It replaces:

- known secret values wherever they appear: provider API keys (set directly or through `api_key_env`), extra provider header values, calendar passwords and iCalendar links, and the secret settings of every installed module (bot tokens, API keys)
- by their shape: `oshi_<prefix>_<secret>` keys and login sessions, `Authorization` and `Bearer` values, `sk-`, `AIza`, `ghp_` and `xox` keys, Telegram bot tokens (also inside `/bot<token>/` paths), `user:password@` in URLs, `token`, `key`, `sig`, `code`, `start` and similar query parameters, signed file URLs, her schedule feed token, `/link` and `/start` codes, `#signup/` invite links, setup codes and PEM private keys
- whole values under keys named like secrets (`api_key`, `password`, `token`, `*_secret`, `cookie`, ...) and every value of a `headers` object

Requests are recorded from the request the engine built, never from HTTP headers, so the provider key is not in the body to begin with. The masking is a second layer.

### Reading it

The Debug view (owner only) has the switch with a line about what it records, the space used against the cap, a clear button with a confirm step, the kinds with their counts, filters by person, chat, text and time, and the entries. A model request opens as the conversation the model saw: system, user, her and tool blocks, long ones folded, then the tools offered and the answer. A tool call shows its arguments and result. Other entries show their body as JSON. Copy puts the whole entry on the clipboard. New entries are polled every few seconds while the view is open; there is no debug event, so entries never go over the event stream.

From the CLI: `oshi debug on|off|status`, `oshi debug tail [--kind llm,tool] [--body]`, `oshi debug show <id>` and `oshi debug clear`. Without the engine, the JSON lines files can be read with `jq`.

`RUST_LOG=oshi_llm=trace` still logs raw request bodies to the engine log; debug mode is the structured, masked and capped way to see the same.
