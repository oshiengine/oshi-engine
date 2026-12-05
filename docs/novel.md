# Novel mode

In novel mode a user meets her in person. The world is a set of scenes (her room, a café, a park). She is in one of them, or away, depending on her day plan. Each user is in one scene too. They can talk only while they are in the same place; she answers in spoken lines, can suggest going somewhere else with `go_to`, and, with an avatar (a Live2D or Spine model), moves and changes expression with `act`.

The engine holds all of this. The novel UI part (`modules/novel`, route `/novel`) draws it and posts what the user says. Code: `crates/oshi-runtime/src/novel.rs`, `scenes.rs`, `avatar/`, `signing.rs`; routes in `crates/oshi-api/src/routes/novel.rs` and `avatars.rs`.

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

`act {motion?, expression?}` is offered in novel chats while she is with the user, the user has the `avatar` feature on, and an active avatar exists. `motion` is a motion group of the model (the idle group is left out) or `group:index` for a motion that has a note; `expression` is an expression name. She gets "Done. It shows while you say your line." The engine sends one `animation` right after her line goes out, with the motion resolved to `group:index` (a bare group picks one motion from the call id) and `duration_ms` from the motion's `Meta.Duration`. Several `act` calls in one reply merge; the last one for each part wins.

On a Spine avatar `act` is `{motion?, skin?}`. `motion` is an animation of the skeletons that are shown, the idle left out. Blue Archive pairs (`Talk_01_A` with `Talk_01_M`) are offered once under the name they share (`Talk_01`) and play the `_A` half on track 1 and the `_M` half on track 2; any other animation plays on track 1. The idle stays on track 0 underneath, so she returns to it by herself. `skin` lists the skins as outfits when the rig has more than one; she keeps the outfit she changed into (it is stored per avatar) until she changes again or the owner picks another default. The `animation` event then has `tracks` and `skin`, and `duration_ms` is the longer half of a pair. Names she types as an action (`*Dance_01*`) work the same way. Until the names of a binary skeleton are known (`PUT /v1/avatars/{id}/rig`), `act` offers nothing for it.

Text-tool profiles (`native_tools = false`) get both tools in the prompt as text, like every other tool.

When her strongest emotion changes and `avatar.emotion_expressions` maps it to an expression of the active avatar, every user who is with her in a running novel conversation gets an `animation` with only `expression`.

Both tools belong to feature `novel` / `avatar` and are engine tools; they do not appear for modules.

## Touch

Users can tap or pat her avatar on the novel page. The touch areas are the Live2D `HitAreas` of the model and the bounding box attachments of the Spine skeletons that are shown. The cursor turns into a hand over one. A pat is a stroke back and forth over an area (two changes of direction); a tap is a press that barely moves. A ring shows where it landed, two for a pat.

The rig reacts at once in the page: the motion group or animation whose name has a touch verb (`pat`, `stroke`, `touch`, `tap`, `poke`) and, best, the body part of the area (`Touch_Head` and `Pat_Head`, `HitAreaHead` and `TapHead`). Then the page calls `POST /v1/novel/touch {"area", "gesture": "tap" | "pat"}` (`chat:send`, a user key, or `"user"` for admin keys). The engine checks the area belongs to the active avatar and the user has `novel` and `avatar` on. When the user is with her and she is awake, and their last touch that reached her is older than `avatar.touch_cooldown_seconds` (20), it:

- stores "Ana patted your head." in the novel chat as an engine note (`Origin::Engine`, `meta.touch` with the area and gesture). Engine notes never reach memory, never leave the server (`GET /v1/chats/{id}/messages` leaves them out), and are not in her context as something the user said;
- puts the touch into the "Now" section of her next turn ("Just now: Ana patted your head. React to it as you would if it happened to you in person…", `assets/prompts/engine/avatar_touch.md`);
- queues a reply as for a message.

The answer is `{"told": true, "note"}`, or `{"told": false, "wait_secs"?}` when the touch only played on the page (not together, asleep, or within the cooldown). The body part comes from the area name: `Touch_Head` and `head_box` say "your head"; a name that says nothing (`Touch_Point`, `Body`) gives "Ana tapped you.".

## Talking and following

While her line is typed, her mouth moves:

- Live2D: the lip sync parameters of the model (`ParamMouthOpenY` when it lists none) follow a loose syllable rhythm.
- Spine: the talk animation loops on track 2. It is found by name at import (`talk`, a `Talk_01` pair, then any name with talk) and can be changed in the preview (`PATCH /v1/avatars/{id}` with `"talk"`). A pair plays its `_M` half. A rig with no talk animation gets its mouth slot (a slot named like mouth) flipped between its closed and another attachment to the same rhythm.

Her head and eyes follow the pointer:

- Live2D: the model's focus parameters, through the library.
- Spine: the bones or IK constraints in `follow` (`PATCH /v1/avatars/{id}`). Empty means found by name: IK constraints named like look, aim, eye or head move their target bone; otherwise bones named `head` or `neck` lean a little and bones named like eye shift. The movement is small and eased, and returns when the pointer leaves.

Parts the owner lists in `drag` follow a drag on her instead, for rigs made for it (Azur Lane skins with full parameter control): Live2D parameter ids (the first moves with sideways drags, the next with up and down drags, and so on, across their range) or Spine bones (moved towards the drag). They ease back when it ends. A drag that starts on a touch area and barely moves is still a tap.

## Avatars

Her model in novel mode is an avatar: a Live2D model, or Spine skeletons taken from a game. There is no separate module for it. The engine keeps the avatars, the runtimes that draw them, the `act` tool and the animation events. The novel part renders, and the `avatar` feature switches it per user. Before 0.16 this was "Live2D", and the old names stay for compatibility: the `live2d` feature, `[live2d]` and `OSHI_LIVE2D__*` settings (`configuration.md`), the `/v1/live2d/*` routes and the `live2d_changed` event (below).

### Uploading

The owner uploads an avatar as one zip, as the extractor wrote it: `POST /v1/avatars?name=Mika` (admin, raw body, `Content-Type: application/zip`), or `oshi avatar add avatar.zip`. A Live2D upload needs a `*.model3.json` (a single folder is fine) with the `.moc3`, textures, and the physics, pose, expression and motion files it names. A Cubism 2 model works the same way with its `*.model.json`, `.moc`, textures and the `.mtn` motions, expressions, physics and pose it names; it becomes an avatar of kind `cubism2`. Its motion lengths come from the `.mtn` files (frames over `$fps`), its idle group is `idle`, and `act`, touch and following treat it like a Live2D model. A `.model3.json` or `.model.json` that is not a valid model file stops the upload with its name.

Files are recognised by their content, not their names: Unity extractors write `x.skel.bytes`, `x.atlas.txt`, `x.moc3.bytes`, `x.asset` and `x.prefab`. Those suffixes are stripped. Exports from AssetStudioMod import as they are: motions in a group with no name, or present only as `motion3.json` files the `model3.json` does not list, become groups named after their files, and expression files nobody listed become expressions. A lone `.moc3` with no `model3.json` gets one written from the textures next to it.

The upload is unpacked to `<data>/avatars/<id>/files/`, rooted at the folder of the model, with `info.json` next to it. Rules:

- entries with `..`, absolute paths, drive letters or links reject the whole upload; nothing is left behind;
- only images, sounds, models, skeletons, atlases, motions and JSON are kept; other files are skipped and listed in `skipped`; `__MACOSX`, `.DS_Store` and `._*` are dropped silently;
- the body and the unpacked size are limited by `avatar.max_model_mb` (100); at most 4000 entries; encrypted archives are refused;
- every file the `model3.json` names must be present.

A Spine upload needs one or more skeletons (`.skel` binary or `.json`), the `.atlas` of each and the texture pages the atlas names:

- The version comes from the skeleton: in a binary 3.x file a length-prefixed hash string and then the version string, in 4.x an 8 byte hash and then the version string, in JSON `skeleton.spine`. Spine 3.6, 3.7, 3.8, 4.0, 4.1 and 4.2 are supported; other versions are refused with that list. The official 3.6 and 3.7 runtimes for the web read JSON skeletons only, so binary 3.6 and 3.7 skeletons are refused with a message that says so.
- Each skeleton is paired with the atlas of the same name, else the one whose name it starts with, else the only one. Every page the atlas names must be in the upload.
- Premultiplied alpha comes from the atlas (`pma: true`, written by Spine 4). Spine 3 atlases do not say; the engine guesses from the first PNG page (straight alpha shows bright half-transparent pixels) and the owner can flip it in the preview.
- Several skeletons make one avatar, drawn in order: names ending in `_bg`, `_back`, `_b` first, then `_m`, plain names, `_t`, then `_fg` and `_front`. A Blue Archive lobby with its `_bg` and Azur Lane's `_B`, `_M` and `_T` parts come out in the right order; the owner can change the order, move and scale each skeleton, or hide one.
- The files are kept from the folder all skeletons, atlases and pages share; what lies outside it is skipped.

Animations, skins, slots, bones, bounding boxes and IK constraints are read from JSON skeletons at once. Binary skeletons are read by the browser runtime when the preview first plays them; it posts the names with `PUT /v1/avatars/{id}/rig`, and `act` offers them from then on. The idle animation is found by name (`idle`, `Idle_01`, `normal`, `stand`) and can be changed.

The engine does not decrypt game files and has no extractor. Rigs from games that pack or encrypt their assets have to be extracted with community tools first.

The engine reads motion groups (with counts and durations), expression names and hit areas from a Live2D model. `PATCH /v1/avatars/{id}` sets `name`, `notes` (a short text per expression, group, `group:index`, Spine animation or skin, "a small bow", that she sees in the `act` description), `idle` (the idle motion group or animation, when it is not the default; an empty string clears it) and, for Spine, `skeletons`: per skeleton id `order`, `x` and `y` (in stage heights, -2 to 2), `scale` (0.05 to 10), `hidden` and `pma`.

`avatar.model` selects the active avatar (`oshi avatar use <id>`, or "Make it hers" in the Avatars view of the settings UI, `frontend.md`). The Avatars view is where an import is tried right away: the avatar plays on a stage, every motion, animation, expression and outfit has a button and a field for its note, and the touch areas, following, skeletons and alpha can be tried and changed there. Deleting the active avatar clears it. Other settings: `avatar.scale`, `avatar.idle_motion_group` (default `Idle`, played by the client when nothing else plays; a model with no `Idle` group but one starting with `idle` uses that), `avatar.emotion_expressions` (emotion → expression name). All apply live; clients hear `avatar_changed`.

Data from before 0.16 under `<data>/live2d/` is copied to `<data>/avatars/` and `<data>/runtimes/cubism-core/` on the first start. The old folder stays until a later start with no update pending, so a rollback to 0.15 still finds it (`updates.md`, Rolling back below 0.16). An old model whose id is taken is kept as `<id>-legacy`.

### Files for the browser

The runtimes load the model file and resolve the paths inside it, so they cannot send an API key. `GET /v1/avatars/active` (any key with `character:read`) returns a signed base URL; everything under it is served without a key:

```
/v1/avatars/files/<avatar id>.<expires unix>.<mac>/<path inside the avatar>
```

The MAC is the first 16 bytes of HMAC-SHA256 over `live2d:<id>:<expires>` with a key made once and kept in the settings table (the tag kept its old name so links made before 0.16 still work). Expiry is rounded up to six-hour steps, so a URL stays the same for a while (browsers cache the files) and lives 12 to 18 hours. Only plain paths inside `files/` are served, with their content type, `nosniff` and `Cache-Control: private, max-age=43200`. Scene backgrounds use the same scheme (`/v1/novel/background/<media id>.<expires>.<mac>`).

### Runtimes

Nothing that draws an avatar and is not free to ship is in the repository, the release or the Docker image. The owner gets each runtime once, and the engine serves it same-origin.

Cubism Core (`live2dcubismcore.min.js`) is proprietary Live2D software:

- `POST /v1/avatars/runtimes/cubism-core/fetch {"accept_license": true}` (owner) downloads it from `avatar.core_url`, by default `https://cubism.live2d.com/sdk-web/cubismcore/live2dcubismcore.min.js`. Without `accept_license: true` the call is refused with the license link (`https://www.live2d.com/eula/live2d-proprietary-software-license-agreement_en.html`). CLI: `oshi avatar core --fetch --accept-license`.
- Or, offline: `PUT /v1/avatars/runtimes/cubism-core` with the file as the raw body (`oshi avatar core --file live2dcubismcore.min.js`).

The engine checks it looks like Cubism Core (text, names `Live2DCubismCore`, at most 8 MB), stores it in `<data>/runtimes/cubism-core/` and serves it at `GET /v1/avatars/runtimes/cubism-core.js` without a key (`text/javascript`, cached a day). `GET /v1/avatars/runtimes/cubism-core` reports `installed`, `size`, `sha256`, `installed_at`, `source_url`. The license allows redistributing this file with a product; the owner accepts it on their own install, and the novel UI shows the license link next to the fetch button.

Cubism Core compiles WebAssembly, so pages of the novel part, and of the settings part for its preview, get `script-src 'self' 'wasm-unsafe-eval'`. Other parts keep `script-src 'self'`.

Spine plays each version on its own official `spine-webgl` build, since Spine data loads only in a runtime with the same major and minor version. The builds are under the Spine Runtimes License (`https://esotericsoftware.com/spine-runtimes-license`), which lets software use them only for people who hold their own Spine Editor license, so they are never shipped either:

- `POST /v1/avatars/runtimes/spine/fetch {"accept_license": true, "versions"?: ["4.2"]}` (owner) records that the owner accepted the license, then downloads the builds the imported avatars need (or the versions named). Once accepted, later calls need no `accept_license`, and an import that needs a version not yet there fetches it in the background. CLI: `oshi avatar spine --fetch --accept-license [--version 4.2]`.
- Each version is pinned to one build with its sha256 in the engine (`SPINE_BUILDS` in `crates/oshi-runtime/src/avatar/runtimes.rs`): 3.6, 3.7 and 3.8 from a commit of their branch on GitHub (`spine-ts/build/spine-webgl.js`), 4.0, 4.1 and 4.2 from the npm package `@esotericsoftware/spine-webgl` (`dist/iife/spine-webgl.js` inside the tarball). A download whose sha256 differs is refused and nothing is stored. Newer versions are added there as games move to them.
- Offline: `PUT /v1/avatars/runtimes/spine/{version}?accept_license=true` with the script as the raw body (`oshi avatar spine --file spine-webgl.js --version 4.2 --accept-license`). An upload only has to look like a spine-webgl build; its status says whether it is the pinned one (`pinned`).

Cubism 2 models need the legacy runtime `live2d.min.js`, which Live2D no longer offers for download, so there is no fetch: the owner uploads their copy with `PUT /v1/avatars/runtimes/cubism2` (raw body; `oshi avatar cubism2 --file live2d.min.js`, or the button in the Avatars view). It must name `Live2DModelWebGL` and be at most 4 MB. It is kept in `<data>/runtimes/cubism2/` and served at `GET /v1/avatars/runtimes/cubism2.js`; `GET /v1/avatars/runtimes/cubism2` reports it, `DELETE` removes it. The link shown next to the upload is Live2D's SDK license page.

The Spine builds are kept in `<data>/runtimes/spine-<version>/` and served at `GET /v1/avatars/runtimes/spine-<version>.js` without a key. `GET /v1/avatars/runtimes` lists every build with `installed` (size, sha256, source, `pinned`), `needed` (an imported avatar uses it) and the license acceptance. None of the builds uses `eval` or `new Function` (the live test checks), so the page CSP stays as it is.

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

`motion` and `expression` can each be null. `start_at` is 600 ms after the engine sent it, on the engine clock. On a Spine avatar the event has `tracks` and maybe `skin`:

```json
{"type": "animation", "chat_id": "0193…", "motion": "Talk_01",
 "tracks": [{"track": 1, "animation": "Talk_01_A"}, {"track": 2, "animation": "Talk_01_M"}],
 "skin": "swimsuit", "start_at": "…", "duration_ms": 2500}
```

```json
{"type": "avatar_changed", "model": "hiyori", "kind": "live2d"}
```

Sent to every client when `avatar.*` is saved, the active avatar is renamed, gets notes or other choices or is deleted, or a runtime is installed or removed. `model` is the active avatar id and `kind` its kind, both left out when there is none. Fetch `GET /v1/avatars/active` again and reload the avatar if it changed. `{"type": "live2d_changed", "model"}` goes out with it for novel pages of before 0.16.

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

### Avatars

```
GET    /v1/avatars                     character:read   [Avatar + {"active"}]
GET    /v1/avatars/{id}                character:read   Avatar
POST   /v1/avatars?name=               admin   raw zip → 201 Avatar   (413 over the size limit)
PATCH  /v1/avatars/{id}                admin   {"name"?, "notes"?, "idle"?, "talk"?, "skin"?, "follow"?, "drag"?, "skeletons"?} → Avatar
PUT    /v1/avatars/{id}/rig            admin   {"skeletons": {id: Rig}} → Avatar
GET    /v1/avatars/{id}/view           admin   ActiveAvatar of any avatar, with "active", for the preview
DELETE /v1/avatars/{id}                admin   {"deleted": true}
GET    /v1/avatars/active              character:read   ActiveAvatar
GET    /v1/avatars/files/{token}/{*path}   public, signed
GET    /v1/avatars/runtimes            character:read   {"cubism_core": CoreStatus, "spine": SpineStatus, "cubism2": Cubism2Status}
GET    /v1/avatars/runtimes/cubism-core          character:read   CoreStatus
POST   /v1/avatars/runtimes/cubism-core/fetch    owner   {"accept_license": true} → CoreStatus
PUT    /v1/avatars/runtimes/cubism-core          owner   raw file → CoreStatus
DELETE /v1/avatars/runtimes/cubism-core          admin   {"deleted": bool}
GET    /v1/avatars/runtimes/cubism-core.js       public
POST   /v1/avatars/runtimes/spine/fetch          owner   {"accept_license"?, "versions"?} → SpineStatus
PUT    /v1/avatars/runtimes/spine/{version}      owner   raw file, ?accept_license=true → SpineStatus
DELETE /v1/avatars/runtimes/spine/{version}      admin   {"deleted": bool}
GET    /v1/avatars/runtimes/spine-{version}.js   public
GET    /v1/avatars/runtimes/cubism2              character:read   {"installed", "size"?, "sha256"?, "installed_at"?, "url", "license_url"}
PUT    /v1/avatars/runtimes/cubism2              owner   raw live2d.min.js
DELETE /v1/avatars/runtimes/cubism2              admin   {"deleted": bool}
GET    /v1/avatars/runtimes/cubism2.js           public
```

```json
Avatar:
{"id": "hiyori", "name": "Hiyori", "kind": "live2d", "model_file": "Hiyori.model3.json",
 "motions": [{"group": "Idle", "count": 1, "durations_ms": [4000]},
             {"group": "Tap", "count": 2, "durations_ms": [2500, 1200]}],
 "expressions": ["smile", "angry"], "hit_areas": ["Head", "Body"],
 "notes": {"Tap": "a small bow"},
 "size": 1834201, "files": 9, "skipped": ["Hiyori/readme.txt"],
 "created_at": "2026-11-30T10:00:00Z"}
```

A Spine avatar has `"kind": "spine"`, no `model_file`, `motions` or `expressions`, and `skeletons`:

```json
{"id": "CH0184_home", "file": "CH0184_home.skel", "atlas": "CH0184_home.atlas",
 "pages": ["CH0184_home.png"], "version": "4.2.43", "runtime": "4.2", "binary": true,
 "pma": true, "pma_from": "atlas", "order": 1, "x": 0.0, "y": 0.0, "scale": 1.0, "hidden": false,
 "rig": {"animations": [{"name": "Idle_01", "duration_ms": 3000}], "skins": ["default"],
         "slots": ["mouth"], "bones": ["head"], "bounding_boxes": ["Touch_Head"], "ik": []}}
```

`pma_from` is `atlas`, `guess` or `owner`. `rig` is missing until the names are known. Its `url` is the base URL; each skeleton's files resolve against it.

```json
ActiveAvatar:
{"model": Avatar | null,
 "url": "/v1/avatars/files/hiyori.1796061600.9efb…/Hiyori.model3.json",
 "base_url": "/v1/avatars/files/hiyori.1796061600.9efb…/",
 "expires_at": "2026-11-30T18:00:00Z",
 "scale": 1.0, "idle_motion_group": "Idle", "emotion_expressions": {"joy": "smile"},
 "enabled": true,
 "runtime": {"installed": true, "license_url": "https://www.live2d.com/eula/…",
             "scripts": [{"id": "cubism-core", "url": "/v1/avatars/runtimes/cubism-core.js", "installed": true}]},
 "core": {"installed": true, "url": "/v1/avatars/runtimes/cubism-core.js"}}

CoreStatus:
{"installed": true, "size": 207155, "sha256": "25ae…", "installed_at": "…",
 "source_url": "https://cubism.live2d.com/…", "url": "/v1/avatars/runtimes/cubism-core.js",
 "fetch_url": "https://cubism.live2d.com/…", "license_url": "https://www.live2d.com/eula/…"}

SpineStatus:
{"license_url": "https://esotericsoftware.com/spine-runtimes-license",
 "accepted": {"accepted_at": "…", "url": "…"} | null,
 "builds": [{"version": "4.2", "build": "4.2.120", "url": "https://registry.npmjs.org/…",
             "sha256": "98e1…", "binary": true, "needed": true,
             "script_url": "/v1/avatars/runtimes/spine-4.2.js",
             "installed": {"size": 554544, "sha256": "98e1…", "installed_at": "…",
                           "source_url": "https://registry.npmjs.org/…", "pinned": true} | null}]}
```

`runtime.scripts` lists what the page loads before it draws the avatar, in order: Cubism Core for Live2D, `cubism2` for Cubism 2, one `spine-<version>` per Spine version of the skeletons that are shown. `binary` says whether a build reads `.skel` files.

Without an active avatar `/v1/avatars/active` answers `{"model": null, "runtime": null, "enabled", "core"}`. `enabled` is the `avatar` feature of the key's user (true for admin keys without a user). `idle_motion_group` is the avatar's own idle when it has one.

The routes of before 0.16 stay for older clients: `GET`/`POST /v1/live2d/models` (the list holds Live2D avatars only), `GET`/`PATCH`/`DELETE /v1/live2d/models/{id}`, `GET /v1/live2d/active` (the active avatar when it is a Live2D model, with file URLs under `/v1/live2d/files/` and `core.url` `/v1/live2d/core.js`), `GET /v1/live2d/files/{token}/{*path}`, `GET`/`PUT`/`DELETE /v1/live2d/core`, `POST /v1/live2d/core/fetch` and `GET /v1/live2d/core.js`. They answer as before.

## What the novel client does

1. Sign in (`POST /v1/auth/login`) and keep the session key. Members get user keys; an owner login is bound to the owner user.
2. `GET /v1/novel/state`, draw `scene` with `background_url` (a gradient by `scene.kind` without one), the picker from `scenes`, and her when `her.present`. When she is not there, show where she is or that she is away, with `her.activity`.
3. Open `/v1/events?token=…` (`&mine=true` for owner and admin logins), start the clock sync, and handle `scene_changed` (redraw; animate the change by `reason`), `message_outbound` for `chat_id` (show her line, paced by `typing_ms`), `typing`, `animation` and `avatar_changed`. After a reconnect, or a `lagged` frame, fetch the state again.
4. Send what the user says with `POST /v1/messages` `{"platform": "novel", "text"}`; show `notice` when it is set.
5. Move with `POST /v1/novel/move`; the answer is the new state.
6. When `her.present` and `GET /v1/avatars/active` has a model with `enabled` and its runtime installed: load the runtime with a script tag, then the model from `url`; play the idle; play `animation` events at `start_at`. Call `/v1/avatars/active` again on `avatar_changed`, before `expires_at`, and after a failed file load.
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
| `menu.ts` | corner menu (other parts, theme, sign out) and the owner's avatar hint |
| `mood.ts` | her mood face on the placeholder |
| `avatar.ts` | asks `/v1/avatars/active`, loads the runtimes and the renderer when she is on screen, plays `animation` events |

The renderers are shared with the settings preview and live in `web-shared/src/avatar/` (`frontend.md`, Shared code): `live2d-render.ts` (PixiJS 8 and `untitled-pixi-live2d-engine`, with its Cubism 3+ build or its Cubism 2 build; both register a render pipe called `live2d`, so the renderer swaps the registered one before it makes a new canvas), `spine-render.ts` (the official spine-webgl build of each version), `runtime.ts` (script tags), `view.ts` (picks the renderer by kind).

What the user sees:

- Not signed in: a username and password card over a blurred scene. The key goes to `oshi.key`, shared with the settings part on the same domain. Before the owner login exists the card links to the settings part, where setup happens.
- The scene fills the screen: `background_url`, or a gradient by `kind` (a darker one at night). A day picture at night gets a dark veil. A change of scene crossfades in 250 ms.
- She is there: her avatar, or a silhouette with her name and a mood face while there is no model. She is away: a pill with where she is and what she is doing; when her scene is in the picker it is a button that walks there. Asleep, she is dimmed and a sleep badge shows. Model, placeholder and pill crossfade in place.
- Her lines are typed out over `typing_ms`, with `*actions*` in italic and dimmed. A tap on the line shows the rest; lines that arrive while one is typing wait behind it (an arrow shows there is more). While she types, a "Mika …" chip sits next to the name plate. A `notice` from the receipt (she is not here, she is asleep) shows above the input.
- Places: thumbnails of every scene in the picker with "you are here" and "she is here" marks and a lock on private ones; tapping one moves there. The backlog pages back through `GET /v1/chats/{chat_id}/messages` with an "Earlier" button. On 16:9 both open as a side panel and the stage and dialogue box make room; on 1:2 they are bottom sheets (closed after a move). The place pill at the top left also opens the places.
- Corner menu: who is signed in, links to the other parts from `GET /v1/ui`, the three themes, sign out. A dot on it shows whether the event stream is connected.
- Owners and admins see a small sparkle button while a runtime or an avatar is missing. For a runtime it opens the license link and an "Accept and download" button; for an avatar, a link to the Avatars view of the settings part (`#avatars/<id>`), where a Cubism 2 runtime is also uploaded.

Avatar details:

- The renderer loads only when she is in the scene, the feature is on, the runtimes are installed and an avatar is active. Core comes first (a script tag for `/v1/avatars/runtimes/cubism-core.js`, since the library checks for it on import), then the renderer chunk (about 710 KB, 195 KB gzipped) with a dynamic import. The page itself is about 40 KB of script, so the scene shows before any of it.
- `pixi.js/unsafe-eval` is imported so Pixi does not need `new Function`; the page CSP allows WebAssembly only. WebGL is required. Without it the placeholder stays.
- The renderer chunk contains the Cubism Web Framework through `untitled-pixi-live2d-engine` (MIT). The Framework itself is under the Live2D Open Software License, which allows shipping it in an app; Cubism Core is never in the bundle.
- Spine avatars draw with the official spine-webgl build of each skeleton's version. Each build is loaded once with a script tag from `/v1/avatars/runtimes/spine-<version>.js`; the `spine` global it defines is taken right after it loads and cleared, so the next version gets a clean one and several versions can share the page. Scripts load one after the other for that reason. All skeletons draw into one WebGL canvas, behind each other in their order, with their premultiplied alpha, offset and scale. The renderer chunk is about 9 KB. Without WebGL the placeholder stays.
- The idle plays on track 0. Without a known idle the renderer looks for one by name in the skeletons. Avatars are fitted by the bounds of their shown skeletons in the idle pose, like Live2D models.
- When an owner or admin page loads a binary skeleton whose names the engine does not have yet, it posts them (`PUT /v1/avatars/{id}/rig`), as the preview does.
- Touches, the talk animation and following are described in Touch and Talking and following above.
- She is asked to show gestures with `act`. When a model writes motion or expression names as an action instead (`*exp_01, TapBody*`), the engine plays them and takes them out of the line; other actions (`*laughs*`) stay.
- All motions and expressions are loaded with the model, because the signed file URLs run out after some hours. `/v1/avatars/active` is asked again 30 minutes before `expires_at`, on `avatar_changed`, and once after a failed load.
- The model is scaled to the stage height times `avatar.scale` (larger in portrait) and follows the free centre when a side panel opens. Her eyes follow the pointer.
- `animation` events start at `start_at` on the server clock (pings as in "Starting animations together"); a motion already over by `duration_ms` is skipped. `group` without an index plays a random motion of the group. The library returns to `idle_motion_group` by itself.
- `emotion_expressions` maps her dominant mood to an expression, applied when the state is fetched again after each of her lines.
- While a spoken part of her line is typed, the mouth parameters from the model's `LipSync` group (or `ParamMouthOpenY`) open and close; `*actions*` keep the mouth still.

Events: the socket adds `&mine=true` for owner and admin logins, pings three times after connecting and then every 10 to 30 seconds, reconnects with backoff up to 30 s, and fetches the state, the active model and the newest history page again after a reconnect or a `lagged` frame.
