# Updates and backups

## Automatic updates

Two switches, both in the settings UI (or the env file):

| Setting | Default | Covers |
|---|---|---|
| `modules.auto_update` | on | every installed module |
| `updates.auto` | off | the core (the `oshi` binary) |

Checks run every `updates.check_interval_hours`, first a few minutes after start. With a switch off, the UI and `oshi update check` still show what is available and the owner installs it by hand.

Both sections apply when saved. A new interval moves the next check at once (it is counted from the last check), and a new `registry_url`, `channel` or `github_repo` is used by the next lookup. The launcher reads `health_timeout_secs` and `keep_backups` when it waits for a new version.

## Compatibility

Each module release records the core versions it can run on: `engine` in its `oshi-module.toml` and in the store index (`engine = ">=0.4, <0.6"`).

A module only updates to a release whose `engine` range includes the running core. When the newest release needs a newer core, the module stays on the newest compatible release. `GET /v1/modules` and `oshi module list` show both: `store.compatible` is the newest release this core runs, `store.needs_core` the newest one that needs a newer core, with its range and the lowest core in it (`"core": "0.3.0"`, shown as "needs core 0.3.0").

Before a core update, every enabled module is checked against the new version (`ModuleManager::check_core`):

| Result | Meaning |
|---|---|
| `installed` | the installed version already accepts the new core |
| `store` | the store has a newer release for the new core; it is installed after the restart |
| `linked` | runs from a `--link` directory; never blocks, never held |
| `left_behind` | no release for the new core, or the store could not be read |

The store check follows the same rules as module updates: the release needs a build for this machine (or `any`), and prereleases count only for a prerelease core or a module already on a prerelease. Disabled modules are not checked. A module installed from a directory without `--link` has no store, so only its installed manifest counts.

`GET /v1/updates` returns the available release, the full check as `modules`, the modules left behind as `blocked_by` (`{"module", "installed", "needs", "status", "error"}`), and `auto_waits_for`, the ids the automatic update waits for.

With `updates.auto` on, the core update waits while any module is left behind. With `modules.auto_update` off it also waits for `store` modules, because nothing would install their new release after the restart. Each check logs the waiting modules and sends an `update_status` event with status `waiting`. Once every module can follow, the next check installs the core.

A manual update (`oshi update apply`, `POST /v1/updates/apply`) prints the modules it would leave behind and asks first; `--yes` skips the question. The API refuses with 409 unless the body has `{"confirm_left_behind": true}`. Confirmed modules are held: `enabled` turns false and `modules/<id>/state.json` gets `"held": {"core": "0.2.0", "since": "..."}`. The hold is written after the backup, so a rolled-back update also brings the modules back. If replacing the binary fails, the hold is undone.

A held module:

- is not started by the engine and cannot be enabled while its manifest rejects the running core;
- is updated by the next module check (`modules.auto_update`, also run right after start when a module is held, or `oshi module update`). When a release for the core is installed and connects, the module is enabled again and the hold is cleared. If the new release fails its health check, it is removed and the module stays held;
- is enabled again on start when its manifest accepts the running core, for example after the old binary was put back;
- loses the hold when the owner disables it, so an update does not turn it back on.

When the engine starts, an enabled module whose installed manifest does not accept the running core (a binary or image swapped by hand) is held the same way instead of started. Linked modules are left enabled; they fail to start with the engine mismatch in `last_error`.

## Restarts

An update is one of the two cases that restart the engine; the other is a changed env file. The launcher does the restart on its own. Module updates only restart that module's process, never the engine.

## Engine

Releases come from GitHub (`updates.github_repo`), built by `.github/workflows/release.yml`. Each release has `oshi-<arch>-<os>.tar.gz` holding only the `oshi` binary, and a checksum asset (`.sha256` or `SHA256SUMS`). Tags look like `v1.2.3`; tags with a dash are prereleases, which only the `beta` channel takes. Modules are released as separate store tarballs and updated by the module manager, not by the engine updater.

`oshi update apply`, the UI, or the automatic check when `updates.auto` is on runs:

1. download into `run/staged/`, verify the checksum (a release without one is refused), extract, run `oshi --version` on the new binary;
2. snapshot the database with `VACUUM INTO`, then back up the old binary, the snapshot, `oshi.toml`, `character/`, `memory/`, `prompts/`, `live2d/` when it is still there, and module state and settings into `backups/<UTC time>-pre-update-v<old>/` (mode 0700, with a `manifest.json`). `avatars/` and `runtimes/` are not backed up: a model can be 100 MB or more, every update would copy them again, and no update changes them, so a rollback finds them as they were;
3. hold the modules the update leaves behind (manual updates only, after confirmation);
4. replace the binary in place and write `run/update.json` (state `pending`);
5. exit with code 42.

`oshi serve` is a small launcher around the engine process. On code 42 it starts the new binary. If `run/update.json` is pending, it waits up to `updates.health_timeout_secs` for `GET /health` to report the new version. On success the marker is cleared and old backups are pruned to `keep_backups`. On failure, or if the new process exits, the launcher kills it, restores the binary and data from the backup and starts the old version. The launcher is the old binary already in memory, so a broken new version cannot break the rollback.

In Docker the new binary goes to `/data/bin/oshi` instead of replacing the one in the image, and the launcher runs whichever of the two is newer (`deployment.md`). Pulling a newer image updates the core the same way, with the same backup and health check.

`oshi update restore <dir>` restores a backup by hand (stop the engine first). Restore tries every part even if one fails and reports what failed. With `OSHI_CORE_DIR` set (Docker) the old binary goes to `<OSHI_CORE_DIR>/oshi`, since the image's own binary cannot be written; `deployment.md` has the steps. `prune` never deletes the backup a pending update points to.

### Rolling back below 0.16

0.16 moved avatars from `<data>/live2d/` to `<data>/avatars/` and `<data>/runtimes/cubism-core/`. From 0.17.1 the first start copies them and leaves `live2d/` alone; `live2d/.copied-to-avatars.json` lists what was copied. A later start with no update pending removes `live2d/`. An old model whose id is already taken under `avatars/` is copied as `<id>-legacy` instead of being dropped.

- A failed health check rolls back to 0.15 with `live2d/` untouched.
- Whether the pre-update backup holds `live2d/` depends on who made it. The 0.17.1 launcher makes it when a newer image is pulled, and it includes `live2d/`. A 0.15 engine that applies the update itself makes it with its own code, which leaves `live2d/` out.
- After `live2d/` is gone, restoring a backup that holds it (`oshi update restore`) brings it back. With a backup made by 0.15 itself, copy the models back by hand as in the next point. Models uploaded after the update are only under `avatars/` and stay there; 0.15 does not see them.
- 0.16.x and 0.17.0 moved the folder instead of copying it. A rollback from those to 0.15 finds models only under `avatars/`; copy `avatars/<id>/` back to `live2d/models/<id>/` and `runtimes/cubism-core/live2dcubismcore.min.js` to `live2d/core/` by hand.

## Modules

See `modules.md`: each module install or update is health-checked and rolled back to the previous version on failure.

## Database migrations

`oshi-store/src/migrations.rs` holds numbered steps tracked with `PRAGMA user_version`. Append steps; never change a shipped one. Because the pre-update backup holds the old database, a rollback also undoes the migrations of the failed version.
