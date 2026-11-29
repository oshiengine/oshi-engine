# Watcher

The watcher is a set of cheap detectors. When one of them finds a problem it records an incident, and the incident decides the recovery. Incidents are logged, stored in the `incidents` table, published to admins as `watcher_incident` events and listed by `GET /v1/watcher/incidents`.

## Detectors

| Incident | Detector |
|---|---|
| `loop` | word n-gram (`repetition_ngram`) repeated `repetition_limit` times, the same line repeated, a run of one character, a short period repeating at the end; also a reply that repeats one of her last three replies (word overlap ≥ 0.85), checked in `turn.rs` |
| `artifact` | share of garbage (replacement chars, control chars, private-use, zero-width runs, stacked combining marks, script soup) above `artifact_ratio`. Long contexts on local GPUs tend to produce this |
| `template_leak` | chat-template tokens in the text (`<\|im_end\|>`, `<\|eot_id\|>`, `[INST]`, ...) |
| `too_long` | reply over `max_reply_chars` |
| `empty_reply` | nothing left after post-processing |
| `duplicate_tool_call` | the exact same call (name + canonical arguments) made again |
| `tool_flush` | the same call attempted `identical_call_flush_at` times (3) |
| `tool_spam` | more than `max_tool_calls_per_turn` calls in one turn |
| `malformed_tool_call` / `unknown_tool` | a call that could not be parsed or names no tool |
| `compaction_spam` | compaction requested too often for one chat |
| `memory_rejected` | a memory rewrite that looks broken |
| `provider_error` | the LLM server failed |

The stream monitor runs on every delta, so a loop is stopped while it is being generated instead of after `max_tokens`.

## Recovery

`recovery_for(kind, attempt, max_retries)`:

- loop: retry with lower temperature and an anti-repetition note, then flush;
- artifact: retry with lower temperature, then flush (a smaller context usually fixes it);
- template leak, too long: cut the text at the leak or a sentence end;
- empty reply: retry, with a larger output budget if the model ran out of tokens;
- context overflow from the server: shrink the context window used for this turn, flush, request a compaction and retry;
- repeated earlier reply: retry with a higher temperature and a note quoting what she already said, then flush; out of retries, the reply is sent anyway;
- beyond `max_retries`: abort the turn.

`plan_recovery` returns the real cut point for truncation; `recovery_for` alone does not know the text.

A flush drops the working context of the chat, keeps the last `fresh_context_messages`, adds the `flush.md` cue and retries.

## Tool calls

Every call goes through `ToolGuard::inspect`:

1. Auto-correction (`fixer.rs`) when `autocorrect_tools` is on: name matched case- and separator-insensitively, then by similarity (`tool_name_similarity`); arguments repaired (broken JSON, wrapped in `arguments`/`parameters`, encoded as a string), fields renamed to the closest property, types coerced, enum values matched, unknown fields dropped, defaults filled. Missing required fields are an error.
2. When a call was corrected, it runs, and a system note tells the model what was wrong so it uses the exact names next time. Corrections are counted per tool; after two, a reminder is added to the system prompt.
3. The first identical call runs. The second is blocked with a message saying the result is already above and something is wrong. At the third, the working context is flushed and the turn retried.
4. Past the per-turn limit, tools are disabled for the rest of the turn.

## Memory

`memory_guard::check_rewrite` rejects short memory and profile rewrites that are empty, too long, shrunk to under 35% of the old text, looping or garbage. `check_items` flags floods of near-duplicate memories. The old version is kept as `.prev`.
