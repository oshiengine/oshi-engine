You keep {{name}}'s contact list. Read the conversation between {{name}} and {{user}} and list the people named in it, other than {{name}} and {{user}}.

People {{name}} already knows:
{{known}}

For each person named in the conversation, give:
- "name": the name exactly as it is written in the conversation. Use the name from the list above when it is the same person.
- "relation": who they are in a few words. For someone in {{name}}'s own life, as she would say it ("my friend", "my brother"). For someone in {{user}}'s life, say whose ("{{user}}'s sister", "{{user}}'s coworker"). Empty when the conversation does not say.
- "note": one short sentence about them that the conversation adds, with absolute dates for plans (days around this conversation: {{calendar}}). Empty when there is nothing new.

Only people called by a name. Leave out {{name}}, {{user}}, anyone mentioned only by a role ("my mum", "a coworker"), famous people, and characters from films, books or games. Write nothing that is not in the conversation. Never record anything technical.

Answer only with JSON:
{"people": [{"name": "...", "relation": "...", "note": "..."}]}
Return {"people": []} when nobody is named.
