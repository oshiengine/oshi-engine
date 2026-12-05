# Deployment

## Docker image

One image, `ghcr.io/oshiengine/oshi-engine:<tag>`, for every variant, built for amd64 and arm64 by the release workflow. Tags: the exact version (`0.6.0`), `major.minor` (`0.6`), `beta` for every release, and `stable` and `latest` for releases that are not prereleases.

- Entrypoint `oshi serve` (the launcher, under `tini`), data in the `/data` volume (`OSHI_HOME=/data`), API and UI on port 7420 (`OSHI_BIND=0.0.0.0:7420`). It runs as user `oshi` (uid 1000). The engine keeps its data directory at mode 0700, so only its own user can look inside, and writes the database and `oshi.toml` as 0600, on bare metal too.
- The image carries a local store under `/opt/oshi/store`: an `index.json` plus the tarballs of every first-party module of that release. On first start, the modules named in `OSHI_INSTALL_MODULES` (comma separated, or `all`) are installed from it into `/data/modules`, so a fresh deployment works offline. Each module is installed once per volume: one you remove later does not come back. Updates come from the online store.
- `OSHI_AUTO_INIT=1` (set in the image) turns an empty `/data` into an instance on first start, like `oshi init`: a small `oshi.toml`, the personality template, the default scenes, the owner user and an owner key in `/data/cli.key`. Everything else comes from the env file and the defaults. The settings UI then shows a one-time setup screen to create the owner login. It asks for a setup code, which the engine writes to the container log on every start until the first login exists:

  ```
  WARN No login exists yet. Open the settings UI and enter this setup code to create the owner login: K7QM-4XPA
  ```

  In Dokploy it is in the service's Logs tab; elsewhere `docker compose logs oshi-engine`. The code is also in `/data/run/setup-code`. It works once, so a stranger who finds a fresh instance first cannot claim it.

The CLI works inside the container with the owner key: `docker compose exec oshi-engine oshi status`. The health check runs `oshi health`.

## Compose files

Three files at the repository root. Dokploy deploys `docker-compose.yml` unless another compose path is set.

| File | Services and modules |
|---|---|
| `docker-compose.yml` (default) | `oshi-engine` with `webchat`, `novel` and `settings` installed |
| `docker-compose-lite.yml` | `oshi-engine` only. Manage it with the `oshi` CLI inside the container or through the API |
| `docker-compose-full.yml` | `oshi-engine` with every first-party module, plus SearXNG (`oshi-searxng`) and a headless Chrome (`oshi-browser`) for the browser module |

The three files use the same image and differ in `OSHI_INSTALL_MODULES` and the sidecars. The default file:

```yaml
services:
  oshi-engine:
    image: ghcr.io/oshiengine/oshi-engine:${OSHI_IMAGE_TAG:-stable}
    restart: unless-stopped
    env_file:
      - path: .env
        required: false
    environment:
      OSHI_INSTALL_MODULES: ${OSHI_INSTALL_MODULES:-webchat,webchat-themes,webchat-stickers,webchat-attachments,novel,settings}
    expose:
      - "7420"
    volumes:
      - oshi-data:/data

volumes:
  oshi-data: {}
```

`expose` keeps the port inside the Docker network for the reverse proxy. To reach it on the machine itself, add `ports: ["127.0.0.1:7420:7420"]`.

The full file needs `SEARXNG_SECRET` (`openssl rand -hex 32`). Its SearXNG gets a settings file from the compose file with the JSON format on, and the engine reaches both sidecars by service name. Only `oshi-engine` gets a domain.

Every service name starts with `oshi-`. Dokploy puts each service that has a domain on the shared `dokploy-network`, where its service name works as a host name for every other stack on the server. A plain `engine` or `searxng` would clash with other stacks there.

The LLM server is not part of any compose file. Point `OSHI_LLM__PROVIDERS__LOCAL__BASE_URL` at an existing server, or add an Ollama or llama.cpp service to the stack yourself.

To build the image from a checkout for this machine: `docker/build-local.sh` (tag `oshi-engine:local`), then set `OSHI_IMAGE_TAG=local` and change the image name, or retag it.

## Dokploy

1. Create a Compose service from the `oshiengine/oshi-engine` repository. Keep the compose path `./docker-compose.yml`, or pick the lite or full file.
2. In the Environment tab, paste `.env.example` and fill in what you need. Dokploy writes it to `.env` next to the compose file, and `env_file` passes it to the container.
3. In the Domains tab, add the main domain to the `oshi-engine` service on port 7420. To serve the chat, novel or settings UI on its own domain, add that domain to the same service and set the matching `OSHI_*_URL` variable (see [UI domains](#ui-domains)).
4. Deploy. Data lives in the named volume `oshi-data`, which Dokploy's volume backups can include.

Compose files up to 0.9.0 named the service `engine`. Before the first deploy of a newer compose file, open the Domains tab and move every domain from `engine` to `oshi-engine`; Dokploy refuses to deploy a domain whose service is not in the file. The data volume keeps its name, and the old container is removed on that deploy (`--remove-orphans`). With plain `docker compose`, run `docker compose up -d --remove-orphans` once after the update, or the old `engine` container keeps running next to `oshi-engine` on the same volume.

Do not bind-mount absolute host paths. Dokploy cleans them up on redeploy; use the named volume, or `../files/...` for files you want to edit on the host.

`dokploy/oshi-engine/` holds a template in the format of the Dokploy template store (`docker-compose.yml`, `template.toml`, `meta.json`, a logo). It creates the domain on port 7420 and prefills the environment. To use it before it is in the store, open a Compose service, go to Advanced, Import, and paste the base64 of the template, or copy the two files by hand.

## Env file

`.env.example` lists every setting the engine has. Most lines are commented out, because the normal place to change settings is the settings UI.

```sh
# Public address of this instance.
OSHI_PUBLIC_URL=https://oshi.example.com

# Optional separate domains for parts of the UI.
# OSHI_CHAT_URL=https://chat.example.com
# OSHI_NOVEL_URL=https://world.example.com
# OSHI_SETTINGS_URL=https://admin.example.com

# Everything below can be set in the settings UI instead. A value set here
# wins over the UI and shows as locked there.
# OSHI_LLM__PROVIDERS__LOCAL__BASE_URL=http://ollama:11434/v1
# OSHI_LLM__PROVIDERS__LOCAL__API_KEY=
# OSHI_LLM__CHAT__MODEL=qwen3-14b
# OSHI_LLM__EMBEDDING__MODEL=nomic-embed-text
# OSHI_CHARACTER__NAME=Oshi
# OSHI_CHARACTER__TIMEZONE=Europe/Rome
# OSHI_UPDATES__AUTO=false
# OSHI_MODULES__AUTO_UPDATE=true
# ...
```

Naming rules and precedence are in `configuration.md`. Changing the env file is one of the two cases that need a restart. In Docker the values reach the engine as container environment, so saving the Environment tab in Dokploy and redeploying does it. On bare metal the engine reads `<data>/.env` (or the file named by `OSHI_ENV_FILE`) itself, checks it every few seconds and restarts on its own when it changes.

Settings set here show as locked in the settings UI and are never written to `oshi.toml`. Remove the line and restart to manage the setting from the UI again.

Module settings have env names too: `OSHI_MODULE_<ID>__<KEY>`, for example `OSHI_MODULE_TELEGRAM__BOT_TOKEN`. A `-` in the module id becomes `_`. The value is read as the manifest declares the setting: text as is, `true`/`false` (also `1`/`0`, `yes`/`no`, `on`/`off`), numbers, and lists as TOML (`[1, 2]`) or comma separated text. These are locked in the module's settings form the same way. A value that does not fit the setting is logged and ignored.

## UI domains

The whole UI runs on one domain by default:

```
https://oshi.example.com/            chat
https://oshi.example.com/novel       novel mode
https://oshi.example.com/settings    settings
https://oshi.example.com/v1/...      API
```

A part is there when its module is installed and enabled (`webchat`, `novel`, `settings`). Without a chat module, `/` opens the settings.

Chat, novel and settings can each move to their own domain or subdomain. When `OSHI_CHAT_URL` (or `OSHI_NOVEL_URL`, `OSHI_SETTINGS_URL`) is set, requests whose host matches that URL serve only that part, at the root of the domain; the main domain keeps serving it at its path too. The engine reads the host from `X-Forwarded-Host`, else `Host`, so the reverse proxy must pass one of them through (Traefik in Dokploy does). The URLs can also be set in the settings UI and apply at once. The engine allows CORS between all configured domains on its own; the API stays reachable from every one of them at `/v1`. All domains point at the same `oshi-engine` service and port, so in Dokploy each is just another domain entry.

Behind a reverse proxy, login rate limits count per client address from the last `X-Forwarded-For` entry. That works when the proxy is the only way in; do not publish port 7420 to the internet next to the proxy.

## Updates in Docker

Modules update inside the volume, the same way as on bare metal.

For the core, the launcher runs the engine from `/data/bin/oshi` (`OSHI_CORE_DIR=/data/bin`), which the updater can replace, while the image's own binary (`/usr/local/bin/oshi`) stays read-only. On every start it compares the two and runs the newer one. Pulling a newer image (a Dokploy redeploy) therefore updates the core too: the launcher backs up the volume, copies the image's binary into `/data/bin` and runs the usual health check. If that fails, it rolls back and does not try that image version again. Both paths take the same pre-update backup, run the same health check and roll back the same way (see `updates.md`). No access to the Docker socket is needed.

The same works on bare metal: set `OSHI_CORE_DIR` and the launcher runs the engine from there.

### Restoring a backup in Docker

A failed update rolls back on its own. To go back to an older backup by hand, the engine must be stopped, so run the restore in a one-off container on the same volume:

1. List the backups: `docker compose exec oshi-engine oshi update backups`. Note the directory and the version in its name (`...-pre-update-v0.16.0`).
2. Stop the engine: `docker compose stop oshi-engine`.
3. Restore: `docker compose run --rm oshi-engine update restore /data/backups/<dir>` (the image's entrypoint is `oshi`, so the arguments replace `serve`). With `OSHI_CORE_DIR=/data/bin` (set in the image) the old binary goes to `/data/bin/oshi`; the image's own binary is never written.
4. Set `OSHI_IMAGE_TAG` to the backup's version (`0.16.0`) and start again: `docker compose up -d`. In Dokploy, set it in the Environment tab and redeploy.

Step 4 matters: the launcher runs the newer of `/data/bin/oshi` and the image's binary. On a newer image it takes the restored volume as an older install and updates it again, with a new backup and health check. An image of the backup's version, or older, keeps the restored core.
