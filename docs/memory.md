# Memory

Every platform shares one memory. There are three stores and one working context.

## Short memory

`memory/short.md`, at most `memory.short_memory_max_chars` characters. She reads it on every turn ("Your recent days" in the prompt). It holds what is going on in her life right now across everyone: recent events with dates, open threads, her state of mind, the people she talked to.

The background worker rewrites it after each consolidation (`maintain::rewrite_short_memory`, prompt `short_memory.md`). Writes go through `ShortMemory::write`, which sanitizes the text and asks the watcher (`memory_guard::check_rewrite`) to reject broken rewrites: empty, far too long, shrunk to under 35% of the old note, looping, garbage. The previous version is kept as `short.md.prev`. Owner edits use `write_manual`, which skips the shrink check.

## Long memory

Rows in the `memories` table with an embedding (`oshi_memory::LongMemory`). Each row stores:

- `kind`: episode, fact, preference, event, summary, reflection
- `content`: one sentence from her point of view
- `created_at`: when it happened (an extracted date, or the time of the conversation)
- `emotion`: her full `EmotionState` at that moment, taken from `emotion_log`
- `importance`, `tags`, platform, chat, recall counters

Recall is brute-force cosine over an in-process index rebuilt from SQLite at start. Scores blend similarity with importance. Embedders differ in range (`text-embedding-3-small` puts a right answer near 0.3 to 0.4, nomic near 0.6), so a memory also counts when it is at least 0.12 above the median similarity of all candidates, even under `recall_min_score`. Without an embedding model, recall falls back to word overlap. Memories stored while the embedder was down are embedded later (`Backfill` job). A new memory with similarity ≥ 0.95 to an existing one is dropped as a duplicate.

`embedding_model` holds the vector space of each row: the model name, plus `@<dimensions>` when vectors are cut. The index only holds rows of the current space. When `llm.embedding` changes in the settings, the engine swaps the embedder, rebuilds the index from the rows already in the new space and queues `Backfill`, which re-embeds the other rows 64 at a time until none are left. Until then those rows are missing from vector recall.

Recall happens two ways: automatically before each reply when `memory.auto_recall` is on (top `recall_top_k` above `recall_min_score`), and through the `recall_memory` tool when she tries to remember something. Recalled memories are shown with their date, time and how she felt.

## Contacts

Every person she knows has a contact (`contacts` table, `crates/oshi-store/src/contacts.rs`, engine side in `crates/oshi-runtime/src/contacts.rs`). A user has exactly one, with the same id as the user, made with the user. People who exist only in her life (her friend Sara, Ana's sister Giulia) are contacts without a user. A contact holds the name and other names, who they are to her, how she knows them, where they live (a place from `travel.md` or a few words), a birthday, the relationship numbers, her notes and where it came from (`source`: owner, her, told, user, migration).

Her notes about a person are the contact's `notes`, with the previous version in `notes_prev`. Consolidation rewrites a user's notes with the `user_profile.md` prompt and the watcher's rewrite check, as the profile file had it. The owner's edits skip the shrink check. Before 0.14 the notes lived in `memory/users/<user id>.md`; on start the engine copies each file into the contact and then moves it to `memory/users/migrated/`. A file whose user is gone stays where it is.

Memories tied to a person: a memory about a user carries their `user_id`. Other people are tied through `contact_memories`: after consolidation, each new memory that names a known person by a name or another name of at least three letters, as whole words, is tied to them. The owner can tie and untie by hand.

## People after a conversation

A private chat's consolidation also asks `people_extract.md` for the people named in it, other than her and the person she talks with. The engine checks the answer before anything is stored:

- the name must appear in a memorable message of the conversation, so a name the model made up is dropped;
- a role without a name ("mum", "my boss"), her name, their name, digits and names longer than four words are dropped;
- whether she or they named the person comes from where the name appears, not from the model. A name only in her own lines makes a contact of hers (`source: her`); a name the other person wrote is someone she was told about (`source: told`, `learned_from` that user). When that user is deleted with `keep_contact`, `learned_from_contact` points at their kept contact instead, and only the owner can ask about these people;
- notes and relations pass the sanitizer;
- at most 5 people per conversation and 3 new contacts.

A known person (same name or other name) gets the note as a dated line, once; when the notes get too long the oldest dated lines go first. Users are left alone here, their notes come from their own chats. Group chats add nobody.

## Working context and compaction

A chat session (`oshi-runtime/src/session.rs`) starts when she opens a chat after a pause and ends after `memory.session_idle_minutes` of silence. On activation she reads the unread messages plus at least the last `fresh_context_messages` (3).

While the session is open, every message stays in context. Compaction replaces the older part with a short first-person summary and keeps the last `keep_after_compaction` messages verbatim. It is triggered by:

- topic drift: `TopicTracker` compares the average embedding of the last `topic_window` user messages with the centroid of the earlier ones; below `topic_shift_threshold` the topic has changed;
- the `topic_changed` tool, when she notices it herself;
- the context window filling up (`context_budget_ratio`).

The watcher limits compactions per chat (`min_compaction_interval_secs`, `max_compactions_per_hour`). Each compaction also consolidates memory in the background.

## Consolidation

`background::consolidate_range` takes the memorable messages since the last consolidation and:

1. extracts memories (`memory_extract.md`), checks the batch for floods of near-duplicates, keeps the 6 most important, stores each item with the emotion she had at that time. The prompt gets her notes about the user and the 15 newest memories as "already known", and a calendar of the week so "saturday" becomes a date. A plan for later is stored at the time she heard it, with its date in the sentence. A memory that names the user stays theirs even when the model marks it as not about them;
2. updates her notes about the user (on their contact), then the people named in a private chat (see above), then ties the new memories to the people they name;
3. rewrites the short memory with a summary and the new items.

It runs every 20 messages, after a compaction, and when a session ends. If a user turned the `memory` feature off, only the short memory gets a summary line; nothing about them goes to long memory, their notes or the contact list.

## Deleting chats and people

`Engine::delete_chat` and `Engine::delete_user` (`crates/oshi-runtime/src/forget.rs`, routes in `api.md`) first drop the waiting jobs and the open session, so nothing writes back, then delete in one transaction (`oshi_store::forget`). A deleted chat takes the memories whose `chat_id` is that chat. A deleted person takes their chats, the memories whose `user_id` is theirs, their contact with her notes, the contacts she learned about in their chats, the homes of those contacts, old notes files and their opinions in the stance ledger. With `keep_contact` their contact stays as someone who is not a user, with the notes, the relationship, their home and the plans with them; the chats and the memories from them still go. Their messages in group chats are deleted too and taken out of running sessions, so a later compaction or consolidation of the group never sees them. Memories of a group chat with no `user_id` stay, since they cannot be told apart. Consolidation checks that its chat still exists after each model call and stops if it was deleted meanwhile. Short memory is not edited.

## Keeping system text out

Two layers, both required:

1. Structural. Engine text (watcher notes, goodbye cues, tool output, system prompts) is never stored as a chat message, or is stored with `Origin::Engine` / `Role::System`. Transcripts for memory prompts are built only from `StoredMessage::is_memorable()` messages.
2. Content. `oshi_memory::sanitize` strips thinking blocks, tool-call markup, chat-template tokens, lines like `[System ...]` or `System note:`, and redacts API keys and bot tokens. A memory item that mentions engine terms ("system prompt", "tool call", "stance ledger", ...) is rejected; in documents those lines are dropped, along with bold markers, heading marks and exact repeats of an earlier line.

The memory prompts also tell the model never to record anything technical.

How one of her own events went (`life.md`, Her own events) is engine-made too. It is kept on the event and shown in her prompt for three days, never written to memory; it reaches memory only through what she says about it in a chat.

## Photos and voice messages

A photo or voice message reaches her as text. The vision model's description and the transcript are perception: they are stored in the user's message (`[photo: ...]`, `[voice message, 12 s] ...`), so they enter context and memory like anything the person said. Both pass through `sanitize::clean` first (markup and secrets removed, flattened to one line, cut at 600 and 4000 characters). The vision prompt (`describe_image.md`) asks for a short neutral description with any visible text copied out. Stickers and photos she sends are stored in her own message as `[sticker 😂]` and `[photo: <album description>]`. When she types such a marker herself, it is taken out of the text and turned into a real sticker or photo when the tool is available.
