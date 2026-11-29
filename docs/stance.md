# Stance ledger

LLMs agree too easily. The stance ledger makes her commit to an opinion and keep it for a while.

## Flow

Before each reply, the stance pass (`oshi-runtime/src/stance_pass.rs`) runs in three steps:

1. `invites_opinion` checks the newest user message for opinion questions, claims, proposals and pushback. Small talk and news about the user's own life skip the model calls; earlier positions on the same subject are still shown.
2. The background model pulls up to three neutral statements out of the message (`extraction_instructions`).
3. A second call rates each statement from 0 (fully disagree, "no") to 10 (fully agree, "yes") with only her personality and mood (`rating_instructions`). This call never sees the user's message, so "admit it" or "everyone knows" cannot bend the score.

All of this happens before the reply is written.

`StanceLedger::rate` then:

- finds a matching earlier entry for the same user (cosine on embeddings, or word overlap without them);
- if the match is locked, keeps the old score, counts a challenge and returns `Locked`;
- if the match has expired, records a revision with the new score and a new lock;
- otherwise creates a new entry.

The reply prompt lists the related positions with their scores, reasons and remaining lock time. When `pushback_detected` sees the user pushing ("admit it", "you're wrong", "just agree", "but you said"...) against a locked position, a firm reminder is added: she can explain herself or soften her tone, but she does not flip.

## Lock timer

```
e    = |score - 5| / 5                        extremity, 0..1
lock = base_lock_minutes
     × (0.5 + 3.5·e²)                         strong opinions last longer
     × (0.6 + 0.8·stubbornness)               character trait
     × emotion_modifier                       mood at rating time
clamped to [min_lock_minutes, max_lock_hours]
```

`emotion_modifier` is `oshi_emotion::stubbornness_modifier`: anger, stress, disgust and arousal make her more stubborn, joy and affection less (0.5 to 2.5). With defaults a 5/10 locks for 2 hours and a 0 or 10 for about 16 hours.

## File

`memory/stances.json`, written atomically:

```json
{"version": 1, "entries": [{"id": "...", "user_id": "...", "statement": "...", "kind": "affirmation",
  "score": 2, "reason": "...", "emotion": "clear anger; rested", "rated_at": "...", "locked_until": "...",
  "challenges": 1, "platform": "telegram", "revisions": [], "embedding": "<base64 f32 LE>"}]}
```

A corrupt file is moved to `stances.json.corrupt-<unix time>` and the ledger starts empty. The owner can list and delete entries with `oshi memory stances` or the settings UI.

Ratings never reach memory as numbers: the sanitizer rejects "agreement score" and similar terms.
