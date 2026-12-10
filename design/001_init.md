# Brevity — Universal System of Records for Agentic Apps

## Goal

Provide a multi-tenant, multi-user, multi-agent **System of Records** where any agentic application is defined by a single declarative manifest (`<app>.brevity`) that provisions an isolated **App Scope** spanning three storage primitives:

1. **Structured DB** — PostgreSQL (with `pgvector`, `pg_trgm`, `pgcrypto`, FTS, `JSONB`), evolved via Alembic-style tracked migrations inside `.brevity`, protected by continuous WAL archiving and point-in-time recovery (PITR).
2. **Blob Storage** — S3-backed object buckets exposed via both Brevity HTTP API and an S3-compatible SigV4 proxy.
3. **POSIX Filesystem** — Tenant-rooted directory hierarchy (`/<tenant>/<app>`) mountable into any agent container anywhere via a token-authenticated Linux FUSE client (`brevity mount`) so agents operate with normal local file tools.

Brevity owns durable storage, schema lifecycle, tenancy isolation, capability-scoped access, and auditability. Agents live outside Brevity and invoke whatever HTTP APIs, CLI commands, SQL drivers, S3 SDKs, or local file scripts they choose.

---

## Scope

### In Scope (v1)
- Multi-tenant control plane: tenants, users, memberships, apps, capability tokens (mint/list/revoke), append-only audit log.
- `.brevity` single-file TOML manifest parser, validator, and idempotent `apply` engine (additive bucket/dir provisioning + ordered, checksum-verified SQL migrations).
- Shared PostgreSQL cluster with **database-per-tenant + schema-per-app**, role-enforced schema isolation, `pgvector`/`pg_trgm`/`pgcrypto` extensions enabled per tenant.
- Dual-mode DB data plane: Auto-CRUD HTTP REST API + parameterized SQL HTTP API + TLS-enforced direct Postgres wire startup-splicing proxy (`psql`/`psycopg`/`pgx` compatible).
- Dual-mode Blob data plane: streaming HTTP Blob API + S3-compatible SigV4 proxy (`boto3`/`aws` CLI compatible) backed by MinIO / AWS S3 / R2.
- Filesystem data plane: gRPC `FsService` over host POSIX storage with strict symlink-escape jailing, Linux `fuse3` mount client (`brevity mount`) with close-to-open consistency, plus HTTP FS fallback + `brevity fs` CLI for FUSE-less containers.
- Continuous PostgreSQL WAL archiving (`pgBackRest`) and per-app / per-tenant PITR via ephemeral recovery Postgres subprocess + staging schema restore + atomic promote/swap.
- Single Rust Cargo workspace producing two binaries: `brevityd` (server) and `brevity` (CLI + FUSE mount client).

### Out of Scope (v1)
- Agent runtimes, container orchestration/sandboxes, chat UI, prompt/skill/tool orchestration, or admin web console (CLI + HTTP API only).
- Dedicated Key-Value / cache / message broker engines (apps use Postgres tables, `UNLOGGED` tables, `LISTEN/NOTIFY`, or `SKIP LOCKED`).
- PITR, snapshots, or object versioning for Blob storage or Filesystem (destructive prevention there is the caller's responsibility; DB PITR covers structured state).
- Declarative Postgres schema auto-diffing (Prisma/Atlas style); `.brevity` uses explicit ordered SQL migrations.
- Row-Level Security (RLS) / ABAC policy DSL inside `.brevity` (Brevity sets `brevity.user_id`/`brevity.agent_id` Postgres GUCs on HTTP DB calls so app SQL migrations can write native Postgres RLS if desired).
- Multi-node distributed FS replication/sharding (single `brevityd` FS storage volume — local NVMe, EBS, or CephFS/EFS — in v1).
- macOS / Windows FUSE drivers (Linux containers are the mount target; non-Linux clients use `brevity fs` CLI / HTTP API).

---

## Decisions

1. **Language & Packaging — Rust Cargo workspace (`brevityd` + `brevity`):**
   Every agent container runs a `brevity mount` FUSE client; a Rust `fuse3` daemon idles at ~3–6 MB RSS with deterministic buffer release (no GC spikes when hundreds of agent containers share a host, and no GC heap scanning across concurrent blob/FS streams on `brevityd`). Strong enum/newtype modeling (`TenantUid`, `AppSlug`, `Capability`) enforces multi-tenant boundaries at compile time.
2. **PostgreSQL Tenancy — Shared Postgres cluster, database-per-tenant (`t_<tenant_uid>`), schema-per-app (`<app_slug>`):**
   Mirrors the `/<tenant>/<app>` FS hierarchy, enables cross-app SQL joins within a tenant when a token grants access to multiple apps, isolates tenants at the Postgres database boundary, and avoids per-tenant Postgres instance memory overhead.
3. **Hard Isolation at Tenant Boundary; Token-Configured App Scoping:**
   Tenant isolation is unconditionally enforced at every layer (separate Postgres DB, separate S3 prefix, separate host FS root jailed by `openat2(RESOLVE_BENEATH)`). Within a tenant, capability tokens grant access to one app (`["crm"]`), a subset (`["crm", "billing"]`), or all apps (`["*"]`) — matching the requirement that agents may mount/query across apps in `/tenant_a` when configured to do so.
4. **Filesystem Transport — Token-authenticated gRPC `FsService` + Linux `fuse3` mount client (`brevity mount`):**
   Works from any container anywhere (local Docker, Fly, E2B, Modal, k8s) over standard HTTPS/gRPC with bearer token auth — no shared VPC, IP allowlisting, or Kerberos required.
5. **Dual-Mode DB & Blob Access — HTTP API Gateway + Native Postgres Wire Proxy & S3 SigV4 Proxy:**
   Agents can call simple HTTP/CLI endpoints with zero driver setup, OR drop into native scripts (`psql`, `psycopg`, `sqlalchemy`, `boto3`) using credentials tied to the exact same revocable capability token.
6. **Manifest Contract — Single self-contained TOML file (`<app>.brevity`) with inline SQL `[[migrations]]` (+ optional `sql_file`):**
   One portable file an agent can read, append to, and `brevity apply` atomically. Applied revisions are tracked in `<app>._brevity_migrations` with SHA-256 checksums; editing applied history fails loudly.
7. **Storage Primitives — Core 3 (Postgres + `pgvector`/`pg_trgm`/`pgcrypto`, S3 Blob, POSIX FS) + Control Plane Audit Log:**
   Covers relational, JSON document, full-text search, vector embeddings, blobs, files, and mutation attribution without operating extra stateful databases in v1.
8. **PITR Architecture — `pgBackRest` continuous WAL archiving + ephemeral local `postgres` subprocess recovery:**
   Avoids giving `brevityd` Docker socket privileges while enabling per-app and per-tenant point-in-time recovery on a shared Postgres cluster without rolling back neighboring tenants.

---

## Considered & Rejected

| Decision | Rejected Alternative | Why Rejected |
|---|---|---|
| Rust | Go (`pgx`, `go-fuse`) | Faster v1 proxy plumbing, but higher per-container RSS (~15–30 MB+ vs ~3–6 MB) for `brevity mount` sidecars and GC pressure under concurrent multi-tenant FS/blob streaming. |
| gRPC + FUSE (`brevity mount`) | Kernel/userspace NFSv4 | Requires private VPC/WireGuard networking between Brevity and agent containers; IP/UID auth cannot cleanly express per-token multi-app capability scopes over untrusted networks. |
| DB-per-tenant + schema-per-app | DB-per-app (`tenant__app`) | Blocks cross-app SQL joins within a tenant and multiplies Postgres catalog/connection overhead at thousands of apps. |
| DB-per-tenant + schema-per-app | Dedicated Postgres instance per tenant | Prohibitive baseline RAM/ops cost per tenant for small agentic apps; can still be added as an enterprise tier later via tenant routing. |
| Explicit SQL migrations in `.brevity` | Declarative schema auto-diff (Prisma/Atlas) | Safe Postgres diffing is huge v1 scope and ambiguous on destructive operations (e.g. column rename vs drop+add) when authored by agents. |
| Real PG `session_user` per effective role | `SET ROLE` from a shared pool user | Untrusted SQL over HTTP `/sql` or direct PG wire could execute `RESET ROLE` or `SET ROLE other_app` to escape app boundaries. |
| Ephemeral `postgres` subprocess for PITR | Docker-in-Docker / `/var/run/docker.sock` | Mounting Docker socket into `brevityd` is a host-root privilege escalation vector and breaks non-Docker deployments (k8s, bare metal). |
| Core 3 + Postgres extensions | Bundling Valkey/Redis + NATS in v1 | Doubles stateful ops, tenancy isolation, and manifest surface area before core storage primitives are proven. |

---

## Architecture & Workspace Layout

```
                   Agent Container (anywhere)
  ┌───────────────────────────────────────────────────────────┐
  │ Agent / Scripts / psql / boto3 / ls, cat, git             │
  │   ├─ HTTP/REST + SQL + Blob ───────────────────────────┐  │
  │   ├─ Native PG Driver (TLS, port 5433) ──────────────┐ │  │
  │   ├─ Native S3 SDK (SigV4, port 9001) ─────────────┐ │ │  │
  │   └─ POSIX VFS ─▶ /dev/fuse ─▶ brevity mount (gRPC)┼─┼─┼─┐│
  └────────────────────────────────────────────────────┼─┼─┼─┼┘
                                                       ▼ ▼ ▼ ▼
  ┌────────────────────────────────────────────────────────────┐
  │                       brevityd (Rust)                      │
  │  ├─ Control & HTTP API (axum, :8080)  [REST/SQL/Blob/FS]   │
  │  ├─ S3 SigV4 Gateway   (axum, :9001)  [Path-style S3]      │
  │  ├─ PG Wire Proxy      (tokio, :5433) [TLS startup splice] │
  │  ├─ gRPC FsService     (tonic, :50051)[POSIX + openat2]    │
  │  └─ PITR Worker        (pgBackRest + ephemeral postgres)   │
  └──────────┬───────────────────────┬────────────────────┬────┘
             ▼                       ▼                    ▼
     Shared PostgreSQL 16+     Backing S3 / MinIO    POSIX Storage Root
     ├─ brevity_control        ├─ tenants/<tid>/...  /var/lib/brevity/fs/
     ├─ t_<tenant_uid_1>       └─ pgbackrest/wal/...   └─ <tid>/<app>/...
     │   ├─ crm (schema)
     │   └─ billing (schema)
     └─ t_<tenant_uid_2>
```

### Cargo Workspace Layout
```
Cargo.toml                          # Workspace root (edition 2021, resolver = "2")
crates/
  brevity-core/                     # Zero-network domain types, manifest parser, capability rules
    src/
      ids.rs                        # TenantUid, AppSlug, BucketName, TokenId, validated slug parsers
      auth.rs                       # Capability enum, AppScope (One/Many/All), token verification rules
      manifest.rs                   # .brevity TOML schema, checksum calculation, sql_file loader
      provisioner.rs                # ResourceProvisioner trait (buckets/dirs hooks used by apply)
      error.rs                      # Typed domain errors -> HTTP/gRPC status mapping
  brevity-proto/                    # Protobuf definitions + tonic-build codegen
    proto/fs.proto                  # FsService gRPC contract
  brevityd/                         # Server binary
    src/
      main.rs                       # Config, graceful shutdown, multi-listener bootstrap
      control/                      # Control-plane PG store, migrations, tenants/users/tokens/audit
      apply/                        # .brevity apply orchestrator, advisory locks, schema/role provisioner
      db/                           # pg_catalog cache, Auto-CRUD REST, raw SQL API, set-role manager
      pgproxy/                      # TLS Postgres wire startup splicer + CancelRequest forwarder
      blob/                         # Backing S3 adapter, HTTP Blob API, SigV4 S3 gateway
      fs/                           # Host POSIX openat2 jail, gRPC FsService, HTTP FS fallback
      pitr/                         # pgBackRest runner, ephemeral postgres subprocess, dump/restore/swap
  brevity-cli/                      # CLI + FUSE client binary (`brevity`)
    src/
      main.rs                       # clap subcommands (auth, tenant, token, apply, status, db, blob, fs, mount, recovery)
      client.rs                     # HTTP client + config (~/.config/brevity/config.toml, env vars)
      mount/                        # Linux fuse3 implementation over tonic FsService (cfg(target_os = "linux"))
deploy/
  docker-compose.yml                # Local Postgres 16 (pgvector), MinIO + minio-init bucket bootstrap
  postgres/
    Dockerfile                      # Postgres 16 + pgvector (+ pgBackRest added in P5)
    init.sql                        # Creates brevity_control DB on first boot
.env.example                        # Ready-to-copy local dev env (DB, MinIO, ./.local/fs, dev keys)
.gitignore                          # Ignores target/, .env, .local/
```

---

## Identifiers, Naming & Multi-Tenant Physical Mapping

PostgreSQL caps identifiers at **63 bytes** and favors `snake_case`; S3 buckets require `[a-z0-9-]` and forbid `_`. To avoid silent PG truncation, rename hazards, and S3 bucket ambiguity, all identifiers obey strict rules:

- **`tenant_uid`**: Immutable 12-char lowercase base32 (`[a-z2-7]{12}`, generated on tenant create). Used for all physical paths/DB names so renaming `tenant_slug` never moves data.
- **`tenant_slug`**: `^[a-z][a-z0-9-]{1,30}[a-z0-9]$` (no `--`). Human-readable API/CLI/mount identifier.
- **`app_slug`**: `^[a-z][a-z0-9_]{0,28}[a-z0-9]$` (2–30 chars, no `__`, starts/ends alphanumeric; reserved names rejected: `public`, `pg_*`, `information_schema`, `_brevity*`). Used verbatim as the Postgres schema name (`crm.contacts`) and FS subdirectory (`/<tenant_slug>/<app_slug>`).
- **`bucket_name`**: `^[a-z][a-z0-9-]{1,28}[a-z0-9]$` (3–30 chars, no `--`, starts/ends alphanumeric to satisfy S3 bucket rules).
- **Physical mapping:**
  - Postgres tenant database: `t_<tenant_uid>` (14 bytes).
  - Postgres app schema: `<app_slug>` inside `t_<tenant_uid>`.
  - Postgres app group roles (NOLOGIN): `b_<tenant_uid>_<app_slug>_ro`, `b_<tenant_uid>_<app_slug>_rw`, `b_<tenant_uid>_<app_slug>_mig` (max `2+12+1+30+1+3 = 49` bytes <= 63).
  - Postgres tenant wildcard roles (NOLOGIN): `b_<tenant_uid>__all_ro`, `b_<tenant_uid>__all_rw` (22 bytes).
  - Postgres effective login roles (LOGIN, server-managed random password encrypted in control plane):
    - Single app runtime: `u_<tenant_uid>_<app_slug>_{ro|rw}` (max 49 bytes) inheriting `b_<tenant_uid>_<app_slug>_{ro|rw}`.
    - Single app migration (used exclusively by `apply` runner): `u_<tenant_uid>_<app_slug>_mig` inheriting `b_<tenant_uid>_<app_slug>_mig`.
    - All apps runtime: `u_<tenant_uid>__all_{ro|rw}` (22 bytes) inheriting `b_<tenant_uid>__all_{ro|rw}`.
    - Multi-app subset runtime: content-addressed `u_<tenant_uid>_s_<blake3_16hex>` (33 bytes) created idempotently on first use for unique `(tenant_uid, sorted[(app_slug, level)])`, inheriting the exact member `b_*` roles.
  - Backing S3 prefix: `tenants/<tenant_uid>/apps/<app_slug>/buckets/<bucket_name>/<key>`.
  - S3 proxy virtual bucket name: `<app_slug.replace('_', '-')>--<bucket_name>` (100% bijective via `split_once("--")` because neither half contains `--` nor starts/ends with `-`; max `30+2+30 = 62` bytes <= 63-char S3 limit).
  - Host POSIX FS path: `<BREVITY_FS_ROOT>/<tenant_uid>/<app_slug>/...`.

---

## Control Plane Data Model (`brevity_control` DB)

Managed by `brevityd` using `sqlx::migrate!` on startup against a dedicated control-plane Postgres database (`brevity_control`).

| Table | Key Columns | Notes |
|---|---|---|
| `tenants` | `id (UUID PK)`, `uid (TEXT UNIQUE)`, `slug (TEXT UNIQUE)`, `pg_db_name (TEXT UNIQUE)`, `status (active\|suspended)`, `created_at` | `uid` is immutable 12-char base32; `pg_db_name = 't_' \|\| uid`. |
| `users` | `id (UUID PK)`, `email (TEXT UNIQUE)`, `password_hash (TEXT)`, `is_root_admin (BOOL)`, `created_at` | Argon2id password hash; root admin bootstrapped via `BREVITY_ROOT_KEY` env var. |
| `tenant_memberships` | `tenant_id`, `user_id`, `role (owner\|member)`, `created_at` | PK `(tenant_id, user_id)`. |
| `apps` | `id (UUID PK)`, `tenant_id (FK)`, `slug`, `description`, `schema_version (BIGINT DEFAULT 0)`, `created_at`, `updated_at` | Unique `(tenant_id, slug)`. `schema_version` increments on every applied migration to invalidate `pg_catalog` caches. |
| `app_buckets` | `id (UUID PK)`, `app_id (FK)`, `name`, `public_read (BOOL DEFAULT false)`, `created_at` | Unique `(app_id, name)`. Authoritative registry of declared buckets. |
| `app_dirs` | `id (UUID PK)`, `app_id (FK)`, `rel_path`, `created_at` | Unique `(app_id, rel_path)`. Declared subdirectories under `/<tenant>/<app>/`. |
| `pg_role_credentials` | `tenant_id (FK)`, `role_name (TEXT)`, `password_ciphertext (BYTEA)`, `nonce (BYTEA)`, `created_at` | PK `(tenant_id, role_name)`. AES-256-GCM encrypted with `BREVITY_MASTER_KEY` for `u_*` login roles used internally by `brevityd`. |
| `tokens` | `id (UUID PK)`, `tenant_id (FK)`, `user_id (FK)`, `agent_id (TEXT)`, `name`, `token_prefix (TEXT)`, `token_hash (BYTEA UNIQUE)`, `s3_access_key (TEXT UNIQUE NULL)`, `s3_secret_ciphertext (BYTEA NULL)`, `s3_secret_nonce (BYTEA NULL)`, `app_scopes (JSONB)`, `capabilities (TEXT[])`, `expires_at (TIMESTAMPTZ NULL)`, `revoked_at (TIMESTAMPTZ NULL)`, `created_at` | `app_scopes`: `{"mode":"all"}` or `{"mode":"list","apps":["crm","billing"]}`. `s3_secret_ciphertext` encrypted with `BREVITY_MASTER_KEY` only when `direct:s3` is granted (SigV4 verification requires plaintext HMAC key recovery; bearer token itself is SHA-256 hashed). |
| `audit_log` | `id (BIGINT GENERATED ALWAYS AS IDENTITY)`, `ts`, `tenant_id`, `user_id`, `agent_id`, `token_id`, `app_slug`, `surface (control\|db_rest\|db_sql\|pg_wire\|blob_http\|blob_s3\|fs_grpc\|fs_http\|pitr)`, `action`, `resource`, `status_code`, `latency_ms`, `meta (JSONB)` | Partition-ready append-only log. Control/migration/PITR events write synchronously; high-frequency data-plane mutations write via bounded async batcher (flush every 250ms or 500 rows; drop counter metric if saturated). |
| `recovery_jobs` | `id (UUID PK)`, `tenant_id (FK)`, `app_slug (TEXT NULL)`, `target_time (TIMESTAMPTZ)`, `staging_name (TEXT)`, `status (pending\|restoring\|ready\|promoted\|failed\|cleaned)`, `error (TEXT NULL)`, `created_by`, `created_at`, `completed_at` | Tracks async PITR jobs and staged recovery schemas/databases. |

---

## Auth, Tenancy & Capability Tokens

### Control Plane Auth
- **Bootstrap:** `BREVITY_ROOT_KEY` env var authenticates `POST /v1/bootstrap/admin` (or `Authorization: Bearer <root_key>` for initial tenant/user creation).
- **Users:** `POST /v1/auth/login` (email + password) returns a short-lived user session JWT (`HS256` derived from `BREVITY_MASTER_KEY`, 24h TTL) used solely for control-plane management (`/v1/tenants`, `/v1/users`, `/v1/tokens`).

### Runtime Capability Tokens (`brv_<id>_<secret>`)
- Issued by a tenant `owner` or `member` via `POST /v1/tenants/{tenant}/tokens` (or `brevity token create`).
- Always bound to `(tenant_id, user_id, agent_id, app_scopes, capabilities)`.
- **Capabilities:**
  - `db:read` — `SELECT` via REST/SQL; implies PG `_ro` role.
  - `db:write` — `INSERT`/`UPDATE`/`DELETE` via REST/SQL; implies PG `_rw` role (superset of `db:read`).
  - `db:migrate` — `POST /v1/apps/apply` (schema DDL, creating apps/buckets/dirs); connects as `u_<tid>_<app>_mig` exclusively inside the apply runner. Ad-hoc DDL over `/db/sql` or `:5433` is intentionally disallowed so live schemas never drift from `.brevity` migration history.
  - `blob:read`, `blob:write` — read/list vs put/delete objects in permitted apps' buckets.
  - `fs:read`, `fs:write` — read/stat/readdir vs write/create/unlink/mkdir/rename under permitted apps' directories.
  - `direct:pg` — allows connecting through PG wire proxy (`:5433`) using `brv_...` as PG password (effective PG role matches highest granted of `db:read`/`db:write`).
  - `direct:s3` — generates paired `s3_access_key = brv_<16hex>` + `s3_secret_key` for S3 SigV4 gateway (`:9001`).
- **Token lookup & revocation:** `brevityd` caches validated tokens in an in-process LRU (`moka`, 5s TTL) keyed by SHA-256 hash. `DELETE /v1/tokens/{id}` sets `revoked_at = NOW()` and immediately evicts the cache entry (plus closes active PG wire proxy sockets and rejects subsequent gRPC FS calls).
- **Important security invariant:** Every token lookup derives `tenant_id` exclusively from the token record — client-supplied tenant headers/URL params are verified to match the token's `tenant_id` (`403 Forbidden` on mismatch).

---

## `.brevity` Manifest & Migration Engine

### File Format (`crm.brevity`)
Strict TOML (`brevity-core::manifest::Manifest`). Unknown top-level keys fail validation (`#[serde(deny_unknown_fields)]`) so agent typos never silently no-op.

```toml
version = 1

[app]
name = "crm"
description = "Customer relationship management records"

[[buckets]]
name = "attachments"
public_read = false

[[buckets]]
name = "exports"

[[dirs]]
path = "imports"

[[dirs]]
path = "reports/monthly"

[[migrations]]
id = "0001_init_contacts"
up = """
CREATE TABLE contacts (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    email       TEXT NOT NULL UNIQUE,
    full_name   TEXT NOT NULL,
    notes       TEXT DEFAULT '',
    embedding   vector(1536),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX contacts_notes_trgm_idx ON contacts USING gin (notes gin_trgm_ops);
"""
down = "DROP TABLE IF EXISTS contacts;"

[[migrations]]
id = "0002_add_deals"
transactional = true          # default: true; set false for CREATE INDEX CONCURRENTLY
sql_file = "migrations/0002_add_deals.sql"   # mutually exclusive with `up`
```

### Manifest Validation Rules
- `version` must equal `1`.
- `app.name` must match `AppSlug`.
- `buckets[].name` must match `BucketName` and be unique within the manifest.
- `dirs[].path` must be relative, normalized, no `..`, no leading `/`, no null bytes, max depth 16.
- `migrations[]` must have unique `id` matching `^[a-z0-9][a-z0-9_-]{1,63}$`. Each migration specifies **exactly one** of `up` or `sql_file`. When CLI runs `brevity apply crm.brevity`, the CLI resolves any `sql_file` relative to `crm.brevity`'s directory and sends the inlined migration SQL over `POST /v1/apps/apply` so `brevityd` never touches client paths.
- Checksum = `sha256(trimmed_up_sql)`.

### Apply Execution Semantics (`POST /v1/apps/apply`)
1. Verify token has `db:migrate` and `app.name` is permitted by `token.app_scopes` (note: creating a brand-new app requires `app_scopes = {"mode": "all"}` OR `app.name` pre-listed in `app_scopes.apps`).
2. Acquire Postgres transaction-independent session advisory lock on `t_<tenant_uid>`: `SELECT pg_advisory_lock(hashtext('brevity_apply:' || $app_slug))` (always released via guard on drop).
3. **Bootstrap app schema & roles (idempotent, as `brevity_admin`):**
   - `CREATE SCHEMA IF NOT EXISTS <app_slug>;`
   - Create `b_<tid>_<app>_{ro,rw,mig}` and `u_<tid>_<app>_{ro,rw,mig}` roles if missing; grant `b_<tid>_<app>_{ro,rw}` to `b_<tid>__all_{ro,rw}` respectively.
   - `ALTER SCHEMA <app_slug> OWNER TO b_<tid>_<app>_mig;`
   - `GRANT USAGE ON SCHEMA <app_slug> TO b_<tid>_<app>_ro;`
   - **Critical Postgres default-privilege rule:** Execute `ALTER DEFAULT PRIVILEGES FOR ROLE u_<tid>_<app>_mig IN SCHEMA <app_slug> GRANT SELECT ON TABLES TO b_<tid>_<app>_ro;` (and `SELECT, INSERT, UPDATE, DELETE, TRUNCATE` to `_rw`, plus `USAGE, SELECT` / `ALL` on sequences and `EXECUTE` on functions). Apply runner always connects as `u_<tid>_<app>_mig`, guaranteeing `ALTER DEFAULT PRIVILEGES` fires uniformly on every table created by future migrations!
   - Ensure `<app_slug>._brevity_migrations (id TEXT PRIMARY KEY, ordinal INT NOT NULL, checksum TEXT NOT NULL, applied_by TEXT NOT NULL, applied_at TIMESTAMPTZ NOT NULL DEFAULT now())` exists.
4. **Checksum & ordering verification:**
   - Load existing rows ordered by `ordinal`.
   - For every applied row `i`: assert `manifest.migrations[i].id == applied[i].id` and `manifest.migrations[i].checksum == applied[i].checksum`. On mismatch, abort immediately with `409 Conflict` (`MigrationDriftError`) explaining which revision diverged and instructing the caller to append a new migration rather than editing history.
5. **Run pending migrations (as `u_<tid>_<app>_mig` with `search_path = <app_slug>, public`):**
   - Execute each pending migration in order.
   - If `transactional = true` (default): run `BEGIN`, execute SQL, insert row into `_brevity_migrations`, `COMMIT`. On error, `ROLLBACK` and return `422 Unprocessable Entity` with Postgres SQLSTATE, message, and failing migration ID.
   - If `transactional = false`: execute SQL outside transaction, then insert `_brevity_migrations` row on success.
6. **Reconcile buckets & dirs (additive & idempotent):**
   - Upsert `app_buckets` and `app_dirs` in `brevity_control`, call `ResourceProvisioner::provision_buckets` and `provision_dirs`.
   - Buckets/dirs removed from `.brevity` are **never deleted** by `apply`; they are reported in the response `warnings: ["orphaned_bucket: ..."]`. Explicit deletion uses `DELETE /v1/apps/{app}/buckets/{name}` or `fs` unlink.
7. Increment `apps.schema_version` in `brevity_control` (invalidates REST `pg_catalog` cache), write synchronous `audit_log` entry, return `{ app, applied_migrations, skipped_migrations, buckets, dirs, warnings }`.

> **Provisioning surprise (Postgres extensions):** `CREATE DATABASE t_<uid>` cannot run inside a transaction block. Tenant creation (`P0`) must run `CREATE DATABASE` on the maintenance pool, then open a dedicated connection to `t_<uid>` to run `REVOKE CREATE ON SCHEMA public FROM PUBLIC`, `CREATE EXTENSION IF NOT EXISTS vector`, `pg_trgm`, `pgcrypto`, and create `b_<tid>__all_{ro,rw}` + `u_<tid>__all_{ro,rw}`.

---

## DB Data Plane

### Security Invariant: No `RESET ROLE` Escape
`brevityd` NEVER runs user/agent SQL via `SET ROLE` from a privileged connection. Every HTTP DB call and every PG wire proxy connection connects to `t_<tenant_uid>` **authenticating directly as the resolved `u_*` effective login role** (`session_user == current_user == u_*`):
- Single-app token (`apps = ["crm"]`, `db:write`) -> `u_<tid>_crm_rw`.
- All-app token (`apps = ["*"]`, `db:read`) -> `u_<tid>__all_ro`.
- Multi-app subset (`apps = ["crm", "billing"]`, `db:write`) -> idempotently provisioned `u_<tid>_s_<blake3_16hex>` inheriting `b_<tid>_crm_rw` + `b_<tid>_billing_rw`.
- Connection pools are managed in a bounded LRU map (`max_pools = 256`, idle eviction 60s, max 8 conns per `(tenant_uid, role_name)` pool) so Postgres `max_connections` is bounded.
- On every HTTP DB transaction, `brevityd` executes `SELECT set_config('brevity.tenant_id', $1, true), set_config('brevity.user_id', $2, true), set_config('brevity.agent_id', $3, true)` so optional user-authored Postgres triggers/RLS policies can read actor identity.

### Auto-CRUD HTTP REST API
Schema metadata (`tables`, `columns`, `pg_type`, `primary_key`, `nullable`) is introspected from `pg_catalog` and cached keyed by `(tenant_uid, app_slug, schema_version)`. All identifiers are verified against the cache and double-quoted; all values are bound as typed Postgres parameters (zero string interpolation).

| Endpoint | Method | Behavior |
|---|---|---|
| `/v1/apps/{app}/db/schema` | `GET` | Returns cached JSON schema of tables, columns, types, PKs, indexes (lets agents self-discover schema in one call). |
| `/v1/apps/{app}/db/tables/{table}` | `GET` | Query rows. Supports `select=col1,col2`, filters `col=eq.val\|neq\|gt\|gte\|lt\|lte\|ilike\|in.(a,b)\|is.null`, `order=col.asc\|desc`, `limit` (default 100, max 1000), `offset`. |
| `/v1/apps/{app}/db/tables/{table}` | `POST` | Insert single JSON object or JSON array (batch). Returns inserted rows (`RETURNING *`). |
| `/v1/apps/{app}/db/tables/{table}` | `PATCH` | Update rows matching query filters. Rejects unfiltered `PATCH` with `400` unless `?allow_full_update=true`. Returns updated rows. |
| `/v1/apps/{app}/db/tables/{table}` | `DELETE` | Delete rows matching query filters. Rejects unfiltered `DELETE` with `400` unless `?allow_full_delete=true`. Returns deleted count + rows. |
| `/v1/apps/{app}/db/sql` | `POST` | Parameterized raw SQL (`{ "sql": "...", "params": [...] }`) with `search_path = <app>, public`, statement timeout 30s (configurable up to 120s). Returns `{ columns, rows, rows_affected }`. |
| `/v1/db/sql` | `POST` | Tenant-wide parameterized SQL (for cross-app joins when token permits multiple apps); `search_path` set to comma-joined permitted apps + `public`. |

### Direct Postgres Wire Proxy (`:5433`)
- **Mandatory TLS:** Proxy responds `'S'` to `SSLRequest`, completes `tokio-rustls` handshake, and rejects plaintext `StartupMessage` with PG `ErrorResponse` (`28000` TLS required).
- **Auth flow:** Reads `StartupMessage` (`database`, `application_name`), sends `AuthenticationCleartextPassword`, reads `PasswordMessage` containing `brv_...` token.
- **Validation:** Verifies token is active and has `direct:pg`. Resolves `database`:
  - `<tenant_slug>` or `brevity` -> tenant DB, `search_path` = permitted apps + `public`.
  - `<app_slug>` -> verifies `app_slug` is permitted, connects to tenant DB with `search_path = <app_slug>, public`.
- **Upstream splice:** Opens upstream connection to Postgres `t_<tenant_uid>` as the resolved `u_*` role using its decrypted internal password, sets `application_name = brevity:<user_id>:<agent_id>` and `search_path` in startup params, completes SCRAM-SHA-256 with Postgres, forwards `ParameterStatus`/`BackendKeyData`/`ReadyForQuery` to client, then runs `tokio::io::copy_bidirectional`.
- **`CancelRequest` handling:** When an incoming connection starts with Postgres `CancelRequest` magic (`80877102`), proxy forwards the 16-byte packet directly to the shared Postgres backend (safe because PG validates the 32-bit random secret key).
- **Revocation:** Active proxy handles register a `CancellationToken` keyed by `token_id`; revoking a token aborts its active wire splices immediately.

---

## Blob Data Plane

### Backing Layout
- Configured via `BREVITY_S3_ENDPOINT`, `BREVITY_S3_BUCKET`, `BREVITY_S3_ACCESS_KEY`, `BREVITY_S3_SECRET_KEY`, `BREVITY_S3_REGION`.
- Object key layout inside the single backing bucket: `tenants/<tenant_uid>/apps/<app_slug>/buckets/<bucket_name>/<object_key>`.
- Bucket operations verify `(app_id, bucket_name)` exists in `app_buckets` (404 `NoSuchBucket` otherwise). Objects are streamed end-to-end (no buffering full files in `brevityd` RAM).

### Brevity HTTP Blob API (`:8080`)
- `GET /v1/apps/{app}/blobs/{bucket}` — list objects (`prefix`, `cursor`, `limit`).
- `PUT /v1/apps/{app}/blobs/{bucket}/{*key}` — streaming upload (`Content-Type` preserved, returns ETag + size).
- `GET /v1/apps/{app}/blobs/{bucket}/{*key}` — streaming download (supports `Range`, `If-None-Match`).
- `HEAD /v1/apps/{app}/blobs/{bucket}/{*key}` — metadata (`Content-Length`, `Content-Type`, `ETag`, `Last-Modified`).
- `DELETE /v1/apps/{app}/blobs/{bucket}/{*key}` — delete object.
- `POST /v1/apps/{app}/blobs/{bucket}/{*key}/presign` — returns short-lived Brevity-signed download/upload URL (default 15m, max 24h) scoped to that single object.

### S3-Compatible SigV4 Gateway (`:9001`)
- **Path-style addressing:** `https://<host>:9001/<s3_bucket>/<key>`, where `<s3_bucket> = <app_slug_hyphen>--<bucket_name>`.
- **Auth:** Parses AWS SigV4 `Authorization` header (and presigned query params), extracts `AccessKeyId` (`brv_<16hex>`), loads token row (verifying active + `direct:s3`), decrypts `s3_secret_ciphertext` with `BREVITY_MASTER_KEY`, verifies SigV4 signature (both `UNSIGNED-PAYLOAD` and SHA-256 payload hashes).
- **Operations supported in v1:** `ListBuckets` (returns only permitted apps' buckets), `HeadBucket`, `ListObjectsV2`, `PutObject`, `GetObject` (with `Range`), `HeadObject`, `DeleteObject`, `DeleteObjects`, `CreateMultipartUpload`, `UploadPart`, `CompleteMultipartUpload`, `AbortMultipartUpload`.
- **Discovery helper:** `GET /v1/apps/{app}` and `brevity blob env --app crm` print exact `AWS_ENDPOINT_URL`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, and S3 bucket names so agents never compute `--` names manually.

---

## Filesystem Data Plane

### Host Storage & Symlink-Escape Jail (`brevityd`)
- Root directory: `BREVITY_FS_ROOT` (default `/var/lib/brevity/fs`), structured as `<FS_ROOT>/<tenant_uid>/<app_slug>/...`.
- **Critical security rule (no host symlink traversal):** `brevityd` NEVER resolves symlinks on the host OS.
  - Every path lookup walks components from the opened tenant/app root `OwnedFd` using Linux **`openat2(..., RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)`** (with `O_NOFOLLOW` on leaf operations).
  - Symlinks created by agents are stored as raw target strings (`symlinkat`) and read back verbatim (`readlinkat`). Symlink resolution happens exclusively inside the client container's kernel VFS against the FUSE mount — so `ln -s ../../other_tenant/secret leak` resolves inside the container and can NEVER escape to another tenant on `brevityd`.
- **Root semantics:** When a token mounts the tenant root (`brevity mount /mnt/tenant`), the virtual root directory lists only `app_slug` directories permitted by `token.app_scopes` (`read-only` at level 0: `mkdir`/`unlink`/`rename` directly at `/` returns `EROFS`, while inside `/<app>/...` full POSIX write ops are permitted if `fs:write` is held). When mounting a single app (`brevity mount /mnt/crm --app crm`), the mount root is `<app_slug>` directly.

### gRPC `FsService` (`crates/brevity-proto/proto/fs.proto`, `:50051`)
Authenticated via `authorization: Bearer brv_...` gRPC metadata on every call; supports mTLS/TLS.
- Metadata RPCs: `Lookup`, `GetAttr`, `SetAttr` (size/truncate, mode, mtime/atime), `ReadDirPlus` (batched entries + attrs in one round trip), `Mkdir`, `Rmdir`, `Unlink`, `Rename` (within same app only; cross-app rename returns `EXDEV` so client `mv` falls back to copy+unlink cleanly), `Symlink`, `Readlink`, `StatFs`.
- File I/O RPCs: `Open` (returns opaque server handle ID bound to token + `fs:read`/`fs:write`), `Read` (offset + size, chunked up to 1 MiB per frame), `Write` (offset + bytes, chunked up to 1 MiB), `Flush` / `Fsync`, `Release`, `Flock` (advisory shared/exclusive lock per open handle, auto-released on disconnect/TTL).
- **Consistency model (NFS close-to-open):**
  - `brevity mount` enables kernel `writeback_cache` for fast sequential writes, with short `entry_ttl = 1s` and `attr_ttl = 1s` (tunable via `--cache-ttl`, `0s` for strict coherence).
  - On `release()` (`close()`), `brevity mount` flushes all dirty buffers and waits for server `Flush` ack; on `open()`, it revalidates `GetAttr` (mtime + size) and invalidates kernel page cache if modified by another agent.

### Container Deployment & Non-FUSE Fallback
- **Container FUSE requirement (surprise):** Mounting FUSE inside a container requires `--device /dev/fuse --cap-add SYS_ADMIN` (or running `brevity mount` in a privileged sidecar / host sharing a `rslave` bind mount into an unprivileged agent container).
- **Non-FUSE fallback:** For restricted sandboxes without `/dev/fuse`, `brevityd` exposes HTTP FS endpoints (`/v1/apps/{app}/fs/list`, `/v1/apps/{app}/fs/file/{*path}` `GET`/`PUT`/`DELETE`, `/v1/apps/{app}/fs/mkdir/{*path}`) backed by the exact same `openat2` jail, wrapped by `brevity fs ls|cat|put|rm|mkdir|sync`.

---

## Continuous Backups & PITR Recovery Flow

### Continuous WAL Archiving
- Shared Postgres runs with `archive_mode = on` and `archive_command = 'pgbackrest --stanza=brevity archive-push %p'`, shipping WAL segments and scheduled full/differential base backups to `<BREVITY_S3_BUCKET>/pgbackrest/`.
- Achieves RPO of seconds (bounded by `archive_timeout = 60s`).

### Per-App / Per-Tenant PITR Workflow
Because Postgres WAL recovery is cluster-wide, `brevityd` never rolls back the live cluster in place:

1. **Initiate recovery:** Tenant owner calls `POST /v1/tenants/{tenant}/recovery` with `{ "target_time": "2026-12-10T08:30:00Z", "app": "crm" }` (`app` optional; omit for full tenant DB restore). Creates a `recovery_jobs` row (`status = pending`) and returns `202 Accepted` with `job_id`.
2. **Ephemeral restore (background worker, max 1 concurrent PITR job by default to bound disk/CPU):**
   - Allocates scratch dir `<BREVITY_RECOVERY_DIR>/<job_id>/pgdata`.
   - Runs `pgbackrest --stanza=brevity --type=time --target="<target_time>" --target-action=promote --pg1-path=<pgdata> restore`.
   - Starts an isolated local `postgres -D <pgdata> -p <free_port> -k <tmp_sock> -c listen_addresses=''` subprocess (Unix socket only — unreachable from network).
   - Waits for recovery promotion (`pg_is_in_recovery() = false`).
3. **Logical extraction & staging restore:**
   - **App-scoped PITR (`app = "crm"`):** Because `pg_restore` has no `--rename-schema` flag, first run `ALTER SCHEMA crm RENAME TO crm__pitr_<short_job_id>;` directly on the **ephemeral recovery instance** (so Postgres itself rewrites all internal schema references, sequences, and constraints cleanly without fragile SQL text rewriting). Then run `pg_dump -h <tmp_sock> -p <free_port> -d t_<tenant_uid> -n crm__pitr_<short_job_id> --no-owner --no-privileges -Fc | pg_restore -d t_<live_tenant_uid> --no-owner --no-privileges`, and grant `b_<tid>_crm_ro` read access to `crm__pitr_<short_job_id>` so the operator/agent can inspect recovered data (including `_brevity_migrations` state at `target_time`) before cutting over.
   - **Tenant-scoped PITR (`app = null`):** Creates staging database `t_<tenant_uid>__pitr_<short_job_id>` on the live cluster and pipes `pg_dump -Fc` from the ephemeral recovery instance into it.
   - Stops ephemeral `postgres` subprocess and deletes `<BREVITY_RECOVERY_DIR>/<job_id>/pgdata`. Marks job `status = ready`.
4. **Inspect & Promote (explicit operator action):**
   - Operator queries `crm__pitr_<id>` (or staging DB) to verify data.
   - **App-scoped promote:** `POST /v1/tenants/{tenant}/recovery/{job_id}/promote` acquires the app apply advisory lock, checks `pg_constraint` for inbound cross-schema FKs (failing fast with `409` if found), terminates active sessions on `t_<tenant_uid>` holding locks on `<app>`, atomically swaps in one transaction:
     - `ALTER SCHEMA crm RENAME TO crm__pre_pitr_<id>;`
     - `ALTER SCHEMA crm__pitr_<id> RENAME TO crm;`
     - Re-applies schema ownership (`b_<tid>_crm_mig`), object grants (`b_<tid>_crm_{ro,rw}`), and `ALTER DEFAULT PRIVILEGES FOR ROLE u_<tid>_crm_mig`, bumps `apps.schema_version`, logs synchronous audit event, marks job `promoted`.
   - **Tenant-scoped promote:** Terminates all connections to `t_<tenant_uid>` (note: `ALTER DATABASE RENAME` cannot run inside a transaction block), runs `ALTER DATABASE t_<uid> RENAME TO t_<uid>__pre_pitr_<id>;` followed by `ALTER DATABASE t_<uid>__pitr_<id> RENAME TO t_<uid>;`, flushes all LRU connection pools for `tenant_uid`, bumps `apps.schema_version` for all tenant apps, logs synchronous audit event, marks job `promoted`.
   - `DELETE /v1/tenants/{tenant}/recovery/{job_id}` drops the staging (or `__pre_pitr_`) schema/database when no longer needed.

---

## Local Development Stack

Everything runs 100% locally with zero external cloud dependencies. `brevityd` loads `.env` (via `dotenvy`) when present and ensures local storage directories exist on startup.

| Component | Local Backing | Address / Path | Notes |
|---|---|---|---|
| **PostgreSQL 16 + `pgvector`** | Docker Compose (`deploy/postgres/Dockerfile`) | `127.0.0.1:5432` | `deploy/postgres/init.sql` creates `brevity_control` DB; superuser `brevity`/`brevity` for local dev. |
| **Blob Storage (MinIO)** | Docker Compose (`minio/minio`) | API `127.0.0.1:9000`, Console `127.0.0.1:9009` | Console moved off `:9001` so it never collides with `brevityd`'s S3 SigV4 gateway on `:9001`. One-shot `minio-init` reuses `minio/minio:latest` (which bundles `mc`) to auto-create bucket `brevity-local`. |
| **POSIX Filesystem Root** | Host directory (gitignored) | `./.local/fs` (`BREVITY_FS_ROOT`) | Created automatically by `brevityd` (`0700`); tenant/app trees live under `./.local/fs/<tenant_uid>/<app_slug>`. |
| **PITR Scratch Dir** | Host directory (gitignored) | `./.local/recovery` (`BREVITY_RECOVERY_DIR`) | Ephemeral recovery `pgdata` dirs; cleaned up on job completion/failure. |
| **Local FUSE Mounts (P4)** | Linux `/dev/fuse` on host or test container | `./.local/mnt/<name>` | Host Linux dev runs `brevity mount ./.local/mnt/crm` directly; containerized CI uses `--device /dev/fuse --cap-add SYS_ADMIN`. |

Two-command local bring-up:
```bash
cp .env.example .env
docker compose -f deploy/docker-compose.yml up -d
cargo run -p brevityd
```

---

## Implementation Phases

Work is executed one requested phase at a time; do not combine or execute phases concurrently. If implementation needs to cross a phase boundary, explain why and get user approval first.

### Phase 0 — Workspace Foundation, Local Stack, Control Plane, Tenancy & Auth · deps: none · ✅ DONE

- **Deliverables:**
  - Cargo workspace root `Cargo.toml` with `crates/brevity-core`, `crates/brevityd`, `crates/brevity-cli`, plus `.gitignore` (ignoring `target/`, `.env`, `.local/`) and `.env.example` wired for local Postgres, MinIO, and `./.local/fs`.
  - `deploy/docker-compose.yml` + `deploy/postgres/{Dockerfile, init.sql}` bootstrapping local PostgreSQL 16 (`pgvector`), MinIO (`:9000` API, `:9009` console), and one-shot `minio-init` (`mc`) auto-creating the `brevity-local` backing bucket.
  - `brevityd` startup bootstrap: loads `.env`, creates `BREVITY_FS_ROOT` (`./.local/fs`) and `BREVITY_RECOVERY_DIR` (`./.local/recovery`) if missing, validates DB and MinIO reachability in `/healthz`.
  - `crates/brevity-core/src/{ids.rs, auth.rs, error.rs}`: validated `TenantUid`, `TenantSlug`, `AppSlug`, `BucketName`, `Capability`, `AppScope`, and error-to-HTTP mapping.
  - `crates/brevityd/src/control/`: `sqlx` control-plane migrations (`tenants`, `users`, `tenant_memberships`, `apps`, `app_buckets`, `app_dirs`, `pg_role_credentials`, `tokens`, `audit_log`, `recovery_jobs`), AES-256-GCM envelope helper (`BREVITY_MASTER_KEY`), Argon2id user auth, bootstrap admin key (`BREVITY_ROOT_KEY`).
  - Tenant provisioning service: non-transactional `CREATE DATABASE t_<uid>`, second connection enabling `vector`, `pg_trgm`, `pgcrypto`, revoking `CREATE ON SCHEMA public FROM PUBLIC`, creating `b_<tid>__all_{ro,rw}` and `u_<tid>__all_{ro,rw}` (encrypted passwords stored in `pg_role_credentials`).
  - HTTP control endpoints (`axum`, `:8080`): `/healthz`, `POST /v1/auth/login`, `POST/GET /v1/tenants`, `POST /v1/tenants/{t}/users`, `POST/GET/DELETE /v1/tenants/{t}/tokens` (with `moka` token cache + instant revoke eviction), `GET /v1/tenants/{t}/audit`.
  - `crates/brevity-cli`: `brevity login`, `brevity tenant create|ls`, `brevity token create|ls|revoke`, `brevity audit tail`.
- **Verify:**
  - `docker compose -f deploy/docker-compose.yml up -d` brings up Postgres (`brevity_control` ready) and MinIO (`brevity-local` bucket created); starting `brevityd` creates `./.local/fs` and `./.local/recovery` and `/healthz` reports `{ "db": "ok", "s3": "ok", "fs": "ok" }`.
  - Integration test `crates/brevityd/tests/p0_control_plane.rs` against local compose proves: creating two tenants provisions two separate DBs (`t_<uid1>`, `t_<uid2>`) with `pgvector` active; minting a token scoped to Tenant 1 returns `403` against Tenant 2 endpoints; revoking a token immediately returns `401` (cache evicted); every mutation appears in `GET /v1/tenants/{t}/audit`.
  - `brevity tenant create acme && brevity token create --tenant acme --agent bot1 --apps '*' --caps db:read` succeeds end-to-end.
- **Checklist:**
  - [x] Cargo workspace, `.gitignore`, `.env.example`, and `deploy/docker-compose.yml` (Postgres 16 + `pgvector`, MinIO + `minio-init`, local `./.local/fs` & `./.local/recovery`) boot cleanly
  - [x] `/healthz` verifies local DB, MinIO bucket, and FS root readiness
  - [x] `brevity-core` ID/slug/capability validators with unit tests (including 63-byte PG limit & reserved schema checks)
  - [x] `brevity_control` migrations + AES-256-GCM credential encryption
  - [x] Tenant DB + `pgvector`/`pg_trgm`/`pgcrypto` + wildcard PG role provisioning
  - [x] User auth, capability token mint/validate/cache/revoke, audit log API
  - [x] CLI control-plane commands & `p0_control_plane` integration suite passing
- **Implementation notes:**
  - `minio-init` in `deploy/docker-compose.yml` runs `mc` from `minio/minio:latest` because `minio/mc:latest` returns Docker Hub pull access denied.
  - `/healthz` verifies the MinIO bucket with a minimal SigV4 `HEAD` request in `brevityd::control::crypto`; `aws-sdk-s3` stays out of the workspace until Phase 3.

### Phase 1 — `.brevity` Manifest Engine & App Migration Runner · deps: P0 · ✅ DONE

- **Deliverables:**
  - `crates/brevity-core/src/manifest.rs`: strict TOML parser (`#[serde(deny_unknown_fields)]`), `sql_file` relative path resolver, SHA-256 checksum computation, validation of `app`, `buckets`, `dirs`, `migrations`.
  - `crates/brevity-core/src/provisioner.rs`: `ResourceProvisioner` trait (`provision_buckets`, `provision_dirs`) with control-plane-only default implementation (extended by P3 and P4).
  - `crates/brevityd/src/apply/`: advisory-locked `POST /v1/apps/apply` engine — idempotent schema creation, per-app `b_<tid>_<app>_{ro,rw,mig}` + `u_<tid>_<app>_{ro,rw,mig}` role setup, `ALTER DEFAULT PRIVILEGES FOR ROLE u_<tid>_<app>_mig`, `_brevity_migrations` state tracking, checksum & order verification (`409 MigrationDriftError`), transactional & `transactional = false` execution, additive `app_buckets`/`app_dirs` reconciliation + orphan drift warnings, `apps.schema_version` increment, synchronous audit record.
  - `GET /v1/apps`, `GET /v1/apps/{app}`, `GET /v1/apps/{app}/migrations`.
  - `crates/brevity-cli`: `brevity apply <file.brevity>` (resolving local `sql_file` paths before upload) and `brevity status [app]`.
- **Verify:**
  - Integration test `crates/brevityd/tests/p1_apply_migrations.rs` proves: applying a sample `crm.brevity` (with a `vector(1536)` column, two migrations, two buckets, two dirs) succeeds; re-applying the identical file is a no-op (`applied = 0, skipped = 2`); editing migration `0001` fails with `409 MigrationDriftError` leaving DB untouched; appending migration `0003` creating a new table automatically grants `SELECT`/`INSERT` on that new table to `u_<tid>_crm_rw` (proving `ALTER DEFAULT PRIVILEGES` works); concurrent apply calls serialize cleanly via advisory lock; token without `db:migrate` is rejected with `403`.
- **Checklist:**
  - [x] `.brevity` TOML parser + `sql_file` loader + unit tests
  - [x] `ResourceProvisioner` trait & stub registration
  - [x] App schema + role + `ALTER DEFAULT PRIVILEGES` bootstrapper
  - [x] Advisory-locked migration runner with checksum drift & non-transactional support
  - [x] `POST /v1/apps/apply`, `GET /v1/apps*`, and CLI `brevity apply` / `brevity status`
  - [x] `p1_apply_migrations` integration tests passing
- **Implementation notes:**
  - `POST /v1/apps/apply` accepts `ResolvedManifest` JSON with `sql_file` inlined client-side by `brevity apply`. Runtime tokens derive tenant from the token; user and root sessions pass `?tenant=<slug>`.
  - `ResourceProvisioner` uses boxed `Send` futures (`BoxFuture`) on `Arc<dyn ResourceProvisioner>` in `AppState` to avoid extra async-trait proc-macro dependencies.

### Phase 2 — DB Data Plane: Auto-CRUD REST, Raw SQL API & Direct Postgres Wire Proxy · deps: P1 · ✅ DONE

- **Deliverables:**
  - `crates/brevityd/src/db/roles.rs`: effective role resolver (`u_<tid>_<app>_{ro|rw}`, `u_<tid>__all_{ro|rw}`, and idempotent content-addressed multi-app `u_<tid>_s_<blake3_16hex>` creation) + bounded LRU `PgPool` cache keyed by `(tenant_uid, role_name)`.
  - `crates/brevityd/src/db/catalog.rs`: `pg_catalog` introspector cached by `(tenant_uid, app_slug, schema_version)`.
  - `crates/brevityd/src/db/rest.rs`: `GET /v1/apps/{app}/db/schema`, `GET/POST/PATCH/DELETE /v1/apps/{app}/db/tables/{table}` with query filter grammar (`eq`/`neq`/`gt`/`gte`/`lt`/`lte`/`ilike`/`in`/`is.null`), `order`, `limit`/`offset`, batch insert, and `400` guard against unfiltered `PATCH`/`DELETE`.
  - `crates/brevityd/src/db/sql.rs`: `POST /v1/apps/{app}/db/sql` and `POST /v1/db/sql` (parameterized queries, 30s default timeout, `brevity.tenant_id`/`user_id`/`agent_id` local GUCs, async batched audit log).
  - `crates/brevityd/src/pgproxy/`: TLS-only Postgres wire startup splicer (`:5433`) handling `SSLRequest`, `StartupMessage`, `AuthenticationCleartextPassword` (`brv_...` token), upstream SCRAM auth as resolved `u_*` role, `application_name` + `search_path` injection, `CancelRequest` forwarding, and instant disconnect on token revocation.
  - `crates/brevity-cli`: `brevity db schema <app>`, `brevity db query <app> <sql>`, `brevity db url [--app <app>]`.
- **Verify:**
  - Integration test `crates/brevityd/tests/p2_db_dataplane.rs` proves:
    - REST CRUD (`POST`, filtered `GET`, `PATCH`, guarded `DELETE` rejecting unfiltered delete and succeeding with filter) works on `crm.contacts`.
    - Cross-app SQL join via `/v1/db/sql` succeeds for a token with `apps = ["crm", "billing"]` and fails with Postgres `42501 permission denied` for a `crm`-only token (including attempting `RESET ROLE` or `SET ROLE` escalation — both fail!).
    - Real `tokio-postgres` / `psql` client connects over TLS to `:5433` using `brv_...` token, executes `SELECT` + `INSERT`, fails `DROP TABLE` (`db:migrate` not held), and gets disconnected when the token is revoked.
- **Checklist:**
  - [x] Effective role resolver + content-addressed multi-app `u_*_s_*` roles + bounded LRU pool
  - [x] `pg_catalog` introspector + `schema_version` cache invalidation
  - [x] Auto-CRUD REST endpoints + guarded `PATCH`/`DELETE`
  - [x] Parameterized raw SQL endpoints (`/v1/apps/{app}/db/sql`, `/v1/db/sql`) + actor GUCs
  - [x] TLS Postgres wire startup splicer (`:5433`) + `CancelRequest` + revocation termination
  - [x] CLI `brevity db` commands & `p2_db_dataplane` integration tests passing
- **Implementation notes:**
  - REST Auto-CRUD binds JSON values via `$n::text::<format_type>` and returns rows via Postgres `to_jsonb(...)` so all Postgres column types (including `uuid`, `jsonb`, `timestamptz`, `vector`) work uniformly without manual per-type serialization.
  - PG wire proxy implements RFC 5802 SCRAM-SHA-256 upstream authentication directly for Postgres 16 compatibility and generates self-signed dev TLS certs via `rcgen` when `BREVITY_TLS_CERT`/`BREVITY_TLS_KEY` are unset.

### Phase 3 — Blob Data Plane: HTTP Blob API & S3-Compatible SigV4 Gateway · deps: P1 · ✅ DONE

- **Deliverables:**
  - `crates/brevityd/src/blob/store.rs`: streaming S3 backend client (`aws-sdk-s3` / `object_store`) mapping `(tenant_uid, app_slug, bucket, key)` -> `tenants/<tid>/apps/<app>/buckets/<bucket>/<key>`, plus `ResourceProvisioner::provision_buckets` implementation verifying backing bucket connectivity.
  - `crates/brevityd/src/blob/http.rs`: streaming `GET`/`PUT`/`HEAD`/`DELETE` `/v1/apps/{app}/blobs/{bucket}/{*key}`, list endpoint, and HMAC-signed single-object presign endpoint.
  - `crates/brevityd/src/blob/s3_gateway.rs`: S3-compatible HTTP server (`:9001`) verifying AWS SigV4 (decrypting `s3_secret_ciphertext` via `BREVITY_MASTER_KEY`), mapping `<app_hyphen>--<bucket>` virtual buckets, supporting `ListBuckets`, `HeadBucket`, `ListObjectsV2`, `PutObject`, `GetObject` (`Range`), `HeadObject`, `DeleteObject`, `DeleteObjects`, and multipart uploads.
  - `crates/brevity-cli`: `brevity blob ls|put|get|rm|presign|env`.
- **Verify:**
  - Integration test `crates/brevityd/tests/p3_blob_dataplane.rs` against compose MinIO proves: streaming upload/download/range-read/delete via HTTP Blob API; presigned URL works without bearer token and expires; standard `aws-sdk-s3` client configured with `force_path_style(true)` and token S3 creds runs `ListBuckets` (sees only permitted apps), `PutObject`, `GetObject`, and multipart upload on `crm--attachments`, gets `403 AccessDenied` on another app's bucket or after token revocation, and cannot access Tenant 2's prefix.
- **Checklist:**
  - [x] Streaming S3 backend adapter + `ResourceProvisioner::provision_buckets` wired into `apply`
  - [x] HTTP Blob streaming API + presigned URLs + async audit logging
  - [x] SigV4 verifier + S3-compatible gateway (`:9001`) including multipart uploads
  - [x] CLI `brevity blob` commands (including `brevity blob env`)
  - [x] `p3_blob_dataplane` integration tests passing against MinIO
- **Implementation notes:**
  - `BlobStore` streams directly over `reqwest` with SigV4 `UNSIGNED-PAYLOAD` rather than pulling `aws-sdk-s3` into `brevityd`'s runtime binary; `aws-sdk-s3` lives in `[dev-dependencies]` to test real SDK wire compatibility.
  - S3 gateway registers both `/{bucket}` and `/{bucket}/` routes (required by `aws-sdk-s3` path-style `HeadBucket`/`ListObjectsV2`) and decodes `aws-chunked` streaming uploads (`STREAMING-*` / `Content-Encoding: aws-chunked`).

### Phase 4 — Filesystem Data Plane: gRPC `FsService`, HTTP Fallback & `brevity mount` FUSE Client · deps: P1 · ✅ DONE

- **Deliverables:**
  - `crates/brevity-proto/proto/fs.proto` + `build.rs`: gRPC `FsService` definitions (`Lookup`, `GetAttr`, `SetAttr`, `ReadDirPlus`, `Mkdir`, `Rmdir`, `Unlink`, `Rename`, `Symlink`, `Readlink`, `StatFs`, `Open`, `Read`, `Write`, `Flush`, `Fsync`, `Release`, `Flock`).
  - `crates/brevityd/src/fs/jail.rs`: Linux `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)` path resolver + `ResourceProvisioner::provision_dirs` wired into `apply` (creating `<FS_ROOT>/<tid>/<app>/<dir>`).
  - `crates/brevityd/src/fs/grpc.rs`: `tonic` `FsService` (`:50051`) enforcing bearer token + `app_scopes` + `fs:read`/`fs:write`, virtual read-only tenant root listing only permitted apps, open file handle table with idle reaper, `EXDEV` on cross-app rename, advisory lock tracking, and audit logging on mount/metadata mutations.
  - `crates/brevityd/src/fs/http.rs`: non-FUSE HTTP FS fallback (`/v1/apps/{app}/fs/...`).
  - `crates/brevity-cli/src/mount/`: Linux `fuse3` mount client (`brevity mount <mountpoint> [--app <app>] [--cache-ttl 1s]`) with `writeback_cache`, `readdirplus`, close-to-open `release`/`open` cache revalidation, and clean unmount on `SIGINT`/`SIGTERM`.
  - `crates/brevity-cli`: `brevity fs ls|cat|put|rm|mkdir` commands.
- **Verify:**
  - Integration test `crates/brevityd/tests/p4_fs_jail_and_grpc.rs` proves: symlink pointing to `../../../../etc/passwd` or `../../<other_tenant_uid>/crm/x` is stored as raw target string and NEVER traverses host FS (reading via gRPC/HTTP cannot escape tenant root); token scoped to `["crm"]` cannot see or open `billing`; `fs:read`-only token rejects writes with `EACCES`.
  - Linux FUSE E2E test `crates/brevity-cli/tests/p4_fuse_mount.rs` (run with `/dev/fuse` in CI/dev container) mounts both tenant root (`/mnt/t`) and single app (`/mnt/crm`), executes standard POSIX operations (`echo`, `mkdir`, `mv`, `ln -s`, `git init && git commit`), and verifies two concurrent mounts observe each other's writes after `close()` -> `open()` (close-to-open consistency).
- **Checklist:**
  - [x] `crates/brevity-proto` `fs.proto` and `tonic` codegen
  - [x] `openat2` symlink-escape jail + `ResourceProvisioner::provision_dirs` wired into `apply`
  - [x] gRPC `FsService` (`:50051`) + handle table + advisory locks + virtual tenant root
  - [x] HTTP FS fallback + `brevity fs` CLI commands
  - [x] Linux `fuse3` `brevity mount` client with close-to-open consistency
  - [x] `p4_fs_jail_and_grpc` and `p4_fuse_mount` tests passing
- **Implementation notes:**
  - `brevity mount` disables Linux `FUSE_WRITEBACK_CACHE` (`write_back(false)`) and sets zero `attr_ttl` / `ReplyCreated.ttl` for regular files while retaining `--cache-ttl` on directories. Under Linux FUSE `writeback_cache`, the kernel skips remote `i_size` updates on `getattr`, which broke concurrent-mount close-to-open visibility and atomic rename-over-existing (`git config` `.git/config.lock` -> `.git/config`).
  - `FsService` propagates exact POSIX errno codes via `x-brevity-errno` gRPC metadata so FUSE returns exact `EROFS`, `EXDEV`, `ELOOP`, `EACCES`, and `EWOULDBLOCK` semantics.

### Phase 5 — Continuous Backups & Per-App / Per-Tenant PITR Orchestrator · deps: P2 · ✅ DONE

- **Deliverables:**
  - `deploy/docker-compose.yml` + `deploy/postgres/` updated with `pgBackRest` stanza config archiving WAL + base backups to MinIO (`pgbackrest/` prefix).
  - `crates/brevityd/src/pitr/runner.rs`: async background recovery worker (single-flight lock / configurable concurrency = 1) running `pgbackrest restore --type=time --target=...` into `<BREVITY_RECOVERY_DIR>/<job_id>/pgdata`, launching ephemeral Unix-socket-only `postgres` subprocess, extracting target schema (`pg_dump -n <app> -Fc`) or full tenant DB, restoring into staging schema (`<app>__pitr_<id>`) or staging DB (`t_<uid>__pitr_<id>`), cleaning up scratch data dir unconditionally (RAII drop guard).
  - `crates/brevityd/src/pitr/api.rs`: `POST /v1/tenants/{t}/recovery`, `GET /v1/tenants/{t}/recovery/{job_id}`, `POST /v1/tenants/{t}/recovery/{job_id}/promote` (advisory lock + terminate conflicting sessions on tenant DB + atomic `ALTER SCHEMA` swap + re-grant roles/default privileges + bump `schema_version`), `DELETE /v1/tenants/{t}/recovery/{job_id}` (drop staging/pre-pitr schema).
  - `crates/brevity-cli`: `brevity recovery start --target <rfc3339> [--app <app>]`, `brevity recovery status <job_id>`, `brevity recovery promote <job_id>`, `brevity recovery cleanup <job_id>`.
- **Verify:**
  - End-to-end test `crates/brevityd/tests/p5_pitr_recovery.rs` proves:
    1. Create two tenants (`acme`, `globex`) and two apps in `acme` (`crm`, `billing`), populate rows in all three, take `pgbackrest` base backup.
    2. Record timestamp `T1` after inserting contact `"Alice"`, then corrupt `acme.crm` (`DELETE FROM contacts` and mutate `acme.billing` + `globex.crm` after `T1`).
    3. Trigger app-scoped recovery for `acme.crm` at `T1`, wait for `status = ready`, query `crm__pitr_<id>.contacts` and verify `"Alice"` is present.
    4. Promote recovery job -> `acme.crm.contacts` has `"Alice"` back, `acme.billing` and `globex.crm` retain all post-`T1` writes untouched, and `u_<tid>_crm_rw` continues working without permission errors.
- **Checklist:**
  - [x] `pgBackRest` WAL archiving configured in dev/test Postgres image
  - [x] Ephemeral `postgres` subprocess recovery + RAII scratch cleanup
  - [x] App-scoped (`<app>__pitr_<id>`) and tenant-scoped staging restore
  - [x] Atomic `promote` swap + role/default-privilege re-application + `cleanup`
  - [x] Recovery HTTP API + CLI `brevity recovery` commands
  - [x] `p5_pitr_recovery` E2E test proving zero collateral impact on sibling apps & tenants
- **Implementation notes:**
  - `deploy/postgres/start.sh` idempotently initializes the `brevity` `pgBackRest` stanza and runs an initial base backup on boot against local MinIO (`repo1-s3-endpoint=http://minio`).
  - `pitr/runner.rs` generates a per-job `pgbackrest.conf` from `brevityd` S3 config, passes `--db-include=t_<tenant_uid>` and `--process-max=4` so restores skip neighboring tenants' data files, binds the ephemeral Unix socket under `/tmp/brv_pitr_<short_id>` (staying within Linux's 107-byte `AF_UNIX` `sun_path` limit), and omits `max_connections` override so standby recovery matches the primary's `max_connections`.
  - App-scoped `promote` transfers restored table/sequence ownership to `u_<tid>_<app>_mig` alongside re-applying grants and `ALTER DEFAULT PRIVILEGES` so future `.brevity` migrations can alter restored tables.

### Phase 6 — Full-Stack Docker Compose Deployment, Example Agent & Documentation · deps: P5 · ✅ DONE

- **Deliverables:**
  - `deploy/brevityd/Dockerfile`: multi-stage Rust build producing a slim Debian Bookworm image bundling `brevityd`, `postgresql-16` (`postgres`, `pg_dump`, `pg_restore`), `postgresql-16-pgvector`, and `pgbackrest` running as a non-root user so containerized `brevityd` executes PITR restores with zero host dependencies.
  - Root `docker-compose.yml`: full self-hosted server stack (`postgres`, `minio`, `minio-init`, `brevityd`) with persistent volumes (`brevity_pgdata`, `brevity_minio`, `brevity_fs`, `brevity_recovery`), healthchecks, and published service ports (`8080` HTTP API, `5433` TLS PG proxy, `9001` S3 SigV4 gateway, `50051` gRPC `FsService`). Keeps `deploy/docker-compose.yml` for local backing-services development.
  - `example/` runnable system:
    - `example/crm.brevity`: self-contained sample CRM manifest (tables with `vector(1536)` + trigram index, buckets, dirs).
    - `example/agent/Dockerfile`: agent container image bundling `brevity` CLI, `psql`, `curl`, `python3` (for S3/HTTP checks), `git`, and `fuse3`.
    - `example/agent/run_demo.sh`: script running inside the agent container that creates a tenant, mints a capability token, runs `brevity apply /example/crm.brevity`, inserts and queries rows via REST + SQL + TLS PG proxy (`:5433`), uploads/downloads blobs via HTTP + S3 gateway (`:9001`), mounts the app filesystem via `brevity mount` (or exercises `brevity fs` if `/dev/fuse` is absent), writes/reads/commits files, and triggers + verifies a `pgBackRest` PITR recovery job.
    - `example/docker-compose.yml` (or `profiles: ["demo"]` service in root `docker-compose.yml`) so users run one command (`docker compose --profile demo run --rm agent`) to test the entire system from inside an agent container.
  - `README.md`: project overview, architecture summary, one-command `docker compose up -d` quickstart, running the `example/` agent container, and links to `docs/`.
  - `docs/` reference documentation (written in ASD-STE100):
    - `docs/quickstart.md`: Docker Compose start, CLI setup, first tenant, applying `example/crm.brevity`, and connecting an agent container.
    - `docs/manifest.md`: `.brevity` v1 TOML specification, validation rules, `sql_file`, checksum drift, non-transactional migrations, orphan warnings.
    - `docs/auth-and-tenancy.md`: root key, user JWTs, capability matrix, `app_scopes`, token revocation, isolation guarantees.
    - `docs/api-reference.md`: HTTP Control Plane, Auto-CRUD REST grammar, parameterized SQL + actor GUCs, TLS PG wire proxy, HTTP Blob + presign, S3 SigV4 gateway, HTTP/gRPC FS, and PITR endpoints.
    - `docs/cli-and-mount.md`: complete `brevity` CLI reference, Linux FUSE mount setup (`--device /dev/fuse --cap-add SYS_ADMIN` and sidecar `rslave` pattern), and non-FUSE fallback.
    - `docs/operations-and-pitr.md`: environment variables, TLS cert configuration, `pgBackRest` backups, app-scoped vs tenant-scoped PITR runbook, and troubleshooting.
- **Verify:**
  - `docker compose up -d --build` starts `minio`, `minio-init`, `postgres`, and `brevityd`, and `curl -sf http://127.0.0.1:8080/healthz` returns `{"db":"ok","s3":"ok","fs":"ok"}`.
  - `docker compose --profile demo run --rm agent` runs `example/agent/run_demo.sh` inside the test container and exits `0`, proving DB (REST, SQL, TLS PG `:5433`), Blob (HTTP + S3 `:9001`), Filesystem (FUSE mount + HTTP FS), and PITR work end-to-end against containerized `brevityd`.
  - All documented endpoints, CLI flags, ports, and environment variables match the implementation.
- **Checklist:**
  - [x] `deploy/brevityd/Dockerfile` builds slim non-root image with Postgres 16 + `pgvector` + `pgBackRest`
  - [x] Root `docker-compose.yml` starts full server stack cleanly with persistent volumes
  - [x] `example/` directory (`crm.brevity`, `agent/Dockerfile`, `agent/run_demo.sh`) wired via `demo` profile
  - [x] `README.md` and `docs/*.md` complete and verified against implementation
  - [x] Containerized `agent` demo script passing end-to-end against containerized `brevityd`
- **Implementation notes:**
  - `deploy/brevityd/Dockerfile` uses `pgvector/pgvector:pg16` as its runtime base (with `pgbackrest`, `curl`, and `ca-certificates` added) running as non-root `brevity` (uid `10001`), keeping Postgres 16 binaries and `vector.so` aligned with the `postgres` service.
  - `pitr/runner.rs` now calls `SELECT pg_switch_wal()` (polling `pg_stat_archiver.archived_count` up to 5s) before restore so recent writes archive immediately, and retries `pgbackrest restore --delta` without `--db-include` when `pgBackRest` returns `[080]` for newly created tenant databases that exist only in WAL after the latest base backup.

### Conventions (all phases)
- Format and lint with `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`.
- Unit tests live alongside source (`#[cfg(test)]`); integration tests live in `crates/<crate>/tests/p<N>_*.rs` and run against `deploy/docker-compose.yml`.
- Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` before marking any phase done.
- **Contract freeze:** `brevity-core` ID/slug formats (`ids.rs`), capability names (`auth.rs`), `.brevity` v1 TOML schema (`manifest.rs`), and `fs.proto` RPC signatures are frozen once their introducing phase lands. Changing them requires updating this spec first and noting impact on dependent phases.

### Keeping this spec current
- Update the status marker on the phase heading (`—` -> `IN PROGRESS` -> `CODE DONE, VERIFICATION PENDING` -> `✅ DONE`) and tick the checklist as you go.
- Update the plan to current truth. Add one brief deviation note only when behavior, scope, contracts, or phase boundaries materially change.
- After a phase lands, add only detail that would surprise the next reader. Skip anything the code already says plainly.
- Put unresolved problems in Open Decisions or a Follow-up note with enough detail to act later. Do not fix them outside the requested phase.

---

## Open Decisions

Non-blocking choices parked with explicit defaults for the implementer:

1. **PG wire proxy TLS cert provisioning in local dev:** Default to auto-generating a self-signed dev cert/key on startup when `BREVITY_TLS_CERT`/`BREVITY_TLS_KEY` are unset (logging a loud warning and allowing `sslmode=require`, whereas production sets real certs for `verify-full`).
2. **REST Auto-CRUD pagination & total count:** Default to offset/limit pagination without `COUNT(*)` unless `Prefer: count=exact` header is passed, avoiding expensive full-table counts on large agent tables.
3. **Down migrations (`migrations[].down`):** Parsed and stored in v1 for schema documentation and future rollback support, but `brevity rollback` is not exposed in v1 (PITR handles destructive recovery; forward-only migrations are the default).
4. **S3 gateway virtual-hosted-style URLs:** Path-style (`/:bucket/:key`) is the v1 contract. Virtual-hosted-style (`<bucket>.s3.domain`) can be layered later by configuring `BREVITY_S3_VIRTUAL_HOST_SUFFIX` without changing bucket naming.
5. **Quota / storage limits per tenant:** No hard byte/row quotas enforced in v1; `tenants` table can add `quota_bytes` / `max_connections` columns in a follow-up once usage patterns are observed.

---

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| **Noisy neighbor on shared Postgres** | One runaway agent query (`CROSS JOIN` / unindexed vector scan) saturates CPU/IOPS for other tenants. | Enforce per-role `statement_timeout` (default 30s), `work_mem` cap, bounded per-role connection pools (`max 8`), and reserve `dedicated_pg_dsn` routing column on `tenants` for future enterprise isolation. |
| **FUSE unavailable in restricted agent sandboxes** | Containers without `/dev/fuse` or `CAP_SYS_ADMIN` cannot run `brevity mount`. | Document host/sidecar `rslave` mount pattern clearly and ship full HTTP FS fallback + `brevity fs` CLI in P4. |
| **Multi-agent FS write-write races** | Two agents editing the same file simultaneously under `writeback_cache` overwrite silently. | Default to NFS close-to-open semantics (`1s` attr/entry TTL, flush on `release`, revalidate on `open`), expose `Flock` RPC + `--cache-ttl=0` flag for strict apps. |
| **Cross-schema FKs break app-scoped PITR** | If `billing.invoices` holds a foreign key to `crm.contacts`, renaming/swapping `crm` during PITR fails or leaves dangling references. | Detect inbound cross-schema FKs via `pg_constraint` before `promote` and fail cleanly with an error listing the blocking constraints (recommending tenant-scoped PITR or dropping/recreating the FK). |
| **`BREVITY_MASTER_KEY` compromise or loss** | Leaks encrypted PG internal role passwords & S3 token secrets (or renders them undecryptable on loss). | Support envelope key ID (`key_version` byte prefix in ciphertext) from day one so key rotation is straightforward; keep master key strictly in KMS/secret manager outside Postgres. |
| **Migration non-idempotency on `transactional = false`** | A non-transactional migration (`CREATE INDEX CONCURRENTLY`) failing mid-way leaves partial state without `_brevity_migrations` recorded. | Default `transactional = true`, require explicit opt-in for `transactional = false`, and document `IF NOT EXISTS` best practices in CLI error output. |
