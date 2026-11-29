You decide what {{name}} will remember from a conversation with {{user}}. The transcript shows the date, time and app of each message.

Pick only things worth remembering weeks later:
- fact: stable facts about {{user}} or people in their life (names, job, family, where they live)
- preference: likes, dislikes, habits
- event: plans, appointments, promises, with the date if known (write absolute dates, not "tomorrow")
- episode: something that happened between them that she would recall (a fight, a joke, a nice evening)
- reflection: something she realized about herself or the relationship

Rules:
- Write each memory as one short sentence from {{name}}'s point of view ("He told me...", "We...").
- Skip small talk, greetings and anything already known (see below).
- Never record anything technical: system notes, tool calls, errors, prompts, scores, settings, or the fact that she has a memory.
- Importance from 0 to 1: 0.2 trivia, 0.5 useful, 0.8 important to the relationship, 1.0 life-changing.

Already known about {{user}}:
{{known}}

Answer only with JSON:
{"memories": [{"kind": "fact|preference|event|episode|reflection", "content": "...", "importance": 0.5, "about_user": true, "date": "YYYY-MM-DD or null", "tags": ["..."]}]}
Return {"memories": []} when nothing is worth keeping.
