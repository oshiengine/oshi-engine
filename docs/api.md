# API

Base: `http://127.0.0.1:7420` (`server.bind`). JSON everywhere. Errors are `{"error": {"kind": "not_found", "message": "..."}}` with a matching status code. Kinds: `not_found` 404, `invalid_input` and `config` 400, `unauthorized` 401, `forbidden` 403, `conflict` 409, `rate_limited` 429, `unavailable` 503, `timeout` 504, `io`, `backend` and `internal` 500. Messages are English for logs; UIs show their own text per kind.

Every path outside `/v1` and `/health` belongs to the web UI (see [Web UI](#web-ui)). An unknown `/v1/...` path is a JSON 404.

## Keys

Send `Authorization: Bearer oshi_<prefix>_<secret>`. WebSocket clients may use `?token=` on `/v1/events`; no other route reads a key from the URL. Only the SHA-256 of the secret is stored; the token is shown once.

| Level | Default scopes | Notes |
|---|---|---|
| `viewer` | status, settings, modules, character, users (read) | dashboards |
| `user` | status:read, chat:send, chat:read, events:subscribe, character:read | bound to one user; acts only as that user |
| `module` | status:read, chat:send, events:subscribe, tools:provide, users:read | bound to one module id; minted by the supervisor on each start |
| `admin` | everything except system:update | |
| `owner` | everything | `oshi init` writes one to `cli.key` |

Scopes can be narrowed at creation. Nobody can create a key above their own level or with scopes they do not have. `GET /v1/scopes` lists every scope and each level's defaults, so clients never keep their own copy of this table.

A `user` key whose user is turned off, or waits for approval, gets 403 everywhere except `/v1/auth/me`, `/v1/auth/logout`, `/v1/events`, `POST /v1/messages` (which answers `pending` or `ignored`), and reading its own chats, the clock, her profile and presence. Turning a user off or on, or deleting it, takes effect on the next request.

Some things decide what code runs on the server, so only an `owner` key may do them, even though admins have the scope: changing `updates.*`, `modules.registry_url` or `avatar.core_url` in `PUT /v1/settings`, turning debug mode on or off (`logging.debug`, which records everyone's messages and prompts), installing a module from a `path`, installing an avatar runtime (Cubism Core, Spine, the Cubism 2 runtime), and adding, moving or removing accounts of the owner user (and link codes for it).

A login session from the web UI is an ordinary key of this kind, named `session <username>`, with `login_id` set and an expiry (see [Logins](#logins-and-the-first-start-setup)).

## Routes

```
GET  /health                                   public: {status, version, now}
GET  /v1/ui                                    public: the UI parts and their URLs
GET  /v1/status                                status:read, not user keys
GET  /v1/time                                  server clock
GET  /v1/i18n/{locale}                         public: Fluent source for the UI
GET  /v1/settings | PUT /v1/settings           settings:read / settings:write (secrets masked as ••••)
GET  /v1/settings/locked                       settings:read   paths set from env
GET  /v1/settings/schema                       settings:read   a type hint per settings path
GET  /v1/queue                                 status:read, not user keys: replies waiting and the turn running now
GET  /v1/models/profiles | /v1/models/check    settings:read
GET  /v1/watcher/incidents                     admin with chat:read
GET  /v1/logs/messages?user=&platform=&chat=&direction=&hide_engine=&q=&from=&to=&before=&after=&limit=   admin with chat:read: every message, newest first (logs.md)
GET/PUT /v1/debug                              owner: debug mode status; {"enabled"} turns it on or off
GET  /v1/debug/entries?kind=&user=&chat=&q=&from=&to=&before=&after=&limit=   owner: entries without bodies, counts per group
GET  /v1/debug/entries/{id}                    owner: one entry with its body
DELETE /v1/debug/entries                       owner: clears the debug log, table and files

POST /v1/auth/login                            public: {username, password} → session
POST /v1/auth/logout                           any key: revokes the calling session
GET  /v1/auth/me                               any key: who the key belongs to
POST /v1/auth/password                         session keys: {current, new}
GET  /v1/auth/setup | POST /v1/auth/setup      public: first-start setup of the owner login
GET  /v1/auth/signup | POST /v1/auth/signup    public: sign-up mode; {username, password, display_name?, invite?} → session
GET/POST /v1/auth/invites | DELETE /v1/auth/invites/{id}   users:read / users:write
GET  /v1/ui/{module}/extensions                public: themes, stickers and attachments of a UI part
GET  /v1/ui/{module}/ext/{extension}/{*path}   public: files of an extension
GET/POST /v1/logins | PATCH/DELETE /v1/logins/{id}   keys:manage

POST /v1/messages                              chat:send   InboundMessage → Receipt (novel clients: {"platform": "novel", "text"})
POST /v1/media?name=                           chat:send   raw file body → MediaInfo
GET  /v1/media/{id}                            module keys, admins, the user it belongs to
GET  /v1/chats                                 chat:read   (user keys see their own chats)
GET  /v1/chats/{id}/messages?before=&limit=    chat:read
DELETE /v1/chats/{id}                          users:write + memory:write (the owner's chats: owner only)
GET  /v1/tools                                 status:read
GET  /v1/commands?locale=                      any key: chat commands the engine answers, for platform menus
POST /v1/tools/results                         tools:provide  ToolResult
GET  /v1/events                                events:subscribe (WebSocket)

POST /v1/modules/hello                         module key for itself, or admin
GET  /v1/modules/self/settings                 module-level key only
POST /v1/modules/self/health                   module-level key only: whether its service works
POST /v1/modules/self/presence                 module-level key only: whether an account on its platform is online

GET/POST          /v1/users                    users:read / users:write
GET/PATCH/DELETE  /v1/users/{id}             DELETE takes their chats and memories too, see below; GET adds presence and whereabouts
POST              /v1/users/{id}/identities                          users:write (owner's accounts: owner only)
POST              /v1/users/{id}/link-codes   users:write, or a user key for itself (owner's: owner only)
DELETE            /v1/users/{id}/identities/{platform}/{external_id}   only an account of {id}
GET               /v1/users/{id}/features
PUT               /v1/users/{id}/features/{feature}   {"enabled": true|false|null}
GET/PATCH         /v1/users/{id}/relationship         {"priority_bias": -1..1}; kept for older clients, reads and writes the contact
GET/PUT           /v1/users/{id}/profile              memory:read / memory:write; kept for older clients, her notes on the contact
GET/POST          /v1/contacts?q=&kind=users|people   users:read / users:write   everyone she knows, see Contacts below
GET/PATCH/DELETE  /v1/contacts/{id}                   PATCH users:write (notes also memory:write); DELETE only people who are not users
GET/PUT           /v1/contacts/{id}/notes             memory:read / memory:write
GET/POST          /v1/contacts/{id}/memories          memory:read / memory:write  {"memory_id"} ties one
DELETE            /v1/contacts/{id}/memories/{memory} memory:write  unties it; the memory stays
GET               /v1/contacts/lookup?name=&as=&chat=group   users:read and memory:read: what look_up_person answers that person
GET/POST          /v1/keys | DELETE /v1/keys/{id}     keys:manage
GET               /v1/scopes                          keys:manage  {"scopes": [...], "levels": {"viewer": [...], ...}}

GET/PUT  /v1/character/personality | /v1/character/profile
GET      /v1/character/emotion | /v1/character/life?date= (not user keys; plan blocks with her activities over them, and `activities`) | /v1/character/presence
GET      /v1/character/week                    character:read, not user keys: her week, see Her week below
PUT      /v1/character/week                    character:write  {"blocks": [...]}: replaces the whole week
DELETE   /v1/character/week                    character:write  forgets the saved week; the occupation plans her days again
POST     /v1/character/week/blocks             character:write  {"block": {...}} or {"preset": "gym"}
PUT/DELETE /v1/character/week/blocks/{id}      character:write  one block; the id in the path stays
GET      /v1/character/week/preview?date=&days=   character:read, not user keys: plans with a source per block (7 days, at most 31)
POST     /v1/character/week/preview            same for a week that is not saved: {"blocks": [...], "date"?, "days"?}
GET      /v1/character/presets                 character:read, not user keys: presets with their names
GET      /v1/activities?from=&to=&date=&status=  character:read and users:read, not user keys: `current` and the activities in the range (default yesterday to 14 days ahead)
GET      /v1/activities/history?date=          same: one day as she lived it, plan blocks and activities
GET      /v1/activities/{id}                   same
POST     /v1/activities                        character:write  {"title", "kind", "minutes"?, "at"?, "place"?, "with"?: [contact or user ids], "steps"?: [{"title", "minutes"}]}; no `at`: now
PATCH    /v1/activities/{id}                   character:write  {"at"?, "minutes"?, "title"?, "step"?, "cancel"?}; with `step` only that part
DELETE   /v1/activities/{id}                   character:write  cancels a planned one, stops a running one
GET      /v1/character/events?from=&to=&date=  character:read and users:read, not user keys: her own events in the range (default two weeks back to two weeks ahead) and today's roll
GET      /v1/character/events/{id}             same
POST     /v1/character/events                  character:write and users:read: she plans one now; {"event" or null, "dropped" or null, "notes"}
PATCH    /v1/character/events/{id}             same  {"at"?, "minutes"?, "title"?, "note"?, "cancel"?, "answers"?: [{"contact_id", "status": "yes|no|maybe|invited"}]}
DELETE   /v1/character/events/{id}             same  deletes it with its activity and guests
GET      /v1/character/album                  character:read
POST     /v1/character/album                  character:write  raw image + ?description=&tags=, or JSON
PATCH/DELETE /v1/character/album/{id}         character:write
GET/PUT  /v1/memory/short
GET      /v1/memory?user=&kind=&q=&limit=&offset=
GET      /v1/memory/recall?q=&user=&k=
DELETE   /v1/memory/{id}
GET      /v1/stances?user= | DELETE /v1/stances/{id}

GET/POST /v1/calendars | GET/PATCH/DELETE /v1/calendars/{id} | POST /v1/calendars/{id}/sync   own key, or users:read/write (calendar.md)
GET      /v1/calendars/events?user=&days=
GET/POST /v1/calendar/feeds | DELETE /v1/calendar/feeds/{id}
GET      /v1/calendar/her/{token}.ics          public, by token: her schedule

GET      /v1/scenes | /v1/scenes/{id}          character:read   novel mode places
POST     /v1/scenes | PUT/DELETE /v1/scenes/{id}   character:write

GET      /v1/places | /v1/places/{id}          character:read and users:read   places she knows (travel.md)
POST     /v1/places | PUT/DELETE /v1/places/{id}   character:write
GET      /v1/travel                            character:read   router, lookups today, map tiles, attribution
GET      /v1/travel/geocode?q=                 character:write  addresses and places for a text (one lookup)
POST     /v1/travel/route                      character:write  {"to", "from"?, "mode"?, "depart_at"?, "means"?, "learn"?} what her tool would answer
GET      /v1/novel/state?user=                 chat:read   what a novel client draws (user key, or admin with ?user=)
POST     /v1/novel/move                        chat:send   {"scene", "user"?} the user walks somewhere
POST     /v1/novel/touch                       chat:send   {"area", "gesture": "tap"|"pat", "user"?} the user touched her avatar
GET      /v1/novel/background/{token}          public, signed: a scene background
GET      /v1/avatars | /v1/avatars/{id}        character:read   avatars (Live2D and Spine), with `active`
POST     /v1/avatars?name=                     admin: raw zip body → avatar
PATCH/DELETE /v1/avatars/{id}                  admin
GET      /v1/avatars/active                    character:read   the active avatar with signed URLs and its runtime
GET      /v1/avatars/files/{token}/{*path}     public, signed: files of the active avatar
GET      /v1/avatars/runtimes                  character:read   every runtime and its state
GET      /v1/avatars/runtimes/cubism-core      character:read   Cubism Core status
POST     /v1/avatars/runtimes/cubism-core/fetch   owner: {"accept_license": true}
PUT      /v1/avatars/runtimes/cubism-core      owner: raw live2dcubismcore.min.js body
DELETE   /v1/avatars/runtimes/cubism-core      admin
GET      /v1/avatars/runtimes/cubism-core.js   public: Cubism Core for the browser
POST     /v1/avatars/runtimes/spine/fetch      owner: {"accept_license"?, "versions"?} pinned official Spine builds
PUT      /v1/avatars/runtimes/spine/{version}  owner: raw spine-webgl.js body, ?accept_license=true
DELETE   /v1/avatars/runtimes/spine/{version}  admin
GET      /v1/avatars/runtimes/spine-{v}.js     public: a Spine build for the browser
GET/PUT/DELETE /v1/avatars/runtimes/cubism2    the Cubism 2 runtime: status, owner upload (raw live2d.min.js), admin delete
GET      /v1/avatars/runtimes/cubism2.js       public: the Cubism 2 runtime for the browser
PUT      /v1/avatars/{id}/rig                  admin: names the browser read from binary Spine skeletons
GET      /v1/avatars/{id}/view                 admin: any avatar with signed URLs and its runtimes, for the preview
GET/POST /v1/live2d/models, GET/PATCH/DELETE /v1/live2d/models/{id}, GET /v1/live2d/active,
GET      /v1/live2d/files/…, /v1/live2d/core, /v1/live2d/core/fetch, /v1/live2d/core.js
                                               the routes of before 0.16, kept for older clients (novel.md)

GET  /v1/modules | /v1/store?q=                modules:read
POST /v1/modules/install                       {"id", "version"} or {"path", "link"}
POST /v1/modules/{id}/enable|disable|update|rollback
DELETE /v1/modules/{id}
GET/PUT /v1/modules/{id}/settings
GET  /v1/modules/{id}/schema                   modules:read   settings form and UI part from the manifest

GET  /v1/updates | POST /v1/updates/apply | GET /v1/updates/backups    system:update
```

## Web UI

The engine serves the `[ui]` parts of enabled modules on the same port as the API (`modules.md`, `frontend.md`). On the main domain:

```
/            chat (module with route "/")
/novel/      novel mode (route "/novel")
/settings/   settings (route "/settings")
/<id>/       any other UI module (route "/<id>")
/v1, /health the API
/ui          redirects to /settings/ (old bookmarks)
```

`/novel` and `/settings` redirect to the same path with a slash, so relative asset paths work. Without a chat part, `/` redirects to `/settings/` (or the first part there is); with no part at all it answers a short text. A request whose host (`X-Forwarded-Host`, else `Host`) is the host of `server.chat_url`, `novel_url` or `settings_url` gets only that part, at the root, as long as its manifest says `standalone = true` and the host differs from `public_url`'s. The main domain keeps serving every part. Paths without a file extension that do not exist get the part's `index.html`; missing files are 404. Only GET and HEAD. `server.serve_ui = false` turns all of it off, and every UI path is then 404.

Every UI response carries `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin`, `X-Frame-Options: SAMEORIGIN` and

```
Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline';
  img-src 'self' data: blob:; media-src 'self' data: blob:; font-src 'self' data:;
  connect-src 'self' ws://<host> wss://<host>; worker-src 'self' blob:; frame-src 'self';
  frame-ancestors 'self'; base-uri 'self'; form-action 'self'; object-src 'none'
```

Pages of the novel and settings parts get `script-src 'self' 'wasm-unsafe-eval'`. Cubism Core carries its runtime as WebAssembly, and browsers only compile it with that keyword. It allows WebAssembly, not JS `eval`, and scripts still have to come from the same origin.

Files under `assets/` get `Cache-Control: public, max-age=31536000, immutable`, so their names must change with their content (Vite does this). Everything else, `index.html` included, gets `no-cache`.

`GET /v1/ui` (public) tells each part where the others are:

```json
{"version": "0.1.0", "serve_ui": true, "public_url": "https://oshi.example.com",
 "parts": [
   {"id": "chat", "module": "webchat", "route": "/", "url": "https://oshi.example.com/", "standalone": true, "own_domain": false},
   {"id": "settings", "module": "settings", "route": "/settings", "url": "https://admin.example.com/", "standalone": true, "own_domain": true}],
 "client_idle_minutes": 10}
```

`id` is `chat`, `novel`, `settings` or the module id. `url` is the part's own URL when it has its own domain, else `public_url` + route, else just the route; it always ends with `/`. `public_url` is null when unset. With `serve_ui` off, `parts` is empty. `client_idle_minutes` is `users.client_idle_minutes`: chat and novel pages go idle after that long without input.

## Logins and the first-start setup

People sign in to the web UI with a username and password. Passwords are stored as argon2id hashes. Usernames have 1 to 64 ASCII letters, digits, `.`, `_`, `-` or `@` and are unique without regard to case. Passwords need 8 characters through the API; the CLI may set shorter ones (`oshi login`, the test login `admin` / `admin`).

`POST /v1/auth/login` with `{"username", "password"}` answers

```json
{"token": "oshi_…", "key_id": "…", "expires_at": "2026-12-30T10:00:00Z", "level": "owner",
 "scopes": ["status:read", "…"], "user_id": "…", "login_id": "…", "username": "admin"}
```

The token is a normal API key: send it as `Authorization: Bearer` (or `?token=` on the event stream). It has the login's level and that level's default scopes, acts as the login's user, and expires after `auth.session_days` (30). A wrong username or password is 401 with the same message either way; a disabled login with the right password is 403. Failed attempts count per username and per client address. After `auth.max_failed_logins` (10) within `auth.failed_login_window_minutes` (15) the next attempts get 429 `rate_limited` until the oldest failure leaves the window; a successful login clears the username's count. An attempt counts as failed from the moment it starts until the password checks out, so parallel attempts cannot all get past the limit. Password hashing runs a few at a time (one per CPU, 2 to 8); a request that waits more than 15 s for a turn gets 503. The client address is the TCP peer, or the last `X-Forwarded-For` entry when the peer is a loopback or private address (a reverse proxy).

`POST /v1/auth/logout` revokes the calling key if it is a session and answers `{"revoked": true}`; other keys answer `{"revoked": false}` and keep working.

`GET /v1/auth/me` works with any key:

```json
{"key_id": "…", "name": "session admin", "level": "owner", "scopes": ["…"], "user_id": "…",
 "module_id": null, "expires_at": "…", "session": true,
 "login": {"id": "…", "username": "admin"}, "user": {"id": "…", "display_name": "Filip", "role": "owner", "enabled": true,
          "features": {"chat": true, "calendar": false, "…": true}}}
```

`login` is null for plain keys, `user` when the key has no user. `user.enabled` is false while a sign-up waits for approval. `user.features` are the built-in features in effect for that user, so a client knows what to show (the web chat shows calendars only with `calendar` on).

`POST /v1/auth/password` with `{"current", "new"}` changes the password of the calling session's login. The session stays signed in and the login's other sessions are revoked: `{"changed": true, "revoked_sessions": 1}`. Plain keys get 400; a wrong current password is 401 and counts as a failed login.

### First start

`GET /v1/auth/setup` (public) answers `{"needed": true}` while no login exists. Then the engine keeps a one-time setup code in `<data>/run/setup-code` (mode 0600) and writes it to the log at warn level on every start: "open the settings UI and enter this setup code: K7QM-4XPA". `oshi init` prints it too. Codes have 8 characters without look-alikes; case, spaces and punctuation such as the dash do not matter.

`POST /v1/auth/setup` (public) with `{"code", "username", "password", "display_name"?}` creates the owner login and answers like a login. It creates the owner user first if there is none, named `display_name` or the username, with the default locale and her time zone, as `oshi init` does. A wrong code is 403 and counts against the client address like a failed login; a short password or a bad username is 400 and leaves the code valid. Once any login exists the code file is gone, setup answers 409 and `needed` is false. Deleting the last login opens the setup again with a new code in the log.

### Signing up from the web chat

`auth.signup` decides who can create their own login: `off`, `invite` (the default) or `open`. `GET /v1/auth/signup` (public) answers `{"mode", "min_password"}`.

`POST /v1/auth/signup` (public) with `{"username", "password", "display_name"?, "invite"?}` creates a `user` level login and answers like a login, plus `pending` and `display_name`. With an invite code the login acts as the user the invite names, or a new member when it names none. With `open` and no code, a new guest is made and `users.unknown_users` applies: `ignore` refuses the sign-up, `pending` creates the user disabled until an admin approves it (she does not answer before), `guest` lets them chat at once. Wrong invite codes count like failed logins (429 after too many). Mode and invite code are checked before the password is hashed.

`POST /v1/auth/invites` (users:write) with `{"user_id"?, "note"?}` answers the invite with its `code` (`XXXX-XXXX`, shown once) and `url`, the web chat address with `#signup/<code>`. An invite for an existing user is how someone she knows from Telegram gets a web login that shares the same chats and memories. Codes work once and for `auth.invite_days`. `GET /v1/auth/invites` lists them without codes, `DELETE` withdraws one.

Keys at the `user` level, which is what sign-ups and web chat logins get, read her name and time zone from `GET /v1/character/profile`; the personality text and the other profile fields are for staff keys.

### Managing logins

`keys:manage` (admins and owners). Nobody creates, changes or deletes a login above their own level.

- `GET /v1/logins`: `[{"id", "username", "user_id", "level", "created_at", "last_login_at", "disabled", "sessions"}]`; `sessions` counts the open ones.
- `POST /v1/logins` with `{"username", "password", "level", "user_id"?}`: `level` defaults to `viewer`; `module` is refused; `user` logins need `user_id`; owner logins without one are bound to the owner user. `"allow_short_password": true` skips the length check for owner keys only. Answers the login.
- `PATCH /v1/logins/{id}` with any of `{"password", "disabled", "level", "user_id", "allow_short_password"}`. A new password revokes the login's sessions except the caller's own; disabling, a new level or a new user revokes all of them.
- `DELETE /v1/logins/{id}` deletes the login and its sessions: `{"deleted": true}`.

The last enabled owner login cannot be disabled, lowered or deleted (409).

## Her week

The blocks of her week (`life.md`, Her week) are `character.week` in the profile. These routes read and save them through the same path as `PUT /v1/settings`, so they apply live and a week set from env stays locked (`locked_ignored`).

`GET /v1/character/week`:

```json
{"blocks": [{"id": "work", "title": "at the office", "kind": "work", "shape": "fixed", "days": ["Mon", "Tue", "Wed", "Thu", "Fri"],
  "every_weeks": 1, "week_of": null, "nth": 0, "from": null, "until": null, "date": null, "skip_dates": [],
  "start": "09:00", "end": "17:30", "commute_before": 30, "commute_after": 30, "place": null, "commute_from_place": false,
  "phone": 0.3, "window": "normal", "break_label": "lunch break", "prompt": "", "scene": null,
  "jitter_minutes": 0, "skip_chance": 0.03, "on_holidays": false, "enabled": true, "of": null}],
 "custom": false, "locked": null}
```

`custom: false` means no week is saved and the blocks stand for `character.occupation`. Adding, changing or removing a block saves them all. `locked` names the env variable when the week comes from env.

Saves answer with the same fields plus `locked_ignored`, `added` (ids a `POST` added; a preset can add several, and a taken id gets `-2`) and `notes`: scenes or places that do not exist, and commutes that could not be worked out. A block sent with an empty `id` gets one made from its title. A block that does not validate is refused with 400 and nothing is saved.

`GET /v1/character/week/preview?date=2026-11-30&days=7`:

```json
{"from": "2026-11-30", "today": "2026-12-01", "timezone": "Europe/Rome", "custom": true, "blocks": [...],
 "days": [{"date": "2026-11-30",
   "blocks": [{"start": "...", "end": "...", "activity": "work", "label": "at the office", "availability": 0.3,
               "fixed": {"id": "job", "title": "at the office", "travel": false}, "source": {"kind": "fixed", "id": "job"}},
              {"activity": "sleep", "label": "sleeping", "source": {"kind": "generated", "from": "sleep"}, ...},
              {"activity": "meal", "label": "sushi", "planned": {...}, "source": {"kind": "activity", "id": "..."}}],
   "week": [{"id": "gym", "start": "...", "end": "...", "skipped": true, "holiday": false, "lost_to": []},
            {"id": "job", "start": "...", "end": "...", "skipped": false, "holiday": false, "lost_to": ["exams"]}]}]}
```

`source.from` of a generated block says what it follows: `sleep` (chronotype and age), `routine`, `meals`, `evenings` (sociability, the weekday, the season), `holiday`, `exercise`, `hobbies`, `chores`, `free`. `week` says, per block that falls on the day, where it landed, whether the skip roll or a holiday left it out, and which blocks won some of its time. Without a saved week it reads the occupation's blocks as if they were saved.

`GET /v1/character/presets`: `{"presets": [{"id": "full_time_job", "name": "Full-time job", "blocks": [...]}, ...]}`. Names come from `locales/en/engine.ftl`.

## Queue

`GET /v1/queue` (`status:read`):

```json
{"now": "…", "busy": true,
 "running": {"kind": "reply", "reason": null, "chat_id": "…", "chat_title": null, "platform": "telegram",
             "user_id": "…", "user_name": "Ana", "priority": 0.21, "created_at": "…", "not_before": "…",
             "waiting_for_presence": false, "ready": true},
 "pending": [ …same shape, by not_before… ]}
```

`kind` is `reply`, `initiative` (with `reason`: `good_morning`, `good_night`, `miss_you`, `share_something`, `follow_up`, `bored`), `goodbye`, or `check_back` (she said she was busy and writes back at `not_before`; new messages in that chat wait for it). `user_*` is the person in a private chat or the one an initiative is for; group chats have `chat_title` instead. `ready` means the job may start now; `waiting_for_presence` means it starts as soon as she comes online on `platform`, before `not_before`. `running` is null when no turn runs.

## Settings schema

`GET /v1/settings/schema` (`settings:read`) gives a type hint for every path of `GET /v1/settings`, so a form can be drawn without knowing the config types:

```json
{"fields": {
  "auth.session_days": {"type": "int", "min": 1.0, "max": 3650.0, "unit": "days", "default": 30},
  "server.bind": {"type": "string", "format": "address", "restart": true, "default": "127.0.0.1:7420"},
  "server.public_url": {"type": "string", "format": "url", "optional": true},
  "llm.providers": {"type": "map"},
  "llm.providers.*": {"type": "section"},
  "llm.providers.*.api_key": {"type": "string", "secret": true, "optional": true},
  "llm.background": {"type": "section", "optional": true},
  "life.user_quiet_hours": {"type": "list", "len": 2, "item": {"type": "int", "min": 0.0, "max": 23.0, "unit": "hours"}, "default": [23, 8]},
  "emotion.baseline": {"type": "map", "keys": ["joy", "sadness", "…"]},
  "emotion.baseline.*": {"type": "float", "min": 0.0, "max": 1.0},
  "locale.default": {"type": "enum", "options": ["en"], "default": "en"}}}
```

Types: `bool`, `int`, `float`, `string`, `enum` (`options`), `list` (`item`, `len` when fixed), `map` (free keys, children under `<path>.*`, `keys` lists the usual ones), `section` (fixed keys), `time` (`HH:MM`), `date` (`YYYY-MM-DD`). Optional hints: `min`, `max`, `unit` (`seconds`, `minutes`, `hours`, `days`, `megabytes`, `characters`, `tokens`), `format` (`url`, `origin`, `address`, `timezone`, `locale`, `language`, `provider`, `profile`, `env_var`, `repo`, `log_filter`), `optional` (null allowed), `secret` (masked as `••••`), `restart` (read at start only). `default` is the built-in value of a plain path when it has one. The table lives in `crates/oshi-core/src/config_schema.rs`.

## Settings

`GET /v1/settings` returns the effective config: defaults, `oshi.toml`, then env on top. `PUT /v1/settings` takes the whole config, applies it live and answers:

```json
{"saved": true, "restart_required": false, "locked_ignored": ["llm.chat.model"]}
```

`restart_required` is true only while `server.bind` differs from the address the API listens on. `locked_ignored` lists the paths set from env that the body tried to change; they keep their env value and nothing from env is written to `oshi.toml`. A body that does not validate, or LLM settings that cannot be built, gets a 400 with kind `config` and nothing is saved. `PUT /v1/character/profile` takes only the fields to change and keeps the others. `occupation` is merged key by key; lists and plain values are replaced, and `null` clears an optional field such as `gender` (a field with a default, like `age`, goes back to it). A field the profile does not have, or a value of the wrong type, gets 400 and nothing is saved. Env-locked fields follow the same rules as above and come back in `locked_ignored`:

```json
{"timezone": "Europe/Rome", "occupation": {"title": "barista"}}
```

`GET /v1/settings/locked` lists the locked paths and the variable behind each:

```json
{"locked": {"llm.chat.model": "OSHI_LLM__CHAT__MODEL", "server.public_url": "OSHI_PUBLIC_URL"}}
```

Browsers may call the API from `server.public_url`, `server.chat_url`, `server.novel_url`, `server.settings_url` and the origins in `server.cors_origins`. The list is read on every request, so a saved domain works at once.

## Message log and debug mode

`GET /v1/logs/messages` answers `{"messages": [...], "more"}`. Each row is a stored message with `direction` (`in`, `out` or `engine`), `chat_kind`, `chat_title`, `chat_user_id` and `user_name` (the sender, or the person of a private chat for her lines). `before` pages back from a message id, `after` lists what came after it, newest first; an unknown direction or an id that does not parse gets 400. `limit` is 1 to 500 (100 by default), and `more` is right at 500 too. Admins and the owner only, and their key needs `chat:read`; user, viewer and module keys get 403.

`GET /v1/debug` answers `{"enabled", "locked", "days", "max_mb", "entries", "bytes", "db_bytes", "files", "files_bytes", "oldest", "newest", "dropped", "dir", "groups"}`. `PUT /v1/debug {"enabled": true}` saves `logging.debug` like `PUT /v1/settings` and answers the status; it gets 409 when `OSHI_LOGGING__DEBUG` sets it. `GET /v1/debug/entries` answers `{"entries", "counts", "more", "enabled", "dropped"}`: entries newest first with `id`, `at`, `kind`, `user_id`, `chat_id`, `summary` and the body size in `bytes`, and the count per group for the same filters. `kind` takes groups (`llm`) or whole kinds (`llm.request`), comma separated; `before` and `after` are entry ids. There is no debug event: viewers poll with `after`. `limit` is 1 to 1000. Every debug route is owner only, and the key needs `chat:read` to read entries and `settings:read` or `settings:write` for the status, the switch and clearing. Kinds, masking and caps are in `logs.md`.

## Modules and updates

`GET /v1/modules` returns `{"installed": [{"module": ModuleInfo, "connected", "failing"}], "connected", "failing"}`. `ModuleInfo.status` is `held`, `disabled`, `stopped`, `error`, `broken`, `active` (an enabled module without a process, e.g. a UI part), `failing` (running, but its service refuses it, see below) or a supervisor status (`starting`, `running`, `crashed`, `failed`, `rolled_back`). `installed.held` is `{"core", "since"}` while the module waits for a release for the running core. `store` is set for store installs:

```json
{"compatible": "0.3.0", "needs_core": {"version": "0.4.0", "engine": ">=0.2.0", "core": "0.2.0"}}
```

`POST /v1/modules/hello` takes a `ModuleHello`:

```json
{"module_id": "telegram", "version": "0.1.0", "platforms": ["telegram"], "tools": [], "features": [],
 "capabilities": ["photos", "stickers"], "stickers": ["😂", "❤️", "👋"],
 "link_url": "https://t.me/OshiEngineBot?start={code}"}
```

`capabilities`, `stickers` and `link_url` are optional. `photos` and `stickers` turn on the `send_photo` and `send_sticker` tools for chats on the module's platforms (see `modules.md`); `link_url` is used for link codes.

A running module whose service refuses it says so with `POST /v1/modules/self/health`:

```json
{"state": "failing", "reason": "token_conflict",
 "detail": "Conflict: terminated by other getUpdates request; make sure that only one bot instance is running"}
```

and `{"state": "ok"}` once it works again. `reason` is a code from `oshi_core::module::reason` (`token_conflict`, `webhook_set`, `auth_failed`); the engine has a text for each in `locales/` (`engine-module-failing-<code>`) and shows `detail` for codes it does not know. The answer is `{"failing": ModuleProblem}`, or `{"failing": null}` after ok. The state is kept in memory and dropped when the module's process starts, stops or is disabled.

A `ModuleProblem` is `{"module_id", "reason", "message", "detail", "since"}`, where `message` is the text in `locale.default`. `GET /v1/status` lists them in `failing_modules` next to the connected `modules`. `GET /v1/modules` puts the module's problem in `failing` on its entry (null otherwise), lists all of them in `failing`, and shows the status of a running module that has one as `failing`. Admins get a `module_status` event with `status: "failing"` and the message in `detail` when a problem starts or its reason changes, and `status: "recovered"` when it ends.

A module whose platform shows who is online (declare the `presence` capability in hello) reports it with `POST /v1/modules/self/presence`:

```json
{"platform": "discord", "external_id": "1234", "state": "idle", "last_active_at": "2026-11-30T15:02:00Z"}
```

`state` is `online`, `idle` or `offline`; `last_active_at` is optional. The answer is `{"user_id": …}`, or `{"user_id": null}` for an account nobody owns. A module may report only platforms it said hello with (403 otherwise), and what it reported is dropped when it disconnects. The SDK call is `ModuleClient::report_user_presence`. Platforms without a presence API need nothing: see [People online](#people-online).

`POST /v1/modules/{id}/update` answers `{"updated_to", "resumed", "held"}`; `resumed` is true when a held module got a release and was enabled again.

`GET /v1/modules/{id}/settings` returns the values with secrets masked; `PUT` takes a partial object (see `modules.md`). The form comes from `GET /v1/modules/{id}/schema`:

```json
{"module": "example",
 "schema": {"bot_token": {"type": "string", "secret": true, "required": true, "description": "…"},
            "mode": {"type": "string", "secret": false, "required": false, "default": "fast", "description": "", "enum": ["fast", "slow"]},
             "level": {"type": "integer", "secret": false, "required": false, "description": "", "min": 1.0, "max": 5.0}},
 "ui": null,
 "locked": {"bot_token": "OSHI_MODULE_EXAMPLE__BOT_TOKEN"}}
```

`ui` is the module's `[ui]` section (`{"route", "entry", "standalone"}`) or null. `locked` lists the settings set in env (`OSHI_MODULE_<ID>__<KEY>`) with their variable; a `PUT` leaves them as they are. `GET /v1/modules` carries the same manifest for every module.

`GET /v1/updates` asks GitHub every time (nothing is cached), so a "check now" button is this call:

```json
{"current": "0.1.0", "latest": {"version": "0.2.0", "tag": "v0.2.0", ...}, "auto": false,
 "blocked_by": [{"module": "telegram", "installed": "0.1.0", "needs": ">=0.1.0, <0.2.0", "status": "left_behind", "release": null}],
 "auto_waits_for": ["telegram"],
 "modules": [ ...every enabled module with status installed | store | linked | left_behind... ]}
```

`auto_waits_for` also lists `store` modules while `modules.auto_update` is off.

`POST /v1/updates/apply` takes an optional body `{"confirm_left_behind": true}`. Without it the call fails with 409 while `blocked_by` is not empty. On success it answers `{"status": "applying", "version", "held": [ids]}` and reports progress with `update_status` events (`downloading`, `restarting`, `failed`). The automatic check sends `waiting` while modules block it.

`GET /v1/updates/backups` lists the backups the updater keeps: `[{"path", "label", "version", "created_at", "size_bytes"}]`. Restoring one is done by the launcher after a failed update, or by hand with `oshi update restore <dir>` while the engine is stopped.

## Inbound message

```json
{"platform": "telegram",
 "chat": {"id": "123", "kind": "private", "title": null},
 "sender": {"id": "123", "display_name": "Ana", "username": "ana"},
 "text": "hi", "attachments": [], "external_id": "42",
 "reply_to_external_id": null, "sent_at": "2026-11-29T20:14:00Z", "addressed": true}
```

`addressed` is false for group messages that do not mention her; they are stored for context but get no reply. On a platform served by a UI part (`novel`, later `webchat`), a user key, or an admin key bound to a user, posts as its own user: the engine ignores `sender` and, for `novel`, also `chat` (every user has one novel chat), so both can be left out. A user key always lands in its own private chat, whatever `chat` says, its `sent_at` is ignored, and it gets 403 on a platform a connected module serves (it cannot write into someone's Telegram chat). Modules must send `chat.id` and `sender.id`. Text longer than 8000 characters gets 400. For `novel` the receipt is `accepted` with a `notice` such as "Mika is not here. Your words wait until you meet." when she is elsewhere or asleep; see [novel.md](novel.md). The receipt status is `accepted`, `duplicate` (same `external_id`), `ignored` (unknown sender, disabled user or feature, a `/help` or `/link` message or the answer to the link question; `notice` holds text the module may show) or `pending` (waiting for owner approval). When `answer` is true the notice answers what the sender just did and should be shown every time.

An attachment can carry a `media_id` from `POST /v1/media`: `{"kind": "image", "media_id": "0193…"}`. Kinds are `image`, `audio`, `video`, `file` and `sticker` (`name` holds the emoji). The sender must have uploaded the file and it must not belong to another message yet; otherwise the id is dropped. The message is stored at once and the receipt comes back before anything is read. When the user has `attachments` on, photos are described by `llm.vision` and audio is transcribed by `llm.transcription` in the background, then the stored text becomes e.g.

```
[photo: a grey cat asleep on a keyboard, the screen says "compiling..."]
look who's helping
```

or `[voice message, 12 s] are we still on for tonight?`. Without those models a photo stays `[photo]`. The reply waits until every attachment of that chat has been read. Group messages that do not address her are not read. The message `meta.attachments` keeps `kind`, `media_id`, `mime`, `name`, `description` and, for audio, `transcript`, so UIs can show the file.

## Contacts

Every person she knows: one contact per user, with the user's id, and the people of her life who are not users (`memory.md`, Contacts). A contact as the routes return it:

```json
{"id": "0193…", "user_id": null, "name": "Sara", "aliases": ["Sari"], "relation": "my best friend",
 "how_met": "from the dance school", "notes": "Sara hates mornings.", "notes_prev": null,
 "home_text": "", "birthday": "05-04",
 "bond": {"affection": 0.3, "trust": 0.3, "familiarity": 0.0, "irritation": 0.0, "priority_bias": 0.0, "last_interaction_at": null},
 "source": "owner", "learned_from": null, "learned_from_contact": null, "learned_from_name": null,
 "home": {"id": "sara-s-flat", "name": "Sara's flat", ...},
 "apps": [], "last_talked": null, "last_seen": {"at": "…", "how": "sushi with Sara"},
 "upcoming": [{"id": "…", "title": "dinner with Sara", "start": "…", "end": "…", "status": "planned"}],
 "recent": [], "events": [], "preference": 0.21, "memory_count": 2, "role": null, "enabled": null}
```

For a user, `name` is the user's name (a rename shows here, and renaming the contact renames the user), `role`, `enabled` and `presence` are theirs, and `apps` come from their linked accounts, their web login and the apps they wrote from; nothing about apps is stored on the contact. People who are not users have no apps: she can talk about them and plan with them, but `send_message` refuses them. `last_talked` is the user's last message and its app; `last_seen` is the later of a novel-mode meeting and the end of the last activity with them. `events` is the next week of a user's calendar, for admin keys only. `notes` is `null` for keys without `memory:read`.

`POST` and `PATCH` take `name`, `aliases` (at most 8), `relation`, `how_met`, `home_text`, `home_place` (a place id, `null` to take it away; the place becomes their home and her own home or work is refused), `birthday` (`MM-DD` or `YYYY-MM-DD`, or `null`), `bond` (numbers 0..1, `priority_bias` -1..1) and `notes`. A user's relationship numbers move by themselves as they talk; the owner can still set them. Only the owner changes the owner's contact. A user's contact cannot be deleted on its own: it goes with the user.

`GET /v1/contacts/{id}/memories` lists the memories about a user and those tied to the contact by name, with `linked: true` on the tied ones.

Module keys get 403 on every `/v1/contacts` route, even with `users:read`. Contacts hold homes, birthdays and people she heard of in private chats, and no module needs them; a module finds who a chat is with through `/v1/users`.

`look_up_person` and `GET /v1/contacts/lookup` answer with a short card. What it holds depends on who asks:

- the owner in a private chat, the person themselves, and the user who told her about someone see the whole card: who they are, how she knows them, where they live, birthday, apps, when they last wrote and met, plans together, the relationship, her notes and up to 4 memories (other users only see memories from their own chats);
- anyone else sees what she would say about a friend: the name, other names, who they are to her, how she knows them, the plans with them, and where her own people live. Never her notes, the relationship, a user's apps or home, or memories;
- people she heard about in someone's chats are unknown to everyone but that person and the owner, and to them only in private chats. Once that person is deleted and kept as a contact, only the owner knows of them;
- in a group chat everyone reads the answer, so nobody gets more than the short card there.

Names match exactly, by every word, or close in spelling (one letter off for 4 to 7 letters, two for longer). When several people match equally, the answer lists them and she asks which one. `as=<user id>` asks as that user; without it, as the owner. `chat=group` asks as in a group chat.

From the CLI: `oshi contact list [query] [--users|--people]`, `oshi contact show <name or id>`, `oshi contact add <name> --relation --how --lives --place --birthday --alias`, `oshi contact notes <name>`, `oshi contact lookup <name> [--as <user id>]`, `oshi contact remove <name>`.

## Deleting chats and users

`DELETE /v1/chats/{id}` deletes the chat with its messages and sessions, the long memories written from it (their `chat_id`), its watcher incidents, files that were only used there, and what the engine waits to do in it: queued replies and goodbyes, a promised check-back, the consolidation mark. A novel visit with that chat ends. Album photos and scene backgrounds stay.

`DELETE /v1/users/{id}?keep_contact=` does the same for every chat whose other side is that person (private chats, their novel chat), and also deletes:

- their messages in group chats, also from the context of a running session; the group and her replies stay
- the long memories about them (`user_id`) and the opinions she formed in talks with them
- their contact with her notes, the people she heard about only from them (`learned_from`), and the places that were the homes of those contacts
- their uploads, unless a file is in the album or was sent in a chat that stays
- waiting conversations she meant to start with them, and where they were in novel mode
- the user row, and with it their accounts on each platform, keys, logins, link codes, invites and calendars

With `keep_contact=true` the contact stays as someone who is not a user: her notes, the relationship numbers, their home, other names and the plans with them are kept, and the people she heard of from them stay too, with `learned_from_contact` set to that contact instead of `learned_from`. Only the owner can ask about them after that, and deleting the kept contact later deletes them with their homes. The rest goes as above. The default deletes the contact, as before contacts existed, since the owner deleting a person usually wants her to forget them.

Both answer with what was removed:

```json
{"deleted": true, "removed": {"chats": 2, "messages": 140, "memories": 12, "files": 3, "contacts": 1}}
```

Short memory is her own notes about her life and stays as it is; consolidation rewrites it over time. The owner cannot be deleted, and only the owner can delete the owner's chats. From the CLI: `oshi user remove <user> [--keep-contact]`, `oshi user chats [user]` and `oshi user remove-chat <chat>`.

## Media

`POST /v1/media` takes the file as the raw body. `Content-Type` is the type the client claims and `?name=` the file name. The answer is `{"id", "mime", "size", "name"}`. The stored type comes from the file's first bytes: JPEG, PNG, GIF, WebP, BMP, HEIC/HEIF/AVIF, Ogg, MP3/AAC, M4A/MP4, WebM, WAV, FLAC, AMR, PDF. Audio and video that cannot be recognised keep the claimed type only when it is a plain `audio/<name>` or `video/<name>` (lowercase letters, digits, `.+-`, no parameters or commas); anything else becomes `application/octet-stream`, so nothing uploaded is ever served as HTML or SVG. Files larger than `media.max_upload_mb` get 413. A file uploaded by a user key, or by an admin key that belongs to a user (the owner signed in to the web chat), is that user's and can be attached to their message. A user key can upload only while its user has `attachments` on and a chat client takes files (an extension turns on photos or voice), and at most 100 files and ten times `media.max_upload_mb` a day (429 after that).

`GET /v1/media/{id}` returns the bytes with their type, `X-Content-Type-Options: nosniff`, `Content-Security-Policy: sandbox` and a `Content-Disposition` (inline for images, audio, video and PDF). A stored type outside that list is sent as `application/octet-stream`. Scene backgrounds, avatar files and extension files get the same headers. Module keys and admins can read every file. A user key can read files it uploaded and files sent in that user's chats, including her album photos. Viewer keys get 403.

Files are kept for `media.retention_days` (30); the life tick removes older ones every hour. Album photos are pinned and never removed.

## Album

Photos of her that she can send with `send_photo`. Each entry is `{"id", "media_id", "description", "tags", "mime", "size", "created_at"}`. She picks photos by the description, so write what the photo shows ("me at the beach in Ostia, summer, sunglasses").

`POST /v1/character/album` takes a raw image with `?description=` (required), `?tags=a,b` and `?name=`, or JSON `{"media_id", "description", "tags"}` for a file already uploaded. Only images are accepted. `PATCH` changes `description` and `tags`; `DELETE` takes the photo out and unpins its file, which retention removes later.

## Link codes

`POST /v1/users/{id}/link-codes` answers

```json
{"code": "K7QM4XPA", "expires_at": "2026-11-30T10:15:00Z",
 "links": {"telegram": "https://t.me/OshiEngineBot?start=K7QM4XPA"}}
```

`links` comes from the `link_url` of each connected module. The person opens a link, or sends `/link K7QM4XPA` from the account they want to link. Codes have the same format as setup and invite codes: 8 characters without look-alikes (no 0/O, 1/I/L), where case, spaces and punctuation do not matter. They are stored as SHA-256, work once and expire after 15 minutes. A user keeps at most 3 open codes; a new one drops the oldest.

The engine handles `/link <code>` (any case, `/link@bot <code>` too) before the unknown-user policy, on every platform, and never stores the message. A valid code does not link yet: the receipt is `ignored`, with `answer: true` and a `notice` that names the user and asks for a yes ("Link this account to Ana? Your chats here will move to Ana, who can then read them."). The next message from that account, within 10 minutes, is the answer and is not stored either: `yes` (or `y`) links, anything else cancels. Other notices say already linked, "not valid or expired", or that the account belongs to someone. A code moves an account only when it is new or belongs to a guest without a login; an account of a member, admin, the owner or anyone who signs in stays put, and only an admin can move it with `POST /v1/users/{id}/identities`. A moved account takes that guest's chats and messages on this platform along, and a guest left with no accounts is deleted after its memories move over. After 5 wrong codes in an hour, an account gets "too many wrong codes" until the hour is over.

## Chat commands

The engine answers `/help` itself, on every platform a module serves. `/commands` and `/info` are the same command; any case and `/help@bot` work too. Like `/link`, it is handled before the unknown-user policy, so strangers get it as well, and neither the message nor the answer is stored. It also leaves an open link question open. The receipt is `ignored` with `answer: true`, and its `notice` holds the list in the sender's language, or in `locale.default` for an account nobody owns:

```
Commands:
/help - List the commands
/link <code> - Link this account with a code from the web chat or the settings

Anything else you write goes to Mika.
```

`GET /v1/commands` gives the same list for a platform's own command menu, in `?locale=` or the default locale:

```json
[{"command": "help", "args": "", "description": "List the commands"},
 {"command": "link", "args": "<code>", "description": "Link this account with a code from the web chat or the settings"}]
```

## People online

The engine keeps, per person and platform, whether they are `online`, `idle` or `offline` and when they were last active. In memory, saved in the settings table (`users.presence`) on each change and at shutdown. Sources:

- browser clients (web chat, novel): a page that opens `/v1/events` with `?platform=webchat` (or `novel`) makes its user online there. The page sends `{"type": "idle"}` after `users.client_idle_minutes` without input and `{"type": "active"}` when used again (at most once a minute while in use); without an `active` frame for that long the engine counts it idle anyway. `&idle=true` opens the socket already idle, for a page that reconnects while idle. When the last socket of that user on that platform closes, the state holds for 20 seconds, so a reload does not flap, then goes offline. After a restart, pages that were open get a minute to reconnect. Only keys acting as a person (user keys, or logins with `?mine=true`) count; module keys and pages without `platform` do not;
- modules with the `presence` capability report it (see Modules);
- everywhere else (Telegram has no presence API for bots): online for 5 minutes after their last message, then offline with that message as last seen.

`GET /v1/users` lists each user with `presence`, and `GET /v1/users/{id}` adds `presence` and `whereabouts`. User keys read only their own user, so they never see anyone else's presence. An entry of `presence`:

```json
{"platform": "webchat", "state": "idle", "since": "…", "last_active_at": "…", "shown": "full"}
```

`shown` is what she can see of the person there, like the real app shows a contact: `full` (online, away, last seen: the web chat and modules that report presence), `last_seen` (online and last seen, like Telegram) or `nothing` (novel mode, terminal, email). `whereabouts` is where they said they were going or where she saw them go (`docs/novel.md`), or null:

```json
{"source": "said", "place": "Park", "scene": "park", "platform": "webchat", "at": "…", "until": "…", "expires_at": "…"}
```

`GET /v1/ui` carries `client_idle_minutes`, and pongs on a client socket carry `idle_minutes`, so open pages follow a changed setting without a reload.

## Events

Each WebSocket text frame is an envelope `{"seq", "at", "audience", "event"}`. `event.type` is one of `message_outbound`, `typing`, `presence`, `emotion_changed`, `scene_changed`, `animation`, `avatar_changed`, `live2d_changed`, `tool_invoke`, `watcher_incident`, `module_status`, `update_status`, `module_settings_changed`, `user_presence`, `activity_changed`, `contact_changed`. Each key only gets the events meant for it: a module key sees events for its own platforms and module; a user key sees `message_outbound` addressed to its user, `typing` in its private chats on client platforms, `presence`, and the `scene_changed` and `animation` sent to its user; admins see everything. With `?mine=true` a key bound to a user (an owner or admin login playing in novel mode) gets only what a user key of that user gets.

`presence` is her own presence. `user_presence` goes to admins only, when a person's state on a platform changes:

```json
{"type": "user_presence", "user_id": "0193…", "platform": "webchat", "state": "online",
 "since": "…", "last_active_at": "…", "shown": "full"}
```

`activity_changed` goes to admins only, when one of her activities is planned, starts, moves to its next part, ends, changes or is cancelled. Fetch it again by id for the rest:

```json
{"type": "activity_changed", "id": "0193…", "change": "step", "title": "sushi", "status": "running"}
```

`change` is `planned`, `started`, `step`, `ended`, `changed` or `cancelled`, and for her own events also `invited`, `answered`, `outcome` and `deleted`; `status` is `planned`, `running`, `done` or `cancelled`.

`contact_changed` goes to admins only, when the owner adds, edits or deletes a contact, or a conversation adds someone or a line to their notes: `{"type": "contact_changed", "id": "0193…", "change": "added", "name": "Giulia"}`, with `change` one of `added`, `changed`, `deleted`.

An activity as the routes return it:

```json
{"id": "0193…", "title": "sushi", "kind": "meal", "start": "…19:40", "end": "…21:40", "status": "running",
 "steps": [{"title": "walking to Sushi Ko", "kind": "commute", "start": "…", "end": "…", "travel": "walk"},
           {"title": "choosing from the menu", "kind": "meal", "start": "…", "end": "…"}, …],
 "place": {"id": "sushi-ko", "name": "Sushi Ko", "scene": "sushi-bar", "home": false},
 "with": [{"user_id": "0193…", "name": "Ana"}],
 "decided_by": {"by": "her", "user_id": "0193…", "chat_id": "0193…", "platform": "webchat"},
 "created_at": "…", "updated_at": "…", "moved_from": "…", "ended_early": false,
 "summary": "sushi with Ana", "current_part": 2,
 "parts": [{"start", "end", "label", "kind", "step", "travel", "availability"}, …]}
```

`parts` are the steps with the free time between them (`step: null`). `decided_by.by` is `her` (her tool), `caught` (she agreed in words, the engine noticed), `admin` or `event` (one of her own events, `life.md`).

One of her own events has `event` on top:

```json
"event": {"activity_id": "0193…", "kind": "social", "note": "Singing at Luna with friends.",
  "origin": "roll", "roll_date": "2026-12-01", "outcome": "We sang until our voices gave out…",
  "outcome_at": "…", "before_user": "0193…", "before_at": "…", "after_user": null, "after_at": null,
  "guests": [{"contact_id": "0193…", "user_id": "0193…", "name": "Ana", "status": "yes",
    "queued_at": "…", "invited_at": "…", "platform": "webchat", "chat_id": "0193…", "answered_at": "…"}],
  "created_at": "…", "updated_at": "…"}
```

`status` is `pending` (a user not asked yet), `invited`, `yes`, `no`, `maybe`, `no_answer` (it started without an answer) or `unsent` (it started before the invite went out). `origin` is `roll` or `owner`. Keys without `users:read` get the event with an empty `guests`, on `/v1/character/life` and in the answers of the activity routes.

`GET /v1/character/events` answers `{"now", "events": [activities with "event"], "roll": {"date", "at", "chance", "draw", "plan", "capped", "done"}, "enabled", "per_week", "max_per_week"}`. Before the roll ran (`done: false`), `chance` and `plan` are what it would give now. Errors: 400 for a time that is not still to come, a kind it does not know or a part it does not have; 409 when it would overlap another planned or running activity (the message names it) or is over.

`animation` carries `start_at` on the server clock. Clients send `{"type": "ping", "t": <ms>}` and get `{"type": "pong", "t", "server"}` to estimate the clock offset, so every open instance starts the motion at the same moment. A client socket (`?platform=`) also sends `{"type": "active"}` and `{"type": "idle"}` (see [People online](#people-online)); its pongs add `idle_minutes`.

Novel events (shapes in [novel.md](novel.md#events)):

```json
{"type": "scene_changed", "chat_id": "0193…", "location": "cafe", "background": "0193…",
 "character_present": true, "scene_name": "Café", "background_url": "/v1/novel/background/…",
 "night": false, "her_location": "cafe", "activity": "meeting friends for coffee",
 "asleep": false, "reason": "she_moved"}
{"type": "scene_changed", "chat_id": "0193…", "location": "park", "character_present": false,
 "reason": "user_moved", "trip": {"from": "cafe", "from_name": "Café", "to": "park",
 "to_name": "Park", "mode": "transit", "depart_at": "…", "arrive_at": "…", "together": false}}
{"type": "animation", "chat_id": "0193…", "motion": "Tap:1", "expression": "smile",
 "start_at": "2026-11-30T15:00:00.600Z", "duration_ms": 1200}
{"type": "animation", "chat_id": "0193…", "motion": "Talk_01", "skin": "swimsuit",
 "tracks": [{"track": 1, "animation": "Talk_01_A"}, {"track": 2, "animation": "Talk_01_M"}],
 "start_at": "…", "duration_ms": 2500}
{"type": "avatar_changed", "model": "hiyori", "kind": "live2d"}
{"type": "live2d_changed", "model": "hiyori"}
```

## Novel mode

Scenes, positions, the novel state and avatars are described in [novel.md](novel.md), with request and response shapes.
