# Simulated life

`oshi-life` decides what she is doing, when she is online, how long she takes to answer and when she writes first. It is deterministic: the same profile, seed and date always give the same day. Everything takes the time as an argument, so a whole week can be simulated in a test.

## Inputs

From `[character]` in `oshi.toml` (`CharacterProfile`): time zone, age or birth date, occupation (kind, hours, work days, commute, how often she checks her phone at work), chronotype (early, intermediate, night), sociability, stubbornness, volatility, preferred platforms, hobbies, seed. Plus her current emotional state and the relationship with each user.

## Day plan

`LifeSim::day_plan(date)` builds contiguous blocks covering the local day, DST included. Each block has an activity, a specific label ("lunch break", "at the gym") and an availability from 0 to 1 (how reachable she is by phone).

- Wake time follows the chronotype and must leave room for the morning routine and commute before work. Free days sleep in.
- Sleep length depends on age, with daily jitter.
- Work depends on occupation: office (commute, lunch break), remote (higher availability), student (classes and study), shift (rotating morning/afternoon/night by ISO week), freelance and creative (flexible blocks), unemployed.
- Evenings mix dinner, free time, hobbies, going out (more on Friday and weekends, scaled by sociability), exercise, chores and winding down before sleep.
- Seasons change the evening mix; fixed holidays (24 to 26 Dec, 31 Dec, 1 Jan) are free days with family plans; there is a small chance of a day off.

`oshi life day --date 2026-12-01` prints a plan.

## Presence

Inside each block, online sessions are sampled as a Poisson process whose rate follows availability, sociability and platform preference. Her mood gates each session: loneliness and excitement make her more likely to pick up the phone, sadness, stress and exhaustion less. Platforms in `life.always_online` (the terminal by default) ignore presence.

The life tick compares the planned presence with the current one:

- going online publishes a `presence` event and starts jobs that were waiting for her;
- going offline never interrupts a running reply. If she is in a conversation on that platform, a `Goodbye` job runs first: the model gets the `goodbye.md` cue with the reason ("work starts", "going to sleep") and when she will be back. The reason is looked up at the end of the online window she just left, so long ticks still get the real one. She goes offline after `life.goodbye_grace_seconds`.

She can also leave on her own with the `leave_conversation` tool, which also ends her availability window. What happens when she picks up the phone to answer is in "Availability windows" below.

Novel mode has no phone. Each block puts her in a scene, or away, and on platform `novel` she is online while she is in a scene and awake (`novel.md`).

## Reply delay

`LifeSim::reply_delay`: online, 3 to 60 seconds; offline but awake, minutes to hours depending on availability, capped near the next online window, shorter for people she likes; asleep, until she wakes up, with a small chance that a notification from someone she adores wakes her. Inside an availability window (below) there is no reply delay.

## Availability windows

When a reply job runs and she is not already at the phone on that platform, she picks it up and `LifeSim::pick_up` decides what happens. It starts from the availability of her block, scaled by her mood (loneliness, boredom and excitement raise it, stress and sadness lower it, low energy too) and by how much she likes the person, then moves it by up to ±0.15 at random:

- below 0.2: she has no time. The `busy_later.md` cue has her say she is busy and will write back around the time she is free, and she promises to come back (below);
- below 0.42: one quick answer with the `busy.md` cue, then the phone goes down;
- otherwise an availability window opens, a few minutes up to three hours or more (six at most), longer the freer she is. It ends early at sleep or at the first later block less reachable than 0.4, and it carries the reason she puts the phone down then ("work starts").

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

Novel mode greetings (`novel.md`, Who she sees) use the reason `walked_in`. `LifeSim::may_greet` applies the daily maximum, the gap since her last initiative and the user's quiet hours, without the roll; a recent message does not block it and her availability does not matter, since they are in front of her.

## People's presence

When she picks up the phone (a reply, a check-back, writing first), "Right now" says what the app shows of the person, as the real app would: "Ana is online on the web chat right now.", "Ana has the web chat open but has been away from it for 12 minutes." (web chat and modules that report presence), "Ana was last seen on Telegram at 15:20." (Telegram shows online and last seen), and "Ana is also online on Telegram right now." for other apps. Novel mode, the terminal and email show nothing. The rules for online, idle and offline are in `api.md`, People online; the life tick re-checks them.

## Stepping the clock by hand

The ticker runs every `life.tick_seconds` of real time. Simulations on a `ManualClock` set it high (a day) and drive the tick themselves: move the clock, call `Engine::tick_life_once(step)`, then wait until `Engine::is_idle()` (no turn running or ready, background worker empty). `tick_life_once` returns a `TickReport` with the goodbye and initiative jobs it scheduled and the number of chat sessions it closed. `Engine::pending_jobs()` lists the jobs still waiting, so a test can jump the clock straight to the next due reply. `live_week` in the harness works this way.
