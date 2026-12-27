# Brevity How-To Guide

This guide gives step-by-step instructions for deploying Brevity, connecting machines, granting container access, controlling browsers, evolving apps, and recovering data.

## Contents

- [Self-Host Brevity in Production](#self-host-brevity-in-production)
- [Create the First Tenant, User, and CLI Login](#create-the-first-tenant-user-and-cli-login)
- [Connect and Manage a Machine](#connect-and-manage-a-machine)
- [Give a Container Full Access to Files, Blobs, Database, and Machines](#give-a-container-full-access-to-files-blobs-database-and-machines)
- [Control a Running Browser Over CDP](#control-a-running-browser-over-cdp)
- [Expose Local Services and Desktop VNC](#expose-local-services-and-desktop-vnc)
- [Create and Evolve an App with Manifests](#create-and-evolve-an-app-with-manifests)
- [Host App Code Repositories with Git](#host-app-code-repositories-with-git)
- [Recover From Agent Mistakes](#recover-from-agent-mistakes)
- [Manage Users, Personal CLI Tokens, and Agent Scopes](#manage-users-personal-cli-tokens-and-agent-scopes)

## Self-Host Brevity in Production

Brevity ships three multi-arch container images on GHCR (`linux/amd64` and `linux/arm64`):

- `ghcr.io/malayh/brevity-postgres` (PostgreSQL 16, `pgvector`, and `pgBackRest`)
- `ghcr.io/malayh/brevityd` (HTTP API, WebSockets, gRPC, S3 gateway, and TLS PostgreSQL wire proxy)
- `ghcr.io/malayh/brevity-ui` (Tenant Web UI)

Brevity supports any S3-compatible object store (AWS S3, Backblaze B2, Cloudflare R2, MinIO, Wasabi, or Ceph RGW). Blobs and PostgreSQL backups can share one bucket or use separate buckets via `BREVITY_BACKUP_S3_*`.

### 1. Generate Secrets

Generate strong secrets before writing `docker-compose.yaml`:

```bash
openssl rand -hex 20
echo "brv_root_$(openssl rand -hex 24)"
openssl rand -hex 32
```

Use those three outputs for `POSTGRES_PASSWORD`, `BREVITY_ROOT_KEY`, and `BREVITY_MASTER_KEY`.

### 2. Configure DNS

Point these hostnames (or a wildcard `A` record `*.bv.example.com`) to your server IP:

- `ui.bv.example.com` (Tenant Web UI)
- `api.bv.example.com` (HTTP REST and WebSockets for PTY, VNC, and tunnels)
- `grpc.bv.example.com` (FUSE `brevity mount` and Machine reverse tunnels)
- `s3.bv.example.com` (S3 SigV4 gateway)
- `pg.bv.example.com` (optional direct TCP port `5433` for PostgreSQL clients)

### 3. Add Services to `docker-compose.yaml`

```yaml
services:
  caddy:
    image: caddy:2-alpine
    restart: unless-stopped
    ports:
      - "80:80"
      - "443:443"
      - "443:443/udp"
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy_data:/data
      - caddy_config:/config

  brevity-postgres:
    image: ghcr.io/malayh/brevity-postgres:1.4.0
    restart: unless-stopped
    environment:
      POSTGRES_USER: brevity
      POSTGRES_PASSWORD: REPLACE_PG_PASSWORD
      POSTGRES_DB: postgres
      BREVITY_BACKUP_S3_ENDPOINT: https://s3.region.example.com
      BREVITY_BACKUP_S3_BUCKET: my-backups-bucket
      BREVITY_BACKUP_S3_REGION: us-east-1
      BREVITY_BACKUP_S3_ACCESS_KEY: REPLACE_BACKUP_S3_KEY
      BREVITY_BACKUP_S3_SECRET_KEY: REPLACE_BACKUP_S3_SECRET
      BREVITY_BACKUP_S3_PATH: /brevity/pgbackrest
      BREVITY_BACKUP_S3_URI_STYLE: path
      BREVITY_PGBACKREST_STANZA: brevity
      BREVITY_PGBACKREST_RETENTION_FULL: "4"
    volumes:
      - brevity_pgdata:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U brevity -d brevity_control"]
      interval: 5s
      timeout: 5s
      retries: 20

  brevityd:
    image: ghcr.io/malayh/brevityd:1.4.0
    restart: unless-stopped
    depends_on:
      brevity-postgres:
        condition: service_healthy
    ports:
      - "5433:5433"
    environment:
      BREVITY_BIND_ADDR: 0.0.0.0:8080
      BREVITY_PGPROXY_BIND_ADDR: 0.0.0.0:5433
      BREVITY_S3_GATEWAY_BIND_ADDR: 0.0.0.0:9001
      BREVITY_FS_GRPC_BIND_ADDR: 0.0.0.0:50051
      BREVITY_DATABASE_URL: postgres://brevity:REPLACE_PG_PASSWORD@brevity-postgres:5432/brevity_control
      BREVITY_PG_ADMIN_URL: postgres://brevity:REPLACE_PG_PASSWORD@brevity-postgres:5432/postgres
      BREVITY_S3_ENDPOINT: https://s3.region.example.com
      BREVITY_S3_BUCKET: my-blobs-bucket
      BREVITY_S3_REGION: us-east-1
      BREVITY_S3_ACCESS_KEY: REPLACE_BLOBS_S3_KEY
      BREVITY_S3_SECRET_KEY: REPLACE_BLOBS_S3_SECRET
      BREVITY_BACKUP_S3_ENDPOINT: https://s3.region.example.com
      BREVITY_BACKUP_S3_BUCKET: my-backups-bucket
      BREVITY_BACKUP_S3_REGION: us-east-1
      BREVITY_BACKUP_S3_ACCESS_KEY: REPLACE_BACKUP_S3_KEY
      BREVITY_BACKUP_S3_SECRET_KEY: REPLACE_BACKUP_S3_SECRET
      BREVITY_BACKUP_S3_PATH: /brevity/pgbackrest
      BREVITY_BACKUP_S3_URI_STYLE: path
      BREVITY_FS_ROOT: /var/lib/brevity/fs
      BREVITY_GIT_ROOT: /var/lib/brevity/git
      BREVITY_RECOVERY_DIR: /var/lib/brevity/recovery
      BREVITY_PGBACKREST_STANZA: brevity
      BREVITY_PGBACKREST_BIN: pgbackrest
      BREVITY_PG_BIN_DIR: /usr/lib/postgresql/16/bin
      BREVITY_ROOT_KEY: REPLACE_ROOT_KEY
      BREVITY_MASTER_KEY: REPLACE_MASTER_KEY
      BREVITY_CORS_ORIGINS: https://ui.bv.example.com
      RUST_LOG: brevityd=info,tower_http=info
    volumes:
      - brevity_fs:/var/lib/brevity/fs
      - brevity_git:/var/lib/brevity/git
      - brevity_recovery:/var/lib/brevity/recovery
    healthcheck:
      test: ["CMD-SHELL", "curl -sf http://127.0.0.1:8080/healthz | grep -q '\"git\":\"ok\"'"]
      interval: 10s
      timeout: 5s
      retries: 20

  brevity-ui:
    image: ghcr.io/malayh/brevity-ui:1.4.0
    restart: unless-stopped
    depends_on:
      brevityd:
        condition: service_healthy
    environment:
      PORT: "6623"
      BREVITY_API_URL: https://api.bv.example.com
      BREVITY_GRPC_URL: https://grpc.bv.example.com

volumes:
  caddy_data:
  caddy_config:
  brevity_pgdata:
  brevity_fs:
  brevity_git:
  brevity_recovery:
```

Remove the `ports: ["5433:5433"]` block if you do not need direct external PostgreSQL wire access. Omit all `BREVITY_BACKUP_S3_*` variables to store PostgreSQL backups in the same S3 bucket as blobs.

### 4. Configure Caddy

Use explicit subdomains in `Caddyfile` so `caddy:2-alpine` obtains Let's Encrypt TLS certificates over HTTP-01:

```caddyfile
ui.bv.example.com {
	reverse_proxy brevity-ui:6623
}

api.bv.example.com {
	reverse_proxy brevityd:8080
}

grpc.bv.example.com {
	reverse_proxy h2c://brevityd:50051
}

s3.bv.example.com {
	reverse_proxy brevityd:9001
}
```

### 5. Start and Verify Health

```bash
docker compose up -d
curl -sf https://api.bv.example.com/healthz
```

Expected output:

```json
{"db":"ok","s3":"ok","fs":"ok","git":"ok"}
```

Schedule periodic `pgBackRest` backups with cron or Ofelia:

```bash
docker compose exec -u postgres brevity-postgres pgbackrest --stanza=brevity --type=diff backup
docker compose exec -u postgres brevity-postgres pgbackrest --stanza=brevity --type=full backup
```

## Create the First Tenant, User, and CLI Login

### 1. Create a Tenant and Owner User

Use `BREVITY_ROOT_KEY` to create your first tenant and human `owner` account:

```bash
export BREVITY_URL="https://api.bv.example.com"
export BREVITY_ROOT_KEY="brv_root_..."

curl -sf -X POST "${BREVITY_URL}/v1/tenants" \
  -H "Authorization: Bearer ${BREVITY_ROOT_KEY}" \
  -H "Content-Type: application/json" \
  -d '{"slug":"acme"}'

curl -sf -X POST "${BREVITY_URL}/v1/tenants/acme/users" \
  -H "Authorization: Bearer ${BREVITY_ROOT_KEY}" \
  -H "Content-Type: application/json" \
  -d '{"email":"you@example.com","password":"your-strong-password","role":"owner"}'
```

Tenant slugs must use 3 to 32 lowercase letters, digits, or single hyphens. Passwords must contain at least 8 characters.

Open `https://ui.bv.example.com` and sign in with that email and password.

### 2. Install the CLI and Log In Once

Install the latest `brevity` release binary with SHA-256 verification:

```bash
curl -fsSL https://raw.githubusercontent.com/malayh/brevity/main/scripts/install.sh | sh
```

Run interactive login:

```bash
brevity login
```

`brevity login` prompts for your API URL, gRPC URL, email, and hidden password. It mints a non-expiring, revocable personal CLI token (`brv_pat_...`) and selects your default tenant. It saves `url`, `grpc_url`, `tenant`, and `token` to `~/.config/brevity/config.toml` with mode `0600`. Your password is never saved.

Verify your saved login:

```bash
brevity auth status
```

All CLI commands now use the saved URL, gRPC URL, and default tenant automatically.

## Connect and Manage a Machine

### Connect a Personal PC (Fast Path)

After running `brevity login`, enroll your workstation and install its startup service with one command:

```bash
brevity machine setup
```

The wizard automatically creates a single-use join token, asks for an access profile (`full`, `custom`, or `none`), writes `~/.brevity/machine.toml`, enrolls the machine, and installs the background service:

- Linux: `~/.config/systemd/user/brevity-machine.service` (`systemctl --user enable --now`)
- macOS: `~/Library/LaunchAgents/dev.brevity.machine.plist` (`RunAtLoad` and `KeepAlive`)

Verify the machine is online:

```bash
brevity machine ls
brevity machine ping <machine-slug>
```

### Connect a Headless Linux Server

Mint a join token in the Web UI (`Machines` -> `Join tokens` -> `Mint join token`) or from your laptop:

```bash
brevity machine token create --name build-box --max-uses 1
```

On the remote server, run the installer and setup wizard with the join token (no human CLI login needed on the server):

```bash
curl -fsSL https://raw.githubusercontent.com/malayh/brevity/main/scripts/install.sh | sh
"$HOME/.local/bin/brevity" machine setup \
  --api-url https://api.bv.example.com \
  --grpc-url https://grpc.bv.example.com \
  --join-token brv_join_...
```

Enable lingering on headless Linux servers so the user service starts at boot before SSH login:

```bash
loginctl enable-linger "$USER"
```

### Connect Ephemeral Cloud Workers

Create a reusable ephemeral-only join token:

```bash
brevity machine token create \
  --name worker-pool \
  --ephemeral-only \
  --forced-tags worker,linux \
  --max-uses 100
```

Inside the worker container or VM entrypoint, initialize and run the daemon in the foreground:

```bash
brevity machine init --name "worker-${HOSTNAME}" --preset full --ephemeral \
  --api-url https://api.bv.example.com \
  --grpc-url https://grpc.bv.example.com

export BREVITY_JOIN_TOKEN="brv_join_..."
brevity machine daemon
```

When the worker stops, `brevityd` removes its machine record automatically.

### Pause or Remove a Machine Temporarily

To take a machine offline temporarily while keeping its enrollment:

- Linux (until next reboot): `systemctl --user stop brevity-machine.service`
- Linux (across reboots): `systemctl --user disable --now brevity-machine.service`
- macOS: `brevity machine service uninstall`

`brevityd` marks the machine `offline` immediately and rejects agent requests with `503 machine_offline`. Reconnect later with `systemctl --user enable --now brevity-machine.service` (Linux) or `brevity machine service install` (macOS).

To stay connected while blocking specific surfaces, edit `~/.brevity/machine.toml` (for example set `preset = "none"` or `enabled = false` on `[browser]`, `[exec]`, or `[fs]`) and hot-reload without restarting:

```bash
brevity machine reload
```

### Upgrade the CLI on an Enrolled Machine

Re-run the installer (it replaces the running binary atomically) and restart the daemon:

```bash
curl -fsSL https://raw.githubusercontent.com/malayh/brevity/main/scripts/install.sh | sh
systemctl --user restart brevity-machine.service
```

### Permanently Revoke a Machine

To invalidate a machine credential immediately and permanently:

```bash
brevity machine revoke <machine-slug>
```

Rejoining after a revoke requires a new join token.

## Give a Container Full Access to Files, Blobs, Database, and Machines

### 1. Mint a Scoped Agent Token

Agent tokens have no expiry by default unless you pass `--expires-in-hours`. Mint one token scoped to the apps, machines, and capabilities the container needs:

```bash
brevity token create \
  --agent ops-bot \
  --name ops-container \
  --apps '*' \
  --machines '*' \
  --caps db:migrate,db:write,direct:pg,blob:read,blob:write,direct:s3,fs:read,fs:write,code:read,code:write,machine:read,machine:exec,machine:fs:read,machine:fs:write,machine:tunnel,machine:screen:read,machine:screen:control,machine:clipboard,machine:lease
```

Save three fields from the JSON output:

- `token` (`brv_...`) for HTTP, CLI, FUSE mount, PostgreSQL wire proxy, and Machines
- `s3_access_key` (`brv_...`) for S3 SDKs (`AWS_ACCESS_KEY_ID`)
- `s3_secret_key` for S3 SDKs (`AWS_SECRET_ACCESS_KEY`)

Brevity shows raw secrets once. Agent tokens cannot create or revoke other tokens.

### 2. Mount the Whole Tenant Filesystem Inside a Container

Pass `BREVITY_URL`, `BREVITY_GRPC_URL`, `BREVITY_TOKEN`, and S3 credentials into the container. Omit `--app` on `brevity mount` to mount the entire tenant filesystem (one subdirectory per authorized app under `/workspace/<app>`):

```yaml
services:
  agent:
    image: ubuntu:24.04
    environment:
      BREVITY_URL: https://api.bv.example.com
      BREVITY_GRPC_URL: https://grpc.bv.example.com
      BREVITY_TOKEN: brv_...
      AWS_ENDPOINT_URL: https://s3.bv.example.com
      AWS_REGION: us-east-1
      AWS_ACCESS_KEY_ID: brv_...
      AWS_SECRET_ACCESS_KEY: ...
    devices:
      - /dev/fuse:/dev/fuse
    cap_add:
      - SYS_ADMIN
    security_opt:
      - apparmor:unconfined
    command:
      - /bin/bash
      - -lc
      - |
        mkdir -p /workspace /mnt/laptop
        brevity mount /workspace --grpc-url "$BREVITY_GRPC_URL" &
        brevity machine attach my-laptop --mount /mnt/laptop --services all --manifest-out /tmp/laptop.json &
        sleep 2
        exec your-agent-command
```

To mount a single app instead of all apps, pass `--app crm`.

### 3. Least-Privilege Sidecar FUSE Pattern

If your agent container must not hold `CAP_SYS_ADMIN` or `/dev/fuse`, run `brevity mount` in a dedicated sidecar container and share the mountpoint:

1. Bind-mount a host directory into the sidecar with `rshared` propagation and run `brevity mount /shared/workspace`.
2. Bind-mount the same host directory into the unprivileged agent container with `rslave` propagation.
3. The agent container reads and writes normal POSIX files without `CAP_SYS_ADMIN`.

If FUSE is unavailable (macOS, Windows, or restricted containers), use the HTTP CLI fallback instead:

```bash
brevity fs ls crm
brevity fs put crm notes/plan.md ./plan.md
brevity fs cat crm notes/plan.md
```

### 4. Access Database, Blobs, Code, and Machines Inside the Container

- **Database (direct PostgreSQL driver or `psql`):**
  ```bash
  export DATABASE_URL="postgresql://brevity:${BREVITY_TOKEN}@pg.bv.example.com:5433/crm?sslmode=require"
  psql "$DATABASE_URL" -c "SELECT now();"
  ```
- **Database (CLI or HTTP SQL):**
  ```bash
  brevity db schema crm
  brevity db query crm "SELECT * FROM contacts LIMIT 20"
  ```
- **Blobs (AWS CLI, `boto3`, or any S3 SDK):**
  Virtual bucket names map `<app>` and `<bucket>` as `<app>--<bucket>` (underscores in `<app>` become hyphens):
  ```bash
  aws --endpoint-url "$AWS_ENDPOINT_URL" s3 ls s3://crm--attachments/
  aws --endpoint-url "$AWS_ENDPOINT_URL" s3 cp report.pdf s3://crm--attachments/reports/report.pdf
  ```
- **Blobs (CLI):**
  ```bash
  brevity blob put crm attachments reports/report.pdf ./report.pdf
  brevity blob presign crm attachments reports/report.pdf --ttl-secs 900
  ```
- **Code (Git):**
  ```bash
  brevity repo ls
  brevity repo clone agents assistant /tmp/assistant
  ```
- **Machines (exec, shell, remote files, and tunnels):**
  ```bash
  brevity machine exec my-laptop -- uname -a
  brevity machine fs ls my-laptop
  brevity machine tunnel my-laptop --service ollama --local 127.0.0.1:11434
  ```

### Mount Files Directly From Your Own Laptop

After running `brevity login`, your personal `brv_pat_...` token works directly with `brevity mount` without creating an agent token:

```bash
brevity mount /tmp/workspace
brevity mount /tmp/remote-box --machine build-box
```

## Control a Running Browser Over CDP

Brevity exposes a machine browser over Chrome DevTools Protocol (CDP) through the reverse tunnel with zero open inbound ports.

### Option A: Install the Brevity Browser Extension (Recommended)

The Brevity Manifest V3 extension connects your browser to `brevity machine daemon` via Chrome Native Messaging. After one-time setup, Playwright, `agent-browser`, and Chrome DevTools MCP connect repeatedly with zero "Allow remote debugging" modals.

1. On your enrolled machine, install the extension files and Native Messaging manifests:
   ```bash
   brevity machine browser-ext install
   ```
2. Open `brave://extensions` (or `chrome://extensions`) in the browser profile you want agents to control.
3. Enable **Developer mode**, click **Load unpacked**, and select `~/.brevity/extension`.
4. Click the Brevity toolbar icon and verify the status shows **Connected**. You can also verify from the terminal:
   ```bash
   brevity machine browser-ext status
   brevity machine browser my-laptop --list
   ```
5. On the agent side (with an agent token holding `machine:tunnel`), start the local CDP proxy:
   ```bash
   brevity machine browser my-laptop --local-port 19222
   ```
6. Connect Playwright or `agent-browser` directly to `http://127.0.0.1:19222`:
   ```javascript
   import { chromium } from "playwright";
   const browser = await chromium.connectOverCDP("http://127.0.0.1:19222");
   const page = await browser.contexts()[0].newPage();
   await page.goto("https://example.com");
   await page.close();
   await browser.close();
   ```

Agent-created tabs open inside a dedicated non-focus-stealing **Brevity** window by default so your working window keeps keyboard focus. When the last CDP client closes, the extension detaches `chrome.debugger` and clears the browser debugging banner.

#### Humanized Browsing, Stealth Controls, and Zero-Tunnel `browse` Commands

The Brevity extension (`1.1.0+`) reduces bot detection automatically for both raw CDP clients and zero-tunnel `brevity machine browse` commands:

- **Popup toggles:** Open the Brevity toolbar popup to configure three switches. **Humanize CDP** suppresses persistent `Runtime.enable`, curves mouse paths, smooths wheel scrolls, and adds physical keystroke cadence. **Dedicated window** keeps agent tabs in a separate normal window. **Visual cursor** shows a live pointer arrow and click ripple.
- **Zero-tunnel Claude-style browsing:** Use `brevity machine browse` to load and read pages through isolated-world `chrome.scripting` with zero debugger attached during page load. Input actions attach `chrome.debugger` on demand and detach 4 seconds after the last action:
  ```bash
  brevity machine browse open my-laptop https://example.com
  brevity machine browse scroll-read my-laptop --tab 42 --steps 3
  brevity machine browse read my-laptop --tab 42 --mode interactive
  brevity machine browse click my-laptop --tab 42 --ref e12
  brevity machine browse type my-laptop --tab 42 --ref e15 "hello world" --enter
  brevity machine browse shot my-laptop --tab 42 -o page.png
  brevity machine browse close my-laptop --tab 42
  ```
- **Legacy `browser-harness` users:** Export `BH_TAB_MARKER=0` so `browser-harness` does not mutate `document.title` on controlled pages.
- **Upgrading an existing unpacked install:** Run `brevity machine browser-ext install`, then open `brave://extensions` or `chrome://extensions` and click **Reload** on **Brevity Browser Bridge**.

#### Multiple Browsers, Profiles, and the Pause Switch

- Install the extension in your everyday profile to reuse existing logins, or create a separate browser profile and load it only there.
- If you install the extension in multiple browsers or profiles, edit each **Browser label** in the extension popup (for example `brave-personal` or `chrome-work`). Optionally select **Set as default browser**.
- Agents select a specific browser with `brevity machine browser my-laptop --browser brave-work --local-port 19222`.
- Toggle **Pause agent access** in the extension popup at any time. Pausing detaches all active tabs immediately and returns `503 browser_paused` until you resume.
- If you run Brave or Chrome inside Flatpak on Linux, grant host-spawn permission (`flatpak override --user --talk-name=org.freedesktop.Flatpak <app-id>`) and place a `flatpak-spawn --host` wrapper inside the Flatpak `NativeMessagingHosts` directory.

### Option B: Start an Isolated Headless or Profile-Managed Browser

On headless Linux servers (or when you prefer no extension), configure `[browser]` in `~/.brevity/machine.toml` with `mode = "launch"` and reload:

```toml
[browser]
enabled = true
mode = "launch"
cdp_port = 9222
binary = "brave"
profile_dir = "~/.brevity/browser-profile"
headless = true
```

```bash
brevity machine reload
brevity machine browser my-laptop --local-port 9222
```

The daemon starts Chromium or Brave with `~/.brevity/browser-profile` and exposes standard `http://127.0.0.1:9222/json/version` and `ws_url`.

### Coordinate Multiple Agents With a Browser Lease

Acquire a TTL lease so two agents do not fight over the same browser:

```bash
brevity machine lease acquire my-laptop --surface browser --ttl 300 --reason "checkout flow"
brevity machine lease release my-laptop --surface browser
```

Other agents receive `409 machine_leased` on leased mutating surfaces until the lease expires or the holder releases it.

## Expose Local Services and Desktop VNC

### Forward Local TCP and Unix Socket Services

Declare services in `~/.brevity/machine.toml` on the machine and hot-reload:

```toml
[net]
enabled = true
allow_arbitrary_loopback = false

[[net.services]]
name = "ollama"
target = "127.0.0.1:11434"
protocol = "tcp"

[[net.services]]
name = "docker"
target = "unix:///var/run/docker.sock"
protocol = "unix"
```

```bash
brevity machine reload
```

Forward a declared service from any agent container or laptop:

```bash
brevity machine tunnel my-laptop --service ollama --local 127.0.0.1:11434
brevity machine tunnel my-laptop --service docker --local unix:///tmp/remote-docker.sock
```

If `allow_arbitrary_loopback = true` (included in `preset = "full"`), you can also tunnel any loopback port directly:

```bash
brevity machine tunnel my-laptop --remote 127.0.0.1:3000 --local 127.0.0.1:13000
```

### Enable Desktop Screen, VNC, and Clipboard

Start a local loopback VNC server on the machine:

- Wayland Linux: `wayvnc 127.0.0.1 5900`
- X11 Linux: `x11vnc -localhost -rfbport 5900 -forever`
- macOS: enable Screen Sharing in System Settings and grant Screen Recording and Accessibility permissions to `brevity`

Access the screen and clipboard from CLI or the responsive Tenant Web UI (`Machines` -> `Screen`, including fullscreen VNC with `Fit`/`1:1` scaling and mobile touch/keyboard controls):

```bash
brevity machine screen info my-laptop
brevity machine screen shot my-laptop --format png --max-width 1280 -o screen.png
brevity machine screen vnc my-laptop --local 127.0.0.1:5901 --view-only
brevity machine screen click my-laptop 640 360
brevity machine screen type my-laptop "hello"
brevity machine clipboard get my-laptop
brevity machine clipboard set my-laptop "copied text"
```

Grant `machine:screen:read` without `machine:screen:control` for read-only viewing. The daemon drops all keyboard, pointer, and cut-text frames in view-only mode.

## Create and Evolve an App with Manifests

Define each application schema, its blob buckets, and its filesystem directories in one `.brevity` TOML file:

```toml
version = 1

[app]
name = "crm"
description = "Customer records"

[[buckets]]
name = "attachments"

[[dirs]]
path = "notes"

[[dirs]]
path = "exports"

[[migrations]]
id = "0001_init"
up = """
CREATE EXTENSION IF NOT EXISTS pgcrypto;
CREATE TABLE contacts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    email TEXT NOT NULL UNIQUE,
    full_name TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
"""
```

Apply the manifest (idempotent):

```bash
brevity apply ./crm.brevity
brevity status crm
```

To evolve the schema later, append a new `[[migrations]]` block with a new `id` (for example `0002_add_stage`). Never edit an already-applied migration, because `brevityd` verifies migration checksums and rejects drift.

Open `https://ui.bv.example.com` on desktop or mobile to manage all tenant apps. Browse `Files` in Monaco, inspect `Blobs`, view `Database` tables in Grid, List, Kanban, Gallery, Calendar, Form, SQL, and ERD modes, browse and merge Git repos under `Code`, and manage `Machines`.

## Host App Code Repositories with Git

Declare bare Git repositories inside any `.brevity` manifest (see [example/agents.brevity](../example/agents.brevity)):

```toml
version = 1

[app]
name = "agents"

[[repos]]
name = "assistant"
default_branch = "main"
```

Apply the manifest, clone locally, and push changes with standard Git:

```bash
brevity apply example/agents.brevity
brevity repo clone agents assistant
cd assistant
echo "# Assistant" > README.md
git add README.md
git commit -m "initial commit"
git push -u origin main
```

To sync with GitHub or another external Git server, add a second local remote:

```bash
git remote add github git@github.com:you/assistant.git
git push github main
```

Grant agents `code:read` or `code:write` in their capability token. Brevity blocks force-push and branch deletion for agent tokens so agents cannot overwrite commit history.

## Recover From Agent Mistakes

PostgreSQL uses continuous WAL archiving to S3 via `pgBackRest`, so you can recover from bad `DELETE` or `UPDATE` writes without data loss.

### 1. Stop the Misbehaving Agent Immediately

Revoke the agent token:

```bash
brevity token ls
brevity token revoke <token-id>
```

Revocation evicts the auth cache, closes active `:5433` PostgreSQL wire sessions, and closes open `:50051` FUSE file handles immediately.

### 2. Inspect the Audit Trail

Find the exact UTC timestamp right before the bad write:

```bash
brevity audit tail --limit 50
```

### 3. Stage a Point-in-Time Recovery

Stage an app schema into `<app>__pitr_<short_id>` (omit `--app` to stage the full tenant database):

```bash
brevity recovery start --app crm --target 2026-12-11T14:00:00Z
brevity recovery status <job-id>
```

Wait until `status` is `ready`. Inspect rows in the staged schema returned in `staging_name`.

### 4. Promote or Discard

Promote swaps the staged schema into live production in one transaction and keeps the old schema under `<app>__pre_pitr_<short_id>` for rollback:

```bash
brevity recovery promote <job-id>
```

If you decide not to promote, remove the staged recovery:

```bash
brevity recovery cleanup <job-id>
```

Note: PITR covers PostgreSQL only. Blobs and filesystem files follow standard object and POSIX semantics.

## Manage Users, Personal CLI Tokens, and Agent Scopes

### Add Users to a Tenant

Tenant owners (or `BREVITY_ROOT_KEY`) can add more `owner` or `member` users to a tenant:

```bash
curl -sf -X POST "${BREVITY_URL}/v1/tenants/acme/users" \
  -H "Authorization: Bearer $(grep '^token' ~/.config/brevity/config.toml | cut -d'"' -f2)" \
  -H "Content-Type: application/json" \
  -d '{"email":"teammate@example.com","password":"strong-temp-password","role":"member"}'
```

### Switch Default Tenant in the CLI

If your account belongs to multiple tenants, switch your default tenant at any time:

```bash
brevity tenant ls
brevity tenant use acme
```

Override for a single command with `--tenant <slug>` or `BREVITY_TENANT=<slug>`.

### Audit and Revoke Personal CLI Tokens

Every `brevity login` creates one revocable `brv_pat_...` token named after your hostname. List and revoke old devices without changing your password:

```bash
brevity auth tokens ls
brevity auth tokens revoke <token-id>
```

### Scope Agent Tokens by App, Machine, and Tag

Limit each agent to the minimum access it needs:

- Single app, read-only database: `--apps crm --machines none --caps db:read`
- Specific machine only: `--apps '*' --machines my-laptop --caps machine:read,machine:tunnel`
- Tagged worker pool: `--apps '*' --machines tag:gpu --caps machine:read,machine:exec,machine:fs:read,machine:fs:write`
- Temporary token with expiry: add `--expires-in-hours 24` to `brevity token create`
