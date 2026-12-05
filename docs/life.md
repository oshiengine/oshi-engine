# Simulated life

`oshi-life` decides what she is doing, when she is online, how long she takes to answer and when she writes first. It is deterministic: the same profile, seed and date always give the same day. Everything takes the time as an argument, so a whole week can be simulated in a test.

## Inputs

From `[character]` in `oshi.toml` (`CharacterProfile`): time zone, age or birth date, her week (`character.week`, below) or, until one is saved, her occupation (kind, hours, work days, commute, how often she checks her phone at work), chronotype (early, intermediate, night), sociability, stubbornness, volatility, preferred platforms, hobbies, seed. Plus her current emotional state and the relationship with each user.

## Day plan

`LifeSim::day_plan(date)` builds contiguous blocks covering the local day, DST included. Each block has an activity, a specific label ("lunch break", "at the gym") and an availability from 0 to 1 (how reachable she is by phone).

- Wake time follows the chronotype and must leave room for the morning routine and commute before work. Free days sleep in.
- Sleep length depends on age, with daily jitter.
- Work depends on occupation: office (commute, lunch break), remote (higher availability), student (classes and study), shift (rotating morning/afternoon/night by ISO week), freelance and creative (flexible blocks), unemployed.
- Evenings mix dinner, free time, hobbies, going out (more on Friday and weekends, scaled by sociability), exercise, chores and winding down before sleep.
- Seasons change the evening mix; fixed holidays (24 to 26 Dec, 31 Dec, 1 Jan) are free days with family plans; there is a small chance of a day off.

`oshi life day --date 2026-12-01` prints a plan.

## Her week

The owner shapes her week as a list of blocks: a job, a side hustle, classes, the gym, family time, sleep. They are placed first and the generator fills the rest of each day around them, the same way for a given seed and date. The code is `oshi-core/src/week.rs` (blocks, repeat rules, presets, the blocks of an occupation) and `oshi-life/src/plan.rs`.

A block (`WeekBlock`):

| Field | Meaning |
|---|---|
| `id` | unique, lowercase letters, digits and `-`; the seed of its random draws |
| `title` | what her plan says while she is in it, e.g. "at the office" |
| `kind` | one of the plan's activities (`work`, `study`, `exercise`, `social`, `hobby`, `free`, `sleep`, ...) |
| `shape` | `fixed`: one stretch, with a break in the middle when it lasts five hours or more and `break_label` is set; `classes`: classes until about one, lunch at the canteen, then classes, the library or study at home; `flexible`: two to four stretches, four to seven hours in all, between start and end, the first about 90 minutes after she wakes |
| `days` | weekdays it starts on |
| `every_weeks`, `week_of` | every N weeks, counted from the week of `week_of` |
| `nth` | 1 to 5: only that one of the month (the first Monday); -1: the last |
| `from`, `until` | a date range, both included |
| `date` | one day only |
| `skip_dates` | days it does not happen |
| `start`, `end` | `HH:MM`; an end at or before the start is the next day |
| `commute_before`, `commute_after` | minutes on the way there and back |
| `place`, `commute_from_place` | a place id (`travel.md`); with the switch the commute is the trip between her home and the place, worked out when the week is saved |
| `phone` | how often she checks the phone, 0 to 1; her availability in the block |
| `window` | `short`, `normal` or `long`: availability windows in the block last 0.4, 1 or 2 times as long |
| `break_label` | "lunch break"; empty for no break |
| `prompt` | what she reads in "Right now" while she is in it |
| `scene` | the novel mode scene she is in, instead of one matched by activity |
| `jitter_minutes` | start and end move by up to this much from day to day |
| `skip_chance` | chance she skips it on a day |
| `on_holidays` | it happens on the fixed holidays too |
| `enabled` | off keeps it in the list without planning it |
| `of` | for a one-day change, the block it was made from |

How a day is planned:

- Each block that falls on the date gets its own random stream from `(seed, block id, date)`: first the skip roll, then the jitter, then its shape. Changing one block leaves the others where they were.
- Where blocks overlap, a one-day block (`date`) beats a date range, which beats the rest; between equals the later one in the list wins. The losing block keeps the time outside the winner's. `GET /v1/character/week/preview` lists who lost time to whom.
- Blocks happen on the fixed holidays only with `on_holidays`.
- A sleep block that crosses midnight or starts before noon sets that night: she goes to bed and wakes up at its times. Other blocks win over it. Without one, sleep comes from her chronotype and age as before. A sleep block in the afternoon is a nap.
- A day is a work day when its work and study blocks add up to three hours or more. Otherwise it is a free day: she sleeps in, unless a block in the morning gets her up for it. When the skip roll leaves out the work of a work day, it is a day off.
- The generator then places her morning, meals, evenings out, exercise, hobbies, chores and free time in the gaps, as in Day plan above. It leaves out exercise, hobbies, chores and evenings out on days a block already covers them. On days with several blocks she has lunch and dinner in a gap between them when the usual time is taken.
- A block's own activity gets its `phone` as availability; its commute and break keep theirs (0.5, 0.4).

Plan blocks show where they come from: `fixed` names the block of her week (and `travel` for the way there and back), `planned` one of her activities; blocks with neither were generated. Activities still take the place of plan blocks, fixed ones included.

While she is in a block with a prompt, "Right now" ends with it, on one line, cleaned of template tokens and markup and cut at 600 characters. Not on the way there or back, and not while an activity runs.

Until the owner saves a week, `character.week` is unset and her occupation plans her days with the old code, so existing installs keep the same days. `oshi_core::week::from_occupation` gives the blocks the occupation stands for (an office job, remote work, classes, freelance or creative work, three rotating shifts; nothing for unemployed); the plan already marks the occupation's stretches with their ids, and the settings UI shows them as her first blocks. Saving the week writes them with the rest. For every kind but shift work the saved blocks give exactly the same plans: their id `work` seeds the same draws, and the harness compares four months of plans. Shift work becomes three blocks every third week, which match the old rotation inside a calendar year; the old one restarted with the ISO week number each January. An empty saved week (`week = []`) is a week with no blocks, not the occupation.

Presets fill every field: full-time job, part-time job, side hustle, school or university, shift work (three rotating blocks), gym, classes, family time, free time, sleep. `GET /v1/character/presets` lists them with their names.

`oshi life week [--date] [--days]` prints the plans with the source of each block, and which blocks were skipped or gave way. `oshi life block list|presets|add --preset <id>|remove <id>|reset` changes the week.

## Activities

Activities are things she does on top of the plan: sushi at 8, a film tonight, a run now. Each has a title, a kind (the plan's kinds plus `errand` and `outing`), a start and an end, a status (`planned`, `running`, `done`, `cancelled`), an optional place, the people who join (contacts, so users and people of her life alike; `api.md`, Contacts), who decided it (`her`, `caught`, `admin`) and its parts (steps). Steps have a title, a kind, a start and an end; time between them is free time. They are kept in the database (`activities`), and `LifeSim::with_activities` lays them over the plan, so the day stays deterministic for a seed, a date and the stored activities. The code is in `oshi-life/src/planned.rs` and `oshi-runtime/src/activities.rs`.

Building one ("sushi at 8", 80 minutes, parts "choosing from the menu 5; eating 60", at Sushi Ko):

- the place is looked up among her places and scenes (`travel.md`); her home means no trip;
- the trip there starts from her workplace during work, else from home, and the trip back goes home. Their length and way come from the engine's travel estimate with her means: made-up places need no network, real ones use a kept route or a lookup that gives up after 6 seconds and falls back to the distance guess (no lookups with `travel.enabled` off). The lengths are stored on the activity, so the plan never waits for the network;
- the parts follow each other from the start of the stay; what is left of the stay is free time before the trip back. Parts she names for the trips themselves are dropped when the engine adds a trip;
- when she should have left already, she gets there late.

While it runs, its parts are the blocks of her day: presence, reply delays, availability windows, the reason for a goodbye, "Right now", her scene in novel mode and her schedule feed all follow it. Availability is the kind's, at most 0.35 while she is out or on the way and 0.3 with company, so going out ends a phone chat: an open availability window is cut where the activity starts, and the life tick says goodbye with "time to leave for sushi" or "time for a run". When it ends, the plan takes over again.

Rules:

- One at a time. A new activity that overlaps a planned or running one is refused and the answer names the other one, so she moves or cancels it first. Starting something now (no time) ends the one running now instead.
- At most 14 days ahead, 12 hours long and 8 parts.
- A planned activity can be moved (the trips move with it), made longer or shorter (the trip back follows the end), renamed or cancelled. One part can be made longer or shorter (later parts move) or skipped (later parts move up, and the time is free before the trip back). A running one cannot be moved; cancelling it stops it now. Nothing before now changes.
- The life tick sets the stored status as time passes and sends `activity_changed` to admins when one starts, moves to its next part and ends.

Her tools, in private chats with someone who has the `activities` feature (on by default):

- `start_activity {title, kind, minutes, at, place?, with?, steps?}`: `minutes` is the stay; the description lists typical lengths per kind and the places she knows. `at` is `now` or takes `20:00`, `8pm`, `tonight at 9`, `tomorrow 18:30`, `saturday 15:00` or `in 30 minutes`. A time the clocks skip (02:30 on the night they go forward) is read as the time an hour later, as everywhere a local time is read (`oshi_core::time::resolve_local`); a number of minutes that is not finite, negative or past 60 days is not a time. It is required, because small models left it out for plans later in the day and started them at once. `with: "you"` adds the person she is talking with; other names add the people she knows by that name or another name, among the users, her own people and the people this person told her about. When the part she starts now leaves her no room for the phone (under 0.4), her reply is her goodbye: the availability window ends and she goes offline after the grace time.
- `change_activity {activity, step?, at?, minutes?, title?, cancel?}`: `activity` is `current`, a word of the title or place, or its time.
- `activity_history {date?}`: her day as she lived it, up to now, or her plans for a coming day. Offered wherever the feature is on, groups too.

She plans with someone only for that person: an activity with other users cannot be changed from a chat with someone else. People who are not users do not count here; they cannot change plans with her.

When she agrees to a plan in words and skips the tool, the appraisal after the reply (`emotion.appraisal`) also returns a `plan`, and sees her coming plans. Nothing is caught when her tools planned or changed something in that chat since the words were said, or when the hour it names was not said. A plan at a new time that matches one of her coming plans with that person (a word of the title, or the kind when its title was not said) moves that one. Otherwise it is kept as a new activity, stored as `caught`, only when a word of its title was said.

Her prompt has the activity in "Right now" (the activity, the part now with the minutes left, what comes next and when it ends), a line about one that ended in the last 45 minutes, and "Your plans" with what is coming in the next two days, followed by a reminder to change one with `change_activity` when it moves.

The history is one day at a time: the plan blocks she lived and the activities in their place, with cancelled ones marked (`GET /v1/activities/history`, `activity_history`, the settings UI). Activities that ended more than `life.activity_history_days` ago (90 by default, 0 keeps all) are deleted every four hours of life ticks. Deleting a person deletes the activities they joined, unless their contact is kept; the others only lose the link to them. Activities are engine state and never memory text; what she says about them follows the normal memory flow.

`oshi life activities [--date]` lists them, `oshi life activity add|change|cancel` changes them.

## Her own events

Now and then she plans something of her own: karaoke with friends on Saturday, a museum on Sunday, the dentist. Each event is an activity decided by `event`, with a row in `life_events` for its kind (`social`, `family`, `hobby`, `errand`, `appointment`, `culture`, `sport`, `trip`), a note, how it went, and when she talked about it, and the people she invites in `life_event_guests` with their answers. The rolls and her free time are in `oshi-life/src/events.rs`, the rest in `oshi-runtime/src/life_events.rs`.

### The roll

Once a day, at a time taken from `(seed, "event", date)` between 10:00 and 22:00 in a block where she can look at her phone (availability 0.5 or more), the life tick decides whether she plans one:

```
rate   = events_per_week / 7 × (0.2 + 1.8 × sociability)
busy   = (1.15 − 0.6 × share of her waking week in blocks of her week) / (1 + 0.2 × activities in the next 7 days)
chance = min(0.9, rate × busy × mood)
```

`mood` goes from 0.4 to 1.6: joy, excitement, boredom and loneliness raise it, sadness, stress and low energy lower it. The draw is uniform from the same seed, so for a seed and a date only the chance moves with her week and her mood. She plans one when the draw is under the chance, `life.events` is on, and fewer than `life.max_events_per_week` events were made in the seven days before. The roll of the day is kept in the settings table (`life.events.roll`), so a restart does not roll again. In a simulated year with the default of two a week (`harness-algorithms`, `events`), a sociable profile (0.9) planned 2.6 a week, an average one (0.5) 1.8 and an introvert (0.1) 0.7.

### Planning one

`LifeSim::free_slots` finds her free time in the next seven days from three hours after now: the stretches the generator filled in (free time, hobbies, meals, chores and the like), never a block of her week, an activity, sleep, work or a commute, between 08:00 and 23:30, an hour or longer, in whole quarter hours. The longest two of each day, up to eight, go to the model as `S1`, `S2`, ... with `event_plan.md`, together with her persona, sociability, mood, hobbies, the places she knows, what she already has, and up to twelve people she could invite as `P1`, `P2`, ..., closest first: users who are on, not guests, open to her writing first and reachable on an app, and people of her life. People she knows only from someone else's chats are never offered, so an invite cannot reveal them.

The answer is checked against what was offered. A slot that was not offered (or a weekday that names no single slot) or a start outside the slot drops the plan; a start up to 15 minutes early is moved to the slot's start. Lengths are kept between 30 minutes and twice the usual length of the kind. Names that are not on the list, guests over five, and guests of an errand or appointment are left out with a note. The activity is then built as usual (trips included) and moved earlier, or shortened down to 30 minutes, so that all of it fits in the slot. Every dropped plan, and every kept plan with something left out, records an `event_dropped` watcher incident.

People of her life answer at once, from the seed, the start and the person: yes with a chance of 0.55 + 0.35 × affection. Users start as `pending`. Whoever says yes joins the activity, so "Your plans", the summary and novel mode see them.

### Invites

Each tick with `life.initiative` on, a pending user is invited with a message she writes first (`event_invite`), under the same limits as any initiative (`LifeSim::may_follow_up`: the daily maximum, the gap after the last message or initiative, their quiet hours, and her availability above 0.25), until 30 minutes before the start. An invite that was queued but never sent is tried again after two hours. The cue `event_invite.md` has the title, the day and time, the place, the note, and the people who said yes, named as she would to a friend: people of her life with who they are to her, users by name and only once they said yes. Contacts hidden from that person are never named. When the message goes out, the guest is `invited` on that app.

In a private chat with someone she invited, "Right now" says where they stand ("You invited Ana to karaoke night (Saturday at 21:00); no answer yet.") and she has `answer_invite {event?, answer}` for their answer: `yes`, `no` or `maybe`, only their own, for events that have not started. When she answers in words only, the appraisal after the reply returns `invite`, which is kept only when their words back it (a yes needs a yes word and no no or maybe word) and the tool did not run in that chat since. When the event starts, an invite still `pending` becomes `unsent` and one still `invited` becomes `no_answer`; for three days her prompt in that chat says they never answered.

### Before and after

From 17:00 the day before until an hour before she gets there, she brings it up with one person (`event_before`): someone who said yes first, else someone not invited, closest first. Half an hour after it ends and up to 16 hours later, once how it went is written, she tells one person who was not invited (`event_after`). Both are initiatives under the same limits, once per event.

When it ends, `event_outcome.md` asks for two or three sentences in her voice about how it went. The text passes `oshi_memory::sanitize` and the memory guard and is kept on the event only; for three days "Right now" has "How karaoke night went (yesterday): ...". It reaches memory only through what she says in a chat, like anything else.

### Owner and calendar

`GET /v1/character/events` lists them with today's roll, `POST` plans one now as if the roll said yes, `PATCH` moves, resizes, renames or cancels one and sets answers by hand, `DELETE` removes it (`api.md`). `oshi life events [--date]` and `oshi life event plan|change|cancel|delete` do the same. Her schedule feed (`calendar.md`) has the note in the description and, for someone she invited, their own answer. Deleting a person takes them off the guest list and keeps the event; deleting the activity deletes the event.

## Presence

Inside each block, online sessions are sampled as a Poisson process whose rate follows availability, sociability and platform preference. Her mood gates each session: loneliness and excitement make her more likely to pick up the phone, sadness, stress and exhaustion less. Platforms in `life.always_online` (the terminal by default) ignore presence.

The life tick compares the planned presence with the current one:

- going online publishes a `presence` event and starts jobs that were waiting for her;
- going offline never interrupts a running reply. If she is in a conversation on that platform, a `Goodbye` job runs first: the model gets the `goodbye.md` cue with the reason ("work starts", "going to sleep") and when she will be back. The reason is looked up at the end of the online window she just left, so long ticks still get the real one. She goes offline after `life.goodbye_grace_seconds`.

She can also leave on her own with the `leave_conversation` tool, which also ends her availability window. What happens when she picks up the phone to answer is in "Availability windows" below.

Novel mode has no phone. Each block puts her in a scene, or away (an activity at a place with a scene puts her there, one somewhere else or a trip keeps her away), and on platform `novel` she is online while she is in a scene and awake (`novel.md`).

## Reply delay

`LifeSim::reply_delay`: online, 3 to 60 seconds; offline but awake, minutes to hours depending on availability, capped near the next online window, shorter for people she likes; asleep, until she wakes up, with a small chance that a notification from someone she adores wakes her. Inside an availability window (below) there is no reply delay.

## Availability windows

When a reply job runs and she is not already at the phone on that platform, she picks it up and `LifeSim::pick_up` decides what happens. It starts from the availability of her block, scaled by her mood (loneliness, boredom and excitement raise it, stress and sadness lower it, low energy too) and by how much she likes the person, then moves it by up to ±0.15 at random:

- below 0.2: she has no time. The `busy_later.md` cue has her say she is busy and will write back around the time she is free, and she promises to come back (below);
- below 0.42: one quick answer with the `busy.md` cue, then the phone goes down;
- otherwise an availability window opens, a few minutes up to three hours or more (six at most), longer the freer she is. A block of her week with `window = "short"` or `"long"` makes it 0.4 or 2 times as long. It ends early at sleep or at the first later block less reachable than 0.4, and it carries the reason she puts the phone down then ("work starts").

A notification that wakes her at night gets one answer. When her plan already has her online, the window lasts at least to the end of that online stretch. After a goodbye she answers at most once more. When she writes first she stays 5 to 15 minutes even when the rules above give less.

Inside a window she shows as online and a new message on that platform is answered after 1 to 3 seconds of reading, then the usual typing time. `GET /v1/character/presence` reports the end of the window as `until`. When the window runs out the life tick ends it: with a goodbye (the window's reason, `goodbye.md`) when someone talked to her in the last five minutes, quietly otherwise. Windows are per platform and are kept in the settings table (`life.windows`), so a restart keeps them.

A promise to write back is a `check_back` job at `LifeSim::check_back_at`: a few minutes into the first stretch, at least 20 minutes later, where she is awake and at least 0.4 reachable (three hours later when the next two days have none). New messages in that chat wait for it instead of rolling a reply delay of their own. When a window opens on the same platform she is at the phone anyway, and the promised answers come first. The check-back reads what she put off and what came after, gets the `check_back.md` cue, and never says "later" a second time. Promises are kept in the settings table (`life.check_back.<chat id>`) and queued again after a restart. While a promise is open she does not write first to that person.

## Spontaneous messages

Each tick, for every user with the `initiative` feature, `LifeSim::initiative` computes a hazard per hour:

```
λ = 0.15 × (0.3 + 1.4·affection) × (0.5 + sociability) × (1 + 2·loneliness) × (1 + boredom)
    × (1 − e^(−hours_since_contact / 8)) × availability
```

It is zero during the user's quiet hours (`life.user_quiet_hours`, in the user's time zone), after `max_initiatives_per_day`, and within `min_initiative_gap_minutes` of the last message or initiative. She sends when a roll is below `1 − e^(−λ·tick)`. The reason (good morning, good night, miss you, bored, follow-up, share something) picks the hint in `initiative.md`. She writes on her preferred platform among the ones where she has a chat with that user, and can switch with `send_message`.

A calendar follow-up (`calendar.md`) is an initiative too, with the reason `calendar_follow_up`. `LifeSim::may_follow_up` applies the same limits without the roll, and asks that her availability is above 0.25.

Her own events (above) use `event_invite`, `event_before` and `event_after`, with `may_follow_up` too.

Novel mode greetings (`novel.md`, Who she sees) use the reason `walked_in`. `LifeSim::may_greet` applies the daily maximum, the gap since her last initiative and the user's quiet hours, without the roll; a recent message does not block it and her availability does not matter, since they are in front of her.

## People's presence

When she picks up the phone (a reply, a check-back, writing first), "Right now" says what the app shows of the person, as the real app would: "Ana is online on the web chat right now.", "Ana has the web chat open but has been away from it for 12 minutes." (web chat and modules that report presence), "Ana was last seen on Telegram at 15:20." (Telegram shows online and last seen), and "Ana is also online on Telegram right now." for other apps. Novel mode, the terminal and email show nothing. The rules for online, idle and offline are in `api.md`, People online; the life tick re-checks them.

## Stepping the clock by hand

The ticker runs every `life.tick_seconds` of real time. Simulations on a `ManualClock` set it high (a day) and drive the tick themselves: move the clock, call `Engine::tick_life_once(step)`, then wait until `Engine::is_idle()` (no turn running or ready, background worker empty). `tick_life_once` returns a `TickReport` with the goodbye and initiative jobs it scheduled and the number of chat sessions it closed. `Engine::pending_jobs()` lists the jobs still waiting, so a test can jump the clock straight to the next due reply. `live_week` in the harness works this way.
