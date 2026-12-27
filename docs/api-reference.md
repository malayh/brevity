# API Reference

Brevity exposes four network listeners from `brevityd`.

| Listener | Default address | Protocol | Purpose |
| --- | --- | --- | --- |
| Control and data HTTP | `:8080` | HTTP/1.1 + WS | Auth, tenants, apps, REST CRUD, raw SQL, HTTP Blob, HTTP FS, Git Smart HTTP, Code REST, Machines HTTP/WS, PITR |
| PostgreSQL wire proxy | `:5433` | PostgreSQL TLS | Native `psql` and SQL driver access |
| S3 SigV4 gateway | `:9001` | S3 HTTP | Native AWS SDK and `boto3` blob access |
| Filesystem and machine gRPC | `:50051` | gRPC | `brevity mount` Linux FUSE client and `brevity machine daemon` reverse tunnel |

All authenticated HTTP requests send `Authorization: Bearer <token>`. User sessions and root keys pass `?tenant=<slug-or-id>` on tenant-scoped endpoints when the path does not contain `{tenant}`. Agent tokens bind to one tenant automatically.

All error responses return JSON with `error` and `message` fields.

## Health and Auth

### `GET /healthz`

Returns component readiness for PostgreSQL, S3, local filesystem directories, and Git storage. Returns `200 OK` when all four report `"ok"` and `503 Service Unavailable` otherwise.

```json
{"db": "ok", "s3": "ok", "fs": "ok", "git": "ok"}
```

### `POST /v1/bootstrap/admin`

Creates the initial admin user. Requires the `BREVITY_ROOT_KEY` bearer token. Returns `409 Conflict` after the first admin exists.

Body: `{"email": "admin@example.com", "password": "<secret>"}`

### `POST /v1/auth/login`

Exchanges an email and password for a user bearer token.

Body: `{"email": "admin@example.com", "password": "<secret>"}`

### `GET /v1/auth/me` and Personal CLI Tokens (`/v1/auth/tokens`)

- `GET /v1/auth/me`: returns the authenticated user or token identity and tenant memberships.
- `POST /v1/auth/tokens`: mints a non-expiring, revocable personal CLI token (`brv_pat_...`). Body: `{"name": "laptop"}`.
- `GET /v1/auth/tokens`: lists the caller's personal CLI tokens.
- `DELETE /v1/auth/tokens/{id}`: revokes a personal CLI token.

## Tenants, Users, Tokens, and Audit

| Method and path | Auth requirement | Description |
| --- | --- | --- |
| `POST /v1/tenants` | Root key or user | Creates a tenant database and returns `slug` and `uid`. Body: `{"slug": "acme"}` |
| `GET /v1/tenants` | Root key or user | Lists accessible tenants |
| `POST /v1/tenants/{tenant}/users` | Owner or root key | Adds a user to a tenant with role `owner`, `member`, or `viewer` |
| `POST /v1/tenants/{tenant}/tokens` | Owner or root key | Issues a scoped agent token (`brv_<prefix>_<secret>`) |
| `GET /v1/tenants/{tenant}/tokens` | Tenant member or root key | Lists active and revoked tokens for the tenant |
| `DELETE /v1/tenants/{tenant}/tokens/{id}` | Owner or root key | Revokes a token and drops active PG proxy sessions |
| `DELETE /v1/tokens/{id}` | Owner or root key | Revokes a token by ID without specifying the tenant in the path |
| `GET /v1/tenants/{tenant}/audit` | Tenant member or root key | Lists recent audit entries. Query: `limit` (default `50`) |

## Apps and Migrations

| Method and path | Capability | Description |
| --- | --- | --- |
| `POST /v1/apps/apply` | `db:migrate` | Applies a parsed `.brevity` manifest JSON payload |
| `GET /v1/apps` | Any tenant access | Lists apps in the tenant |
| `GET /v1/apps/{app}` | App scope | Returns app details, buckets, dirs, repos, and applied migrations |
| `GET /v1/apps/{app}/migrations` | App scope | Returns migration version history and checksums |

## Database HTTP API

### `GET /v1/apps/{app}/db/schema`

Requires `db:read` or `db:write`. Returns introspected tables, columns, primary keys, foreign keys, and indexes for the app schema.

### Auto-CRUD REST (`/v1/apps/{app}/db/tables/{table}`)

Auto-CRUD executes all operations inside a PostgreSQL transaction using the caller's scoped database role.

- `GET /v1/apps/{app}/db/tables/{table}` (`db:read` or `db:write`): queries rows.
- `POST /v1/apps/{app}/db/tables/{table}` (`db:write`): inserts one JSON object or an array of JSON objects and returns the inserted rows.
- `PATCH /v1/apps/{app}/db/tables/{table}` (`db:write`): updates rows matching query filters and returns updated rows. Requires at least one filter.
- `DELETE /v1/apps/{app}/db/tables/{table}` (`db:write`): deletes rows matching query filters. Requires at least one filter.

Query parameters on `GET`, `PATCH`, and `DELETE`:

- `select=col1,col2`: limits returned columns.
- `order=col1.asc,col2.desc`: sorts rows.
- `limit=N`: caps returned rows. Default is `100`, maximum is `1000`.
- `offset=N`: skips `N` rows.
- `<column>=<op>.<value>`: filters rows with parameterized bindings.

Supported filter operators:

| Operator | SQL meaning | Example |
| --- | --- | --- |
| `eq` | `=` | `stage=eq.lead` |
| `neq` | `<>` | `stage=neq.lost` |
| `gt`, `gte` | `>`, `>=` | `amount=gte.1000` |
| `lt`, `lte` | `<`, `<=` | `amount=lt.500` |
| `ilike` | `ILIKE` | `name=ilike.%acme%` |
| `in` | `IN (...)` | `stage=in.(lead,won)` |
| `is` | `IS NULL` / `IS NOT NULL` | `deleted_at=is.null` or `deleted_at=is.not_null` |

Send header `Prefer: count=exact` on `GET` to receive the total matching count in the `X-Total-Count` response header.

### Raw SQL (`POST /v1/apps/{app}/db/sql` and `POST /v1/db/sql`)

Requires `db:read` or `db:write`. The tenant-level endpoint `POST /v1/db/sql` runs across every app schema granted to the caller's token.

Request body:

```json
{
  "sql": "SELECT id, name FROM accounts WHERE name = $1",
  "params": ["Acme Corp"],
  "timeout_ms": 30000
}
```

`timeout_ms` defaults to `30000` and clamps between `100` and `120000`.

Brevity sets these transaction-local PostgreSQL GUCs before running queries:

- `brevity.tenant_id`
- `brevity.user_id`
- `brevity.agent_id`
- `brevity.token_id`

## PostgreSQL Wire Proxy (`:5433`)

Connect with any PostgreSQL driver using TLS (`sslmode=require` in local dev, `sslmode=verify-full` with trusted certificates):

```text
postgresql://brevity:<token>@<host>:5433/<app-or-brevity>?sslmode=require
```

- Password is the Brevity bearer token (`brv_...` or user token). Agent tokens require `direct:pg` plus `db:read` or `db:write`.
- Database name sets `search_path` to that app schema when it matches an authorized app slug.
- Use `brevity` as the database name to set `search_path` across all authorized app schemas.
- Plaintext connections receive a fatal TLS-required error.
- Revoking a token drops active proxy sessions for that token.

## Blob HTTP API

All blob routes enforce the token's app scope and capability (`blob:read` or `blob:write`).

| Method and path | Capability | Description |
| --- | --- | --- |
| `GET /v1/apps/{app}/blobs/{bucket}` | `blob:read` | Lists objects. Query: `prefix`, `cursor`, `limit` |
| `PUT /v1/apps/{app}/blobs/{bucket}/{*key}` | `blob:write` | Uploads raw bytes with optional `Content-Type`. Returns `key`, `size`, `etag` |
| `GET /v1/apps/{app}/blobs/{bucket}/{*key}` | `blob:read` | Streams object bytes. Supports `Range` and `If-None-Match` |
| `HEAD /v1/apps/{app}/blobs/{bucket}/{*key}` | `blob:read` | Returns `Content-Type`, `Content-Length`, `ETag`, and `Last-Modified` |
| `DELETE /v1/apps/{app}/blobs/{bucket}/{*key}` | `blob:write` | Deletes the object |
| `POST /v1/apps/{app}/blobs/{bucket}/{*key}/presign` | `blob:read` (`GET`) or `blob:write` (`PUT`) | Generates an HMAC-signed temporary URL |

Presign body: `{"method": "GET", "ttl_secs": 900}`. Maximum `ttl_secs` is `86400`.

## S3 SigV4 Gateway (`:9001`)

Use any S3-compatible client with path-style addressing (`addressing_style: path`):

- Endpoint: `http://<host>:9001`
- Region: `us-east-1`
- `AWS_ACCESS_KEY_ID`: `s3_access_key` returned when creating the token
- `AWS_SECRET_ACCESS_KEY`: `s3_secret_key` returned when creating the token
- Required token capabilities: `direct:s3` plus `blob:read` or `blob:write`
- Virtual bucket name: `<app-with-hyphens>--<bucket>` (for example `crm--attachments` or `sales-crm--invoices`)

Supported S3 operations: `HeadBucket`, `ListObjectsV2`, `GetObject`, `HeadObject`, `PutObject`, `DeleteObject`, `CreateMultipartUpload`, `UploadPart`, `CompleteMultipartUpload`, and `AbortMultipartUpload`.

## Filesystem HTTP and gRPC API

HTTP fallback endpoints on `:8080`:

| Method and path | Capability | Description |
| --- | --- | --- |
| `GET /v1/apps/{app}/fs/list` | `fs:read` | Lists directory entries. Query: `path` (default root) |
| `GET /v1/apps/{app}/fs/file/{*path}` | `fs:read` | Downloads file contents |
| `PUT /v1/apps/{app}/fs/file/{*path}` | `fs:write` | Writes file contents and creates parent directories |
| `DELETE /v1/apps/{app}/fs/file/{*path}` | `fs:write` | Deletes a file or directory |
| `POST /v1/apps/{app}/fs/mkdir/{*path}` | `fs:write` | Creates a directory path |

The gRPC `FsService` on `:50051` serves `Lookup`, `GetAttr`, `ReadDir`, `Open`, `Read`, `Write`, `Create`, `Unlink`, `Mkdir`, `Rmdir`, `Rename`, `SetAttr`, `Fsync`, `Release`, and `StatFs` for `brevity mount`. Every request carries `authorization: Bearer <token>` metadata.

## Point-in-Time Recovery API

All recovery endpoints require tenant owner or root key access.

| Method and path | Description |
| --- | --- |
| `POST /v1/tenants/{tenant}/recovery` | Starts an asynchronous PITR restore job. Body: `{"target_time": "<RFC3339>", "app": "<optional-slug>"}`. Returns `202 Accepted` |
| `GET /v1/tenants/{tenant}/recovery/{job_id}` | Returns job status (`pending`, `restoring`, `ready`, `promoted`, `failed`, `cleaned`) and `staging_name` |
| `POST /v1/tenants/{tenant}/recovery/{job_id}/promote` | Atomically swaps the staging schema or database into production |
| `DELETE /v1/tenants/{tenant}/recovery/{job_id}` | Drops the staging schema or database and removes temporary recovery files |

## Machines API

All machine runtime endpoints require a caller authorized for the machine's tenant and `machine_scopes`. Offline machines return `503 Service Unavailable` with `code: "machine_offline"` and `last_seen_at`. Pass `?wait=<0..30>` to wait for reconnect. Lease conflicts return `409 Conflict` with `code: "machine_leased"`.

| Method and path | Auth or capability | Description |
| --- | --- | --- |
| `POST /v1/tenants/{tenant}/machine-tokens` | Owner, member, or root key | Mints a join token (`brv_join_...`) |
| `GET /v1/tenants/{tenant}/machine-tokens` | Tenant member or root key | Lists join tokens |
| `DELETE /v1/tenants/{tenant}/machine-tokens/{id}` | Owner, member, or root key | Revokes a join token |
| `POST /v1/machines/enroll` | `Bearer brv_join_...` | Enrolls a machine and returns `brv_mach_...` |
| `GET /v1/machines` | `machine:read` | Lists machines. Query: `status`, `tag`, `app`, `service` |
| `GET /v1/machines/{machine}` | `machine:read` | Returns machine metadata, roots, services, and active leases |
| `POST /v1/machines/{machine}/ping` | `machine:read` | Sends a live heartbeat round-trip. Query: `wait` |
| `POST /v1/machines/{machine}/ws-ticket` | Caller matching target WS cap | Mints a single-use short-lived WebSocket ticket for browser PTY or VNC connections |
| `DELETE /v1/machines/{machine}` | Owner, member, or root key | Revokes the machine credential and closes its active tunnel |
| `POST /v1/machines/{machine}/leases` | `machine:lease` | Acquires or renews a lease on `all`, `screen`, `browser`, `exec`, or `fs` |
| `GET /v1/machines/{machine}/leases` | `machine:read` | Lists active leases on the machine |
| `DELETE /v1/machines/{machine}/leases/{surface}` | Holder or owner (`force=true`) | Releases an active lease |
| `POST /v1/machines/{machine}/exec` | `machine:exec` | Runs a command. Add `?stream=true` for NDJSON stdout and stderr streaming |
| `GET /v1/machines/{machine}/pty` | `machine:exec` (WebSocket) | Opens an interactive PTY session |
| `GET /v1/machines/{machine}/fs/list` | `machine:fs:read` | Lists a machine root or subdirectory |
| `GET /v1/machines/{machine}/fs/file/{*path}` | `machine:fs:read` | Reads a machine file. Supports `Range` and `ETag` |
| `PUT /v1/machines/{machine}/fs/file/{*path}` | `machine:fs:write` | Writes a machine file. Supports `If-Match` (`412` on mismatch) |
| `DELETE /v1/machines/{machine}/fs/file/{*path}` | `machine:fs:write` | Deletes a machine file or directory (`?recursive=true`) |
| `POST /v1/machines/{machine}/fs/mkdir/{*path}` | `machine:fs:write` | Creates a directory on the machine |
| `POST /v1/machines/{machine}/fs/rename` | `machine:fs:write` | Renames a path on the machine |
| `GET /v1/machines/{machine}/tunnel` | `machine:tunnel` (WebSocket) | Opens a binary TCP or Unix socket tunnel (`?service=<name>` or `?target=<addr>`) |
| `POST /v1/machines/{machine}/browser/ensure` | `machine:tunnel` | Attaches to or starts Chrome, Brave, or Chromium with CDP enabled, or resolves a connected extension browser |
| `POST /v1/machines/{machine}/browser/action` | `machine:tunnel` | Runs zero-tunnel humanized browser extension actions (`tabs`, `open`, `close`, `navigate`, `read`, `scroll_read`, `click`, `type`, `scroll`, `key`, `shot`) |
| `GET /v1/machines/{machine}/screen/info` | `machine:screen:read` | Returns display width, height, backend, and control status |
| `GET /v1/machines/{machine}/screen/screenshot` | `machine:screen:read` | Returns a PNG or JPEG screenshot with `X-Screen-*` and `X-Image-*` headers |
| `POST /v1/machines/{machine}/screen/input` | `machine:screen:control` | Dispatches pointer or keyboard input |
| `GET /v1/machines/{machine}/screen/vnc` | `machine:screen:read` (WebSocket) | Streams raw RFB 3.8 frames. Enforces view-only filtering without `machine:screen:control` |
| `GET /v1/machines/{machine}/clipboard` | `machine:clipboard` | Reads UTF-8 clipboard text |
| `PUT /v1/machines/{machine}/clipboard` | `machine:clipboard` | Writes UTF-8 clipboard text (up to `1 MiB`) |

The gRPC server on `:50051` serves `MachineService::Session` for outbound machine daemons (authenticated with `authorization: Bearer brv_mach_...`) and routes `FsService` RPCs carrying `x-brevity-machine: <slug>` metadata to the target machine's open tunnel.

## Code Repositories (Git Smart HTTP and REST)

### Git Smart HTTP (`/v1/git/{tenant}/{app}/{repo}.git`)

Accepts HTTP Basic auth (password set to `brv_...` or `brv_pat_...`) or `Authorization: Bearer`. Missing auth returns `401` with `WWW-Authenticate: Basic realm="Brevity"`.

- `GET /v1/git/{tenant}/{app}/{repo}.git/info/refs?service=git-upload-pack` (`code:read`)
- `GET /v1/git/{tenant}/{app}/{repo}.git/info/refs?service=git-receive-pack` (`code:write`)
- `POST /v1/git/{tenant}/{app}/{repo}.git/git-upload-pack` (`code:read`)
- `POST /v1/git/{tenant}/{app}/{repo}.git/git-receive-pack` (`code:write`). Blocks force-push and branch deletion for runtime agent tokens.

### Code REST API (`/v1/apps/{app}/repos/...`)

- `GET /v1/apps/{app}/repos` (`code:read`): list repos with `default_branch`, `head_sha`, `is_empty`, and `clone_path`.
- `GET /v1/apps/{app}/repos/{repo}/refs` (`code:read`): list branches and tags.
- `GET /v1/apps/{app}/repos/{repo}/tree?ref=&path=` (`code:read`): list directory entries.
- `GET /v1/apps/{app}/repos/{repo}/blob?ref=&path=` (`code:read`): read UTF-8 file text (up to 2 MiB) or binary metadata.
- `GET /v1/apps/{app}/repos/{repo}/commits?ref=&limit=&cursor=` (`code:read`): list commit history.
- `GET /v1/apps/{app}/repos/{repo}/diff?commit=` or `?base=&head=` (`code:read`): return changed files and unified diff.
- `POST /v1/apps/{app}/repos/{repo}/branches` (`code:write`): create a branch `{name, from_ref}`.
- `PUT /v1/apps/{app}/repos/{repo}/file` (`code:write`): commit one file `{branch, path, content, message, expected_head_sha}` atomically. Returns `409 Conflict` when branch HEAD changed.
- `POST /v1/apps/{app}/repos/{repo}/merge` (`code:write`): merge `{source_branch, target_branch, message?, expected_target_sha?, delete_source?}` in memory. Returns `409` with `conflicts` paths on conflict, and `403` if an agent token sets `delete_source: true`.
