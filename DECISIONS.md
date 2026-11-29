# Decisions to review

Choices made while working through the roadmap without the owner at hand. Each entry says what was decided and why. Change any of them and the code follows.

## Process

- Releases: one tag per milestone, `v0.1.0` to `v0.8.0`, plain tags (not prereleases), so the stable channel sees them. The workspace version is bumped in the same commit series before the tag.
- Live tests and prompt tuning use OpenRouter (the key the owner provided). No local GPU is available on the build machine, so Ollama is not used for the 7B+ runs.
- `DECISIONS.md` lives at the repository root so it is reviewed with the code. It is not public documentation; the wiki is.

## Release pipeline and store

- The store index lives in a new public repository, `oshiengine/oshi-modules`, which is what the default `modules.registry_url` already pointed at.
- Deploy keys are disabled in the organization, so the engine workflow cannot push to the store repository. Instead of a personal token in a secret, the store repository pulls: each engine release uploads a `store.json` with its module entries, and `oshi-modules` rebuilds `index.json` from all releases twice an hour or on `gh workflow run sync`. No cross-repository secret exists.
- A module version keeps the artifacts of the first release that shipped it. Rebuilding an unchanged module in a later engine release does not change its checksum in the index; bump the module version to publish new code.
- Modules without a native binary (scripts, UI-only modules) are packaged once with target `any`, on the x86_64 runner.
- The release job fails when the tag does not match the workspace version, so a forgotten version bump cannot publish a binary that reports the old version.

## Env file and live settings (0.1)

- Env values go on top of `oshi.toml` with defaults filled in: `OSHI_EMOTION__BASELINE__JOY` changes only `joy`. An inline-table value replaces the whole table and locks every key in it.
- A save patches only what changed in the file the engine read, so a section set only in env (for example `llm.background`) is never written to `oshi.toml`. Hand edits to `oshi.toml` while the engine runs are overwritten by the next save.
- A save that tries to change a locked value is not refused: the locked part is ignored and listed in `locked_ignored`, and everything else is saved.
- When both are set, the long name wins over the short one (`OSHI_SERVER__BIND` over `OSHI_BIND`).
- `RUST_LOG` wins over `logging.level`.
- The bare-metal daemon checks the env file every 3 seconds and restarts when it changes.
- Changing the embedding model never mixes vector spaces: each memory row records the model it was embedded with, the index holds only the current one, and a backfill re-embeds the rest 64 at a time. Until it finishes those rows are missing from vector recall.
- Variables from the bare-metal `.env` are not passed to module processes. Modules keep the cleared environment and read their settings from the engine.

## Core updates and module compatibility (0.1)

- Linked dev modules (`--link`) count as compatible and are never held: no store release will ever arrive for them. On an incompatible core they stay enabled, do not start, and `last_error` says why.
- When the store cannot be read, a module counts as left behind. A wrongly held module comes back at the next check, while a wrongly updated core could break it.
- Directory installs without `--link` are judged by their installed manifest only. Once held, they come back only by reinstalling.
- Disabled modules are not checked. Disabling a held module drops the hold, so a later update does not turn it back on.
- Held modules keep running until the engine restarts for the update, so a failed apply causes no downtime.
- With `updates.auto` on and `modules.auto_update` off, the core also waits for modules that only have a compatible release in the store (`auto_waits_for`), so an unattended update never leaves them disabled.
- Store lookups for listings and checks time out after 10 seconds.
- No downgrades are made to find a compatible release.
- The manual API apply answers 409 with the list of modules unless the body has `"confirm_left_behind": true`; the CLI asks, `--yes` skips the question.
