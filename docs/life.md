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

She can also leave on her own with the `leave_conversation` tool. If she answers during a planned offline period (a quick look at the phone at work), the `busy.md` cue asks her to keep it short and she leaves right after.

Novel mode has no phone. Each block puts her in a scene, or away, and on platform `novel` she is online while she is in a scene and awake (`novel.md`).

## Reply delay

`LifeSim::reply_delay`: online, 3 to 60 seconds; offline but awake, minutes to hours depending on availability, capped near the next online window, shorter for people she likes; asleep, until she wakes up, with a small chance that a notification from someone she adores wakes her.

## Spontaneous messages

Each tick, for every user with the `initiative` feature, `LifeSim::initiative` computes a hazard per hour:

```
λ = 0.15 × (0.3 + 1.4·affection) × (0.5 + sociability) × (1 + 2·loneliness) × (1 + boredom)
    × (1 − e^(−hours_since_contact / 8)) × availability
```

It is zero during the user's quiet hours (`life.user_quiet_hours`, in the user's time zone), after `max_initiatives_per_day`, and within `min_initiative_gap_minutes` of the last message or initiative. She sends when a roll is below `1 − e^(−λ·tick)`. The reason (good morning, good night, miss you, bored, follow-up, share something) picks the hint in `initiative.md`. She writes on her preferred platform among the ones where she has a chat with that user, and can switch with `send_message`.

A calendar follow-up (`calendar.md`) is an initiative too, with the reason `calendar_follow_up`. `LifeSim::may_follow_up` applies the same limits without the roll, and asks that her availability is above 0.25.

## Stepping the clock by hand

The ticker runs every `life.tick_seconds` of real time. Simulations on a `ManualClock` set it high (a day) and drive the tick themselves: move the clock, call `Engine::tick_life_once(step)`, then wait until `Engine::is_idle()` (no turn running or ready, background worker empty). `tick_life_once` returns a `TickReport` with the goodbye and initiative jobs it scheduled and the number of chat sessions it closed. `Engine::pending_jobs()` lists the jobs still waiting, so a test can jump the clock straight to the next due reply. `live_week` in the harness works this way.
