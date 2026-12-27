# Auth and Tenancy

Brevity enforces hard isolation at the tenant boundary and capability-scoped access within a tenant.

## Identifiers and physical mapping

Every tenant receives an immutable 12-character lowercase base32 `tenant_uid` (`[a-z2-7]{12}`) and a human-readable `tenant_slug` (`3–32` chars, `[a-z0-9-]`, no `--`).

| Resource | Physical Mapping |
|---|---|
| Postgres database | `t_<tenant_uid>` |
| Postgres app schema | `<app_slug>` inside `t_<tenant_uid>` |
| Single-app login roles | `u_<tenant_uid>_<app_slug>_{ro,rw,mig}` |
| All-app login roles | `u_<tenant_uid>__all_{ro,rw}` |
| Multi-app subset login role | `u_<tenant_uid>_s_<blake3_16hex>` |
| Backing S3 prefix | `tenants/<tenant_uid>/apps/<app_slug>/buckets/<bucket_name>/<key>` |
| S3 gateway virtual bucket | `<app_slug.replace('_', '-')>--<bucket_name>` |
| Host POSIX directory | `<BREVITY_FS_ROOT>/<tenant_uid>/<app_slug>/...` |
| Bare Git repository | `<BREVITY_GIT_ROOT>/<tenant_uid>/<app_slug>/<repo_name>.git` |

All Postgres identifiers stay under the 63-byte Postgres limit. Virtual S3 bucket names stay under 63 bytes and map bijectively on `--`.

## Authentication modes

1. **Root key (`BREVITY_ROOT_KEY`):** Send `Authorization: Bearer <root_key>` to bootstrap the first admin user (`POST /v1/bootstrap/admin`) or manage tenants directly.
2. **User session JWT:** Authenticate via `POST /v1/auth/login` with email and Argon2id-verified password. Returns a 24-hour HS256 JWT derived from `BREVITY_MASTER_KEY` for control-plane endpoints (`/v1/tenants`, `/v1/tenants/{t}/users`, `/v1/tenants/{t}/tokens`, `/v1/tenants/{t}/recovery`).
3. **Runtime capability token (`brv_<prefix>_<secret>`):** Mint via `POST /v1/tenants/{tenant}/tokens` or `brevity token create`. Bound to `(tenant_id, user_id, agent_id, app_scopes, capabilities)`. Stored as a SHA-256 hash.

## Capabilities

| Capability | Access Granted |
|---|---|
| `db:read` | `SELECT` over REST and SQL APIs. Resolves to Postgres `_ro` role. |
| `db:write` | `INSERT`, `UPDATE`, `DELETE` over REST and SQL APIs. Implies `db:read`. Resolves to Postgres `_rw` role. |
| `db:migrate` | `POST /v1/apps/apply` only. Runs schema DDL as `u_<tid>_<app>_mig`. Ad-hoc DDL over `/db/sql` or `:5433` is disallowed. |
| `blob:read` | List, download, `HEAD`, and `GET`-presign objects in permitted apps' buckets. |
| `blob:write` | Upload, delete, multipart upload, and `PUT`-presign objects in permitted apps' buckets. |
| `fs:read` | Read, stat, readdir, and readlink under permitted apps' directories. |
| `fs:write` | Write, create, mkdir, unlink, rmdir, rename, symlink, and setattr under permitted apps' directories. |
| `code:read` | Clone, fetch, browse refs, trees, blobs, commits, and diffs for permitted apps' Git repositories. |
| `code:write` | Push commits, create branches, commit single files, and merge branches in permitted apps' Git repositories. Implies `code:read`. Blocks force-push and branch deletion for agent tokens. |
| `direct:pg` | Direct TLS Postgres wire proxy access (`:5433`) using the `brv_...` token as password. Requires `db:read` or `db:write`. |
| `direct:s3` | Generates `s3_access_key` (`brv_<16hex>`) and AES-256-GCM encrypted `s3_secret_key` for the S3 SigV4 gateway (`:9001`). |

## App scopes

Each capability token declares an `app_scopes` JSON object:

- All apps in the tenant: `{"mode":"all"}` (`--apps '*'`)
- Specific app subset: `{"mode":"list","apps":["crm","billing"]}` (`--apps crm,billing`)

## Security invariants

- **Tenant derivation:** Runtime tokens derive `tenant_id` exclusively from the token record. Any mismatched tenant URL parameter or query parameter returns `403 Forbidden`.
- **No `RESET ROLE` escalation:** `brevityd` never uses `SET ROLE` from a privileged connection for agent queries. Every HTTP DB call and PG wire session authenticates directly to Postgres as the resolved `u_*` login role.
- **Instant revocation:** `DELETE /v1/tenants/{tenant}/tokens/{id}` (or `DELETE /v1/tokens/{id}`) sets `revoked_at = now()`, evicts the `moka` cache entry (5s TTL), disconnects active `:5433` Postgres wire sessions, and closes open `:50051` FS handles immediately.
- **No host symlink traversal:** `brevityd` accesses host files exclusively through Linux `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS)`. Symlinks are stored and returned as raw strings and resolved only inside the client container VFS.
- **Encrypted secrets at rest:** Internal `u_*` Postgres role passwords (`pg_role_credentials`) and token `s3_secret_ciphertext` values are encrypted with AES-256-GCM using `BREVITY_MASTER_KEY` and a 1-byte key-version prefix.
