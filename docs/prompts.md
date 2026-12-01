# Prompts

There are three kinds of prompt text.

1. The personality prompt, `character/personality.md`, written by the owner. `oshi init` copies a template from `assets/character/personality.example.md`. Before it reaches the model, `<!-- notes -->` are removed and headings with nothing under them are dropped, so the unedited template sends nothing.
2. Model profiles, `assets/prompts/models/*.toml`. Each holds a short system prompt that fixes habits of one model family (assistant phrasing, markdown in chat, language switching, emoji spam) plus quirks: whether the template supports a system role, native tool calling, JSON mode, context window, thinking tags to strip. The profile is picked by `llm.chat.profile` or by matching the model name. Files in `prompts/models/` override or add profiles.
3. Engine templates, `assets/prompts/engine/*.md`, embedded at build time. A file with the same name in `prompts/engine/` replaces one. Placeholders are `{{name}}`.

| Template | Used for |
|---|---|
| `core.md` | rules at the top of every reply prompt |
| `activation.md` | she opens a chat after a pause |
| `returning.md` | she was away and is reading old messages |
| `busy.md` | she has time for one quick answer before the phone goes down |
| `busy_later.md` | she only has time to say she is busy and will write back around `{{back}}` |
| `check_back.md` | she writes back as promised, `{{ago}}` after saying she was busy |
| `goodbye.md` | she has to go offline |
| `initiative.md` | she writes first |
| `reply.md` | last line of a reply prompt: answer the newest message, in the chat's language |
| `language.md` | last line of goodbye and initiative prompts when the chat's language is known |
| `flush.md` | the watcher discarded the working context |
| `compaction.md` | summary of the older part of a session (JSON) |
| `memory_extract.md` | memories from a transcript (JSON); `{{calendar}}` lists the dates of the week around it |
| `short_memory.md` | rewrite of the short memory; `{{today}}` is the local date |
| `user_profile.md` | update of her notes about a user (kept on their contact); also gets `{{calendar}}` |
| `people_extract.md` | the people named in a conversation, for the contact list (JSON; `{{known}}`: people she knows, `{{calendar}}`; `memory.md`, People after a conversation) |
| `describe_image.md` | description of a photo sent to her, for `llm.vision` |
| `novel.md` | novel chats: the scene she shares with the user, face to face, spoken lines (`{{user}}`, `{{scene}}`, `{{description}}`, `{{others}}`: who else is there, or that the user went quiet) |
| `novel_trip.md` | novel chats instead of `novel.md` while she and the user travel together (`{{user}}`, `{{scene}}`: where to, `{{how}}`: "by public transport", `{{left}}`: time left, `{{others}}`; `travel.md`) |
| `novel_greet.md` | novel chats: she greets someone who walked in without a word (`{{user}}`, `{{gap}}`) |
| `texting_in_person.md` | a phone chat: the person is standing right in front of her and texted anyway (`{{user}}`, `{{app}}`) |
| `novel_meet.md` | novel chats: first reply of a meeting, after time apart, with words said before she was there |
| `calendar_follow_up.md` | initiative to ask how something in the person's calendar went (`calendar.md`) |
| `event_plan.md` | she plans an event of her own (JSON): `{{slots}}` her free time as `S1`.., `{{people}}` who she could invite as `P1`.., `{{places}}`, `{{recent}}` what she already has, her persona, mood and hobbies (`life.md`, Her own events) |
| `event_invite.md` | initiative to invite someone to one of her events (`{{event}}`, `{{when}}`, `{{place}}`, `{{note}}`, `{{others}}`: who is coming, named as to a friend) |
| `event_before.md` | initiative to talk about one of her events coming up (`{{status}}`: the person is coming) |
| `event_after.md` | initiative to tell someone how one of her events went (`{{ago}}`, `{{outcome}}`, `{{others}}`: who was there) |
| `event_outcome.md` | how one of her events went, in her words, kept on the event (JSON) |
| `novel_close.md` | novel chats: last lines, so a walk or a gesture becomes a tool call instead of words |
| `avatar_touch.md` | novel chats: the user touched her avatar since her last line (`{{touches}}`: "Ana patted your head.") |

The appraisal and stance extraction instructions live in `oshi-emotion` and `oshi-stance`. A `stance_extract.md` file in `prompts/engine/` overrides the stance one.

## Reply prompt order

One system message, in this order (`oshi-runtime/src/prompt.rs`); empty sections are skipped:

1. model profile prompt (prepended by `ModelHandle::build_request`)
2. `core.md`
3. Who you are: personality
4. Right now: local date, time, season, current activity and what comes next, and the prompt of the block of her week she is in (`life.md`, Her week) (inside one of her activities: the activity, the part now with the minutes left, the parts still to come and when it ends; after one: a line about it for 45 minutes); "Your plans": her activities in the next two days, with a reminder to use `change_activity` when one moves (`life.md`, Activities); in a private chat with someone she invited, where they stand on it, and how her events of the last three days went (`life.md`, Her own events); a warning when she has to stop soon (in novel chats: when she has to go, and nothing about her phone); in private chats what the app shows of the person (online, away, last seen, and other apps where they are online; `life.md`, People's presence) and where they said they were going or where she saw them go (`novel.md`, Where they went); where she lives and how she gets around, when her home is set or she has `travel_time` (`travel.md`)
   Where you are: novel chats, `novel.md` with the scene name and description (`novel.md` in docs), or `novel_trip.md` while they travel there together; a phone chat with someone standing in front of her says so
5. How you feel: emotion description and guidance
6. Your recent days: short memory
7. About <user>: from their contact, what the owner set (who they are to her, how she knows them, other names, where they live, birthday with "today" or "tomorrow"), her notes, and the relationship description
8. Earlier in this conversation: compaction summary
9. Memories: recalled long memories with date, time and feeling
10. Elsewhere: the last messages with the same person on other apps in the last two hours
11. <user>'s plans: entries from their calendar, private chats only, with the `calendar` feature (`calendar.md`)
12. Your positions: related stances, plus the pushback reminder
13. Tool use: correction reminders from the watcher
14. Now: activation, returning, busy, busy later, check back, goodbye, initiative or flush cue (novel chats: `novel_meet.md` instead of activation and returning, `novel_greet.md` for someone who walked in; a calendar follow-up adds `calendar_follow_up.md`; an initiative about one of her events adds `event_invite.md`, `event_before.md` or `event_after.md`; a text from someone in front of her adds `texting_in_person.md`; touches on her avatar add `avatar_touch.md`), then `reply.md` or `language.md`, and `novel_close.md` in novel chats

The closing line names the language. `prompt::chat_language` guesses it with whatlang from the person's last messages (6, then 20, then the chat log). Unsure guesses only count when they match the user's `locale`; otherwise the line says "the language of the newest message". Small models follow the end of the prompt much better than the top, and without it 8B models drift into the persona's home language.

Then the conversation. User messages are tagged `[telegram · Sun 20:14]`, and `[webchat · 15:01 · typed right in front of you]` when the person stood in front of her in novel mode; in groups the sender name follows the tag. Consecutive messages from the same side are merged into one turn. A leading tag that the model imitates is stripped from the reply.

Models whose template has no system role get the system text folded into the first user message. Models without native tools get the tool list as text, before the engine text so the closing line stays last. Each tool gets a filled-in example call. Their calls are parsed from `<tool_call>` markup, from a tag named after the tool (`<recall_memory {...}>`, also without the `<` as Llama 3.1 8B writes it: `note_whereabouts>{...}</note_whereabouts>`), and each tool result ends with a line telling the model to answer the chat now.

`core.md` asks her to note where people say they are going with the whereabouts tool. In private chats the appraisal instructions get one more rule asking for `going` (`whereabouts::GOING_RULE`), the fallback for models that answer without calling it (Mistral Small 3.2 did, in every run). The rule says a question about a place, or about where she goes, is not where they are going: without it Mistral read "how long would it take you to get to the Colosseum?" as the person going there.

While the person has an open invite to one of her events, the appraisal gets a rule asking for `invite` (`Engine::invite_rule` in `life_events.rs`). The first wording ("add "invite": null, unless ...") made Mistral Small 3.2 answer `null` after "sure, I'd love to come"; putting the case first and null last fixed it in the live run. A line in "Right now" also reminds her to note their answer with `answer_invite`.

The tools line of `core.md` lists looking up how long a trip takes among the things her tools do. The `travel_time` description asks her to answer from its result instead of guessing.

The tools line of `core.md` also lists looking someone up. `look_up_person` answers with a short card about one contact, cut down by who is asking (`api.md`, Contacts). `send_message` has a `to` field meant to stay empty: when the model fills it with someone other than the person in the chat, she gets a plain line that she cannot write to them from here, or that they are not on any app.
