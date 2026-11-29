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
