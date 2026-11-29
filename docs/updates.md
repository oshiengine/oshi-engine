# Updates and backups

## Automatic updates

Two switches, both in the settings UI (or the env file):

| Setting | Default | Covers |
|---|---|---|
| `modules.auto_update` | on | every installed module |
| `updates.auto` | off | the core (the `oshi` binary) |

Checks run every `updates.check_interval_hours`, first a few minutes after start. With a switch off, the UI and `oshi update check` still show what is available and the owner installs it by hand.

## Compatibility

Each module release records the core versions it can run on: `engine` in its `oshi-module.toml` and in the store index (`engine = ">=0.4, <0.6"`).

- A module only updates to a release whose `engine` range includes the running core. When the newest release needs a newer core, auto-update stays on the newest compatible release, and the UI shows the newer one as "needs core X".
- Planned: core auto-update waits until every enabled module has a release that supports the new core. A manual core update lists the modules it would leave without a compatible release, and those modules are disabled until a compatible release exists.

Today module updates already pick only compatible releases (`StoreModule::best_release`). The core-side check and the "needs core X" display are on the roadmap.

## Restarts

An update is one of the two cases that restart the engine; the other is a changed env file. The launcher does the restart on its own. Module updates only restart that module's process, never the engine.

## Engine

Releases come from GitHub (`updates.github_repo`), built by `.github/workflows/release.yml`. Each release has `oshi-<arch>-<os>.tar.gz` holding only the `oshi` binary, and a checksum asset (`.sha256` or `SHA256SUMS`). Tags look like `v1.2.3`; tags with a dash are prereleases, which only the `beta` channel takes. Modules are released as separate store tarballs and updated by the module manager, not by the engine updater.

`oshi update apply`, the UI, or the automatic check when `updates.auto` is on runs:

1. download into `run/staged/`, verify the checksum (a release without one is refused), extract, run `oshi --version` on the new binary;
2. snapshot the database with `VACUUM INTO`, then back up the old binary, the snapshot, `oshi.toml`, `character/`, `memory/`, `prompts/` and module state and settings into `backups/<UTC time>-pre-update-v<old>/` (mode 0700, with a `manifest.json`);
3. replace the binary in place and write `run/update.json` (state `pending`);
4. exit with code 42.

`oshi serve` is a small launcher around the engine process. On code 42 it starts the new binary. If `run/update.json` is pending, it waits up to `updates.health_timeout_secs` for `GET /health` to report the new version. On success the marker is cleared and old backups are pruned to `keep_backups`. On failure, or if the new process exits, the launcher kills it, restores the binary and data from the backup and starts the old version. The launcher is the old binary already in memory, so a broken new version cannot break the rollback.

In Docker the new binary goes to `/data/bin/oshi` instead of replacing the one in the image, and the launcher runs whichever of the two is newer (`deployment.md`). Pulling a newer image updates the core the same way, with the same backup and health check.

`oshi update restore <dir>` restores a backup by hand (stop the engine first). Restore tries every part even if one fails and reports what failed. `prune` never deletes the backup a pending update points to.

## Modules

See `modules.md`: each module install or update is health-checked and rolled back to the previous version on failure.

## Database migrations

`oshi-store/src/migrations.rs` holds numbered steps tracked with `PRAGMA user_version`. Append steps; never change a shipped one. Because the pre-update backup holds the old database, a rollback also undoes the migrations of the failed version.
