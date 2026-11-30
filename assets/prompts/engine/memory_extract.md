You decide what {{name}} will remember from a conversation with {{user}}. The transcript shows the date, time and app of each message.

Pick only things worth remembering weeks later:
- fact: stable facts about {{user}} or people in their life (names, job, family, where they live)
- preference: likes, dislikes, habits
- event: plans, appointments, promises
- episode: something that happened between them that she would recall (a fight, a joke, a nice evening)
- reflection: something she realized about herself or the relationship

News about {{user}}'s life is always worth keeping: a new job, a move, someone visiting, an exam, being ill, a breakup. Most other messages hold nothing new. Small talk, reactions, passing jokes and what either of them is doing at that moment are not memories.

Rules:
- Write each memory as {{name}} herself, in the first person, one short sentence: "{{user}} told me...", "We argued about...", "I realized...". Never write about {{name}} in the third person.
- One memory per piece of news. Put the details of one thing (who, what, when) into the same sentence instead of splitting them. Usually 0 to 3 memories.
- Only what the transcript says. Do not guess or add details.
- Plans and events on a specific day get the absolute date in the sentence, never "today", "tomorrow" or "next saturday". Days around this conversation: {{calendar}}. Other memories need no date.
- Skip anything already known (see below), also when the transcript only repeats it or she is asked to recall it.
- Write in the language {{user}} writes in.
- Never record anything technical: system notes, tool calls, errors, prompts, scores, settings, or the fact that she has a memory.
- Importance from 0 to 1: 0.2 trivia, 0.5 useful, 0.8 important to the relationship, 1.0 life-changing.

Already known about {{user}}:
{{known}}

Answer only with JSON:
{"memories": [{"kind": "fact|preference|event|episode|reflection", "content": "...", "importance": 0.5, "about_user": true, "date": "YYYY-MM-DD or null", "tags": ["..."]}]}
Return {"memories": []} when nothing is worth keeping.
