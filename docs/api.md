# API

Base: `http://127.0.0.1:7420` (`server.bind`). JSON everywhere. Errors are `{"error": {"kind": "not_found", "message": "..."}}` with a matching status code.

## Keys

Send `Authorization: Bearer oshi_<prefix>_<secret>`. WebSocket clients may use `?token=` instead. Only the SHA-256 of the secret is stored; the token is shown once.

| Level | Default scopes | Notes |
|---|---|---|
| `viewer` | status, settings, modules, character, users (read) | dashboards |
| `user` | status:read, chat:send, chat:read, events:subscribe, character:read | bound to one user; acts only as that user |
| `module` | status:read, chat:send, events:subscribe, tools:provide, users:read | bound to one module id; minted by the supervisor on each start |
| `admin` | everything except system:update | |
| `owner` | everything | `oshi init` writes one to `cli.key` |

Scopes can be narrowed at creation. Nobody can create a key above their own level or with scopes they do not have.

## Routes

```
GET  /health                                   public: {status, version, now}
GET  /v1/status                                status:read
GET  /v1/time                                  server clock
GET  /v1/i18n/{locale}                         public: Fluent source for the UI
GET  /v1/settings | PUT /v1/settings           settings:read / settings:write (secrets masked as ••••)
GET  /v1/settings/locked                       settings:read   paths set from env
GET  /v1/models/profiles | /v1/models/check    settings:read
GET  /v1/watcher/incidents                     admin

POST /v1/messages                              chat:send   InboundMessage → Receipt
GET  /v1/chats                                 chat:read   (user keys see their own chats)
GET  /v1/chats/{id}/messages?before=&limit=    chat:read
GET  /v1/tools                                 status:read
POST /v1/tools/results                         tools:provide  ToolResult
GET  /v1/events                                events:subscribe (WebSocket)

POST /v1/modules/hello                         module key for itself, or admin
GET  /v1/modules/self/settings                 module key

GET/POST          /v1/users                    users:read / users:write
GET/PATCH/DELETE  /v1/users/{id}
POST              /v1/users/{id}/identities
DELETE            /v1/users/{id}/identities/{platform}/{external_id}
GET               /v1/users/{id}/features
PUT               /v1/users/{id}/features/{feature}   {"enabled": true|false|null}
GET/PATCH         /v1/users/{id}/relationship         {"priority_bias": -1..1}
GET/PUT           /v1/users/{id}/profile              memory:read / memory:write
GET/POST          /v1/keys | DELETE /v1/keys/{id}     keys:manage

GET/PUT  /v1/character/personality | /v1/character/profile
GET      /v1/character/emotion | /v1/character/life?date= | /v1/character/presence
GET/PUT  /v1/memory/short
GET      /v1/memory?user=&kind=&q=&limit=&offset=
GET      /v1/memory/recall?q=&user=&k=
DELETE   /v1/memory/{id}
GET      /v1/stances?user= | DELETE /v1/stances/{id}

GET  /v1/modules | /v1/store?q=                modules:read
POST /v1/modules/install                       {"id", "version"} or {"path", "link"}
POST /v1/modules/{id}/enable|disable|update|rollback
DELETE /v1/modules/{id}
GET/PUT /v1/modules/{id}/settings

GET  /v1/updates | POST /v1/updates/apply | GET /v1/updates/backups    system:update
```

## Settings

`GET /v1/settings` returns the effective config: defaults, `oshi.toml`, then env on top. `PUT /v1/settings` takes the whole config, applies it live and answers:

```json
{"saved": true, "restart_required": false, "locked_ignored": ["llm.chat.model"]}
```

`restart_required` is true only while `server.bind` differs from the address the API listens on. `locked_ignored` lists the paths set from env that the body tried to change; they keep their env value and nothing from env is written to `oshi.toml`. A body that does not validate, or LLM settings that cannot be built, gets a 400 with kind `config` and nothing is saved. `PUT /v1/character/profile` follows the same rules and also returns `locked_ignored`.

`GET /v1/settings/locked` lists the locked paths and the variable behind each:

```json
{"locked": {"llm.chat.model": "OSHI_LLM__CHAT__MODEL", "server.public_url": "OSHI_PUBLIC_URL"}}
```

Browsers may call the API from `server.public_url`, `server.chat_url`, `server.novel_url`, `server.settings_url` and the origins in `server.cors_origins`. The list is read on every request, so a saved domain works at once.

## Modules and updates

`GET /v1/modules` returns `{"installed": [{"module": ModuleInfo, "connected"}], "connected"}`. `ModuleInfo.status` is `held`, `disabled`, `stopped`, `error`, `broken` or a supervisor status (`starting`, `running`, `crashed`, `failed`, `rolled_back`). `installed.held` is `{"core", "since"}` while the module waits for a release for the running core. `store` is set for store installs:

```json
{"compatible": "0.3.0", "needs_core": {"version": "0.4.0", "engine": ">=0.2.0", "core": "0.2.0"}}
```

`POST /v1/modules/{id}/update` answers `{"updated_to", "resumed", "held"}`; `resumed` is true when a held module got a release and was enabled again.

`GET /v1/updates`:

```json
{"current": "0.1.0", "latest": {"version": "0.2.0", "tag": "v0.2.0", ...}, "auto": false,
 "blocked_by": [{"module": "telegram", "installed": "0.1.0", "needs": ">=0.1.0, <0.2.0", "status": "left_behind", "release": null}],
 "auto_waits_for": ["telegram"],
 "modules": [ ...every enabled module with status installed | store | linked | left_behind... ]}
```

`auto_waits_for` also lists `store` modules while `modules.auto_update` is off.

`POST /v1/updates/apply` takes an optional body `{"confirm_left_behind": true}`. Without it the call fails with 409 while `blocked_by` is not empty. On success it answers `{"status": "applying", "version", "held": [ids]}` and reports progress with `update_status` events (`downloading`, `restarting`, `failed`). The automatic check sends `waiting` while modules block it.

## Inbound message

```json
{"platform": "telegram",
 "chat": {"id": "123", "kind": "private", "title": null},
 "sender": {"id": "123", "display_name": "Ana", "username": "ana"},
 "text": "hi", "attachments": [], "external_id": "42",
 "reply_to_external_id": null, "sent_at": "2026-11-29T20:14:00Z", "addressed": true}
```

`addressed` is false for group messages that do not mention her; they are stored for context but get no reply. The receipt status is `accepted`, `duplicate` (same `external_id`), `ignored` (unknown sender, disabled user or feature; `notice` holds text the module may show) or `pending` (waiting for owner approval).

## Events

Each WebSocket text frame is an envelope `{"seq", "at", "audience", "event"}`. `event.type` is one of `message_outbound`, `typing`, `presence`, `emotion_changed`, `scene_changed`, `animation`, `tool_invoke`, `watcher_incident`, `module_status`, `update_status`, `module_settings_changed`. Each key only gets the events meant for it: a module key sees events for its own platforms and module, a user key sees its own messages and presence, admins see everything.

`animation` carries `start_at` on the server clock. Clients send `{"type": "ping", "t": <ms>}` and get `{"type": "pong", "t", "server"}` to estimate the clock offset, so every open instance starts the motion at the same moment.
