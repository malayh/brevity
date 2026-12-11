<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="web/public/assets/brevity-logo-on-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="web/public/assets/brevity-logo-on-light.svg">
    <img alt="Brevity" src="web/public/assets/brevity-logo-on-dark.svg" height="36">
  </picture>
</h1>

Brevity is a multi-tenant, multi-user, multi-agent System of Records.

Define an application in one `.brevity` file. Brevity provisions three isolated storage primitives for that application:

1. **Structured DB:** PostgreSQL 16 with `pgvector`, `pg_trgm`, `pgcrypto`, full-text search, and `JSONB`. Evolve schemas with tracked SQL migrations and protect data with continuous WAL archiving and point-in-time recovery (PITR).
2. **Blob Storage:** S3-backed object buckets exposed through an HTTP streaming API and a path-style S3 SigV4 gateway.
3. **POSIX Filesystem:** A tenant-rooted directory tree (`/<tenant>/<app>`) mountable inside Linux agent containers with `brevity mount` (FUSE over gRPC) or accessible through an HTTP fallback and `brevity fs`.
4. **Machines Fleet:** Connected Linux and macOS machines dialing out over a reverse gRPC tunnel to expose files, shell commands, local TCP or Unix services, browser CDP, desktop VNC screens, and clipboards to scoped agents.

Brevity owns storage, tenancy isolation, capability tokens, migrations, and audit logs. Agents run outside Brevity and interact through HTTP, CLI, Postgres drivers, S3 SDKs, or mounted local files.

## Architecture

| Service | Default Port | Purpose |
|---|---|---|
| HTTP Control & Data API | `8080` | Auth, tenants, tokens, `.brevity` apply, Auto-CRUD REST, SQL, HTTP Blob, HTTP FS, Machines HTTP/WS, PITR, audit |
| TLS Postgres Wire Proxy | `5433` | Direct `psql` / `psycopg` / `pgx` / `sqlx` connections using capability tokens |
| S3 SigV4 Gateway | `9001` | Path-style S3 endpoint for `aws` CLI, `boto3`, and `aws-sdk-s3` |
| gRPC `FsService` & `MachineService` | `50051` | POSIX filesystem transport for `brevity mount` and reverse tunnel for `brevity machine daemon` |
| Tenant Web UI | `6623` | React + Tailwind tenant-first UI (`Overview`, `Files` + Monaco, read-only `Blobs`, multi-schema `Database` Studio, and `Machines` fleet with PTY, remote files, VNC, and leases) |

## Quickstart (Docker Compose)

Start the full server stack (`minio`, `minio-init`, `postgres`, `brevityd`, and `ui`):

```bash
cp .env.example .env
docker compose up -d --build
curl -sf http://127.0.0.1:8080/healthz
curl -sf http://127.0.0.1:6623/healthz
```

Open the Tenant Web UI at `http://127.0.0.1:6623` and sign in with any tenant user account (admin accounts have no web UI).

Expected health response:

```json
{"db":"ok","s3":"ok","fs":"ok"}
```

Run the example agent container to verify every storage surface from inside a container:

```bash
docker compose --profile demo run --rm agent
```

The demo container runs [example/agent/run_demo.sh](example/agent/run_demo.sh) against [example/crm.brevity](example/crm.brevity) and an ephemeral `demo-machine` worker container. It creates a tenant, mints a capability token, applies the CRM manifest, and tests Auto-CRUD REST, raw SQL, TLS `psql`, HTTP Blob, presigned URLs, Python `boto3` S3, HTTP FS, Linux FUSE `brevity mount` with `git commit`, PITR, Brevity Machines (join, exec, remote FS, service tunnel), and the audit log.

## Install CLI

```bash
curl -fsSL https://raw.githubusercontent.com/malayh/brevity/main/scripts/install.sh | sh
brevity login
brevity machine setup
```

## Documentation

- [Quickstart Guide](docs/quickstart.md) — start Brevity, install the CLI, apply your first app, and connect an agent container.
- [Manifest Reference](docs/manifest.md) — `.brevity` v1 TOML schema, `sql_file`, checksum drift rules, and migrations.
- [Auth and Tenancy](docs/auth-and-tenancy.md) — root keys, user JWTs, capability tokens, scopes, and isolation boundaries.
- [API Reference](docs/api-reference.md) — HTTP endpoints, REST filter grammar, SQL GUCs, TLS PG proxy, S3 gateway, FS APIs, Machines APIs, and PITR.
- [CLI and FUSE Mount](docs/cli-and-mount.md) — full `brevity` command reference, container FUSE configuration, and non-FUSE fallback.
- [Machines Guide](docs/machines.md) — `machine.toml` reference, personal PC services, ephemeral workers, browser CDP, VNC screens, leases, and `attach`.
- [Interactive Architecture Diagram](docs/architecture.html) — self-contained browser diagram of every Brevity component and feature flow.
- [Operations and PITR](docs/operations-and-pitr.md) — environment variables, TLS certificates, `pgBackRest` backups, and PITR runbook.
