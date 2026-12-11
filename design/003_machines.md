# Brevity Machines — Fleet Access for Agentic Apps

## Goal

Extend Brevity from durable storage to a fleet of connected **machines** (personal workstations, persistent servers, and ephemeral cloud workers). Agents access these machines with the same tenant isolation, capability tokens, and local-feeling interfaces.

A machine runs a local daemon configured by `~/.brevity/machine.toml` (default-deny, live-reloadable like nginx) and dials out to `brevityd` over a reverse gRPC tunnel. Agents access connected machines through five open surfaces:

1. **Filesystem (`fs`)** — Remote directories exposed via HTTP API, CLI, and the existing Linux FUSE mount client (`brevity mount --machine`).
2. **Command Line (`exec`, `pty`)** — One-shot command execution and interactive pseudo-terminal shells.
3. **Open Port Forwarding (`net:tunnel`)** — Multiplexed TCP and Unix-socket forwarding so remote services (browsers, Ollama, Docker, VNC, dev servers) bind to `127.0.0.1` inside agent containers.
4. **Browser Control (`browser`)** — Built on `net:tunnel` to attach to or start Chrome, Brave, or Chromium. Exposes a local Chrome DevTools Protocol (CDP) endpoint for Playwright, Puppeteer, and `agent-browser`.
5. **Desktop Screen & Clipboard (`screen`, `clipboard`)** — Live VNC/RFB streaming (with view-only enforcement) plus a uniform screenshot, mouse, keyboard, and clipboard API.

---

## Scope

### In Scope (v1)
- Control-plane fleet registry, join tokens (`brv_join_...`), scoped machine credentials (`brv_mach_...`), heartbeat tracking, and automatic pruning for disconnected ephemeral machines.
- Tenant-owned machines with optional app bindings (`apps = ["*"]` or `["crm"]`) and token `machine_scopes` (`inherit_apps`, `all`, explicit machine list, or required tags).
- Nginx-style local config at `~/.brevity/machine.toml` (`--config` override), separate `0600` credentials file, config check (`brevity machine test`), `SIGHUP` live reload, and Linux systemd / macOS LaunchAgent service installation.
- Outbound multiplexed bidirectional gRPC reverse tunnel (`MachineService::Session`) on existing `brevityd` port `:50051` (compatible with Caddy HTTPS `h2c`).
- Agent HTTP + WebSocket APIs on existing `brevityd` port `:8080`, plus `FsService` machine routing on `:50051`.
- All five surfaces (`fs`, `exec`/`pty`, `net:tunnel`, `browser` CDP helper, VNC-bridged `screen` + OS-tool fallback, `clipboard`), `--preset full`, and optional TTL leases for multi-agent concurrency.
- Composite local bind command (`brevity machine attach`), Linux and macOS join binaries (inside `brevity`), example fleet setup, and documentation.

### Out of Scope (v1)
- Tenant web UI (`web/` on `:6623`) fleet views, web terminal, and browser VNC viewer (deferred to a follow-up UI spec).
- Windows join client, ConPTY support, and Windows release builds.
- Custom native display servers for Linux Wayland/X11 or macOS CoreGraphics. Version 1 bridges local VNC servers via an embedded RFB 3.8 client and uses OS CLI utilities as fallback.
- Interactive per-command human approval prompts on personal machines (`machine.toml` policy is the local boundary).
- Peer-to-peer NAT hole-punching or WireGuard mesh networking (`brevityd` relays all traffic over TLS).
- Multi-node `brevityd` horizontal tunnel routing (single `brevityd` instance holds live tunnels in memory, matching `FsHandleManager`).

---

## Decisions

1. **Tenant-owned machines with optional app bindings (`apps = "*"` or `["crm"]`):**
   A personal laptop often serves multiple apps, while a CI runner may serve only one app. Tenant ownership avoids joining the same machine twice, and optional app bindings let app-scoped agent tokens discover only matching machines via `machine_scopes = "inherit_apps"`.
2. **Nginx-style local config (`~/.brevity/machine.toml`) with separate credentials (`~/.brevity/machine-credentials.toml`):**
   A static config file lets the daemon start on boot via systemd or LaunchAgent. The daemon reloads policy on `SIGHUP` without changing service arguments. Storing `brv_mach_...` in a separate `0600` file keeps secrets out of `machine.toml` so users can edit or version-control policies safely.
3. **Default-deny local enforcement (defense in depth):**
   Both `brevityd` and the machine daemon enforce permissions independently. `brevityd` enforces tenant isolation, `machine_scopes`, token capabilities, and leases. The machine daemon enforces `machine.toml` roots, read-only flags, exec allowlists, and loopback service rules so a compromised server or over-broad token cannot exceed local policy.
4. **Dedicated join tokens (`brv_join_...`) exchanged for machine credentials (`brv_mach_...`):**
   Separating host identity from agent tokens (`brv_...`) limits blast radius. A compromised machine credential can only maintain that machine's reverse tunnel and holds zero database, blob, control-plane, or cross-machine permissions. Multi-use join tokens with TTL also enable unattended ephemeral worker pools.
5. **Zero new listening ports on `brevityd`:**
   `MachineService` shares the existing `:50051` tonic gRPC listener (already behind Caddy `h2c` with TLS support). Agent HTTP and WebSocket APIs share the existing `:8080` Axum listener. Deployments require zero new firewall rules or Caddy routes.
6. **Single-binary daemon inside `brevity` (`crates/brevity-cli`):**
   `brevity` already builds and releases natively for Linux (`x86_64`, `aarch64`) and macOS (`aarch64-apple-darwin`). Embedding `brevity machine daemon` avoids shipping and versioning a third binary.
7. **Open protocol bridge for Browser and Screen (`net:tunnel` + CDP helper + RFB 3.8 client):**
   Agents already have mature tools for CDP (Playwright, Puppeteer, `agent-browser`) and VNC. Forwarding raw TCP/Unix sockets with a thin CDP Host/port rewriter makes browser automation feel local with zero proprietary browser protocol. An embedded RFB 3.8 client bridges local VNC for live streaming and uniform screenshot/input APIs across Linux and macOS without compositor-specific C bindings.
8. **Shared concurrent access with optional TTL leases and fail-fast offline:**
   Multiple agents can share a build host concurrently. An agent doing GUI or browser work can acquire an optional TTL lease (`all`, `screen`, `browser`, `exec`, `fs`) to block conflicting mutations. Calls to an offline machine fail immediately with `503 machine_offline` (plus `last_seen_at`), with optional `?wait=<1..=30>` for brief reconnects.

### Considered & Rejected

| Decision | Rejected Alternative | Why Rejected |
|---|---|---|
| Tenant-owned + optional app bindings | Strictly app-scoped machines | Forces a personal workstation to enroll and run multiple daemons to serve multiple apps. |
| Separate `brv_join_` and `brv_mach_` credentials | Reusing `brv_` agent tokens with `machine:join` | Mixes host lifecycle with agent revocation and expands blast radius on host compromise. |
| `~/.brevity/machine.toml` + `SIGHUP` reload | Startup CLI flags only | Hard to persist across boot on systemd/LaunchAgent and awkward to audit or update without restarts. |
| VNC/RFB client bridge + OS-tool fallback | Custom native Wayland/X11/macOS display server | Massive platform-specific C/FFI maintenance surface for v1 compared to bridging existing VNC daemons. |
| `brevityd` gRPC relay (`:50051`) | Direct WireGuard / peer-to-peer WebRTC | Requires kernel privileges or STUN/TURN infrastructure and bypasses central audit logging and instant revocation. |
| Optional TTL leases | Mandatory exclusive lock for all calls | Prevents multiple agents from sharing a single dev or build machine for independent `exec` and `fs` work. |

---

## Codebase Surprises & Existing Constraints

Implementers must handle these behaviors found in the current codebase:

- **Prefix collision in `Principal` auth extractor ([auth.rs](file:///home/malay/Code/brevity/crates/brevityd/src/control/auth.rs#L90-L93)):** `FromRequestParts` matches any token starting with `brv_` and queries `tokens`. `brv_join_` and `brv_mach_` must be matched before the `brv_` branch and rejected with `403` on standard user/agent endpoints.
- **Axum lacks WebSocket support ([Cargo.toml](file:///home/malay/Code/brevity/Cargo.toml#L19)):** `axum = "0.8"` does not enable the `"ws"` feature. Phase 2 must add `features = ["ws"]` to support `/pty`, `/tunnel`, and `/screen/vnc`.
- **Tonic keepalive and message limits ([main.rs](file:///home/malay/Code/brevity/crates/brevityd/src/main.rs#L50-L58)):** `tonic::transport::Server::builder()` currently uses default 4 MiB frame limits and no HTTP/2 keepalive. Reverse proxies (Caddy) and NAT gateways drop idle streams unless `brevityd` sets `http2_keepalive_interval(20s)` and `http2_keepalive_timeout(10s)`. `MachineServiceServer` also needs `max_decoding_message_size(16 MiB)` for PNG screenshots.
- **`audit_log.surface` Postgres `CHECK` constraint ([0001_control_plane.sql](file:///home/malay/Code/brevity/crates/brevityd/migrations/0001_control_plane.sql#L89-L91)):** Inserting machine audit events fails unless migration `0003_machines.sql` changes this constraint.
- **Missing `503` and `504` variants in `BrevityError` ([error.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/error.rs#L5-L54)):** `BrevityError` currently maps only `400, 401, 403, 404, 409, 422, 500`. Add `ServiceUnavailable` (`503`, `"machine_offline"`) and `GatewayTimeout` (`504`, `"machine_timeout"`).
- **Stale `'online'` status across `brevityd` restarts:** Live tunnels exist only in memory. `AppState::init` must mark any `status = 'online'` machine rows `'offline'` (setting `disconnected_at = COALESCE(disconnected_at, now())`) at startup so ephemeral machines still get their grace period to reconnect.
- **Linux-only `openat2` jail ([jail.rs](file:///home/malay/Code/brevity/crates/brevityd/src/fs/jail.rs)):** `brevity-cli` builds on macOS (`aarch64-apple-darwin`) where `SYS_openat2` does not exist. The machine FS handler needs Linux `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` under `#[cfg(target_os = "linux")]` and `openat` + `O_NOFOLLOW` + `fcntl(F_GETPATH)` containment under `#[cfg(target_os = "macos")]`.
- **Different CLI config directory ([client.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/client.rs#L30-L34)):** `brevity login` stores user config at `dirs::config_dir()/brevity/config.toml`. The machine daemon intentionally uses `~/.brevity/machine.toml` (`dirs::home_dir().join(".brevity/machine.toml")`) and `~/.brevity/machine-credentials.toml` (`0600`), both overridable by `--config`.
- **Chromium CDP Host and port checks:** Chrome and Brave reject HTTP/WS CDP requests whose `Host` header is not `localhost` or `127.0.0.1`, and `/json/version` embeds the remote debug port in `webSocketDebuggerUrl`. `brevity machine browser` must rewrite `Host` and `/json*` port strings whenever `--local-port` differs from the machine's `cdp_port`.
- **Orphan child processes on `exec` cancel/timeout:** Killing only the direct child leaves grandchild processes running on a personal PC. Unix `exec` and `pty` must spawn each command in a new session/process group (`setsid`) and signal `-pgid` (`SIGTERM`, then `SIGKILL` after 2s).

---

## Architecture & Port Topology

```text
  Cloud Agent Container                     Joined Machine (Personal PC / Ephemeral VM)
  ┌───────────────────────────────────┐     ┌───────────────────────────────────────────┐
  │ Playwright / agent-browser / curl │     │ brevity machine daemon                    │
  │   └─ 127.0.0.1:9222 (CDP tunnel)  │     │   ├─ Policy: ~/.brevity/machine.toml      │
  │ POSIX tools (ls, git, python)     │     │   ├─ Creds:  ~/.brevity/machine-creds...  │
  │   └─ /mnt/my-pc (brevity mount)   │     │   ├─ FS Jail (openat2 / F_GETPATH)        │
  │ Terminal / Scripts / HTTP Client  │     │   ├─ Exec + PTY (portable-pty, setsid)    │
  │   ├─ HTTP + WS (:8080) ───────────┼─┐   │   ├─ Net Dialer + Browser CDP Manager     │
  │   └─ gRPC FsService (:50051) ─────┼─┼─┐ │   └─ Screen (RFB 3.8 client + OS tools)   │
  └───────────────────────────────────┘ │ │ └───────────────────────┬───────────────────┘
                                        │ │                         │ Outbound gRPC TLS
                                        ▼ ▼                         ▼ (reverse tunnel)
  ┌─────────────────────────────────────────────────────────────────────────────────────┐
  │                                  brevityd (Rust)                                    │
  │  ├─ HTTP + WebSocket API (:8080)                                                    │
  │  │    /v1/tenants/{t}/machine-tokens, /v1/machines/enroll, /v1/machines/{m}/*       │
  │  ├─ gRPC Server (:50051, HTTP/2 keepalive 20s, works behind Caddy h2c)              │
  │  │    ├─ FsService       (app storage OR relays to machine via x-brevity-machine)   │
  │  │    └─ MachineService  (Connect reverse tunnel + multiplexed streams)             │
  │  └─ MachineRegistry (in-memory live sessions, stream mux, offline wait notifiers)   │
  └──────────────────────────────────────────────┬──────────────────────────────────────┘
                                                 ▼
                                         brevity_control (PG)
                                         ├─ machine_join_tokens
                                         ├─ machines
                                         └─ machine_leases
```

---

## Identifiers, Capabilities & Scoping

### New Identifiers (`crates/brevity-core/src/ids.rs`)
- **`MachineSlug`:** `^[a-z][a-z0-9-]{1,30}[a-z0-9]$` (3–32 chars, no `--`), unique within a tenant.
- **`ServiceName`:** `^[a-z][a-z0-9_-]{0,30}[a-z0-9]$` (2–32 chars, reserved names: `cdp`, `vnc` reserved for built-in browser and screen adapters).
- **`MachineTag`:** `^[a-z0-9][a-z0-9._:-]{0,31}$` (1–32 chars, max 16 tags per machine).

### New Token Capabilities (`crates/brevity-core/src/auth.rs`)

| Capability | Permits | Implies |
|---|---|---|
| `machine:read` | List and inspect machines, view `system_info`, list leases | — |
| `machine:fs:read` | Read, list, stat remote machine files (HTTP + `brevity mount --machine`) | `machine:read` |
| `machine:fs:write` | Write, create, rename, delete remote machine files | `machine:fs:read`, `machine:lease` |
| `machine:exec` | Run `exec` commands and open `pty` shells | `machine:read`, `machine:lease` |
| `machine:tunnel` | Open TCP or Unix-socket tunnels and use Browser CDP endpoints | `machine:read`, `machine:lease` |
| `machine:screen:read` | Read screen info, capture screenshots, view-only VNC stream | `machine:read` |
| `machine:screen:control` | Inject mouse/keyboard input and interactive VNC control | `machine:screen:read`, `machine:lease` |
| `machine:clipboard` | Read and write clipboard text (write also requires machine policy) | `machine:read` |
| `machine:lease` | Acquire, renew, and release TTL leases | `machine:read` |

### `MachineScope` on Agent Tokens (`crates/brevity-core/src/auth.rs`)

```json
{"mode": "inherit_apps"}
{"mode": "all"}
{"mode": "list", "machines": ["malay-pc", "gpu-box"]}
{"mode": "tags", "tags": ["gpu", "linux"]}
{"mode": "none"}
```

- **`inherit_apps` (default):** Allows any tenant machine whose `app_scopes` intersects the token's `app_scopes`. If the token has `AppScope::All`, it matches all tenant machines. If the token has `AppScope::List(["crm"])`, it matches machines bound to `All` or containing `"crm"`.
- **`tags`:** Matches machines carrying **all** listed tags (logical `AND`).
- Tenant `User` JWT sessions (members and owners) have full access to all machines in tenants where they hold a membership, matching existing DB/Blob/FS user access rules.

---

## Control Plane Data Model (`migrations/0003_machines.sql`)

```sql
ALTER TABLE audit_log DROP CONSTRAINT audit_log_surface_check;
ALTER TABLE audit_log ADD CONSTRAINT audit_log_surface_check CHECK (
    surface IN (
        'control', 'db_rest', 'db_sql', 'pg_wire',
        'blob_http', 'blob_s3', 'fs_grpc', 'fs_http', 'pitr',
        'machine_control', 'machine_fs', 'machine_exec',
        'machine_tunnel', 'machine_screen', 'machine_clipboard'
    )
);

ALTER TABLE tokens
    ADD COLUMN machine_scopes JSONB NOT NULL DEFAULT '{"mode":"inherit_apps"}'::jsonb;

CREATE TABLE machine_join_tokens (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token_prefix TEXT NOT NULL,
    token_hash BYTEA NOT NULL UNIQUE,
    app_scopes JSONB NOT NULL DEFAULT '{"mode":"all"}'::jsonb,
    forced_tags TEXT[] NOT NULL DEFAULT '{}',
    ephemeral_only BOOLEAN NOT NULL DEFAULT false,
    max_uses INT,
    uses_count INT NOT NULL DEFAULT 0,
    expires_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE machines (
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    slug TEXT NOT NULL,
    credential_prefix TEXT NOT NULL,
    credential_hash BYTEA NOT NULL UNIQUE,
    app_scopes JSONB NOT NULL DEFAULT '{"mode":"all"}'::jsonb,
    tags TEXT[] NOT NULL DEFAULT '{}',
    ephemeral BOOLEAN NOT NULL DEFAULT false,
    ephemeral_grace_secs INT NOT NULL DEFAULT 60,
    status TEXT NOT NULL DEFAULT 'offline' CHECK (status IN ('online', 'offline', 'revoked')),
    os TEXT NOT NULL DEFAULT '',
    arch TEXT NOT NULL DEFAULT '',
    hostname TEXT NOT NULL DEFAULT '',
    agent_version TEXT NOT NULL DEFAULT '',
    offered_capabilities TEXT[] NOT NULL DEFAULT '{}',
    fs_roots JSONB NOT NULL DEFAULT '[]'::jsonb,
    services JSONB NOT NULL DEFAULT '[]'::jsonb,
    system_info JSONB NOT NULL DEFAULT '{}'::jsonb,
    last_seen_at TIMESTAMPTZ,
    disconnected_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_by UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (tenant_id, slug)
);

CREATE INDEX machines_tenant_status_idx ON machines (tenant_id, status);
CREATE INDEX machines_ephemeral_reap_idx ON machines (ephemeral, status, disconnected_at)
    WHERE ephemeral = true AND status = 'offline';

CREATE TABLE machine_leases (
    machine_id UUID NOT NULL REFERENCES machines(id) ON DELETE CASCADE,
    surface TEXT NOT NULL CHECK (surface IN ('all', 'screen', 'browser', 'exec', 'fs')),
    holder_token_id UUID REFERENCES tokens(id) ON DELETE CASCADE,
    holder_user_id UUID REFERENCES users(id) ON DELETE CASCADE,
    holder_agent_id TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (machine_id, surface),
    CHECK (holder_token_id IS NOT NULL OR holder_user_id IS NOT NULL)
);
```

---

## Local Config (`~/.brevity/machine.toml`) & Daemon Lifecycle

### Config Schema
Strict TOML parsed with `#[serde(deny_unknown_fields)]` in `crates/brevity-core/src/machine_config.rs`:

```toml
version = 1

[machine]
name = "malay-pc"
api_url = "https://api.brevity.example.com"
grpc_url = "https://fs.brevity.example.com"
credentials_file = "~/.brevity/machine-credentials.toml"
apps = ["*"]
tags = ["personal", "linux", "browser"]
ephemeral = false
ephemeral_grace_secs = 60
preset = "none"

[fs]
enabled = true
read_only = false

[[fs.roots]]
name = "work"
path = "~/Code"
read_only = false

[[fs.roots]]
name = "downloads"
path = "~/Downloads"
read_only = true

[exec]
enabled = true
shell = "/bin/bash"
default_cwd = "~/Code"
timeout_secs = 300
max_concurrent = 16
allow_pty = true
allowed_prefixes = []
denied_env = ["AWS_SECRET_ACCESS_KEY", "BREVITY_ROOT_KEY", "BREVITY_MASTER_KEY"]

[net]
enabled = true
allow_arbitrary_loopback = false
allowed_ports = []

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
binary = "auto"
profile_dir = ""
headless = false

[screen]
enabled = true
allow_control = true
backend = "vnc"
vnc_addr = "127.0.0.1:5900"
vnc_password_env = "BREVITY_VNC_PASSWORD"
screenshot_fallback = "auto"
input_fallback = "auto"

[clipboard]
enabled = true
allow_write = false
```

### Policy Expansion Rules
- **Default-deny (`preset = "none"`, default):** Every capability table defaults to `enabled = false`. The daemon advertises only `system_info` metadata.
- **Full preset (`preset = "full"`):** Sets `fs = { enabled = true, roots = [{ name = "root", path = "/", read_only = false }] }`, `exec = { enabled = true, allow_pty = true, default_cwd = "/" }`, `net = { enabled = true, allow_arbitrary_loopback = true }`, `browser = { enabled = true, mode = "attach_or_launch" }` (if a browser binary exists), `screen = { enabled = true, allow_control = true }` (if VNC or display tools exist), and `clipboard = { enabled = true, allow_write = true }`. Explicit sections in `machine.toml` override preset values.
- **Config rules:** `machine.apps` rejects mixing `"*"` with explicit app slugs. `screen.backend` accepts `"vnc"`, `"native_tools"`, or `"auto"` (`"auto"` tries `vnc_addr` first and switches to OS CLI tools if VNC is unavailable).
- **Tilde expansion:** Leading `~/` in `credentials_file`, `fs.roots[].path`, `exec.default_cwd`, and `browser.profile_dir` expands against the daemon user's home directory at load time.

### Enrollment, Startup & Reload Flows
1. **Personal PC setup:**
   - Mint a single-use join token: `brevity machine token create --tenant acme --name malay-pc --max-uses 1 --expires-in-hours 1`.
   - Generate config: `brevity machine init --name malay-pc --api-url ... --grpc-url ...` (writes `~/.brevity/machine.toml`).
   - Edit `~/.brevity/machine.toml` and check it with `brevity machine test`.
   - Enroll once: `brevity machine join --token brv_join_...` (calls `POST /v1/machines/enroll`, rejects requested `apps` exceeding the join token's `app_scopes` with `403`, and writes `brv_mach_...` into `~/.brevity/machine-credentials.toml` mode `0600`).
   - Install boot service: `brevity machine service install` (writes `~/.config/systemd/user/brevity-machine.service` on Linux or `~/Library/LaunchAgents/dev.brevity.machine.plist` on macOS and starts it).
2. **Live reload (nginx behavior):**
   - `brevity machine reload` checks `machine.toml` first (rejecting syntax errors before signaling), then sends `SIGHUP` to the PID recorded in `~/.brevity/machine.pid`.
   - On `SIGHUP`, the daemon reloads and checks `machine.toml`, atomically swaps its `Arc<RwLock<MachinePolicy>>`, re-probes local browser/VNC status, and sends `CapabilitiesUpdate` over the active gRPC stream. Existing connections stay alive. Newly revoked surfaces reject subsequent requests immediately.
3. **Ephemeral cloud/CI server setup:**
   - Provide a minimal `machine.toml` with `ephemeral = true`, `preset = "full"`, and set `BREVITY_JOIN_TOKEN=brv_join_...` (from a reusable join token).
   - Start `brevity machine daemon --config /etc/brevity/machine.toml`. Because no credentials file exists and `ephemeral = true`, the daemon enrolls on startup, keeps `brv_mach_...` in memory only, and receives an auto-suffixed slug (`<name>-<6hex>`) if `name` is non-unique.
   - On `SIGTERM`, the daemon sends `GracefulShutdown { remove_now: true }` so `brevityd` deletes the ephemeral row immediately. On ungraceful crash, the reaper deletes it after `ephemeral_grace_secs` (default `60s`).
4. **Reconnect backoff:**
   - On stream drop, the daemon reconnects with exponential jittered backoff (`1s`, `2s`, `4s`, ..., capped at `30s`).
   - If `brevityd` returns `Unauthenticated` or `Revoked`, the daemon stops retrying and exits non-zero so systemd/LaunchAgent logs the revocation cleanly.

---

## Reverse Tunnel Protocol (`crates/brevity-proto/proto/machine.proto`)

`MachineService` runs on `:50051` alongside `FsService`. The machine authenticates `Session` with `authorization: Bearer brv_mach_...`.

```protobuf
syntax = "proto3";

package brevity.machine.v1;

import "fs.proto";

service MachineService {
  rpc Session(stream MachineFrame) returns (stream ServerFrame);
}
```

### Multiplexing & Flow Control
- **`stream_id = 0` (control channel):**
  - `MachineFrame.hello`: sent once on connect with `os`, `arch`, `hostname`, `agent_version`, `tags`, `apps`, `offered_capabilities`, `fs_roots`, `services`, `system_info_json`.
  - `ServerFrame.welcome`: returns `machine_id`, `slug`, and `heartbeat_interval_secs` (`20`).
  - `MachineFrame.capabilities_update`: sent after `SIGHUP` reload or browser/VNC status change.
  - `MachineFrame.heartbeat` / `ServerFrame.ping`: checks stream liveness every `20s`.
  - `MachineFrame.graceful_shutdown` / `ServerFrame.revoked`: clean teardown notifications.
- **`stream_id > 0` (unary RPCs):**
  - `ServerFrame.unary_request`: carries `stream_id`, `actor` (`tenant_id`, `user_id`, `agent_id`, `token_id`, `capabilities`), and `oneof payload`:
    - `fs_op` (wraps existing `brevity.fs.v1` request messages: `LookupRequest`, `GetAttr`, `SetAttr`, `ReadDirPlus`, `Mkdir`, `Rmdir`, `Unlink`, `Rename`, `Symlink`, `Readlink`, `StatFs`, `Open`, `Read`, `Write`, `Flush`, `Fsync`, `Release`, `Flock`, plus `DeleteRecursive`).
    - `exec_run` (`cmd`, `shell`, `cwd`, `env`, `stdin`, `timeout_secs`).
    - `browser_ensure` (`headless_override`).
    - `screen_info`, `screen_shot` (`format`, `quality`, `max_width`), `screen_input`.
    - `clipboard_get`, `clipboard_set`.
  - `MachineFrame.unary_response`: carries matching `stream_id` and typed reply or `RpcError { code, errno, message }`.
- **`stream_id > 0` (bidirectional byte streams — `pty`, `exec_stream`, `tunnel`, `vnc`):**
  - `ServerFrame.stream_open`: carries `stream_id`, `actor`, `initial_window_bytes` (`2_097_152`), and `oneof target` (`PtyOpen`, `ExecStreamOpen`, `TunnelOpen`, `VncOpen { view_only }`).
  - `MachineFrame.stream_opened`: acknowledges open (or `stream_close` with error).
  - `StreamData`: carries up to `65_536` bytes plus `credit_grant` bytes consumed by the receiver. Senders pause a single `stream_id` when its send window reaches `0`, preventing one bulk tunnel or VNC stream from stalling control heartbeats or other streams.
  - `StreamResize` (`cols`, `rows`), `StreamSignal` (`signal`), `StreamExit` (`exit_code`, `signal`), `StreamClose` (`error`).

---

## Agent Surfaces & HTTP / CLI / Mount Contracts

All `/v1/machines/*` endpoints accept either a Tenant User JWT (with `?tenant=<slug>`) or an Agent Capability Token (`brv_...`, tenant derived strictly from token). All machine action endpoints accept `?wait=<0..=30>` seconds to wait if the target machine is offline.

### Control & Fleet Endpoints

| Endpoint | Method | Auth / Capability | Behavior |
|---|---|---|---|
| `/v1/tenants/{t}/machine-tokens` | `POST`, `GET` | Tenant User (`MemberWrite` / `Read`) | Mint or list join tokens (`brv_join_...`). |
| `/v1/tenants/{t}/machine-tokens/{id}` | `DELETE` | Tenant User (`MemberWrite`) | Revoke join token. |
| `/v1/machines/enroll` | `POST` | Join Token (`brv_join_...`) | Register machine, increment `uses_count`, return `brv_mach_...`. |
| `/v1/machines` | `GET` | `machine:read` / User | List permitted machines. Filters: `?status=online\|offline`, `?tag=gpu`, `?app=crm`, `?service=cdp`. |
| `/v1/machines/{m}` | `GET` | `machine:read` / User | Machine detail: `status`, `last_seen_at`, `offered_capabilities`, `fs_roots`, `services`, `system_info`, active `leases`. |
| `/v1/machines/{m}` | `DELETE` | Tenant User (`OwnerWrite` or `MemberWrite` for own) | Revoke and delete machine. Disconnects active tunnel immediately. |
| `/v1/machines/{m}/leases` | `POST`, `GET` | `machine:lease` / `machine:read` | Acquire/renew (`{ surface, ttl_secs, reason }`) or list active leases. |
| `/v1/machines/{m}/leases/{surface}` | `DELETE` | Lease holder or Tenant Owner (`?force=true`) | Release active lease. |

### Data & Action Endpoints

| Surface | Endpoint | Method / Proto | Capability | Notes |
|---|---|---|---|---|
| **FS (FUSE)** | `FsService` (`:50051`) | gRPC + `x-brevity-machine: <slug>` | `machine:fs:read` / `write` | Reuses `brevity mount /mnt/m --machine <slug>`. Root `/` maps directly to host `/` if single root `name="root", path="/"`, else lists `/<root.name>/...`. |
| **FS (HTTP)** | `/v1/machines/{m}/fs/list` | `GET` | `machine:fs:read` | List directory (`?path=...`). |
| **FS (HTTP)** | `/v1/machines/{m}/fs/file/{*path}` | `GET`, `PUT`, `DELETE` | `machine:fs:read` / `write` | Supports `Range`, `ETag`, `If-Match` (`412`), `?download=1`, `?recursive=true`. |
| **FS (HTTP)** | `/v1/machines/{m}/fs/mkdir/{*path}`, `/fs/rename` | `POST` | `machine:fs:write` | Directory create and rename within the same declared root. |
| **Exec** | `/v1/machines/{m}/exec` | `POST` | `machine:exec` | Unary JSON `{ cmd, shell, cwd, env, stdin, timeout_secs }` -> `{ exit_code, stdout, stderr, timed_out, duration_ms }`. `?stream=true` streams NDJSON chunks. |
| **PTY** | `/v1/machines/{m}/pty` | `GET` (WebSocket) | `machine:exec` | Binary frames carry stdin/stdout. JSON text frames carry `resize`, `signal`, and `exit`. |
| **Tunnel** | `/v1/machines/{m}/tunnel` | `GET` (WebSocket) | `machine:tunnel` | `?service=<name>` or `?target=127.0.0.1:<port>`. Raw binary TCP/Unix stream. Machine rejects undeclared non-loopback targets (`403`). |
| **Browser** | `/v1/machines/{m}/browser/ensure` | `POST` | `machine:tunnel` | Ensures CDP browser is reachable (attaches or starts per `machine.toml`) and returns `{ service: "cdp", remote_port, browser, cdp_ready }`. |
| **Screen** | `/v1/machines/{m}/screen/info` | `GET` | `machine:screen:read` | Returns `{ width, height, backend, control_enabled }`. |
| **Screen** | `/v1/machines/{m}/screen/screenshot` | `GET` | `machine:screen:read` | `?format=png\|jpeg&quality=80&max_width=1920`. Returns image bytes + `X-Screen-Width`, `X-Screen-Height`, `X-Image-Width`, `X-Image-Height`. |
| **Screen** | `/v1/machines/{m}/screen/input` | `POST` | `machine:screen:control` | `{ action, x, y, button, delta_x, delta_y, text, keys }`. |
| **Screen** | `/v1/machines/{m}/screen/vnc` | `GET` (WebSocket) | `machine:screen:read` / `control` | Raw RFB stream. Machine daemon drops RFB `KeyEvent` (`4`) and `PointerEvent` (`5`) frames when caller holds only `screen:read`. |
| **Clipboard** | `/v1/machines/{m}/clipboard` | `GET`, `PUT` | `machine:clipboard` | UTF-8 text (`<= 1 MiB`). `PUT` requires `clipboard.allow_write = true` in `machine.toml`. |

### Agent CLI Ergonomics ("Feels Like Local")
- **Discovery & leases:** `brevity machine ls [--online] [--tag ...] [--service ...]`, `brevity machine inspect <m>`, `brevity machine lease acquire|release <m> --surface screen --ttl 300`.
- **Execution:** `brevity machine exec <m> [--cwd ...] -- <cmd...>`, `brevity machine shell <m> [--cwd ...]`.
- **Filesystem:** `brevity mount /mnt/my-pc --machine my-pc [--grpc-url ...]`, `brevity machine fs ls|cat|put|rm|mkdir <m> <path>`.
- **Open Port Tunneling:** `brevity machine tunnel <m> --service ollama --local 127.0.0.1:11434` or `--local unix:///tmp/docker.sock --service docker`.
- **Browser CDP:** `brevity machine browser <m> [--local-port 9222]` calls `/browser/ensure`, starts a local TCP/HTTP/WS proxy with CDP `Host` and `/json*` port rewriting, and prints `{ "http_url": "http://127.0.0.1:9222", "ws_url": "ws://127.0.0.1:9222/devtools/browser/..." }`. Playwright, Puppeteer, and `agent-browser --cdp 9222` connect directly.
- **Screen & Clipboard:** `brevity machine screen shot <m> -o shot.png`, `brevity machine screen click|type|key <m> ...`, `brevity machine screen vnc <m> --local 5900`, `brevity machine clipboard get|set <m>`.
- **Composite Attach:** `brevity machine attach <m> [--mount /mnt/my-pc] [--services all|cdp,ollama] [--lease 300] [--manifest-out /run/brevity/my-pc.json]` sets up mount + service tunnels + optional lease in one process and cleans up on `SIGINT`/`SIGTERM`.

---

## Leases, Concurrency & Failure Semantics

- **Lease conflict matrix:**
  - Active `all` lease blocks every other caller's mutating or interactive request (`fs:write`, `exec`, `pty`, `tunnel`, `screen:control`, `clipboard:write`) and blocks acquiring any other lease (`409 machine_leased`).
  - Active `screen` lease blocks other callers' `screen:control` and interactive VNC while permitting `screen:read` (passive screenshot/view-only observation).
  - Active `browser` lease blocks other callers from opening the `cdp` tunnel or calling `/browser/ensure`.
  - Active `exec` or `fs` lease blocks other callers' `exec`/`pty` or `fs:write` respectively.
  - Same caller (`token_id` or `user_id`) re-requesting a held lease extends `expires_at`.
- **Offline & timeout errors:**
  - Offline machine (after optional `?wait` expires): `503 Service Unavailable` with `{ "code": "machine_offline", "machine": "<slug>", "last_seen_at": "<rfc3339>" }`.
  - Unary RPC exceeds timeout (default `30s` for FS/screen/clipboard, `timeout_secs + 5s` for `exec`): `504 Gateway Timeout` with `{ "code": "machine_timeout" }`, and `brevityd` sends `StreamClose` so the machine cancels work immediately.
  - Duplicate machine reconnect: `brevityd` replaces the old live entry in `MachineRegistry`, aborts the superseded stream, and keeps `status = 'online'` without bouncing offline.

---

## Implementation Phases

Execute one requested phase at a time. Do not combine or run phases concurrently. If implementation needs to cross a phase boundary, explain why and get user approval first.

### Phase 1 — Fleet Control Plane, `machine.toml` Daemon & Reverse Tunnel Core · deps: none · ✅ DONE

- **Deliverables:**
  - `crates/brevity-core/src/{ids.rs, auth.rs, error.rs, machine_config.rs}`: add `MachineSlug`, `ServiceName`, `MachineTag`, `MachineScope`, `machine:*` `Capability` variants, `BrevityError::ServiceUnavailable`/`GatewayTimeout`, and strict `MachineConfig` (`machine.toml`) parser + `preset = "full"` expansion + tilde expansion.
  - `crates/brevity-proto/proto/machine.proto` & `crates/brevity-proto/build.rs`: define `MachineService::Session` multiplexed stream envelope (`Hello`, `Welcome`, `CapabilitiesUpdate`, `Heartbeat`, `Ping`, `GracefulShutdown`, `Revoked`, `UnaryRequest`/`UnaryResponse`, `StreamOpen`/`StreamData`/`StreamResize`/`StreamSignal`/`StreamExit`/`StreamClose`).
  - `crates/brevityd/migrations/0003_machines.sql`: expand `audit_log.surface` check, add `tokens.machine_scopes`, create `machine_join_tokens`, `machines`, and `machine_leases`.
  - `crates/brevityd/src/control/{auth.rs, tokens.rs}`: reject `brv_join_` and `brv_mach_` in standard `Principal` extractor before the `brv_` check. Persist and check `machine_scopes` on token create and lookup.
  - `crates/brevityd/src/machines/{mod.rs, registry.rs, grpc.rs, http.rs, leases.rs, reaper.rs}`:
    - Startup reconciliation resetting stale `online` rows to `offline`.
    - `MachineRegistry` holding live streams, stream-ID multiplexers, credit-based flow control, duplicate-reconnect replacement, and `?wait` reconnect notifiers.
    - Join-token CRUD, `POST /v1/machines/enroll`, `GET/DELETE /v1/machines`, lease acquire/list/release + conflict enforcement, ephemeral auto-prune reaper (`15s` interval).
    - Wire `MachineServiceServer` onto `:50051` in `crates/brevityd/src/main.rs` with `http2_keepalive_interval(20s)`, `http2_keepalive_timeout(10s)`, and `16 MiB` max message size.
  - `crates/brevity-cli/src/machine/{mod.rs, daemon.rs, sysinfo.rs, service.rs}`:
    - `brevity machine token create|ls|revoke`, `brevity machine init|test|join|daemon|reload|ls|inspect|revoke`, `brevity machine lease acquire|ls|release`, `brevity machine service install|uninstall` (systemd user unit on Linux, LaunchAgent plist on macOS).
    - `SIGHUP` live reload of `machine.toml` pushing `CapabilitiesUpdate`, `SIGTERM` graceful ephemeral removal, backoff reconnect loop, and `system_info` collector (OS, arch, CPU, RAM, GPU probe).
- **Verify:**
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and existing `cargo test --workspace` pass.
  - New integration test `crates/brevityd/tests/p_machines_core.rs` proves:
    - Minting a single-use join token enrolls one machine and rejects a second use with `401`/`403`.
    - `brevityd` rejects `brv_join_` and `brv_mach_` tokens with `403` on `/v1/apps` and `/v1/tenants`.
    - Connected machine reports `online` and `system_info`. Editing `machine.toml` and triggering reload updates `offered_capabilities` live without dropping the session.
    - Duplicate reconnect replaces the old stream cleanly without leaving the machine offline.
    - Tenant B tokens cannot see Tenant A machines. `machine_scopes` (`inherit_apps`, `list`, `tags`) enforces exact visibility.
    - Lease acquire/renew/conflict (`409 machine_leased`) and owner `?force=true` release behave as specified.
    - Offline machine returns `503 machine_offline` immediately and unblocks when `?wait=5` sees a reconnect.
    - Ephemeral machine auto-deletes after `ephemeral_grace_secs` on crash and deletes immediately on graceful shutdown.
    - Revoking a machine disconnects its live tunnel immediately and records a `machine_control` audit row.
- **Checklist:**
  - [x] `brevity-core` IDs, `MachineScope`, `machine:*` capabilities, `503`/`504` errors, `MachineConfig` parser
  - [x] `machine.proto` contract and codegen
  - [x] `0003_machines.sql` migration + startup online reconciliation + ephemeral reaper
  - [x] `auth.rs` prefix guard + `tokens.rs` `machine_scopes` support
  - [x] `brevityd` `MachineService` + `MachineRegistry` + HTTP fleet/join/lease endpoints + tonic keepalive
  - [x] `brevity-cli` `machine` subcommands, daemon reconnect, `SIGHUP` reload, systemd/LaunchAgent installer
  - [x] `p_machines_core` integration tests passing + full workspace green
- **Implementation notes for later phases:**
  - `MachineService` uses `rpc Session` (not `Connect`) because `tonic` generates `MachineServiceClient::connect`.
  - Added `POST /v1/machines/{machine}/ping?wait=<0..=30>` for live offline/reconnect checks.
  - `brevity machine` local commands accept `-f`/`--machine-config` (`BREVITY_MACHINE_CONFIG`) and also accept `--config` when `BREVITY_CONFIG` is unset to avoid colliding with global CLI `--config`.

---

### Phase 2 — Remote Command Execution & Interactive PTY (`exec` + `pty`) · deps: P1 · ✅ DONE

- **Deliverables:**
  - `Cargo.toml` & `crates/brevityd/Cargo.toml`: enable `axum = { version = "0.8", features = ["ws"] }`.
  - `crates/brevity-cli/Cargo.toml`: add `portable-pty` and `tokio-tungstenite` (with `rustls-tls-webpki-roots`).
  - `crates/brevity-cli/src/machine/exec.rs`:
    - Local `[exec]` policy enforcement: `enabled`, `allowed_prefixes`, `denied_env` scrubbing, `default_cwd` + root-bounded `cwd` checks, `max_concurrent` semaphore, `timeout_secs`, and Unix `setsid` process-group termination (`SIGTERM` -> 2s -> `SIGKILL` to `-pgid`) on timeout or cancel.
    - Unary `ExecRun` handler (4 MiB per-stream cap) and streaming `ExecStreamOpen` handler.
    - Interactive `PtyOpen` handler using `portable-pty` supporting stdin/stdout streaming, `StreamResize`, `StreamSignal`, and `StreamExit`.
  - `crates/brevityd/src/machines/exec.rs`:
    - `POST /v1/machines/{m}/exec` (unary JSON and `?stream=true` NDJSON) and `GET /v1/machines/{m}/pty` (WebSocket).
    - Enforce `machine:exec`, `machine_scopes`, `all`/`exec` lease checks, and enqueue `machine_exec` audit entries (recording command summary, exit code, and duration).
  - `crates/brevity-cli/src/machine/client_exec.rs`:
    - `brevity machine exec <m> [--cwd ...] [--timeout ...] [--env K=V] -- <cmd...>` (streams output and exits with remote exit code).
    - `brevity machine shell <m> [--cwd ...] [-- cmd...]` (raw local tty + `SIGWINCH` forwarding over WebSocket `/pty`).
- **Verify:**
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass.
  - New integration test `crates/brevityd/tests/p_machines_exec.rs` proves:
    - Unary and streaming `exec` return exact stdout, stderr, and non-zero exit codes.
    - `exec` timeout kills the entire subprocess tree (including spawned background `sleep` child) and reports `timed_out = true`.
    - Machine rejects `exec` when `[exec] enabled = false`, rejects commands outside `allowed_prefixes`, and strips `denied_env` variables.
    - Active `exec` or `all` lease held by Agent A blocks Agent B's `exec` and `pty` with `409 machine_leased`.
    - Interactive WebSocket `/pty` runs a shell command, handles a `resize` frame, delivers `SIGINT`, and emits `exit` frame cleanly.
- **Checklist:**
  - [x] Enable Axum `"ws"` feature and CLI `portable-pty` + `tokio-tungstenite` dependencies
  - [x] Machine daemon `exec` + `pty` handlers with policy checks and process-group kill
  - [x] `brevityd` `POST /v1/machines/{m}/exec` and `WS /v1/machines/{m}/pty` with lease and audit hooks
  - [x] CLI `brevity machine exec` and `brevity machine shell`
  - [x] `p_machines_exec` integration tests passing + full workspace green
- **Deviation:** `p_machines_exec.rs` lives in `crates/brevity-cli/tests/` (where `brevityd` is a dev-dependency) so it tests the real `brevity-cli` daemon and `brevityd` in-process without a circular workspace dependency.

---

### Phase 3 — Remote Machine Filesystem (HTTP FS + `brevity mount --machine` FUSE) · deps: P1 · ✅ DONE

- **Deliverables:**
  - `crates/brevity-cli/src/machine/fs_jail.rs`:
    - Cross-platform `MachineFsJail` over configured `[[fs.roots]]`: Linux implementation using `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` and macOS implementation using step-by-step `openat` + `O_NOFOLLOW` + `fcntl(F_GETPATH)` prefix check.
    - Virtual root mapping: map `/` directly to host `/` when `machine.toml` defines one root with `name = "root"` and `path = "/"`. Otherwise expose a read-only level-0 directory listing each `root.name`.
    - Per-root `read_only` enforcement, local `MachineFsHandleManager` (idle TTL + token/disconnect cleanup), and `DeleteRecursive` safe unlink walk.
  - `crates/brevityd/src/fs/grpc.rs`:
    - Inspect optional gRPC metadata `x-brevity-machine: <slug>`. Update `FsGrpcService::auth` so machine-targeted requests require `machine:fs:read` / `machine:fs:write` (instead of app `fs:read` / `fs:write`), check `machine_scopes` and `all`/`fs` leases, and forward the `FsOp` unary request through `MachineRegistry` to the target machine. Preserve 100% existing app FS behavior when header is absent.
  - `crates/brevityd/src/machines/fs_http.rs`:
    - `GET /v1/machines/{m}/fs/list`, `GET/PUT/DELETE /v1/machines/{m}/fs/file/{*path}` (`Range`, `ETag`, `If-Match` `412`, `?download=1`, `?recursive=true`), `POST /v1/machines/{m}/fs/mkdir/{*path}`, `POST /v1/machines/{m}/fs/rename`, audited under `machine_fs`.
  - `crates/brevity-cli/src/mount/mod.rs` & `crates/brevity-cli/src/main.rs`:
    - Add `--machine <slug>` flag to `brevity mount` (mutually exclusive with `--app`), attaching `x-brevity-machine` metadata on every `FsService` RPC.
    - Add `brevity machine fs ls|cat|put|rm|mkdir <m> <path>`.
- **Verify:**
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass (including macOS `cfg` compile check via unit tests for path normalization).
  - New integration test `crates/brevityd/tests/p_machines_fs.rs` proves:
    - HTTP FS list, read (with `Range` `206`), write (with `If-Match` `412` conflict), mkdir, rename, and `?recursive=true` delete work end-to-end across the reverse tunnel.
    - Symlink inside an exposed root pointing to `/etc/passwd` fails with `EACCES`/`ENOENT` and never leaks host files outside `fs.roots`.
    - Writing to a `read_only = true` root fails even with a `machine:fs:write` token.
    - On Linux with `/dev/fuse`, `brevity mount /tmp/... --machine <slug>` mounts the remote machine's roots and supports standard `ls`, `cat`, file write, `mkdir`, and `rm` syscalls.
- **Checklist:**
  - [x] Cross-platform `MachineFsJail` (Linux `openat2` + macOS `openat`/`F_GETPATH`) + handle manager
  - [x] `FsGrpcService` `x-brevity-machine` relay path
  - [x] `brevityd` HTTP machine FS endpoints (`Range`, `ETag`/`If-Match`, rename, recursive delete)
  - [x] `brevity mount --machine <slug>` and `brevity machine fs` CLI commands
  - [x] `p_machines_fs` integration + FUSE tests passing
- **Deviation:** `p_machines_fs.rs` lives in `crates/brevity-cli/tests/` alongside `p4_fuse_mount.rs` to test the real daemon and FUSE mount in-process.

---

### Phase 4 — Open Port Forwarding (`net:tunnel`) & Browser CDP Helper (`browser`) · deps: P1 · ✅ DONE

- **Deliverables:**
  - `crates/brevity-cli/src/machine/net.rs`:
    - Local `[net]` policy enforcement and dialer for `TunnelOpen` streams: resolves named `[[net.services]]` (TCP or `unix://` socket), checks `allowed_ports` and `allow_arbitrary_loopback`, and rejects undeclared non-loopback targets.
    - Bidirectional async copy between the local TCP/Unix stream and multiplexed tunnel `StreamData` frames with credit flow control.
  - `crates/brevity-cli/src/machine/browser.rs`:
    - `[browser]` manager supporting `attach`, `launch`, and `attach_or_launch` modes.
    - Auto-detects Chromium/Chrome/Brave binaries on Linux and macOS, probes `http://127.0.0.1:<cdp_port>/json/version`, starts the browser in `~/.brevity/browser-profile` when `profile_dir` is empty, registers built-in service `cdp`, and handles `BrowserEnsure` RPCs.
  - `crates/brevityd/src/machines/net.rs`:
    - `GET /v1/machines/{m}/tunnel` (WebSocket binary stream, `?service=` or `?target=`) and `POST /v1/machines/{m}/browser/ensure`.
    - Enforce `machine:tunnel`, `machine_scopes`, `all`/`browser` lease checks (when `service == "cdp"` or calling `/browser/ensure`), and `machine_tunnel` audit logging.
  - `crates/brevity-cli/src/machine/client_tunnel.rs`:
    - `brevity machine tunnel <m> --service <name>|--remote <addr> --local <tcp_or_unix_addr>`: accepts multiple concurrent local TCP or Unix connections and bridges each over `/v1/machines/{m}/tunnel`.
    - `brevity machine browser <m> [--local-port 9222]`: calls `/browser/ensure`, starts a local proxy that rewrites `Host` and `/json*` port fields when `local_port != remote_port`, and prints `http_url` and `ws_url`.
- **Verify:**
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass.
  - New integration test `crates/brevityd/tests/p_machines_net.rs` proves:
    - Concurrent TCP connections through `brevity machine tunnel` reach a local echo/HTTP server on the machine and transfer > 4 MiB with flow control intact.
    - Unix-socket service forwarding bridges a local Unix socket server across the reverse tunnel.
    - Requesting an undeclared non-loopback IP or disallowed port fails with `403`.
    - `brevity machine browser` against a mock CDP HTTP+WS server on port `P1` bound locally to port `P2 != P1` rewrites `Host` and `webSocketDebuggerUrl` to `127.0.0.1:P2` and completes a WebSocket CDP JSON-RPC round-trip.
    - Active `browser` lease held by Agent A blocks Agent B from opening `cdp` (`409 machine_leased`) while still permitting Agent B to tunnel a non-browser service like `ollama`.
- **Checklist:**
  - [x] Machine daemon `[net]` policy + TCP/Unix dialer + flow-controlled stream bridge
  - [x] Machine daemon `[browser]` CDP probe/launcher + built-in `cdp` service registration
  - [x] `brevityd` `WS /v1/machines/{m}/tunnel` + `POST /v1/machines/{m}/browser/ensure`
  - [x] CLI `brevity machine tunnel` (TCP + Unix) and `brevity machine browser` (CDP proxy + Host/port rewrite)
  - [x] `p_machines_net` integration tests passing + full workspace green
- **Deviation:** `p_machines_net.rs` lives in `crates/brevity-cli/tests/` so it runs the real daemon, TCP/Unix tunnels, and CDP proxy in-process.

---

### Phase 5 — Desktop Screen (VNC/RFB Bridge + Screenshot & Input API) & Clipboard · deps: P1, P4 · ✅ DONE

- **Deliverables:**
  - `crates/brevity-cli/Cargo.toml`: add `image` (minimal features `["png", "jpeg"]`) and `flate2` (for RFB Zlib/ZRLE decoding) + `des` (for RFB VNC password challenge).
  - `crates/brevity-cli/src/machine/rfb.rs`:
    - Pure-Rust RFB 3.8 client connecting to `screen.vnc_addr` (`127.0.0.1:5900`), handling NoAuth and VNC-Auth (`vnc_password_env`), Raw/CopyRect/Zlib framebuffer updates, PNG/JPEG encoding with optional `max_width` resize, and `PointerEvent`/`KeyEvent` dispatch.
    - View-only RFB stream filter for `VncOpen { view_only: true }` that strips client-to-server `KeyEvent` (`4`) and `PointerEvent` (`5`) messages while forwarding framebuffer requests and updates.
  - `crates/brevity-cli/src/machine/screen.rs` & `clipboard.rs`:
    - Screen adapter selecting VNC primary backend (`backend = "vnc"`) or OS CLI fallback (`screencapture`/`grim`/`scrot` + `xdotool`/`ydotool`/`cliclick`), honoring `screen.allow_control`.
    - Clipboard adapter using `pbpaste`/`pbcopy` (macOS), `wl-paste`/`wl-copy` (Wayland), or `xclip`/`xsel` (X11), honoring `clipboard.enabled` and `clipboard.allow_write`.
    - Extend `brevity machine test` to probe VNC reachability, fallback tools, and macOS screen permission warnings.
  - `crates/brevityd/src/machines/screen.rs`:
    - `GET /v1/machines/{m}/screen/info`, `GET /v1/machines/{m}/screen/screenshot`, `POST /v1/machines/{m}/screen/input`, `GET /v1/machines/{m}/screen/vnc` (WebSocket), and `GET/PUT /v1/machines/{m}/clipboard`.
    - Enforce `machine:screen:read` vs `machine:screen:control`, `machine:clipboard`, `screen` lease (blocks other callers' `screen:control` while allowing `screen:read`), and `machine_screen` / `machine_clipboard` audit events.
  - `crates/brevity-cli/src/machine/client_screen.rs`:
    - `brevity machine screen info|shot|click|type|key|vnc <m>` and `brevity machine clipboard get|set <m>`.
- **Verify:**
  - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass.
  - New integration test `crates/brevityd/tests/p_machines_screen.rs` against an in-process mock RFB 3.8 server proves:
    - `GET .../screen/screenshot?format=png&max_width=320` returns a valid resized PNG and accurate `X-Screen-*` / `X-Image-*` headers.
    - `POST .../screen/input` sends exact RFB `PointerEvent` and `KeyEvent` frames to the mock VNC server and fails with `403` when `screen.allow_control = false`.
    - `WS .../screen/vnc` with a `machine:screen:read`-only token streams framebuffer updates while silently dropping client `PointerEvent` and `KeyEvent` frames.
    - Active `screen` lease by Agent A blocks Agent B's `screen/input` (`409 machine_leased`) while allowing Agent B's `screen/screenshot`.
    - Clipboard `PUT` fails with `403` when `clipboard.allow_write = false`.
- **Checklist:**
  - [x] Embedded RFB 3.8 client (handshake, framebuffer PNG/JPEG + resize, pointer/key events, view-only proxy filter)
  - [x] Screen adapter with OS-tool fallback + Clipboard adapter + `brevity machine test` probes
  - [x] `brevityd` screen + VNC WS + clipboard endpoints with lease and audit enforcement
  - [x] CLI `brevity machine screen` and `brevity machine clipboard` commands
  - [x] `p_machines_screen` integration tests passing + full workspace green
- **Deviation:** `p_machines_screen.rs` lives in `crates/brevity-cli/tests/` so it runs the real daemon, mock RFB 3.8 server, and VNC proxy in-process.

---

### Phase 6 — Composite `brevity machine attach`, Fleet Example & Docs · deps: P2, P3, P4, P5 · ✅ DONE

- **Deliverables:**
  - `crates/brevity-cli/src/machine/attach.rs`:
    - `brevity machine attach <m> [--mount <dir>] [--services all|a,b] [--lease <secs>] [--manifest-out <path>]`: orchestrates FUSE mount (on Linux), service tunnels (including `cdp` with Host/port rewrite), and optional lease renewal. Writes a JSON connection manifest and releases leases and mounts cleanly on `SIGINT`/`SIGTERM`.
  - `example/machine/` & `docker-compose.yml` (demo profile):
    - Add an ephemeral `demo-machine` container running `brevity machine daemon` (`preset = "full"`, `ephemeral = true`, plus a sample local HTTP service on `127.0.0.1:9999`) joining the local stack.
    - Extend `example/agent/run_demo.sh` to check machine discovery, `brevity machine exec`, remote FS read/write, and `brevity machine tunnel` hitting the machine's local service.
  - Documentation:
    - Add `docs/machines.md` covering `machine.toml` reference, personal PC systemd/LaunchAgent setup, ephemeral worker setup, Browser CDP workflow (`agent-browser` / Playwright), VNC screen setup, and Caddy HTTPS compatibility.
    - Update `README.md`, `docs/cli-reference.md`, and `docs/api-reference.md` with machine commands and endpoints.
- **Verify:**
  - `cargo test --workspace` passes (including an `attach` lifecycle test checking manifest emission and clean lease release on shutdown).
  - `docker compose --profile demo run --rm --build agent` passes with machine checks included (`ALL DEMO CHECKS PASSED`).
  - Docs reviewed for ASD-STE100 clarity and accurate commands/URLs.
- **Checklist:**
  - [x] `brevity machine attach` orchestrator with lease renewal and clean teardown
  - [x] `example/machine/` demo worker + extended `example/agent/run_demo.sh`
  - [x] `docs/machines.md` + updates to `README.md`, `docs/cli-and-mount.md`, `docs/api-reference.md`
  - [x] Full workspace tests and Docker Compose demo checks passing
- **Deviation:** `p_machines_attach.rs` lives in `crates/brevity-cli/tests/`, and CLI command docs were added to the existing `docs/cli-and-mount.md` file rather than creating a duplicate `docs/cli-reference.md`.

---

### Conventions (all phases)
- Follow `/home/malay/Code/brevity/AGENTS.md`: **zero code comments anywhere** (no `//`, `/* */`, or `#` comments in source, SQL, proto, TOML, or shell files, except a line-1 shebang). Apply Ponytail simplicity at full intensity and ASD-STE100 in docs.
- Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` before marking any phase done.
- **Contract freeze:** `0003_machines.sql`, `crates/brevity-proto/proto/machine.proto`, `MachineConfig` (`machine.toml`), and `MachineScope` / `Capability` variants freeze in Phase 1. Changing any frozen contract requires updating this spec first.

### Keeping this spec current
- Update the status marker on the phase heading (`—` → `IN PROGRESS` → `CODE DONE, VERIFICATION PENDING` → `✅ DONE`) and tick the checklist as you go.
- Update the plan to current truth. Add one brief deviation note only when behavior, scope, contracts, or phase boundaries materially change.
- After a phase lands, add only detail that would surprise the next reader. Skip anything the code already says plainly.
- Put unresolved problems in Open Decisions or a Follow-up note with enough detail to act later. Do not fix them outside the requested phase.

---

## Open Decisions

1. **Tenant UI (`web/`) fleet panel:** Deferred to a future `004_machines_ui.md` spec. Default for v1 is CLI and HTTP/WebSocket API only.
2. **Multi-node `brevityd` tunnel routing:** Not needed for single-instance deployments. If `brevityd` scales horizontally later, `machines.connected_node_id` plus internal node-to-node gRPC forwarding can route requests to the node holding the tunnel without changing client or machine contracts.
3. **SSH `ProxyCommand` helper (`brevity machine ssh-proxy <m>`):** Easy future CLI sugar over `net:tunnel` targeting `127.0.0.1:22`. Omitted from v1 because `brevity machine shell` + `brevity machine tunnel --service ssh` already cover terminal and SSH workflows.

---

## Risks

- **Compromised personal machine or broad `machine.toml`:** Default-deny config, explicit opt-in per surface/root/service, `denied_env` scrubbing, and loopback-only default dialing limit exposure. Separate `brv_mach_` credentials hold zero DB, blob, or admin scope, and local (`Ctrl+C`) or remote (`DELETE /v1/machines/{m}`) revocation cuts access immediately.
- **Reverse-tunnel stalls under heavy VNC or file transfer:** Per-stream credit-based flow control (`64 KiB` frames, `2 MiB` window) pauses slow streams individually without blocking heartbeats or concurrent `exec` calls.
- **Caddy or NAT idle disconnects:** Tonic `20s` HTTP/2 keepalive, app-level `20s` heartbeats, jittered reconnect backoff, and duplicate-reconnect session replacement recover connections automatically.
- **macOS TCC privacy blocks on screenshots and input:** `brevity machine test` checks display capture during setup and prints exact macOS Privacy instructions. The daemon also prefers built-in macOS Screen Sharing (VNC) as the primary backend.
- **Orphan processes after `exec` timeout or network drop:** Each `exec` and `pty` runs in its own Unix process group (`setsid`). The daemon signals `-pgid` on timeout, cancel, or tunnel disconnect.
