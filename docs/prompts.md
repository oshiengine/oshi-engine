# Prompts

There are three kinds of prompt text.

1. The personality prompt, `character/personality.md`, written by the owner. `oshi init` copies a template from `assets/character/personality.example.md`.
2. Model profiles, `assets/prompts/models/*.toml`. Each holds a short system prompt that fixes habits of one model family (assistant phrasing, markdown in chat, language switching, emoji spam) plus quirks: whether the template supports a system role, native tool calling, JSON mode, context window, thinking tags to strip. The profile is picked by `llm.chat.profile` or by matching the model name. Files in `prompts/models/` override or add profiles.
3. Engine templates, `assets/prompts/engine/*.md`, embedded at build time. A file with the same name in `prompts/engine/` replaces one. Placeholders are `{{name}}`.

| Template | Used for |
|---|---|
| `core.md` | rules at the top of every reply prompt |
| `activation.md` | she opens a chat after a pause |
| `returning.md` | she was away and is reading old messages |
| `busy.md` | she answers during a planned offline period |
| `goodbye.md` | she has to go offline |
| `initiative.md` | she writes first |
| `flush.md` | the watcher discarded the working context |
| `compaction.md` | summary of the older part of a session (JSON) |
| `memory_extract.md` | memories from a transcript (JSON) |
| `short_memory.md` | rewrite of the short memory |
| `user_profile.md` | update of a user profile |
| `describe_image.md` | description of a photo sent to her, for `llm.vision` |

The appraisal and stance extraction instructions live in `oshi-emotion` and `oshi-stance`. A `stance_extract.md` file in `prompts/engine/` overrides the stance one.

## Reply prompt order

One system message, in this order (`oshi-runtime/src/prompt.rs`); empty sections are skipped:

1. model profile prompt (prepended by `ModelHandle::build_request`)
2. `core.md`
3. Who you are: personality
4. Right now: local date, time, season, current activity and what comes next; a warning when she has to stop soon
5. How you feel: emotion description and guidance
6. Your recent days: short memory
7. About <user>: user profile and relationship description
8. Earlier in this conversation: compaction summary
9. Memories: recalled long memories with date, time and feeling
10. Elsewhere: the last messages with the same person on other apps in the last two hours
11. Your positions: related stances, plus the pushback reminder
12. Tool use: correction reminders from the watcher
13. Now: activation, returning, busy, goodbye, initiative or flush cue

Then the conversation. User messages are tagged `[telegram · Sun 20:14]`; in groups the sender name follows the tag. Consecutive messages from the same side are merged into one turn. A leading tag that the model imitates is stripped from the reply.

Models whose template has no system role get the system text folded into the first user message. Models without native tools get the tool list as text and their calls are parsed from `<tool_call>` markup.
