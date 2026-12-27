# CLI and FUSE Mount Guide

The `brevity` CLI provides commands for authentication, manifests, database queries, blobs, files, FUSE mounts, Git code repositories, machines, and point-in-time recovery.

## Global Options and Configuration

Every command accepts these global flags and environment variables:

| Flag | Environment variable | Default | Purpose |
| --- | --- | --- | --- |
| `--url` | `BREVITY_URL` | Saved config or `http://127.0.0.1:8080` | Control and HTTP API base URL |
| `--grpc-url` | `BREVITY_GRPC_URL` | Saved config or derived from API URL | gRPC endpoint for `mount` and `machine` |
| `--tenant` | `BREVITY_TENANT` | Saved default tenant | Default tenant slug for CLI commands |
| `--token` | `BREVITY_TOKEN` | Saved config token | Bearer token for authentication |
| `--config` | `BREVITY_CONFIG` | `~/.config/brevity/config.toml` | Local CLI configuration file |

Flags take priority over environment variables, and environment variables take priority over the config file.

## Installing the CLI

Install the latest `brevity` release binary with SHA-256 verification:

```bash
curl -fsSL https://raw.githubusercontent.com/malayh/brevity/main/scripts/install.sh | sh
```

## Authentication and Tenancy

Run interactive login to mint a non-expiring, revocable personal CLI token (`brv_pat_...`) and save your API URL, gRPC URL, and default tenant to `~/.config/brevity/config.toml` (`0600`). Your password is never saved:

```bash
brevity login
brevity auth status
brevity auth tokens ls
brevity auth tokens revoke <token-id>
brevity tenant use <tenant-slug>
```

You can also log in non-interactively with flags:

```bash
brevity --url https://api.example.com login --email admin@example.com --password "$ADMIN_PASS"
brevity --url http://127.0.0.1:8080 login --root-key "$BREVITY_ROOT_KEY"
```

Manage tenants, tokens, and audit logs:

```bash
brevity tenant create acme
brevity tenant ls

brevity token create \
  --tenant acme \
  --agent crm-bot \
  --name crm-demo \
  --apps crm \
  --machines inherit_apps \
  --caps db:migrate,db:read,db:write,direct:pg,blob:read,blob:write,direct:s3,fs:read,fs:write,code:read,code:write \
  --expires-in-hours 24

brevity token ls --tenant acme
brevity token revoke --tenant acme <token-id>

brevity audit tail --tenant acme --limit 50
```

## Apps and Database Commands

```bash
brevity apply ./example/crm.brevity --tenant acme
brevity status --tenant acme
brevity status crm --tenant acme

brevity db schema crm
brevity db query crm "SELECT id, name FROM accounts WHERE name = \$1" --params '["Acme Corp"]'
brevity db url --app crm --pg-port 5433
```

Pass the output of `brevity db url` directly to `psql` or any SQL client:

```bash
psql "$(brevity db url --app crm)" -c "SELECT count(*) FROM accounts;"
```

## Blob Commands

```bash
brevity blob put crm attachments docs/hello.txt ./hello.txt --content-type text/plain
brevity blob ls crm attachments --prefix docs/
brevity blob get crm attachments docs/hello.txt --output ./downloaded.txt
brevity blob presign crm attachments docs/hello.txt --method GET --ttl-secs 900
brevity blob rm crm attachments docs/hello.txt
```

Export S3 gateway environment variables for AWS CLI or `boto3`:

```bash
eval "$(brevity blob env --app crm --s3-port 9001)"
export AWS_ACCESS_KEY_ID="<s3_access_key>"
export AWS_SECRET_ACCESS_KEY="<s3_secret_key>"
```

`brevity blob env` sets `AWS_ENDPOINT_URL`, `AWS_REGION`, and `BREVITY_BUCKET_<BUCKET>` variables.

## Filesystem HTTP Fallback Commands

Use `brevity fs` on macOS, Windows, or Linux containers without `/dev/fuse`:

```bash
brevity fs mkdir crm notes
brevity fs put crm notes/todo.md ./todo.md
brevity fs ls crm notes
brevity fs cat crm notes/todo.md
brevity fs rm crm notes/todo.md
```

## Linux FUSE Mount (`brevity mount`)

On Linux, `brevity mount` mounts an app workspace or an entire tenant workspace as a local POSIX filesystem over gRPC (`:50051`).

Mount a single app workspace:

```bash
brevity --token "$BREVITY_TOKEN" mount /workspace/crm \
  --app crm \
  --grpc-url http://127.0.0.1:50051 \
  --cache-ttl 1
```

Mount all authorized app workspaces for the token (omit `--app`):

```bash
brevity --token "$BREVITY_TOKEN" mount /workspace \
  --grpc-url http://127.0.0.1:50051
```

The mount root exposes one subdirectory per authorized app (for example `/workspace/crm`). When you mount a single app, the app's files appear directly at `/workspace/crm`.

Mount a connected machine filesystem on Linux:

```bash
brevity --token "$BREVITY_TOKEN" mount /workspace/laptop \
  --machine my-laptop \
  --grpc-url http://127.0.0.1:50051
```

Press `Ctrl+C` or run `fusermount3 -u <mountpoint>` to unmount cleanly.

### Container Deployment Patterns for FUSE

Two container patterns work with `brevity mount`:

1. **In-container FUSE (simplest, used by [example/agent/run_demo.sh](../example/agent/run_demo.sh)):**
   Give the agent container `/dev/fuse` and `CAP_SYS_ADMIN`, start `brevity mount` in the background, and run the agent in the same container.
   ```yaml
   devices:
     - /dev/fuse:/dev/fuse
   cap_add:
     - SYS_ADMIN
   security_opt:
     - apparmor:unconfined
   ```
2. **Sidecar FUSE mount with shared propagation (least privilege for the agent):**
   Run `brevity mount` inside a dedicated sidecar container with `/dev/fuse` and `CAP_SYS_ADMIN`, bind-mounted with `rshared` propagation. Mount the same host directory into the unprivileged agent container with `rslave` propagation. The agent receives normal POSIX files without `CAP_SYS_ADMIN`.

### Mount Behavior Notes

- Brevity enforces every filesystem operation on the server inside a Linux `openat2` (`RESOLVE_BENEATH`) jail.
- Regular file writes bypass kernel writeback cache so concurrent mounts observe updates immediately.
- Standard developer tools including `git init`, `git add`, `git commit`, editors, and compilers operate directly on mounted paths.

## Code Repository Commands

```bash
brevity repo ls
brevity repo ls agents
brevity repo url agents assistant
brevity repo clone agents assistant ./assistant
brevity repo auth-setup
```

`brevity repo clone` configures repo-local `credential.helper` to `!brevity repo credential-helper`. Future `git pull`, `git fetch`, and `git push` calls authenticate without storing tokens in `.git/config`.

## Point-in-Time Recovery Commands

```bash
brevity recovery start --tenant acme --app crm --target 2026-01-15T12:00:00Z
brevity recovery status --tenant acme <job-id>
brevity recovery promote --tenant acme <job-id>
brevity recovery cleanup --tenant acme <job-id>
```

Omit `--app` on `recovery start` to stage a full tenant database recovery instead of a single app schema.

## Machine Commands

See [Machines Guide](machines.md) for full `machine.toml` syntax, background services, browser CDP, VNC screen, and Caddy details.

```bash
brevity machine token create --tenant acme --name laptop --max-uses 1
brevity machine token ls --tenant acme
brevity machine token revoke --tenant acme <id>

brevity machine init --name my-laptop --preset none
brevity machine test
brevity machine join --join-token brv_join_...
brevity machine daemon
brevity machine reload
brevity machine service install
brevity machine service uninstall

brevity machine ls --status online
brevity machine inspect my-laptop
brevity machine ping my-laptop --wait 10
brevity machine revoke my-laptop

brevity machine exec my-laptop -- uname -a
brevity machine shell my-laptop
brevity machine fs ls my-laptop
brevity machine fs cat my-laptop code/README.md
brevity machine fs put my-laptop code/out.txt ./out.txt
brevity machine fs mkdir my-laptop code/tmp
brevity machine fs rm my-laptop code/out.txt

brevity machine tunnel my-laptop --service ollama --local 127.0.0.1:11434
brevity machine browser-ext install
brevity machine browser-ext status
brevity machine browser-ext uninstall
brevity machine browser my-laptop --list
brevity machine browser my-laptop --local-port 9222
brevity machine browse tabs my-laptop
brevity machine browse open my-laptop https://example.com
brevity machine browse navigate my-laptop https://example.com/docs --tab 42
brevity machine browse read my-laptop --tab 42 --mode interactive
brevity machine browse scroll-read my-laptop --tab 42 --steps 3
brevity machine browse click my-laptop --tab 42 --ref e12
brevity machine browse type my-laptop "hello" --tab 42 --ref e15 --enter
brevity machine browse scroll my-laptop --tab 42 --dy 500
brevity machine browse key my-laptop Enter --tab 42
brevity machine browse shot my-laptop --tab 42 -o page.png
brevity machine browse close my-laptop --tab 42
brevity machine screen info my-laptop
brevity machine screen shot my-laptop --format png --max-width 1280 -o shot.png
brevity machine screen click my-laptop 640 360
brevity machine screen type my-laptop "hello"
brevity machine screen key my-laptop ctrl+l
brevity machine screen vnc my-laptop --local 127.0.0.1:5901 --view-only
brevity machine clipboard get my-laptop
brevity machine clipboard set my-laptop "hello"

brevity machine lease acquire my-laptop --surface screen --ttl 300
brevity machine lease ls my-laptop
brevity machine lease release my-laptop --surface screen

brevity machine attach my-laptop --mount /mnt/laptop --services all --lease 300 --manifest-out /tmp/laptop.json
```
