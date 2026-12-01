# Novel mode

In novel mode a user meets her in person. The world is a set of scenes (her room, a café, a park). She is in one of them, or away, depending on her day plan. Each user is in one scene too. They can talk only while they are in the same place; she answers in spoken lines, can suggest going somewhere else with `go_to`, and, with a Live2D model, moves and changes expression with `act`.

The engine holds all of this. The novel UI part (`modules/novel`, route `/novel`) draws it and posts what the user says. Code: `crates/oshi-runtime/src/novel.rs`, `scenes.rs`, `live2d.rs`, `signing.rs`; routes in `crates/oshi-api/src/routes/novel.rs` and `live2d.rs`.

## Scenes

One TOML file per scene in `<data>/character/scenes/<id>.toml`. The id is the file name: lowercase letters, digits and `-`, at most 40 characters.

```toml
name = "Café"
kind = "cafe"            # home | her_home | cafe | park | street | work | school | shop | other
description = "A small café on the corner of your street: ..."
background = "0193…"     # media id of an image, optional
background_night = "0193…"   # optional; used at night instead of background
activities = ["social:coffee", "social:drinks"]
public = true            # users can walk here on their own
order = 20               # lower first, in pickers and when two scenes match
place = "cafe-rosati"    # optional: the place it is at (travel.md)
```

`description` is prompt text: she reads it while she is there, written to her ("your room"). `kind` is for the UI (icon, fallback colours); the engine does not use it.

`activities` says when she is here on her own. An entry is an activity of her day plan (`sleep`, `morning_routine`, `commute`, `work`, `study`, `meal`, `chores`, `exercise`, `hobby`, `social`, `free`, `wind_down`), optionally followed by `:` and words of the block label: `social:coffee` matches "meeting friends for coffee", `meal:dinner` matches "dinner". An entry with words beats a plain one, so `meal:lunch at home` in her room and `meal` at the office work together. When two scenes match equally, the lower `order` wins.

The first start (and `oshi init`) puts three scenes in place when the directory has none: her room (private, holds her through sleep, routine, chores, hobbies, free time, wind-down and meals at home), a café and a park (public). None has a background, so the UI draws a gradient. A `.seeded` marker keeps deleted defaults from coming back.

Backgrounds are uploaded with `POST /v1/media` and set by id. They must be images. A scene pins its background files so retention never removes them; changing or deleting the scene unpins files no other scene uses (album photos stay pinned).

The CLI: `oshi scene list | show | add | edit | background <id> <file> [--night] | remove`.

## Where she is

Her place follows her day plan at `now`: the block she is in picks the scene (above). A block of her week that names a scene (`life.md`, Her week) puts her in that scene instead, and on its way there and back the commute is matched as usual. When no scene matches she is away from the shared world, for example at work when there is no work scene. Same seed and date, same places: it is all computed from the plan.

Her activities (`life.md`, Activities) take the place of plan blocks. One at a place with a scene puts her in that scene while she is there; on the way there and back, and at a place with no scene, she is away; one at home, or with no place, uses the scenes of its kind as plan blocks do. `her.activity` on the novel page shows the activity title and the part she is in, like "sushi · eating"; who comes along is not shown.

Three things change that for a while:

- `go_to`: she goes with the user to another scene. She stays there until that conversation has been quiet for `memory.session_idle_minutes` or the plan block ends, whichever comes first. Then her plan takes over again and the user stays where they are.
- `leave_conversation` in a novel chat: after `life.goodbye_grace_seconds` she is away for 45 minutes.
- Goodbyes: when her plan moves her while someone in her scene talked to her in the last 5 minutes, she says goodbye first (the `goodbye` prompt, with when she will be back there) and goes once the goodbye grace has passed, at most 10 minutes later.

The life tick moves her (every `life.tick_seconds`, also with `life.enabled = false`), and so do moves, scene edits and new messages. Where she is survives restarts (settings table, `novel.her`).

`GET /v1/character/presence` shows platform `novel` online while she is in a scene and awake.

## Where the user is

Each user is in one scene, kept in the settings table (`novel.place.<user id>`). A new user starts in the first public scene. `POST /v1/novel/move` walks them to:

- any public scene;
- a private scene while she is there and awake (her room while she is home).

A user left in a private scene after she went (or after the scene stopped being public) is put back in the first public scene. `go_to` moves the user with her, to any scene.

She is present for a user when both are in the same scene. The user stands in front of her when, on top of that, she is awake and their novel page is open and in use (`online` in `api.md`, People online). An idle page or a closed one means she no longer sees them: they do not count as company for others, and she does not greet them.

## Trips

A scene can say which place it is at (`place`, travel.md). Moving between scenes at different places takes as long as the trip:

- `POST /v1/novel/move` from a scene at one place to a scene at another puts the user on the way. They count as in the new scene, but she does not see them and they do not hear her until they arrive. Users travel on foot, by public transport or by taxi; the way they would usually take sets the time.
- `go_to` with her from one place to another: both set off together, with her means (`character.travel`). She is told "You and Ana set off for Park by public transport; you get there in about 18 minutes. Keep talking on the way." While they travel, "Where you are" uses the `novel_trip` template (on the way, how long is left) instead of the scene's description, and they keep talking.
- Scenes at the same place, or without a place, are a step away, and so is any trip shorter than `travel.novel_min_minutes` (2).
- Messages sent on the way wait, with the notice "You are still on your way to Park. Your words wait until you meet Mika."; she answers them on arrival, as when they meet.
- Arrival is checked by the life tick; the client also asks again when its countdown ends. `scene_changed` then has reason `arrived`.

The trip is kept with the user's place (`novel.place.<id>`, `trip`) and, for a walk together, with hers (`novel.her`, `trip`). `NovelView.trip`, `her.trip` and `scene_changed.trip` carry it (below). The picker adds `minutes` and `mode` to scenes at other places, guessed from the distance with no lookup.

The client blurs the scene ahead and shows a card with the way, the place and a countdown until arrival.

## Who she sees

Her prompt in a novel chat names the other users standing in front of her ("Bob is here too."), and says when the user she talks with went idle ("Ana has gone quiet and seems lost in thought.").

When a user who stands in front of her writes from a phone app (web chat, Telegram, any private chat outside novel mode), she saw them type it:

- the message is marked (`meta.in_front`) and tagged "typed right in front of you" in her prompt;
- she does not pick up her phone for it: no availability check, no reply delay beyond the moment it takes to read;
- "Where you are" says she is at the scene with the user right in front of her, and "Now" adds the `texting_in_person` template, so she can react to it ("why are you texting me, I'm right here");
- the app's online line and the `note_whereabouts` tool are left out of that chat.

She notices a user who comes to stand in front of her: they walk into her scene with the page open, or open the page while in her scene after it was closed. If the last line of their novel chat is theirs, she answers it (as when they meet). Otherwise she may greet them: a `walked_in` initiative in the novel chat (template `novel_greet`), within the limits of writing first (`life.initiative`, the `initiative` feature, `max_initiatives_per_day`, `min_initiative_gap_minutes`, the user's quiet hours), while she is awake and not talking with someone else in novel mode in the last 5 minutes. A recent message does not count against it, and her phone does not matter. The greeting is said in person or not at all; if they speak first, the reply greets them.

## Where they went

Where a user said they were going, or where she saw them go, is a short note per user in the settings table (`users.whereabouts.<user id>`), shown in "Right now" of every private chat with them:

- `note_whereabouts {place, until?}` is an engine tool in private chats for users with the `memory` feature (not on a phone app while they stand in front of her). A place that names a scene ("the park" for Park) becomes that scene; one that names a place she knows (travel.md) is kept with its id, and with the scene at that place when there is one. "Home" and "work" are left as said, since they would mean hers. `until` is a time of day; without it the note holds 3 hours. "Ana said at 15:20 they were going to Park and would be there until 18:00."
- When she did not call it, the appraisal after the reply (`emotion.appraisal`) also asks for `going`; the engine keeps it only when a word of the place is in what the person wrote and she did not note anything during that turn.
- `POST /v1/novel/move` while the user stands in front of her: from a park or a street she sees where they go ("You saw Ana walk off to Café 5 minutes ago."); from indoors only that they left. Something they said in the last hour stays over an exit she only half saw.
- The note ends when `until` or the 3 hours pass, when a newer note replaces it, when they come to stand in front of her again, and when they speak in novel mode from another place than the one noted.

It is not long memory. What they wrote is memorable like any message and reaches memory the normal way.

## Talking

Every user has one novel chat (platform `novel`, private, external id = user id). The client posts `{"platform": "novel", "text": "..."}` to `POST /v1/messages` with its user key; the engine ignores `chat` and `sender` for this platform.

- She is present and awake: the reply job starts 0.8 to 3 seconds later. No phone availability, no "stolen moments".
- She is elsewhere, or asleep: the message is stored, no reply is scheduled, and the receipt carries a `notice` in the user's language ("Mika is not here. Your words wait until you meet." / "... until Mika wakes up."). When they later end up in the same place, she wakes up, or the user walks in, and the last thing in the chat is from the user, she answers.

She writes one line per reply (no bubble splitting). `message_outbound.typing_ms` in novel chats is how long the line takes to say, at 12 to 16 characters a second, so the UI can pace a typewriter effect.

What changes in her prompt for novel chats:

- "Right now" leaves out how often she can look at her phone, and says when she will have to go ("You will have to go around 18:30 (work starts)").
- A "Where you are" section (template `novel`): the scene name and description, that she is face to face with the user, spoken lines with small actions in `*asterisks*`, no emoji or texting habits.
- On the first reply of a meeting (template `novel_meet`): that they meet after some time apart, and that the last lines were said before she was there.
- `send_message` (writing on another app) is not offered, and other chats cannot send into novel chats.
- She starts conversations here (initiative) only with a user who stands in front of her (above); then novel is the channel she prefers.

Memory works as everywhere else: what the user says and her lines are memorable; engine notices and events are not.

## Tools

`go_to {scene}` is offered in novel chats while she is with the user and awake, when there is another scene. The enum lists every other scene, with names and short descriptions. It moves both, sends `scene_changed` (reason `together`), and tells her "You and Ana are now at Park. Carry on talking there." This is how the conversation changes the scene.

`act {motion?, expression?}` is offered in novel chats while she is with the user, the user has the `live2d` feature on, and an active model exists. `motion` is a motion group of the model (the idle group is left out) or `group:index` for a motion that has a note; `expression` is an expression name. She gets "Done. It shows while you say your line." The engine sends one `animation` right after her line goes out, with the motion resolved to `group:index` (a bare group picks one motion from the call id) and `duration_ms` from the motion's `Meta.Duration`. Several `act` calls in one reply merge; the last one for each part wins.

Text-tool profiles (`native_tools = false`) get both tools in the prompt as text, like every other tool.

When her strongest emotion changes and `live2d.emotion_expressions` maps it to an expression of the active model, every user who is with her in a running novel conversation gets an `animation` with only `expression`.

Both tools belong to feature `novel` / `live2d` and are engine tools; they do not appear for modules.

## Live2D

There is no separate Live2D module. The engine keeps the models, Cubism Core, the `act` tool and the animation events. The novel part renders the model, and the `live2d` feature switches it per user. The renderer needs the scene, her presence and the clock sync the novel page already has, and the engine needs the model's motion names to build the tool, so a third process would only pass data between the two.

### Models

The owner uploads a model as one zip: `POST /v1/live2d/models?name=Mika` (admin, raw body, `Content-Type: application/zip`), or `oshi live2d add model.zip`. Cubism 3 and later only: the archive needs one `*.model3.json` at its top level (a single folder is fine) with the `.moc3`, textures, and the physics, pose, expression and motion files it names. A Cubism 2 model (`.model.json`, `.moc`) gets a clear 400.

The upload is unpacked to `<data>/live2d/models/<id>/files/`, rooted at the folder of the `model3.json`, with `info.json` next to it. Rules:

- entries with `..`, absolute paths, drive letters or links reject the whole upload; nothing is left behind;
- only `json`, `moc3`, `png`, `jpg`, `jpeg`, `webp`, `wav`, `mp3`, `ogg`, `m4a` are kept; other files are skipped and listed in `skipped`; `__MACOSX`, `.DS_Store` and `._*` are dropped silently;
- the body and the unpacked size are limited by `live2d.max_model_mb` (100); at most 4000 entries; encrypted archives are refused;
- every file the `model3.json` names must be present.

The engine reads motion groups (with counts and durations) and expression names from it. `PATCH /v1/live2d/models/{id}` sets `name` and `notes`: a short text per expression, group or `group:index` ("a small bow") that she sees in the `act` description.

`live2d.model` selects the active model (`oshi live2d use <id>`, or the settings UI). Deleting the active model clears it. Other settings: `live2d.scale`, `live2d.idle_motion_group` (default `Idle`, played by the client when nothing else plays), `live2d.emotion_expressions` (emotion → expression name). All apply live; clients hear `live2d_changed`.

### Files for the browser

The renderer loads `model3.json` and resolves the paths inside it, so it cannot send an API key. `GET /v1/live2d/active` (any key with `character:read`) returns a signed base URL; everything under it is served without a key:

```
/v1/live2d/files/<model id>.<expires unix>.<mac>/<path inside the model>
```

The MAC is the first 16 bytes of HMAC-SHA256 over `live2d:<id>:<expires>` with a key made once and kept in the settings table. Expiry is rounded up to six-hour steps, so a URL stays the same for a while (browsers cache the files) and lives 12 to 18 hours. Only plain paths inside `files/` are served, with their content type, `nosniff` and `Cache-Control: private, max-age=43200`. Scene backgrounds use the same scheme (`/v1/novel/background/<media id>.<expires>.<mac>`).

### Cubism Core

`live2dcubismcore.min.js` is proprietary Live2D software. It is not in the repository, the release or the Docker image. The owner gets it once:

- `POST /v1/live2d/core/fetch {"accept_license": true}` (admin) downloads it from `live2d.core_url`, by default `https://cubism.live2d.com/sdk-web/cubismcore/live2dcubismcore.min.js`. Without `accept_license: true` the call is refused with the license link (`https://www.live2d.com/eula/live2d-proprietary-software-license-agreement_en.html`). CLI: `oshi live2d core --fetch --accept-license`.
- Or, offline: `PUT /v1/live2d/core` with the file as the raw body (`oshi live2d core --file live2dcubismcore.min.js`).

The engine checks it looks like Cubism Core (text, names `Live2DCubismCore`, at most 8 MB), stores it in `<data>/live2d/core/` and serves it at `GET /v1/live2d/core.js` without a key (`text/javascript`, cached a day). `GET /v1/live2d/core` reports `installed`, `size`, `sha256`, `installed_at`, `source_url`. The license allows redistributing this file with a product; the owner accepts it on their own install, and the novel UI should show the license link next to the fetch button.

Cubism Core compiles WebAssembly, so pages of the novel part get `script-src 'self' 'wasm-unsafe-eval'`. Other parts keep `script-src 'self'`.

## Events

The novel client opens `GET /v1/events?token=<user key>` (WebSocket). A user key gets its own `message_outbound` and `typing`, `presence`, and the `scene_changed` and `animation` events sent to its user, nothing about other users. An owner or admin login that plays adds `&mine=true` to get only its own user's events.

`scene_changed` goes to a user whenever what they see changes: they moved, she moved, the scene was edited, night started, she fell asleep or her block changed. The first `GET /v1/novel/state` of a user sends one too (reason `sync`).

```json
{"type": "scene_changed",
 "chat_id": "0193…", "location": "cafe", "scene_name": "Café",
 "background": "0193…", "background_url": "/v1/novel/background/…", "night": false,
 "character_present": true, "her_location": "cafe",
 "activity": "meeting friends for coffee", "asleep": false,
 "reason": "user_moved"}
```

`reason` is `user_moved`, `she_moved`, `together` (`go_to`), `arrived` (a trip ended), `scene_edited`, `time` (night, sleep, next block) or `sync`. While the user is on the way it also has `trip`: `{"from", "from_name", "to", "to_name", "mode", "depart_at", "arrive_at", "together"}`, with `mode` one of `walk`, `bike`, `motorbike`, `car`, `transit`, `taxi`. `background` and `background_url` are the image in use, the night one at night. `her_location` is null while she is away. Older clients that read only `chat_id`, `location`, `background` and `character_present` keep working.

```json
{"type": "animation", "chat_id": "0193…", "motion": "Tap:1", "expression": "smile",
 "start_at": "2026-11-30T15:00:00.600Z", "duration_ms": 1200}
```

`motion` and `expression` can each be null. `start_at` is 600 ms after the engine sent it, on the engine clock.

```json
{"type": "live2d_changed", "model": "hiyori"}
```

Sent to every client when `live2d.*` is saved, the active model is renamed, gets notes or is deleted, or Cubism Core is installed or removed. `model` is the active model id, left out when there is none. Fetch `GET /v1/live2d/active` again and reload the model if it changed.

### Starting animations together

Every open tab of a user should start a motion at the same moment. The client keeps an estimate of the server clock:

1. Every 10 to 30 seconds (and three times right after connecting), send `{"type": "ping", "t": Date.now()}` on the socket.
2. On `{"type": "pong", "t", "server"}`: `rtt = Date.now() - t`, `offset = server + rtt / 2 - Date.now()`. Keep the last 5 samples and use the offset of the one with the smallest `rtt`.
3. Server time is `Date.now() + offset`. For an animation, wait `Date.parse(start_at) - (Date.now() + offset)` ms; if that is below zero (a late event), start at once and skip that far into the motion when the renderer allows it, or skip a motion that is already over by `duration_ms`.
4. After a motion ends, go back to a random motion of `idle_motion_group`.

The engine clock is the one pong reports (a manual clock in tests), so use `server`, never the HTTP `Date` header.

## API

All routes are JSON; errors as in [api.md](api.md).

### Scenes

```
GET    /v1/scenes              character:read   [SceneOut] by order
GET    /v1/scenes/{id}         character:read   SceneOut
POST   /v1/scenes              character:write  SceneInput → SceneOut     409 when the id exists
PUT    /v1/scenes/{id}         character:write  SceneInput → SceneOut     the id cannot change
DELETE /v1/scenes/{id}         character:write  {"deleted": true}
```

`SceneInput` is the TOML above as JSON, plus `id` (create only; made from the name when missing, `-2`, `-3`... when taken). `order` defaults to after the last scene on create and to the old value on update. `SceneOut` adds signed `background_url` and `background_night_url` (null without an image). A full `PUT` replaces the scene, so send every field (the UI can send back what it got; the URL fields are ignored).

### State and moving

```
GET  /v1/novel/state           chat:read   NovelView   (user key; admins add ?user=<id>)
POST /v1/novel/move            chat:send   {"scene": "park"} → NovelView   (admins may add "user")
```

```json
{"server_now": "2026-11-30T15:00:00Z",
 "user_id": "0193…", "chat_id": "0193…",
 "scene": SceneOut,
 "night": false,
 "background_url": "/v1/novel/background/…",
 "her": {"present": true, "scene_id": "her-room", "scene_name": "Her room",
         "reason": "plan", "activity": "free time", "activity_kind": "free",
         "asleep": false, "until": "2026-11-30T17:30:00Z",
         "mood": {"dominant": "joy", "level": 0.42, "energy": 0.7, "valence": 0.39}},
 "scenes": [SceneOut + {"here": true, "her_here": false, "minutes": 18, "mode": "transit"}],
 "trip": null}
```

- `scene` is where the user is (null only when there is no public scene and she is not with them).
- `her.reason`: `plan`, `together`, `leaving` (saying goodbye before her plan moves her), `left` (she left a conversation), `away` (no scene for her block).
- `her.until`: when that can change next (end of the plan block or of the walk together).
- `scenes` is the picker: public scenes, plus her scene while she is there and awake (or the user is already in it). `minutes` and `mode` are there for scenes at another place than the user's.
- `trip` is the user's trip while it lasts (Trips); `her.trip` is her walk with someone.

Errors: 403 when the user has `novel` off or the scene is private and she is not there awake; 404 for an unknown scene; 400 for an admin key without a user and without `?user=`.

### Messages

```
POST /v1/messages   chat:send   {"platform": "novel", "text": "hi"} → Receipt
GET  /v1/chats/{chat_id}/messages?before=&limit=   chat:read   history for the novel chat
```

Receipt: `{"status": "accepted", "chat_id", "message_id", "user_id", "notice"}`. `notice` is set when she cannot hear it; show it in the scene. `ignored` with a notice means `chat` or `novel` is off for the user.

### Live2D

```
GET    /v1/live2d/models               character:read   [Live2dModel + {"active"}]
GET    /v1/live2d/models/{id}          character:read   Live2dModel
POST   /v1/live2d/models?name=         admin   raw zip → 201 Live2dModel   (413 over the size limit)
PATCH  /v1/live2d/models/{id}          admin   {"name"?, "notes"?} → Live2dModel
DELETE /v1/live2d/models/{id}          admin   {"deleted": true}
GET    /v1/live2d/active               character:read   ActiveModel
GET    /v1/live2d/files/{token}/{*path}   public, signed
GET    /v1/live2d/core                 character:read   CoreStatus
POST   /v1/live2d/core/fetch           admin   {"accept_license": true} → CoreStatus
PUT    /v1/live2d/core                 admin   raw file → CoreStatus
DELETE /v1/live2d/core                 admin   {"deleted": bool}
GET    /v1/live2d/core.js              public
```

```json
Live2dModel:
{"id": "hiyori", "name": "Hiyori", "model_file": "Hiyori.model3.json",
 "motions": [{"group": "Idle", "count": 1, "durations_ms": [4000]},
             {"group": "Tap", "count": 2, "durations_ms": [2500, 1200]}],
 "expressions": ["smile", "angry"], "notes": {"Tap": "a small bow"},
 "size": 1834201, "files": 9, "skipped": ["Hiyori/readme.txt"],
 "created_at": "2026-11-30T10:00:00Z"}

ActiveModel:
{"model": Live2dModel | null,
 "url": "/v1/live2d/files/hiyori.1796061600.9efb…/Hiyori.model3.json",
 "base_url": "/v1/live2d/files/hiyori.1796061600.9efb…/",
 "expires_at": "2026-11-30T18:00:00Z",
 "scale": 1.0, "idle_motion_group": "Idle", "emotion_expressions": {"joy": "smile"},
 "enabled": true,
 "core": {"installed": true, "url": "/v1/live2d/core.js"}}

CoreStatus:
{"installed": true, "size": 207155, "sha256": "25ae…", "installed_at": "…",
 "source_url": "https://cubism.live2d.com/…", "url": "/v1/live2d/core.js",
 "fetch_url": "https://cubism.live2d.com/…", "license_url": "https://www.live2d.com/eula/…"}
```

Without an active model `/v1/live2d/active` answers `{"model": null, "enabled", "core"}`. `enabled` is the `live2d` feature of the key's user (true for admin keys without a user).

## What the novel client does

1. Sign in (`POST /v1/auth/login`) and keep the session key. Members get user keys; an owner login is bound to the owner user.
2. `GET /v1/novel/state`, draw `scene` with `background_url` (a gradient by `scene.kind` without one), the picker from `scenes`, and her when `her.present`. When she is not there, show where she is or that she is away, with `her.activity`.
3. Open `/v1/events?token=…` (`&mine=true` for owner and admin logins), start the clock sync, and handle `scene_changed` (redraw; animate the change by `reason`), `message_outbound` for `chat_id` (show her line, paced by `typing_ms`), `typing`, `animation` and `live2d_changed`. After a reconnect, or a `lagged` frame, fetch the state again.
4. Send what the user says with `POST /v1/messages` `{"platform": "novel", "text"}`; show `notice` when it is set.
5. Move with `POST /v1/novel/move`; the answer is the new state.
6. When `her.present` and `GET /v1/live2d/active` has a model with `enabled` and `core.installed`: load `/v1/live2d/core.js` with a script tag, then the model from `url`; play `idle_motion_group`; play `animation` events at `start_at`. Call `/v1/live2d/active` again on `live2d_changed`, before `expires_at`, and after a failed file load.
7. Load history with `GET /v1/chats/{chat_id}/messages`.

## The novel UI part

`modules/novel/web/` is the client above, built into `modules/novel/ui/` and served at `/novel/` (or at the root of `server.novel_url`). It is plain TypeScript and Vite, like the settings part, and imports the helpers all parts use from `web-shared/` (`frontend.md`, Shared code). Strings are `novel-*` keys in `locales/en/ui.ftl`.

| File | Does |
|---|---|
| `main.ts` | boot, sign-in or the scene, one `Session` per visit: state, events, moves, sending |
| `login.ts` | the sign-in card over a blurred scene; first-start and blocked cards |
| `stage.ts` | background crossfade, her model, placeholder or away marker |
| `dock.ts` | the dialogue box: name plate, typed line, notice, input |
| `text.ts` | `*action*` parsing and the typewriter |
| `panels.ts` | the side panel or bottom sheet with places and the backlog |
| `menu.ts` | corner menu (other parts, theme, sign out) and the owner's Live2D hint |
| `mood.ts` | her mood face on the placeholder |
| `live2d.ts` | asks `/v1/live2d/active`, loads Core and the renderer when she is on screen, plays `animation` events |
| `live2d-render.ts` | PixiJS 8 and `untitled-pixi-live2d-engine` (its own chunk, loaded on demand) |

What the user sees:

- Not signed in: a username and password card over a blurred scene. The key goes to `oshi.key`, shared with the settings part on the same domain. Before the owner login exists the card links to the settings part, where setup happens.
- The scene fills the screen: `background_url`, or a gradient by `kind` (a darker one at night). A day picture at night gets a dark veil. A change of scene crossfades in 250 ms.
- She is there: her Live2D model, or a silhouette with her name and a mood face while there is no model. She is away: a pill with where she is and what she is doing; when her scene is in the picker it is a button that walks there. Asleep, she is dimmed and a sleep badge shows. Model, placeholder and pill crossfade in place.
- Her lines are typed out over `typing_ms`, with `*actions*` in italic and dimmed. A tap on the line shows the rest; lines that arrive while one is typing wait behind it (an arrow shows there is more). While she types, a "Mika …" chip sits next to the name plate. A `notice` from the receipt (she is not here, she is asleep) shows above the input.
- Places: thumbnails of every scene in the picker with "you are here" and "she is here" marks and a lock on private ones; tapping one moves there. The backlog pages back through `GET /v1/chats/{chat_id}/messages` with an "Earlier" button. On 16:9 both open as a side panel and the stage and dialogue box make room; on 1:2 they are bottom sheets (closed after a move). The place pill at the top left also opens the places.
- Corner menu: who is signed in, links to the other parts from `GET /v1/ui`, the three themes, sign out. A dot on it shows whether the event stream is connected.
- Owners and admins see a small sparkle button while Cubism Core or a model is missing. For Core it opens the license link and an "Accept and download" button (`POST /v1/live2d/core/fetch`); for a model, a link to `#settings/live2d` in the settings part.

Live2D details:

- The renderer loads only when she is in the scene, the feature is on, Core is installed and a model is active. Core comes first (a script tag for `/v1/live2d/core.js`, since the library checks for it on import), then the renderer chunk (about 710 KB, 195 KB gzipped) with a dynamic import. The page itself is about 40 KB of script, so the scene shows before any of it.
- `pixi.js/unsafe-eval` is imported so Pixi does not need `new Function`; the page CSP allows WebAssembly only. WebGL is required. Without it the placeholder stays.
- The renderer chunk contains the Cubism Web Framework through `untitled-pixi-live2d-engine` (MIT). The Framework itself is under the Live2D Open Software License, which allows shipping it in an app; Cubism Core is never in the bundle.
- She is asked to show gestures with `act`. When a model writes motion or expression names as an action instead (`*exp_01, TapBody*`), the engine plays them and takes them out of the line; other actions (`*laughs*`) stay.
- All motions and expressions are loaded with the model, because the signed file URLs run out after some hours. `/v1/live2d/active` is asked again 30 minutes before `expires_at`, on `live2d_changed`, and once after a failed load.
- The model is scaled to the stage height times `live2d.scale` (larger in portrait) and follows the free centre when a side panel opens. Her eyes follow the pointer.
- `animation` events start at `start_at` on the server clock (pings as in "Starting animations together"); a motion already over by `duration_ms` is skipped. `group` without an index plays a random motion of the group. The library returns to `idle_motion_group` by itself.
- `emotion_expressions` maps her dominant mood to an expression, applied when the state is fetched again after each of her lines.
- While a spoken part of her line is typed, the mouth parameters from the model's `LipSync` group (or `ParamMouthOpenY`) open and close; `*actions*` keep the mouth still.

Events: the socket adds `&mine=true` for owner and admin logins, pings three times after connecting and then every 10 to 30 seconds, reconnects with backoff up to 30 s, and fetches the state, the active model and the newest history page again after a reconnect or a `lagged` frame.
