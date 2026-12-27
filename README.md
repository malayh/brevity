<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="web/public/assets/brevity-logo-on-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="web/public/assets/brevity-logo-on-light.svg">
    <img alt="Brevity" src="web/public/assets/brevity-logo-on-dark.svg" height="36">
  </picture>
</h1>

Brevity is a multi-tenant, multi-user, multi-agent System of Records.

Define an application in one `.brevity` file. Brevity provisions four isolated storage primitives for that application, plus a connected machine fleet:

1. **Structured DB:** PostgreSQL 16 with `pgvector`, `pg_trgm`, `pgcrypto`, full-text search, and `JSONB`. Evolve schemas with tracked SQL migrations and protect data with continuous WAL archiving and point-in-time recovery (PITR).
2. **Blob Storage:** S3-backed object buckets exposed through an HTTP streaming API and a path-style S3 SigV4 gateway.
3. **POSIX Filesystem:** A tenant-rooted directory tree (`/<tenant>/<app>`) mountable inside Linux agent containers with `brevity mount` (FUSE over gRPC) or accessible through an HTTP fallback and `brevity fs`.
4. **Code Repositories (Git):** App-scoped bare Git repositories over Git Smart HTTP (`/v1/git/{tenant}/{app}/{repo}.git`) and Code REST APIs. Includes `brevity repo` auth helpers and server-side force-push and branch-delete guards for agent tokens.
5. **Machines Fleet:** Connected Linux and macOS machines dialing out over a reverse gRPC tunnel. Exposes files, shell commands, local TCP or Unix services, humanized browser control (extension and CDP), desktop VNC screens, and clipboards to scoped agents.

Brevity owns storage, tenancy isolation, capability tokens, migrations, and audit logs. Agents run outside Brevity and interact through HTTP, CLI, Postgres drivers, S3 SDKs, or mounted local files.

## Architecture

| Service | Default Port | Purpose |
|---|---|---|
| HTTP Control & Data API | `8080` | Auth, tenants, tokens, `.brevity` apply, Auto-CRUD REST, SQL, HTTP Blob, HTTP FS, Git Smart HTTP & Code REST, Machines HTTP/WS, PITR, audit |
| TLS Postgres Wire Proxy | `5433` | Direct `psql` / `psycopg` / `pgx` / `sqlx` connections using capability tokens |
| S3 SigV4 Gateway | `9001` | Path-style S3 endpoint for `aws` CLI, `boto3`, and `aws-sdk-s3` |
| gRPC `FsService` & `MachineService` | `50051` | POSIX filesystem transport for `brevity mount` and reverse tunnel for `brevity machine daemon` |
| Tenant Web UI | `6623` | Responsive React + Tailwind UI (`Overview`, `Files` + Monaco, `Blobs`, `Database` Studio, `Code` repos with Monaco/diffs/merge, and `Machines` with PTY, remote files, fullscreen VNC, and leases) |

## Quick Start

### Try Locally With Docker Compose

Start the full local stack (`minio`, `minio-init`, `postgres`, `brevityd`, and `ui`):

```bash
cp .env.example .env
docker compose up -d --build
curl -sf http://127.0.0.1:8080/healthz
curl -sf http://127.0.0.1:6623/healthz
```

Expected health response:

```json
{"db":"ok","s3":"ok","fs":"ok","git":"ok"}
```

Run the example agent container to verify every storage surface and machine flow end to end:

```bash
docker compose --profile demo run --rm agent
```

Open the Tenant Web UI at `http://127.0.0.1:6623` and sign in with any tenant user account.

### Install the CLI and Connect a Machine

```bash
curl -fsSL https://raw.githubusercontent.com/malayh/brevity/main/scripts/install.sh | sh
brevity login
brevity machine setup
```

### How-To Guides

See [docs/how-to.md](docs/how-to.md) for full task guides:

- [Self-Host Brevity in Production](docs/how-to.md#self-host-brevity-in-production) — GHCR images, Caddy HTTPS, any S3 backend, separate backup bucket, Docker volumes, and `pgBackRest`.
- [Create the First Tenant, User, and CLI Login](docs/how-to.md#create-the-first-tenant-user-and-cli-login) — bootstrap a tenant and `owner` user, install `brevity`, and log in once with a non-expiring personal CLI token.
- [Connect and Manage a Machine](docs/how-to.md#connect-and-manage-a-machine) — personal PC wizard, headless Linux servers, ephemeral worker pools, temporary pause, upgrades, and revoke.
- [Give a Container Full Access to Files, Blobs, Database, and Machines](docs/how-to.md#give-a-container-full-access-to-files-blobs-database-and-machines) — mint a scoped token, mount files with FUSE, and wire DB, S3, and machines.
- [Control a Running Browser Over CDP](docs/how-to.md#control-a-running-browser-over-cdp) — install the Brevity browser extension for humanized `brevity machine browse` actions, Playwright, and `agent-browser`, or use an isolated profile.
- [Expose Local Services and Desktop VNC](docs/how-to.md#expose-local-services-and-desktop-vnc) — tunnel Ollama, dev servers, or Unix sockets, and access VNC screen and clipboard.
- [Create and Evolve an App with Manifests](docs/how-to.md#create-and-evolve-an-app-with-manifests) — write a `.brevity` manifest, apply incremental migrations, and manage records in the Tenant Web UI.
- [Host App Code Repositories with Git](docs/how-to.md#host-app-code-repositories-with-git) — declare `[[repos]]`, clone and push with `brevity repo`, browse diffs and merge branches in Web UI `Code`, and mirror to GitHub.
- [Recover From Agent Mistakes](docs/how-to.md#recover-from-agent-mistakes) — revoke a token immediately, inspect the audit log, stage Point-in-Time Recovery, and promote to live.
- [Manage Users, Personal CLI Tokens, and Agent Scopes](docs/how-to.md#manage-users-personal-cli-tokens-and-agent-scopes) — add tenant users, switch default tenants, revoke CLI tokens, and scope agents by app, machine, or tag.

## Documentation

- [How-To Guide](docs/how-to.md) — production self-hosting, machine setup, container access, browser automation, Git repos, and recovery recipes.
- [Quickstart Guide](docs/quickstart.md) — start Brevity, install the CLI, apply your first app, and connect an agent container.
- [Manifest Reference](docs/manifest.md) — `.brevity` v1 TOML schema, `[[repos]]`, `sql_file`, checksum drift rules, and migrations.
- [Auth and Tenancy](docs/auth-and-tenancy.md) — root keys, user JWTs, personal CLI tokens, capability tokens, scopes, and isolation boundaries.
- [API Reference](docs/api-reference.md) — HTTP endpoints, REST filter grammar, SQL GUCs, TLS PG proxy, S3 gateway, FS APIs, Git Smart HTTP & Code REST, Machines APIs, and PITR.
- [CLI and FUSE Mount](docs/cli-and-mount.md) — full `brevity` command reference (including `repo` and `machine browse`), container FUSE configuration, and non-FUSE fallback.
- [Machines Guide](docs/machines.md) — `machine.toml` reference, personal PC services, ephemeral workers, browser extension and humanized browsing, fullscreen VNC screens, leases, and `attach`.
- [Interactive Architecture Diagram](docs/architecture.html) — self-contained browser diagram of every Brevity component and feature flow.
- [Operations and PITR](docs/operations-and-pitr.md) — environment variables, TLS certificates, `pgBackRest` backups, and PITR runbook.
