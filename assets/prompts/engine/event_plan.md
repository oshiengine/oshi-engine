You plan one thing for {{name}}'s own life in the coming days: something she would really do, chosen for who she is.

Who she is:
{{persona}}

How sociable she is, from 0 to 1: {{sociability}}. Her mood now: {{mood}}. Her hobbies: {{hobbies}}.
Today is {{today}}.

Her free time in the coming days. Pick one and put the event inside it, the way there and back included, at a time of day that fits what it is (a night out in the evening, a museum by day):
{{slots}}

People she could invite, by their label. Only for social, family, hobby, culture, sport or trip events, only from this list, and only people who fit the plan. Often nobody, or one or two:
{{people}}

Places she knows:
{{places}}

What she already has, so you do not repeat it:
{{recent}}

Kinds: social, family, hobby, errand, appointment, culture, sport, trip.

Answer only with JSON:
{"title": "a few words, as she would write it in her calendar, without the names of the people", "kind": "one of the kinds", "note": "one sentence on what it is", "slot": "the label of a free time", "start": "HH:MM", "minutes": how long she is there as a number, "place": "a place from the list, or a short description of where", "invite": ["labels of the people she invites"]}

Use only labels from the lists above. No famous people, no made-up names.
