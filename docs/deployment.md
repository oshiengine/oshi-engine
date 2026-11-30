# Deployment

Status: design. The Docker image and the compose files are not built yet, see `ROADMAP.md`. Bare-metal use with `oshi init` and `oshi serve` works today, and so do the env file, the `OSHI_*` variables, the UI domains and CORS between them.

## Docker image

One image, `ghcr.io/oshiengine/oshi-engine:<tag>`, for every variant. Tags: `stable`, `beta`, and exact versions like `0.4.2`.

- Entrypoint `oshi serve` (the launcher), data in the `/data` volume (`OSHI_HOME=/data`), API and UI on port 7420 (`OSHI_BIND=0.0.0.0:7420`).
- The image carries a local store under `/opt/oshi/store` (an `index.json` plus module tarballs for `webchat`, `novel`, `settings` and the other first-party modules). On first start, the modules named in `OSHI_INSTALL_MODULES` are installed from it into `/data/modules`, so a fresh deployment works offline. Later updates come from the online store.
- First start initializes `/data` the same way `oshi init` does, using the values in the env file. The settings UI then shows a one-time setup screen to create the owner login. It asks for a setup code, which the engine writes to the container log on every start until the first login exists:

  ```
  WARN No login exists yet. Open the settings UI and enter this setup code to create the owner login: K7QM-4XPA
  ```

  In Dokploy it is in the service's Logs tab; elsewhere `docker compose logs engine`. The code is also in `/data/run/setup-code`. It works once, so a stranger who finds a fresh instance first cannot claim it.

## Compose files

Three files at the repository root. Dokploy deploys `docker-compose.yml` unless another compose path is set.

| File | Services and modules |
|---|---|
| `docker-compose.yml` (default) | `engine` with `webchat`, `novel` and `settings` installed |
| `docker-compose-lite.yml` | `engine` only. Manage it with the `oshi` CLI inside the container or through the API |
| `docker-compose-full.yml` | `engine` with every first-party module, plus the sidecar services some modules need (for example a headless browser for internet access) |

The three files use the same image and differ in `OSHI_INSTALL_MODULES` and the sidecars. The default file looks like this:

```yaml
services:
  engine:
    image: ghcr.io/oshiengine/oshi-engine:stable
    restart: unless-stopped
    env_file:
      - .env
    environment:
      - OSHI_INSTALL_MODULES=${OSHI_INSTALL_MODULES:-webchat,novel,settings}
    ports:
      - 7420
    volumes:
      - oshi-data:/data

volumes:
  oshi-data: {}
```

The LLM server is not part of any compose file. Point `OSHI_LLM__PROVIDERS__LOCAL__BASE_URL` at an existing server, or add an Ollama or llama.cpp service to the stack yourself.

## Dokploy

1. Create a Compose service from the `oshiengine/oshi-engine` repository. Keep the compose path `./docker-compose.yml`, or pick the lite or full file.
2. In the Environment tab, paste `.env.example` and fill in what you need. Dokploy writes it to `.env` next to the compose file, and `env_file` passes it to the container.
3. In the Domains tab, add the main domain to the `engine` service on port 7420. To serve the chat, novel or settings UI on its own domain, add that domain to the same service and set the matching `OSHI_*_URL` variable (see [UI domains](#ui-domains)).
4. Deploy. Data lives in the named volume `oshi-data`, which Dokploy's volume backups can include.

Do not bind-mount absolute host paths. Dokploy cleans them up on redeploy; use the named volume, or `../files/...` for files you want to edit on the host.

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

## UI domains

The whole UI runs on one domain by default:

```
https://oshi.example.com/            chat
https://oshi.example.com/novel       novel mode
https://oshi.example.com/settings    settings
https://oshi.example.com/v1/...      API
```

A part is there when its module is installed and enabled (`webchat`, `novel`, `settings`). Without a chat module, `/` opens the settings.

Chat, novel and settings can each move to their own domain or subdomain. When `OSHI_CHAT_URL` (or `OSHI_NOVEL_URL`, `OSHI_SETTINGS_URL`) is set, requests whose host matches that URL serve only that part, at the root of the domain; the main domain keeps serving it at its path too. The engine reads the host from `X-Forwarded-Host`, else `Host`, so the reverse proxy must pass one of them through (Traefik in Dokploy does). The URLs can also be set in the settings UI and apply at once. The engine allows CORS between all configured domains on its own; the API stays reachable from every one of them at `/v1`. All domains point at the same `engine` service and port, so in Dokploy each is just another domain entry.

Behind a reverse proxy, login rate limits count per client address from the last `X-Forwarded-For` entry. That works when the proxy is the only way in; do not publish port 7420 to the internet next to the proxy.

## Updates in Docker

Modules update inside the volume, the same way as on bare metal.

For the core, the launcher runs whichever binary is newer: the one in the image (`/usr/local/bin/oshi`) or the one the updater wrote to `/data/bin/oshi`. That keeps self-update, backup and rollback working without access to the Docker socket. Pulling a newer image (a Dokploy redeploy) also updates the core; the launcher then removes the older binary from the volume. Both paths take the same pre-update backup, run the same health check and roll back the same way (see `updates.md`).
