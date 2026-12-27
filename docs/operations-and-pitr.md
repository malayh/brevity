# Operations and Point-in-Time Recovery

This guide covers `brevityd` configuration, TLS setup, continuous WAL archiving, and point-in-time recovery (PITR) procedures.

## Environment Variables

Configure `brevityd` through environment variables.

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `BREVITY_DATABASE_URL` | Yes | None | PostgreSQL URL for the `brevity_control` database |
| `BREVITY_PG_ADMIN_URL` | Yes | None | Superuser PostgreSQL URL used to create tenant DBs, roles, and staging restores |
| `BREVITY_S3_ENDPOINT` | Yes | None | Backing S3 or MinIO endpoint URL (for example `http://minio:9000`) |
| `BREVITY_S3_BUCKET` | Yes | None | Backing S3 bucket name for tenant blobs and `pgBackRest` archives |
| `BREVITY_S3_ACCESS_KEY` | Yes | None | Backing S3 access key |
| `BREVITY_S3_SECRET_KEY` | Yes | None | Backing S3 secret key |
| `BREVITY_ROOT_KEY` | Yes | None | Bootstrap root key for admin creation and platform admin calls |
| `BREVITY_MASTER_KEY` | Yes | None | 64-character hex string (32 bytes) for AES-256-GCM encryption and presign HMAC |
| `BREVITY_BIND_ADDR` | No | `127.0.0.1:8080` | Control plane and HTTP data plane listen address |
| `BREVITY_PGPROXY_BIND_ADDR` | No | `127.0.0.1:5433` | PostgreSQL TLS wire proxy listen address |
| `BREVITY_S3_GATEWAY_BIND_ADDR` | No | `127.0.0.1:9001` | S3 SigV4 gateway listen address |
| `BREVITY_FS_GRPC_BIND_ADDR` | No | `127.0.0.1:50051` | Filesystem gRPC listen address |
| `BREVITY_TLS_CERT` | No | Self-signed ephemeral | PEM certificate path for the PostgreSQL wire proxy |
| `BREVITY_TLS_KEY` | No | Self-signed ephemeral | PEM private key path for the PostgreSQL wire proxy |
| `BREVITY_S3_REGION` | No | `us-east-1` | Region name for S3 requests |
| `BREVITY_BACKUP_S3_ENDPOINT` | No | `BREVITY_S3_ENDPOINT` | Optional S3 endpoint for `pgBackRest` archives and PITR |
| `BREVITY_BACKUP_S3_BUCKET` | No | `BREVITY_S3_BUCKET` | Optional S3 bucket for `pgBackRest` archives and PITR |
| `BREVITY_BACKUP_S3_ACCESS_KEY` | No | `BREVITY_S3_ACCESS_KEY` | Optional S3 access key for `pgBackRest` archives and PITR |
| `BREVITY_BACKUP_S3_SECRET_KEY` | No | `BREVITY_S3_SECRET_KEY` | Optional S3 secret key for `pgBackRest` archives and PITR |
| `BREVITY_BACKUP_S3_REGION` | No | `BREVITY_S3_REGION` | Optional S3 region for `pgBackRest` archives and PITR |
| `BREVITY_BACKUP_S3_PATH` | No | `/pgbackrest` | Repository prefix inside the backup S3 bucket |
| `BREVITY_BACKUP_S3_URI_STYLE` | No | `path` | S3 URI style (`path` or `host`) for `pgBackRest` |
| `BREVITY_FS_ROOT` | No | `./.local/fs` | Local root directory for tenant filesystems (created mode `0700`) |
| `BREVITY_GIT_ROOT` | No | `./.local/git` | Local root directory for bare app Git repositories (created mode `0700`) |
| `BREVITY_GIT_BIN` | No | `git` | Path to the `git` binary used for Smart HTTP and Code REST operations |
| `BREVITY_GIT_MAX_PUSH_BYTES` | No | `134217728` | Maximum HTTP body size in bytes for `git-receive-pack` pushes (default 128 MiB) |
| `BREVITY_RECOVERY_DIR` | No | `./.local/recovery` | Scratch directory for ephemeral PITR PostgreSQL instances (mode `0700`) |
| `BREVITY_PGBACKREST_STANZA` | No | `brevity` | `pgBackRest` stanza name |
| `BREVITY_PGBACKREST_BIN` | No | `pgbackrest` | Path to the `pgbackrest` binary |
| `BREVITY_PG_BIN_DIR` | No | Auto-detected | Directory containing `postgres`, `pg_dump`, and `pg_restore` |
| `BREVITY_CORS_ORIGINS` | No | `http://localhost:6623,http://127.0.0.1:6623` | Comma-separated allowed browser origins for the Tenant Web UI |
| `RUST_LOG` | No | None | Tracing filter (for example `brevityd=info,tower_http=info`) |

Generate strong secrets before deploying outside local development:

```bash
export BREVITY_MASTER_KEY="$(openssl rand -hex 32)"
export BREVITY_ROOT_KEY="brv_root_$(openssl rand -hex 24)"
```

## Production TLS Setup

If `BREVITY_TLS_CERT` and `BREVITY_TLS_KEY` are unset, `brevityd` generates a self-signed certificate at startup for the PostgreSQL wire proxy. Clients must then use `sslmode=require`.

For production:

1. Mount a valid PEM certificate and private key into `brevityd`.
2. Set `BREVITY_TLS_CERT` and `BREVITY_TLS_KEY`.
3. Place TLS termination (reverse proxy or ingress) in front of `:8080`, `:9001`, and `:50051`.
4. Instruct PostgreSQL clients to connect with `sslmode=verify-full`.

## Continuous WAL Archiving and Backups

The bundled PostgreSQL container ([deploy/postgres/Dockerfile](../deploy/postgres/Dockerfile)) installs `pgBackRest` and runs [deploy/postgres/start.sh](../deploy/postgres/start.sh) on startup:

1. Enables `archive_mode=on`, `wal_level=replica`, and `archive_command='pgbackrest --stanza=brevity archive-push %p'`.
2. Creates the `brevity` stanza in the S3 bucket under `/pgbackrest`.
3. Takes an initial full backup if no full backup exists yet.

Schedule regular backups in production (for example daily differential backups and weekly full backups):

```bash
docker compose exec -u postgres postgres pgbackrest --stanza=brevity backup --type=diff
docker compose exec -u postgres postgres pgbackrest --stanza=brevity backup --type=full
docker compose exec -u postgres postgres pgbackrest --stanza=brevity info
```

## Point-in-Time Recovery Runbook

Brevity performs PITR in two explicit stages: stage first, then inspect and promote. Only one recovery job runs at a time per `brevityd` instance.

### 1. Stage a Recovery

App-scoped recovery restores one app schema into a staging schema `<app>__pitr_<short_id>` inside the tenant database:

```bash
brevity recovery start \
  --tenant acme \
  --app crm \
  --target 2026-01-15T12:00:00Z
```

Tenant-scoped recovery restores the entire tenant database into a staging database `<tenant_db>__pitr_<short_id>`:

```bash
brevity recovery start \
  --tenant acme \
  --target 2026-01-15T12:00:00Z
```

What `brevityd` does during staging:

1. Runs `pgbackrest restore` for the target timestamp into `BREVITY_RECOVERY_DIR/<job_id>`.
2. Starts an ephemeral PostgreSQL instance on a private Unix socket under `/tmp/brv_pitr_<short_id>` until WAL replay reaches `target_time`.
3. Dumps the recovered schema or tenant database with `pg_dump` and loads it into the staging target on the live cluster.
4. Stops the ephemeral instance and marks the job `ready`.

### 2. Poll Status and Inspect Staging Data

Wait until `status` is `ready`:

```bash
brevity recovery status --tenant acme <job-id>
```

Inspect the staged rows using `staging_name` from the status output before promoting.

### 3. Promote to Live

Promote swaps the staged target into production and preserves the previous state under a `*_pre_pitr_*` suffix for rollback safety:

```bash
brevity recovery promote --tenant acme <job-id>
```

- **App-scoped promote:** runs a single PostgreSQL transaction that renames `<app>` to `<app>__pre_pitr_<short_id>` and renames `<app>__pitr_<short_id>` to `<app>`, then reapplies role grants and invalidates the catalog cache.
- **Tenant-scoped promote:** terminates active sessions on the tenant database, renames the live database to `<tenant_db>__pre_pitr_<short_id>`, and renames the staging database to `<tenant_db>`.

### 4. Clean Up

Remove a staged job you decide not to promote, or remove temporary artifacts:

```bash
brevity recovery cleanup --tenant acme <job-id>
```

### Operational Caveats

- **Cross-schema foreign keys:** An app-scoped promote renames schemas. Foreign keys pointing into or out of the restored app schema from another app schema require a tenant-scoped recovery instead of an app-scoped recovery.
- **Recent writes and WAL archiving:** `brevityd` runs `SELECT pg_switch_wal()` on the primary before invoking `pgbackrest restore` and waits up to 5 seconds for the archiver count to advance. This lets recent writes recover immediately without waiting for `archive_timeout` (60 seconds in [deploy/postgres/postgresql.conf](../deploy/postgres/postgresql.conf)).
- **Blob, filesystem, and Git recovery:** PITR covers PostgreSQL data only. Blobs, filesystem paths, and bare Git repositories under `BREVITY_GIT_ROOT` follow standard object, POSIX, and Git backup semantics.

## Troubleshooting

- **`/healthz` reports `s3` error:** Confirm MinIO or your S3 endpoint is reachable from `brevityd` and that `BREVITY_S3_BUCKET` exists.
- **`/healthz` reports `git` error:** Confirm that the `brevityd` container includes `git` (`BREVITY_GIT_BIN`) and can write to `BREVITY_GIT_ROOT`.
- **PITR job fails with `no backup found`:** Run `docker compose exec -u postgres postgres pgbackrest --stanza=brevity info` and take an initial full backup if missing.
- **PITR job fails with `cannot run postgres as root`:** Run `brevityd` as a non-root user. The bundled `deploy/brevityd/Dockerfile` runs as user `brevity` (uid `10001`).
- **`brevity mount` fails with `permission denied` on `/dev/fuse`:** Pass `--device /dev/fuse --cap-add SYS_ADMIN` (and `--security-opt apparmor:unconfined` on AppArmor hosts) to the container running `brevity mount`.
