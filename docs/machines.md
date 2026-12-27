# Brevity Machines

Brevity Machines extends Brevity from storage to a fleet of connected Linux and macOS machines. Each machine runs `brevity machine daemon` and dials out over a reverse gRPC tunnel to `brevityd` on port `50051`. Agents access machine files, shell commands, local TCP or Unix services, browser CDP, desktop screens, and clipboards. All machine traffic shares the existing Brevity HTTP, WebSocket, and gRPC endpoints.

## Architecture and Ports

Machines require no open inbound ports and no extra server ports on `brevityd`.

| Surface | Transport | Port |
| --- | --- | --- |
| Machine reverse tunnel | gRPC `MachineService::Session` | `50051` |
| Machine FUSE mount | gRPC `FsService` with `x-brevity-machine` metadata | `50051` |
| Machine management, exec, FS HTTP, screen shot and input, clipboard, leases | HTTP REST | `8080` |
| Interactive PTY, TCP and Unix tunnels, VNC stream | WebSocket | `8080` |

## Authentication and Enrollment

1. A human tenant user (`owner` or `member`) or root admin creates a join token (`brv_join_...`). Agent tokens cannot create or list join tokens.
2. The machine calls `POST /v1/machines/enroll` with the join token and receives a machine-only credential (`brv_mach_...`).
3. Persistent machines save the credential to `~/.brevity/machine-credentials.toml` with mode `0600`. Ephemeral machines keep the credential in memory and write no credential file.
4. Machine credentials authenticate only `MachineService::Session`. They hold zero database, blob, filesystem, or admin access.
5. Agents access machines with standard scoped agent tokens (`brv_...`). Control which machines a token can access with `--machines inherit_apps|*|m1,m2|tag:gpu|none` and machine capabilities (`machine:read`, `machine:fs:read`, `machine:fs:write`, `machine:exec`, `machine:tunnel`, `machine:screen:read`, `machine:screen:control`, `machine:clipboard`, `machine:lease`).

## Personal PC Setup

Install the CLI, log in once, and run the interactive setup wizard:

```bash
curl -fsSL https://raw.githubusercontent.com/malayh/brevity/main/scripts/install.sh | sh
brevity login
brevity machine setup
```

`brevity machine setup` auto-mints a single-use join token using your saved CLI login, or accepts `--join-token` on servers without a human login. It prompts for access surfaces, validates `machine.toml`, enrolls the machine, and installs the startup service.

You can also run the manual steps:

```bash
brevity machine token create --tenant acme --name laptop-join --max-uses 1

brevity machine init --name my-laptop \
  --api-url https://brevity.example.com \
  --grpc-url https://grpc.brevity.example.com

brevity machine test
brevity machine join --join-token brv_join_...
brevity machine service install
```

`brevity machine service install` writes and enables:

- Linux: `~/.config/systemd/user/brevity-machine.service`
- macOS: `~/Library/LaunchAgents/dev.brevity.machine.plist`

Remove the background service at any time with:

```bash
brevity machine service uninstall
```

Reload `machine.toml` without dropping the tunnel:

```bash
brevity machine reload
```

`reload` validates the file first and sends `SIGHUP` to the running daemon. If validation fails, the daemon rejects the change and keeps the active policy.

## Ephemeral Cloud Workers

Use `preset = "full"` and `ephemeral = true` for short-lived containers or cloud VMs:

```bash
brevity machine token create \
  --tenant acme \
  --name worker-pool \
  --ephemeral-only \
  --forced-tags worker,linux \
  --max-uses 100

brevity machine init --name worker-01 --preset full --ephemeral \
  --api-url http://brevityd:8080 \
  --grpc-url http://brevityd:50051

export BREVITY_JOIN_TOKEN=brv_join_...
brevity machine daemon
```

When an ephemeral worker receives `SIGTERM` or `SIGINT`, it sends `GracefulShutdown` and `brevityd` removes the machine row immediately. If the worker crashes without graceful shutdown, the background reaper removes the row after `ephemeral_grace_secs`.

## `machine.toml` Reference

`machine.toml` is default-deny. Every capability surface starts disabled unless `preset = "full"` or its section sets `enabled = true`.

```toml
version = 1

[machine]
name = "my-laptop"
api_url = "https://brevity.example.com"
grpc_url = "https://grpc.brevity.example.com"
apps = ["*"]
tags = ["dev", "workstation"]
ephemeral = false
ephemeral_grace_secs = 60
preset = "none"

[fs]
enabled = true
read_only = false

[[fs.roots]]
name = "code"
path = "~/Code"
read_only = false

[[fs.roots]]
name = "docs"
path = "~/Documents"
read_only = true

[exec]
enabled = true
shell = "/bin/bash"
default_cwd = "~/Code"
timeout_secs = 120
max_concurrent = 4
allow_pty = true
allowed_prefixes = []
denied_env = ["AWS_SECRET_ACCESS_KEY", "BREVITY_ROOT_KEY", "BREVITY_MASTER_KEY"]

[net]
enabled = true
allow_arbitrary_loopback = false
allowed_ports = [3000, 5432, 11434]

[[net.services]]
name = "ollama"
target = "127.0.0.1:11434"
protocol = "tcp"

[[net.services]]
name = "docker"
target = "unix:///var/run/docker.sock"
protocol = "unix"

[browser]
enabled = true
mode = "attach_or_launch"
cdp_port = 9222
binary = ""
profile_dir = "~/.brevity/browser-profile"
headless = false

[screen]
enabled = true
allow_control = false
backend = "vnc"
vnc_addr = "127.0.0.1:5900"
vnc_password_env = "BREVITY_VNC_PASSWORD"

[clipboard]
enabled = true
allow_write = false
```

Notes on `machine.toml`:

- `preset = "full"` enables `fs` (rooted at `/`), `exec` (with PTY), `net` (with `allow_arbitrary_loopback = true`), `browser`, `screen` (with `allow_control = true`), and `clipboard` (with `allow_write = true`). Explicit section settings override the preset.
- `[net]` dials loopback addresses (`127.0.0.1`, `::1`, `localhost`) and declared Unix sockets only.
- Unknown keys cause `brevity machine test` and startup to fail.

## Agent Workflows

### Discovery and Liveness

```bash
brevity machine ls --status online --tag dev
brevity machine inspect my-laptop
brevity machine ping my-laptop --wait 10
```

Offline calls fail fast with HTTP `503` (`machine_offline`) and include `last_seen_at`. Pass `--wait <1..30>` (or `?wait=<1..30>`) to wait for a reconnecting machine.

### Commands and Interactive Shell

```bash
brevity machine exec my-laptop --cwd /home/me/Code -- git status
brevity machine exec my-laptop --shell -- "ls -la | head -n 20"
brevity machine shell my-laptop --cwd /home/me/Code
```

### Remote Filesystem and Linux FUSE Mount

Use HTTP commands on any OS:

```bash
brevity machine fs ls my-laptop code
brevity machine fs cat my-laptop code/README.md
brevity machine fs put my-laptop code/notes.txt ./notes.txt
brevity machine fs mkdir my-laptop code/scratch
brevity machine fs rm my-laptop code/notes.txt
```

Mount a machine directly on Linux with FUSE:

```bash
brevity mount /mnt/laptop --machine my-laptop --grpc-url http://127.0.0.1:50051
```

### TCP, Unix Socket, and Browser CDP Tunnels

Forward a declared service or allowed loopback port:

```bash
brevity machine tunnel my-laptop --service ollama --local 127.0.0.1:11434
brevity machine tunnel my-laptop --service docker --local unix:///tmp/remote-docker.sock
brevity machine tunnel my-laptop --remote 127.0.0.1:3000 --local 127.0.0.1:13000
```

### Browser Extension, Humanized Browsing, and CDP Tunnels

For zero-prompt control of an existing browser profile, install the Brevity Manifest V3 extension and Native Messaging host on the enrolled machine:

```bash
brevity machine browser-ext install
brevity machine browser-ext status
```

Load `~/.brevity/extension` as an unpacked extension in `brave://extensions` or `chrome://extensions`. The extension popup exposes four live controls: **Humanize CDP**, **Dedicated window**, **Visual cursor**, and **Pause agent access** (returns `503 browser_paused`).

Drive the connected browser without opening a local tunnel using `brevity machine browse`. Page reads run in an isolated world with no debugger attached. Input actions attach `chrome.debugger` on demand and detach 4 seconds after the last action:

```bash
brevity machine browser my-laptop --list
brevity machine browse open my-laptop https://example.com
brevity machine browse read my-laptop --tab 42 --mode interactive
brevity machine browse scroll-read my-laptop --tab 42 --steps 3
brevity machine browse click my-laptop --tab 42 --ref e12
brevity machine browse type my-laptop "hello world" --tab 42 --ref e15 --enter
brevity machine browse shot my-laptop --tab 42 -o page.png
brevity machine browse close my-laptop --tab 42
```

For raw CDP tools (`agent-browser`, Playwright, or Chrome DevTools MCP), start a local CDP proxy (pass `--browser <label>` when multiple browsers connect):

```bash
brevity machine browser my-laptop --local-port 9222
```

`brevity machine browser` calls `POST /v1/machines/my-laptop/browser/ensure`, starts a local proxy on `127.0.0.1:9222`, rewrites `Host` and `webSocketDebuggerUrl` headers when local and remote ports differ, and prints `http_url` and `ws_url`. Connect `agent-browser` or Playwright directly to `http://127.0.0.1:9222`:

```bash
agent-browser --cdp 9222 open https://example.com
```

### Desktop Screen and Clipboard

Start a local VNC server on the machine (`wayvnc` on Wayland, `x11vnc` or `tigervnc` on X11, or Screen Sharing on macOS) bound to `127.0.0.1:5900`. On macOS, grant Screen Recording and Accessibility permissions to `brevity` in System Settings.

```bash
brevity machine screen info my-laptop
brevity machine screen shot my-laptop --format png --max-width 1280 -o screen.png
brevity machine screen click my-laptop 640 360
brevity machine screen type my-laptop "hello world"
brevity machine screen key my-laptop ctrl+l
brevity machine screen vnc my-laptop --local 127.0.0.1:5901 --view-only

brevity machine clipboard get my-laptop
brevity machine clipboard set my-laptop "copied text"
```

When a token holds `machine:screen:read` without `machine:screen:control`, `screen vnc` runs in view-only mode and strips client keyboard, pointer, and cut-text frames in the daemon.

### Leases

Machines allow shared concurrent access by default. Acquire a TTL lease when an agent needs exclusive control over a surface (`all`, `screen`, `browser`, `exec`, or `fs`):

```bash
brevity machine lease acquire my-laptop --surface browser --ttl 300 --reason "checkout flow"
brevity machine lease ls my-laptop
brevity machine lease release my-laptop --surface browser
```

Other callers receive HTTP `409` (`machine_leased`) on leased mutating surfaces while read-only calls remain permitted.

### Composite `attach`

Attach a FUSE mount (Linux), service tunnels (including `cdp`), and an auto-renewed lease in one command:

```bash
brevity machine attach my-laptop \
  --mount /mnt/laptop \
  --services all \
  --lease 300 \
  --manifest-out /tmp/laptop.json
```

`attach` writes a JSON manifest with `mount_path`, local tunnel addresses, CDP URLs, and lease details. On `SIGINT` or `SIGTERM`, it unmounts FUSE, stops all tunnels, and releases the lease.

## Reverse Proxy Compatibility (Caddy)

Brevity Machines uses only existing ports `8080` (HTTP and WebSocket) and `50051` (HTTP/2 gRPC `h2c`). A standard Caddy reverse proxy handles both without extra configuration:

```caddyfile
brevity.example.com {
    reverse_proxy 127.0.0.1:8080
}

grpc.brevity.example.com {
    reverse_proxy h2c://127.0.0.1:50051
}
```

Both `brevityd` and `brevity machine daemon` send `20s` HTTP/2 keepalive pings and application heartbeats to survive NAT and proxy idle timeouts.

## Tenant Web UI

The Tenant Web UI (`http://127.0.0.1:6623`) uses a responsive desktop and mobile layout with six top-level surfaces: `Overview`, `Files`, `Blobs`, `Database`, `Code`, and `Machines`. On narrow viewports, navigation collapses into slide-over drawers with 44px touch targets. `Files`, `Blobs`, `Database`, `Code`, and `Overview` show resources across the selected tenant and provide a multi-select app filter in the upper bar.

The `Machines` surface provides browser controls for the connected fleet:

- **Fleet list and liveness:** Lists all tenant machines with live status, OS and architecture, app scope, tags, search, and one-click `Ping`.
- **Join tokens:** Lets human tenant users create, copy, and revoke `brv_join_` tokens with `max_uses`, expiry, app scope, `ephemeral_only`, and forced tags.
- **Overview and leases:** Shows machine metadata, offered capabilities, active surface leases (`Acquire`, `Release`, and tenant-owner `Force release`), recent machine audit events, and machine revoke.
- **Terminal:** Opens a live interactive PTY shell over a single-use WebSocket ticket (`POST /v1/machines/{machine}/ws-ticket`) and supports streaming one-shot NDJSON `Exec`.
- **Remote Files:** Browses declared `fs.roots` with `[RW]` and `[RO]` badges and blocks writes on `RO` roots. Edits text files in Monaco with `ETag` validation and uses signed temporary URLs for media preview and downloads.
- **Screen and Clipboard:** Probes `GET /screen/info` and opens Live VNC in `View-Only` mode until the user activates `Control`. Supports full-viewport and native browser fullscreen VNC with `Fit` and `1:1` scaling. Also provides a floating mobile toolbar (touch text input, modifier keys, clipboard sheet), Snapshot clicks and keys, and remote clipboard read/write.
- **Services and Browser:** Shows declared TCP and Unix services with ready-to-copy `brevity machine tunnel` and `attach` commands. Calls `POST /browser/ensure` to start or inspect remote Chrome DevTools Protocol (CDP).
