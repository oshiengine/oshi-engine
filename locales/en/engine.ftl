# Messages the engine itself may show to people on a platform.
# The character's own words always come from the LLM, never from here.

engine-unknown-user = This chat is private. Ask the owner to add you.
engine-pending-user = Your request was sent to the owner. You will be able to chat once it is approved.
engine-feature-disabled = This feature is turned off for your account.
engine-link-done = Done: this account is now linked to { $name }.
engine-link-already = This account is already linked to { $name }.
engine-link-invalid = That code is not valid or has expired.
engine-link-too-many = Too many wrong codes. Try again in an hour.
engine-link-confirm = Link this account to { $name }? Your chats here will move to { $name }, who can then read them. Reply yes to link, anything else to cancel.
engine-link-yes = yes
engine-link-cancelled = Not linked.
engine-link-taken = This account already belongs to someone. Only an admin can move it, in the settings.
engine-error-generic = Something went wrong on the server. Try again in a moment.

# Chat commands: the /help answer and the platform command menus
engine-help-title = Commands:
engine-help-footer = Anything else you write goes to { $name }.
engine-command-help = List the commands
engine-command-link = Link this account with a code from the web chat or the settings
engine-command-link-args = <code>

# Novel mode: what someone sees after speaking when she cannot hear them
engine-novel-not-here = { $name } is not here. Your words wait until you meet.
engine-novel-asleep = { $name } is asleep. Your words wait until { $name } wakes up.
engine-novel-on-the-way = You are still on your way to { $place }. Your words wait until you meet { $name }.

# Why a running module says its service refuses it (oshi status, doctor, settings UI)
engine-module-failing = The service behind this module does not work
engine-module-failing-token-conflict = Another instance is using this bot token
engine-module-failing-webhook-set = A webhook is set for this bot token, so messages go to another server
engine-module-failing-auth-failed = The service refused the token or password

# First start and web UI serving
engine-setup-code = No login exists yet. Open the settings UI and enter this setup code to create the owner login: { $code }
engine-ui-none = No web UI is installed. Install the settings UI with `oshi module install settings`.
engine-ui-off = The web UI is turned off (server.serve_ui).
engine-ui-missing = This part of the UI has no built files. Build it and reload the page.
engine-ui-not-found = Not found.

# API error titles
api-error-unauthorized = Missing or invalid API key.
api-error-forbidden = This API key is not allowed to do that.
api-error-not-found = Not found.
api-error-invalid = The request is not valid.
api-error-conflict = That already exists.
api-error-rate-limited = Too many attempts. Wait a few minutes and try again.
api-error-unavailable = The service is not available right now.
api-error-internal = Internal error.

# Presets for the blocks of her week (settings UI and `oshi life block presets`)
engine-preset-full-time-job = Full-time job
engine-preset-part-time-job = Part-time job
engine-preset-side-hustle = Side hustle
engine-preset-school = School or university
engine-preset-shift-work = Shift work
engine-preset-gym = Gym
engine-preset-classes = Classes
engine-preset-family-time = Family time
engine-preset-free-time = Free time
engine-preset-sleep = Sleep

# Her calendar feed: the reader's own answer to an event she invited them to
engine-event-feed-yes = You are coming.
engine-event-feed-no = You said you cannot come.
engine-event-feed-maybe = You said maybe.
engine-event-feed-invited = You are invited.
