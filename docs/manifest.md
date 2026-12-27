# Manifest Reference (`.brevity`)

A `.brevity` file is a strict TOML document that defines one application scope: its Postgres migrations, blob buckets, filesystem directories, and Git code repositories.

Brevity rejects unknown keys at every level (`deny_unknown_fields`). Typos fail validation instead of no-oping.

## Example

See [example/crm.brevity](../example/crm.brevity):

```toml
version = 1

[app]
name = "crm"
description = "Example CRM system of records"

[[buckets]]
name = "attachments"
public_read = false

[[buckets]]
name = "exports"

[[dirs]]
path = "imports"

[[dirs]]
path = "reports/monthly"

[[repos]]
name = "scripts"
default_branch = "main"

[[migrations]]
id = "0001_init_contacts"
up = """
CREATE TABLE contacts (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    email       TEXT NOT NULL UNIQUE,
    full_name   TEXT NOT NULL,
    notes       TEXT NOT NULL DEFAULT '',
    embedding   vector(1536),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX contacts_notes_trgm_idx ON contacts USING gin (notes gin_trgm_ops);
"""
down = "DROP TABLE IF EXISTS contacts;"

[[migrations]]
id = "0002_add_deals"
transactional = true
sql_file = "migrations/0002_add_deals.sql"
```

## Schema fields

| Field | Required | Rules |
|---|---|---|
| `version` | Yes | Must equal `1`. |
| `app.name` | Yes | `AppSlug`: 2–30 chars, `[a-z0-9_]`, starts with `[a-z]`, ends with `[a-z0-9]`, no `__`. Rejects `public`, `information_schema`, `pg_*`, and `_brevity*`. |
| `app.description` | No | Free-form text. Defaults to `""`. |
| `buckets[].name` | No | `BucketName`: 3–30 chars, `[a-z0-9-]`, starts with `[a-z]`, ends with `[a-z0-9]`, no `--`. Must be unique in the manifest. |
| `buckets[].public_read` | No | Boolean. Defaults to `false`. |
| `dirs[].path` | No | Relative normalized path. Rejects leading `/`, trailing `/`, `//`, `.`, `..`, `\`, null bytes, and depth above 16. Must be unique in the manifest. |
| `repos[].name` | No | `RepoName`: 2–32 chars, `[a-z0-9_-]`, starts with `[a-z]`, ends with `[a-z0-9]`, no `--` or `__`. Must be unique in the manifest. |
| `repos[].default_branch` | No | Git branch name. Defaults to `main`. Rejects spaces, `..`, `@{`, `~`, `^`, `:`, `?`, `*`, `[`, `\`, and leading `-`. |
| `migrations[].id` | No | 2–64 chars, `[a-z0-9_-]`, starts with `[a-z0-9]`. Must be unique in the manifest. |
| `migrations[].up` | Conditional | Inline SQL. Mutually exclusive with `sql_file`. Trimmed SQL must not be empty. |
| `migrations[].sql_file` | Conditional | Relative path resolved by `brevity apply` from the `.brevity` file directory. Rejects absolute paths and `..`. |
| `migrations[].down` | No | Parsed and preserved for documentation. Forward-only migrations apply in v1. |
| `migrations[].transactional` | No | Defaults to `true`. Set to `false` for statements that Postgres forbids inside a transaction, such as `CREATE INDEX CONCURRENTLY`. |

## Apply execution rules

When a caller posts a resolved manifest to `POST /v1/apps/apply`:

1. **Authorization:** The caller must hold `db:migrate` and scope permission for `app.name`.
2. **Serialization:** `brevityd` acquires a Postgres session advisory lock keyed by `brevity_apply:<app_slug>` on the tenant database. Concurrent applies serialize cleanly.
3. **Schema and role bootstrap:** `brevityd` creates schema `<app_slug>` and roles `b_<tid>_<app>_{ro,rw,mig}` and `u_<tid>_<app>_{ro,rw,mig}`. It configures `ALTER DEFAULT PRIVILEGES FOR ROLE u_<tid>_<app>_mig` so every table, sequence, and function created by future migrations grants access to `_ro` and `_rw` automatically.
4. **History and checksum check:** `brevityd` reads `<app_slug>._brevity_migrations` ordered by `ordinal`. Every previously applied migration must match in position, `id`, and `sha256(trimmed_up_sql)`. Any edit, reorder, or removal returns `409 Conflict` with error code `migration_drift`. Append a new migration instead of editing history.
5. **Migration execution:** Pending migrations run as `u_<tid>_<app>_mig` with `search_path = "<app_slug>", public`. Transactional failures roll back and return `422 Unprocessable Entity` with the Postgres SQLSTATE and failing migration ID.
6. **Additive resource reconciliation:** `brevityd` upserts `app_buckets`, `app_dirs`, and `app_repos`, checks backing S3 reachability, creates directories inside the host `openat2` jail, and initializes bare Git repos under `BREVITY_GIT_ROOT`. Buckets, directories, or repos omitted from `.brevity` stay on disk. They appear in response `warnings` as `orphaned_bucket: <name>`, `orphaned_dir: <path>`, or `orphaned_repo: <name>`.
7. **Cache invalidation and audit:** `apps.schema_version` increments by the count of applied migrations (invalidating REST `pg_catalog` caches), and a synchronous `app_apply` row writes to `audit_log`.
