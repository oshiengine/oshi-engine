# Updates and backups

## Engine

Releases come from GitHub (`updates.github_repo`), built by `.github/workflows/release.yml`. Each release has `oshi-<arch>-<os>.tar.gz` holding only the `oshi` binary, and a checksum asset (`.sha256` or `SHA256SUMS`). Tags look like `v1.2.3`; tags with a dash are prereleases, which only the `beta` channel takes. Modules are released as separate store tarballs and updated by the module manager, not by the engine updater.

`oshi update apply`, the UI, or the automatic check (`updates.auto`, every `check_interval_hours`) runs:

1. download into `run/staged/`, verify the checksum (a release without one is refused), extract, run `oshi --version` on the new binary;
2. snapshot the database with `VACUUM INTO`, then back up the old binary, the snapshot, `oshi.toml`, `character/`, `memory/`, `prompts/` and module state and settings into `backups/<UTC time>-pre-update-v<old>/` (mode 0700, with a `manifest.json`);
3. replace the binary in place and write `run/update.json` (state `pending`);
4. exit with code 42.

`oshi serve` is a small launcher around the engine process. On code 42 it starts the new binary. If `run/update.json` is pending, it waits up to `updates.health_timeout_secs` for `GET /health` to report the new version. On success the marker is cleared and old backups are pruned to `keep_backups`. On failure, or if the new process exits, the launcher kills it, restores the binary and data from the backup and starts the old version. The launcher is the old binary already in memory, so a broken new version cannot break the rollback.

`oshi update restore <dir>` restores a backup by hand (stop the engine first). Restore tries every part even if one fails and reports what failed. `prune` never deletes the backup a pending update points to.

## Modules

See `modules.md`: each module install or update is health-checked and rolled back to the previous version on failure. `modules.auto_update` updates modules on the same schedule as engine checks.

## Database migrations

`oshi-store/src/migrations.rs` holds numbered steps tracked with `PRAGMA user_version`. Append steps; never change a shipped one. Because the pre-update backup holds the old database, a rollback also undoes the migrations of the failed version.
