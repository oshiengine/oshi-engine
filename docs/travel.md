# Places and travel

She knows places (her home, her work, people's homes, places she was told about, made-up places) and can work out how long it takes to get from one to another, and how. Code: `crates/oshi-travel` (places, modes, distances, estimates, MOTIS URLs and answers, kept plans, which way she picks, the text her tool returns) and `crates/oshi-runtime/src/travel.rs` (files, lookups, the cache and the tool). Routes in `crates/oshi-api/src/routes/travel.rs`.

## Places

One TOML file per place in `<data>/character/places/<id>.toml`. The id is the file name, like scenes.

```toml
name = "Home"
kind = "real"                    # real | fictional
role = "home"                    # home | work, optional
address = "Via del Pigneto 30, Roma"
lat = 41.8886
lon = 12.5292
```

```toml
name = "The Prancing Pony"
kind = "fictional"
x = 400.0                        # metres east of the board's centre
y = -150.0                       # metres south
```

- A real place needs `lat` and `lon`; a made-up one needs `x` and `y`, at most 1000 km from the centre.
- `role = "home"` without `contact` is her home; `role = "work"` is her workplace. Saving a role on one place takes it from the place that had it.
- `role = "home"` with `contact = "<contact id>"` is that person's home (`api.md`, Contacts). A user's contact has the user's id, so files from before 0.14 that say `user` still load, and the API takes `user` too. Deleting the contact deletes the place; deleting a user keeps it only when their contact is kept. "Sara's flat" in a tool call finds the home of the contact named Sara, or called Sara by another name.
- `learned = true` marks a place the engine saved from an address she was told (below), at most 100 of them.
- A scene says where it is with `place = "<place id>"` (novel.md). Deleting a place clears it from its scenes.

Names find places in this order: the id; `home`, `my place`, `work`, `the office` and the like for her home and work; "Ana's place" for a person's home by display name; every word of a place's name in what was said ("the pony" finds The Prancing Pony); every word said in a place's name and address; a scene whose name matches, at a place. Words are folded (lowercase, no accents) and articles are dropped.

## Real places: Transitous

Real trips are looked up on a MOTIS 2 server, `travel.router_url`. The default is [Transitous](https://transitous.org/api/), which runs MOTIS on OpenStreetMap data and open timetables (GTFS) from many countries, with no key. One `GET /api/v6/plan` answers walking, cycling and driving (`direct`) and public transport (`itineraries`) together, so a trip costs one request. `GET /api/v1/geocode` turns a name or an address into coordinates. Owners can run their own MOTIS and point `router_url` at it (`allow_private` for a private address).

Transitous allows open-source, non-commercial use and asks for a User-Agent with the app, its version and a contact, attribution where routes or maps are shown (its [sources page](https://transitous.org/sources/) and OpenStreetMap), and to stay under about 720 route requests a day. So:

- requests go out as `OshiEngine/<version> (+https://github.com/oshiengine/oshi-engine)`;
- all requests together count against `travel.max_requests_per_day` (300), kept per UTC day in the settings table (`travel.requests`); past it, trips are guessed;
- one request runs at a time;
- answers are kept (`travel.plan.<from>><to>:<weekday>:<HHMM>`) per pair of points (rounded to about 10 m), local weekday and half hour, for `travel.cache_days` (14). A trip on a Tuesday at 09:10 reuses the answer for any Tuesday at 09:00 to 09:29, with the departures moved to that day. Walking, cycling and driving do not depend on the time, so any kept answer for the pair serves them when public transport is not wanted;
- the plan asks for the half hour starting at the slot (`searchWindow=1800`), and she gets the connection that leaves after the time asked and arrives first;
- the Places view and `GET /v1/travel` show the attribution.

The fetch follows the calendar's rules (`oshi_calendar::Fetcher`): no private addresses unless allowed (checked on IP literals, every redirect and in the resolver), `travel.fetch_timeout_secs`, answers up to 4 MB. Names from the server are cleaned and cut to 60 characters before they reach her.

Geocoding asks for 10 matches, with local names (towns in addresses are written the local way). A text with a house number asks for addresses only (the server otherwise fills the answer with bus stops on the same street). A leading English "the" is dropped ("The Colosseum" is a hotel in Japan). The matches are then sorted: every word of the name asked for ("Via Nomentana" in "Via Nomentana 20, Roma", since the server also returns other streets with a 20), then in a town named after a comma, then within 150 km of her home, then addresses and places before stops unless the text asks for a stop, then nearer to her home.

From the router's times: driving gets 20% for traffic plus 6 minutes to park, a taxi the same plus 6 minutes of waiting, a scooter the free-flow time plus 3 minutes, a bike 2 minutes to lock. Public transport counts from the time asked to arrival, so the wait for the first connection is in it. Ways the router does not return (a five-day walk, no road) are left out.

With lookups off (`travel.enabled = false` or an empty `router_url`), the day's allowance used up, or the router failing, real trips are guessed from the distance (below) and her answer says they are rough.

## Made-up places and guesses

Made-up places need no network: the path is the straight line on the board times 1.3, then per way:

| way | speed | added |
|---|---|---|
| walk | 4.8 km/h | |
| bike | 15 km/h | 2 min |
| car | 25 km/h, rising towards 80 on long trips (`25 + 55 (1 - e^(-km/30))`) | 6 min to park |
| taxi | as the car | 6 min waiting |
| scooter | 10% faster than the car | 3 min |
| public transport | 18 km/h, rising towards 100 (`18 + 82 (1 - e^(-km/60))`) | 12 min; only from 1 km |

The same table guesses real trips when there is no lookup, and the picker in novel mode uses it for "about 12 min". A trip between a real and a made-up place does not exist; she is told so in plain words.

## Ways to travel

`character.travel` says what she has: `bike`, `car`, `motorbike` (a scooter or a motorbike) and `transit_pass`. Walking, public transport and taxis are always there. She would usually take:

- walking, when the walk is 15 minutes or less;
- else the lowest of: walking × 1.4, bike × 1.15, her car or scooter, public transport (+3 minutes without a pass), a taxi + 30 minutes.

Long trips come out as trains or planes through public transport when the timetables have them.

## Her tool

`travel_time {to, from?, mode?, depart_at?}` is an engine tool in every chat for people with the `travel` feature (off by default, like `browser`, since a call may ask an outside server). Its description names up to 15 places she knows, home and work first; `mode` lists her ways.

- `to` and `from` are names as above, or an address. `from` defaults to where she is now: her scene's place in novel mode, the place of the block of her week she is in, her workplace during work or study blocks, else home.
- An unknown name is looked up as an address when the trip is in the real world and saved as a learned place, so the next question finds it without a lookup.
- `depart_at` is a time of day (`18:30`, `6pm`) or RFC 3339 up to 14 days ahead; earlier than now means now. A time the clocks skip (02:30 on the night they go forward) means the time an hour later.
- People's homes follow the contact rules (`api.md`, Contacts). The description names only the homes the person in the chat may hear of: her own people's, their own, and those of people they told her about. A home they may not know is answered with "You do not know where Ana lives" (or "You do not know where ... is" for someone they do not know of), and the name is never looked up as an address. The same holds for a place in `start_activity` and for whereabouts. `POST /v1/travel/route` sees every home with a key that has `users:read`, and her own people's otherwise.

She reads a few lines, fastest first:

```
From Home (Via del Pigneto 30, Roma) to Colosseum, Rome (about 3.1 km in a straight line), leaving at 15:00:
- by public transport: 12 min (metro MEC from Pigneto at 15:02; no change)
- by taxi: 14 min
- on foot: 52 min
You would usually go by public transport. Pick one way and say it in your own words.
```

With the longest ride when it is not the first ("metro MEB1 from Bologna at 09:09, then high-speed train FR 9620; 1 change"), a line saying the times are rough guesses, or why she cannot go a way she asked for. Errors are sentences she can repeat ("You do not know where "Rivendell" is. Ask where it is.").

The same work is `Engine::journey(TripRequest)` for the engine itself (the Activities milestone will cut "20 minutes walking there" out of it), `POST /v1/travel/route` and `oshi travel route`.

A block of her week can be at a place (`life.md`, Her week). With `commute_from_place` its commute is the trip between her home and that place with her means, worked out when the week is saved, like the trips of an activity: made-up places need no network, real ones use a kept route or a lookup that gives up after 6 seconds and falls back to the distance guess. The minutes are stored on the block, so her plan never waits for the network. A block at her home has no commute.

When her home is set or the tool is offered, "Right now" says where she lives and how she gets around ("You live at Via del Pigneto 30, Roma. You get around on foot and by public transport (you have a pass), and take a taxi when you need one.").

## Novel mode

Scenes at places apart take time to reach (novel.md, Trips). Moves use `TravelMeans::ON_FOOT` for the user (walking, public transport, taxi), `go_to` her means; trips under `travel.novel_min_minutes` stay instant.

## Settings UI

Places (`#places`): the list (hers, people's homes, other places, places she was told about), a map or a board, and a route tester.

- Real places: search an address (one lookup) and pick a match, or click the map to put the pin. The map uses `travel.map_tiles_url`, OpenStreetMap's tiles by default, with their attribution; the settings part's content policy allows only that tile host.
- Made-up places: click the board to put one, drag pins to move them (saved on release). Picking a place draws lines to every other one with the distance and the walking time.
- Each place sets its role, whose home it is, and which scenes are there.
- "Try a route" shows what her tool answers, as her or as someone without a vehicle, with the way she would take marked and the text she reads.

## CLI

```
oshi place list | show <id> | remove <id>
oshi place add --name Home --address "Via del Pigneto 30, Roma" --role home   # looked up when --lat/--lon are missing
oshi place add --name "The Prancing Pony" --x 400 --y -150
oshi place scene <scene id> <place id>
oshi travel route <to> [--from <place>] [--mode walk] [--at 18:30] [--json]
oshi travel find "<text>"
oshi travel usage
```
