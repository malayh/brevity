# 008 — App Code Repositories (Git Smart HTTP, CLI, and Web UI)

## Goal

Add bare Git repositories as the fourth storage primitive of a Brevity application alongside tables, blobs, and POSIX files. Users and agents clone, edit, commit, and push code with existing `brv_...` and `brv_pat_...` tokens. Access works over standard Git Smart HTTP, `brevity repo` CLI commands, and a responsive `Code` surface in the Tenant Web UI.

---

## Scope

### In Scope

- Manifest and core types in [ids.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/ids.rs), [auth.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/auth.rs), [error.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/error.rs), [manifest.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/manifest.rs), and [provisioner.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/provisioner.rs).
- Control-plane migration `crates/brevityd/migrations/0005_code_repos.sql` (`app_repos` table and `audit_log` surface check update).
- Server configuration (`BREVITY_GIT_ROOT`, `BREVITY_GIT_BIN`, `BREVITY_GIT_MAX_PUSH_BYTES`), bare repository provisioning during `brevity apply`, and `/healthz` `"git": "ok"` check in `crates/brevityd/`.
- Git Smart HTTP endpoints at `/v1/git/{tenant}/{app}/{repo}` and `/v1/git/{tenant}/{app}/{repo}.git` with Basic and Bearer auth, Git protocol v2, gzip push decoding, agent force-push and branch-delete rejection, and synchronous `audit_log` writes.
- Code REST APIs under `/v1/apps/{app}/repos/...` for repo listing, refs, trees, blobs, commit history, diffs, branch creation, atomic single-file Monaco commits, and in-memory 3-way branch merges.
- CLI subcommands under `brevity repo` (`ls`, `url`, `clone`, `credential-helper`, `auth-setup`).
- Responsive `Code` surface (`/:tenant/code`) in `web/` with repo and branch navigation, file browser, Monaco edit and commit, commit diffs, and branch merge. Add repo counts to `OverviewPage`.
- Container updates in [Dockerfile](file:///home/malay/Code/brevity/deploy/brevityd/Dockerfile) and [docker-compose.yml](file:///home/malay/Code/brevity/docker-compose.yml), starter example manifest `example/agents.brevity`, and documentation updates in `docs/`.

### Out of Scope

- Server-side remote Git sync or mirroring to GitHub, GitLab, or Forgejo. Users add external remotes locally (`git remote add github ...`) and push or pull directly in v1.
- Preinstalled `agents` system app. Tenants remain empty by default, and users apply `example/agents.brevity` like any normal manifest.
- Per-branch protection rules (`protected_branches`), pull request threads, code reviews, CI pipelines, or SSH Git transport (`git@`).
- Cross-repo code search or server-side execution of repository code.
- Adding the `brevity-git` agent skill in `/home/malay/Code/assistant` (tracked as a follow-up after Brevity releases).
- Production deployment edits in `/home/malay/Code/selfhosting` (applied only after release with user approval).

---

## Decisions

1. **Repositories live inside Brevity Apps via `[[repos]]` in `.brevity`:**
   - Keeps one isolation boundary (`AppSlug`) across manifests, tokens, audit logs, and Web UI catalog responses.
   - Domain apps (`crm`) store data and optional app code. Agent behavior and shared skills live in a normal `agents` app without mixing into domain apps.
2. **No preinstalled `agents` app:**
   - Fresh tenants start empty so `.brevity` manifests stay the single source of truth without special-case system apps.
   - Ship `example/agents.brevity` as a copyable starter template instead.
3. **Local Git remotes only in v1:**
   - Brevity acts as the primary bare Git host (`origin`).
   - Users sync with GitHub or any other Git server from local clones via standard `git remote add`. This omits credential storage, polling, webhooks, and divergence state from v1.
4. **Native `git` subprocesses inside `brevityd` (no `libgit2` or `gix`, no sidecar forge):**
   - `brevityd` spawns `git upload-pack --stateless-rpc`, `git receive-pack --stateless-rpc`, and atomic Git plumbing (`ls-tree`, `cat-file`, `log`, `diff`, `commit-tree`, `merge-tree`, `update-ref`).
   - Matches how `brevityd` already calls `pgbackrest` and Postgres binaries, avoids adding C or heavy Git crates, and requires zero working-tree checkouts.
5. **No branch protection in v1, but block force-push and branch delete for agent tokens:**
   - Any token with `code:write` can push fast-forward commits to any branch, including `main`.
   - When `principal.agent_id().is_some()`, `git receive-pack` adds `-c receive.denyNonFastForwards=true` and `-c receive.denyDeletes=true`, and `POST /merge` rejects `delete_source: true`. Agents cannot overwrite each other's commits, while user tokens (`brv_pat_...` and Web UI) retain full Git control.
6. **Tenant slug in Smart HTTP path (`/v1/git/{tenant}/{app}/{repo}.git`):**
   - Personal tokens (`brv_pat_...`) can access multiple tenants, and `git` strips or rewrites query parameters across Smart HTTP subpaths.
   - Putting `{tenant}` in the path resolves tenancy cleanly for personal tokens while runtime agent tokens still check `token.tenant == {tenant}` and return `403` on mismatch.
7. **Repo-local Git credential helper in `brevity repo clone`:**
   - `brevity repo clone` writes `credential.helper = !brevity repo credential-helper` to `.git/config` inside the new clone instead of embedding tokens in remote URLs.
   - Tokens never leak in `git remote -v` output or logs, and token rotation works automatically across `git pull` and `git push`.
8. **Responsive Web UI `Code` surface with Monaco commit and branch merge:**
   - Follows the tenant-first layout of [FilesPage.tsx](file:///home/malay/Code/brevity/web/src/features/files/FilesPage.tsx) (`lg` desktop cutoff, left `Sheet` drawer on `< 1024px`, in-flow editor swap instead of Radix `Sheet` focus traps around Monaco).
   - Enables reading code, editing text files, inspecting diffs, and merging agent branches from desktop and mobile browsers.

### Considered & Rejected

| Decision | Rejected Alternative | Why Rejected |
|---|---|---|
| Repos inside Brevity Apps (`[[repos]]`) | Tenant-level `Repos` resource with `repo_scopes` | Splits agent code and agent files across two top-level resources and adds a new scope dimension across tokens and UI. |
| Bare Git repos hosted on `brevityd` | Git repo inside existing FUSE FS (`brevity mount`) | Concurrent actors collide on one shared working tree and `.git/index.lock`, and Git metadata churn slows gRPC FUSE. |
| Native `git` subprocesses | Embedded `git2` (`libgit2`) or `gix` crate | Neither library ships a complete Smart HTTP push server, so `brevityd` would still run `git` CLI and maintain two Git stacks. |
| Native `git` subprocesses | Sidecar Forgejo or Soft Serve container | Adds another database, backup surface, and token-sync boundary that breaks Brevity's single-daemon model. |
| Direct `git upload-pack` / `receive-pack` | `git-http-backend` CGI wrapper | Direct subprocess streaming avoids CGI header parsing, handles gzip bodies natively, and applies per-request agent flags cleanly. |
| Per-request `-c receive.denyNonFastForwards=true` | On-disk `pre-receive` shell hook script | On-disk hooks create shell-injection risk, need disk migration on upgrades, and cannot switch behavior per caller safely. |
| Local Git remotes in v1 | Server-side GitHub mirror push and pull | Adds encrypted external token storage, background retry queues, and divergence conflict UI before real demand exists. |

---

## Codebase Surprises & Constraints

Implementers must account for these checked behaviors in the codebase:

1. **`Principal` extractor rejects HTTP Basic auth ([auth.rs:70-92](file:///home/malay/Code/brevity/crates/brevityd/src/control/auth.rs#L70-L92)):**
   `Principal::from_request_parts` only parses `Authorization: Bearer ...` and never sends `WWW-Authenticate`. Smart HTTP routes must use a dedicated `GitPrincipal` extractor that accepts both `Basic <base64(user:token)>` and `Bearer <token>`, calls `authenticate_bearer`, and returns `401` with `WWW-Authenticate: Basic realm="Brevity"`.
2. **`Principal::RootAdmin` omits user email ([auth.rs:118-121](file:///home/malay/Code/brevity/crates/brevityd/src/control/auth.rs#L118-L121), [auth.rs:159-162](file:///home/malay/Code/brevity/crates/brevityd/src/control/auth.rs#L159-L162)):**
   Root admin users authenticate as `Principal::RootAdmin { user_id: Some(uuid) }` without carrying `email` in memory. Web commit (`PUT /file`) and merge (`POST /merge`) handlers must query `users.email` when `user_id` is `Some` (and fall back to `"root@brevity.local"` when `user_id` is `None`).
3. **Axum enforces a 2 MB default body limit ([control/mod.rs:166-362](file:///home/malay/Code/brevity/crates/brevityd/src/control/mod.rs#L166-L362)):**
   `Bytes` extractors reject bodies above 2 MB. Smart HTTP `POST /git-upload-pack` and `POST /git-receive-pack` handlers must read `axum::body::Body` as a stream with `DefaultBodyLimit::disable()` on the Smart HTTP subrouter and enforce `BREVITY_GIT_MAX_PUSH_BYTES` (default 128 MB) in-stream before writing to `git` stdin.
4. **Git clients compress push bodies with `Content-Encoding: gzip`:**
   When packfiles exceed roughly 1 KB, `git push` sends gzipped request bodies. `brevityd` must detect `Content-Encoding: gzip`, decompress with `flate2::read::GzDecoder` (already in workspace [Cargo.toml](file:///home/malay/Code/brevity/Cargo.toml)), and enforce the byte limit on decompressed bytes to block zip bombs.
5. **`BrevityError` lacks a `413` variant ([error.rs:5-62](file:///home/malay/Code/brevity/crates/brevity-core/src/error.rs#L5-L62)):**
   Add `BrevityError::PayloadTooLarge(String)` returning HTTP `413` and error code `"payload_too_large"`.
6. **`audit_log` enforces a hardcoded surface CHECK constraint ([0003_machines.sql:1-9](file:///home/malay/Code/brevity/crates/brevityd/migrations/0003_machines.sql#L1-L9)):**
   Migration `0005_code_repos.sql` must drop and recreate `audit_log_surface_check` with all 15 existing values plus `'git_http'` and `'code_api'`.
7. **Two types implement `ResourceProvisioner` ([provisioner.rs:10-47](file:///home/malay/Code/brevity/crates/brevity-core/src/provisioner.rs#L10-L47), [blob/store.rs](file:///home/malay/Code/brevity/crates/brevityd/src/blob/store.rs)):**
   Extend `ResourceProvisioner` with `provision_repos`, implement it on `BackingResourceProvisioner` (using `git_root` and `git_bin`) and `NoopResourceProvisioner` so existing unit tests stay green.
8. **`git merge-tree` requires Git >= 2.38 (`--write-tree --name-only --no-messages -z`):**
   Tested on Git 2.43 (Debian Bookworm ships Git 2.39): exit `0` outputs `<tree_oid>\0`, and exit `1` outputs `<tree_oid>\0<path1>\0<path2>\0`. `/healthz` checks that `git --version` is at least `2.38` at startup and on health checks.
9. **Empty bare repos have an unborn `HEAD`:**
   Before the first push or commit, `HEAD` points to `refs/heads/<default_branch>`, which does not exist in `refs/heads/`. Read handlers (`refs`, `tree`, `commits`) must detect unborn HEAD and return empty arrays (`is_empty: true`) instead of `500`.
10. **Monaco inside Radix `Sheet` breaks floating popups and mobile text selection ([007_responsive_ui_and_vnc.md](file:///home/malay/Code/brevity/design/007_responsive_ui_and_vnc.md)).**
    On `< lg` (`1024px`), `CodePage` renders the repo and file tree in a left `Sheet` drawer. It swaps the main workspace in-flow for Monaco editing and diff views. `MonacoDiffViewer` switches to inline diff when `isDesktop` is `false`.
11. **Pre-existing dirty files in `extension/`:**
    Unrelated local edits exist under `extension/`. Builders must never run `git add -A` or edit `extension/` while executing these phases.

---

## Architecture & Contracts

### 1. Identifiers, Capabilities, and Manifest (`.brevity`)

- **`RepoName` (`crates/brevity-core/src/ids.rs`):**
  - 2 to 32 ASCII bytes, allowed chars `[a-z0-9_-]`, starts with `[a-z]`, ends with `[a-z0-9]`, rejects `--` and `__`.
  - Rejects `.git` suffix in the manifest name (Smart HTTP strips one trailing `.git` before parsing `RepoName`).
- **`Capability` (`crates/brevity-core/src/auth.rs`):**
  - Add `CodeRead` (`"code:read"`) and `CodeWrite` (`"code:write"`).
  - `CodeWrite.implies(CodeRead)` returns `true`.
- **`Manifest` and `ResolvedManifest` (`crates/brevity-core/src/manifest.rs`):**
  - Add `#[serde(default)] pub repos: Vec<RepoSpec>` with `#[serde(deny_unknown_fields)]`:
    ```toml
    [[repos]]
    name = "assistant"
    default_branch = "main"
    ```
  - `RepoSpec.default_branch` defaults to `"main"`.
  - Branch validation (`validate_branch_name`): 1 to 128 bytes, ASCII printable without spaces or control chars, rejects leading `-`, leading or trailing `/`, `//`, `..`, `@{`, `~`, `^`, `:`, `?`, `*`, `[`, `\`, trailing `.`, or trailing `.lock`.
  - Duplicate repo names in one manifest fail validation.
- **Additive `brevity apply` reconciliation (`crates/brevityd/src/apply/mod.rs`):**
  - Upserts each declared repo into `app_repos` (preserving existing `default_branch` if already initialized, or updating metadata only when the repo is still empty).
  - Provisions the bare repository on disk via `ResourceProvisioner::provision_repos`.
  - Repos present in `app_repos` but omitted from `.brevity` stay intact on disk and emit `orphaned_repo: <name>` in `ApplyResponse.warnings`.
  - `ApplyResponse`, `AppDetailView`, and `TenantCatalogApp` each gain a `repos` field.

### 2. Control Plane Schema & Disk Layout

- **Migration `crates/brevityd/migrations/0005_code_repos.sql`:**
  ```sql
  ALTER TABLE audit_log DROP CONSTRAINT audit_log_surface_check;
  ALTER TABLE audit_log ADD CONSTRAINT audit_log_surface_check CHECK (
      surface IN (
          'control', 'db_rest', 'db_sql', 'pg_wire',
          'blob_http', 'blob_s3', 'fs_grpc', 'fs_http', 'pitr',
          'machine_control', 'machine_fs', 'machine_exec',
          'machine_tunnel', 'machine_screen', 'machine_clipboard',
          'git_http', 'code_api'
      )
  );

  CREATE TABLE app_repos (
      id UUID PRIMARY KEY,
      app_id UUID NOT NULL REFERENCES apps(id) ON DELETE CASCADE,
      name TEXT NOT NULL,
      default_branch TEXT NOT NULL DEFAULT 'main',
      created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
      UNIQUE (app_id, name)
  );
  ```
- **Configuration (`crates/brevityd/src/config.rs`):**
  - `BREVITY_GIT_ROOT`: defaults to `./.local/git` (Docker sets `/var/lib/brevity/git`). Created with `0700` permissions in `ensure_local_dirs()`.
  - `BREVITY_GIT_BIN`: defaults to `"git"`.
  - `BREVITY_GIT_MAX_PUSH_BYTES`: defaults to `134_217_728` (128 MiB).
- **Physical repo path:**
  - `<git_root>/<tenant_uid>/<app_slug>/<repo_name>.git` (`0700`).
  - Constructed only from checked `(TenantUid, AppSlug, RepoName)` types, never raw path input.
  - Initialized idempotently with `git init --bare --initial-branch=<default_branch> <path>` when `<path>/HEAD` does not exist.
- **Health check (`GET /healthz`):**
  - `HealthResponse` adds `pub git: String`.
  - Checks that `git_root` is writable (`check_fs_writable`) and `git --version` parses >= `2.38`.

### 3. Git Subprocess Security Invariants (`crates/brevityd/src/code/git.rs`)

Every `git` subprocess spawned by `brevityd` obeys these rules:

- Invoked directly via `tokio::process::Command::new(&config.git_bin)` with `kill_on_drop(true)`. Never invokes a shell.
- Environment stripped or locked with `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, and `GIT_TERMINAL_PROMPT=0`.
- Always passes `-c core.hooksPath=/dev/null` so hooks inside a bare repo can never execute.
- Always places `--` before any file path argument.
- Checks every ref (`validate_ref_name`), branch (`validate_branch_name`), and commit SHA (4 to 40 lowercase hex chars).
- Checks every relative file path (`validate_repo_path`: relative, no leading `/`, no `\`, no `\0`, no `.` or `..`, no `.git` segment, depth <= 32).
- Enforces timeouts: 300 seconds for Smart HTTP pack transfer, 15 seconds for REST plumbing commands.
- Temp `GIT_INDEX_FILE` files created inside `<repo_dir>/brevity-idx-<uuid>` use an RAII drop guard that deletes the temp file on every exit path.

### 4. Git Smart HTTP Protocol (`crates/brevityd/src/code/smart_http.rs`)

Mounted under `/v1/git/{tenant}/{app}/{repo_seg}/...` (where `{repo_seg}` accepts `<repo>` or `<repo>.git` by stripping one trailing `.git`):

| Endpoint | Required Capability | Behavior |
|---|---|---|
| `GET /v1/git/{tenant}/{app}/{repo_seg}/info/refs?service=git-upload-pack` | `code:read` | Runs `git upload-pack --stateless-rpc --advertise-refs <repo>`. Prepends pkt-line `001e# service=git-upload-pack\n0000`. Returns `application/x-git-upload-pack-advertisement`. |
| `GET /v1/git/{tenant}/{app}/{repo_seg}/info/refs?service=git-receive-pack` | `code:write` | Runs `git receive-pack --stateless-rpc --advertise-refs <repo>` (with agent deny flags when `principal.agent_id().is_some()`). Prepends `001f# service=git-receive-pack\n0000`. Returns `application/x-git-receive-pack-advertisement`. |
| `POST /v1/git/{tenant}/{app}/{repo_seg}/git-upload-pack` | `code:read` | Streams request body (decoding gzip if `Content-Encoding: gzip`) into `git upload-pack --stateless-rpc <repo>` stdin and streams stdout with `application/x-git-upload-pack-result`. |
| `POST /v1/git/{tenant}/{app}/{repo_seg}/git-receive-pack` | `code:write` | Streams request body (decoding gzip, capped at `BREVITY_GIT_MAX_PUSH_BYTES`) into `git receive-pack --stateless-rpc <repo>` stdin. When `principal.agent_id().is_some()`, adds `-c receive.denyNonFastForwards=true -c receive.denyDeletes=true`. Returns `application/x-git-receive-pack-result`. |

- **Git Protocol v2:** If request header `Git-Protocol` matches `^[a-zA-Z0-9_=:-]{1,64}$`, pass it as `GIT_PROTOCOL` to the `git` subprocess.
- **Caching:** Every Smart HTTP response sets `Cache-Control: no-cache, max-age=0, must-revalidate`.
- **Auth:** `GitPrincipal` parses HTTP Basic or `Authorization: Bearer`. For HTTP Basic, it uses password as the bearer token (or accepts a `brv_...` username when password is empty). Missing or invalid credentials return `401` with `WWW-Authenticate: Basic realm="Brevity"`.
- **Audit:** Each completed `git-upload-pack` and `git-receive-pack` records an `audit_log` entry (`surface: "git_http"`, `action: "git_fetch"` or `"git_push"`, `resource: "<repo>"`, status, latency, and `meta` with byte count).

### 5. Code REST APIs (`crates/brevityd/src/code/rest.rs`)

All endpoints accept `?tenant=<slug>` (for user JWT and `brv_pat_...`), enforce `app_scopes`, check `code:read` (GET) or `code:write` (POST, PUT), and write `audit_log` entries with `surface: "code_api"` on mutations:

| Method & Path | Cap | Request / Query | Response |
|---|---|---|---|
| `GET /v1/apps/{app}/repos` | `code:read` | `?tenant=` | `[{ name, default_branch, head_sha, is_empty, clone_path, created_at }]` |
| `GET /v1/apps/{app}/repos/{repo}/refs` | `code:read` | `?tenant=` | `{ default_branch, is_empty, branches: [{ name, sha, is_default, subject, committed_at }], tags: [{ name, sha }] }` |
| `GET /v1/apps/{app}/repos/{repo}/tree` | `code:read` | `?ref=&path=` | `{ ref_name, commit_sha, path, is_empty, entries: [{ name, path, kind, mode, sha, size }] }` |
| `GET /v1/apps/{app}/repos/{repo}/blob` | `code:read` | `?ref=&path=` | `{ ref_name, commit_sha, path, sha, size, is_binary, truncated, content }` (text cap 2 MiB) |
| `GET /v1/apps/{app}/repos/{repo}/commits` | `code:read` | `?ref=&limit=&cursor=` | `{ ref_name, commits: [{ sha, short_sha, parents, author_name, author_email, committed_at, subject, body }], next_cursor }` |
| `GET /v1/apps/{app}/repos/{repo}/diff` | `code:read` | `?commit=` or `?base=&head=` | `{ base, head, files: [{ path, status, additions, deletions }], patch, truncated }` (patch cap 1 MiB) |
| `POST /v1/apps/{app}/repos/{repo}/branches` | `code:write` | `{ name, from_ref }` | `201 { name, sha }` (`409` if branch exists, `404` if `from_ref` missing) |
| `PUT /v1/apps/{app}/repos/{repo}/file` | `code:write` | `{ branch, path, content, message, expected_head_sha }` | `200 { branch, commit_sha, blob_sha, path }` (`409` on stale HEAD, `413` above 2 MiB, `422` on empty message) |
| `POST /v1/apps/{app}/repos/{repo}/merge` | `code:write` | `{ source_branch, target_branch, message?, expected_target_sha?, delete_source? }` | `200 { target_branch, commit_sha, fast_forward, deleted_source }` (`409 { code: "merge_conflict", message, conflicts: [...] }` on conflict, `403` if agent sets `delete_source: true`) |

**Atomic single-file commit flow (`PUT /file`):**
1. Check `branch`, `path`, non-empty `message`, and `content.len() <= 2 MiB`.
2. Resolve `refs/heads/<branch>` (`Option<String>`). Compare with `expected_head_sha`. Return `409 Conflict` if they differ.
3. Write blob via `git hash-object -w --stdin`.
4. Create temp index `GIT_INDEX_FILE=<repo>/brevity-idx-<uuid>` (with drop guard). If parent commit exists, run `git read-tree <parent_sha>`. Run `git update-index --add --cacheinfo 100644,<blob_sha>,<path>`.
5. Run `git write-tree` to get `<tree_sha>`.
6. Run `git commit-tree <tree_sha>` (adding `-p <parent_sha>` when parent exists) with `GIT_AUTHOR_NAME`, `GIT_AUTHOR_EMAIL`, `GIT_COMMITTER_NAME`, `GIT_COMMITTER_EMAIL` resolved from the caller.
7. Run atomic CAS `git update-ref refs/heads/<branch> <new_sha> <expected_old_or_zero_oid>`. Return `409 Conflict` if `update-ref` fails due to a concurrent push.

**Atomic branch merge flow (`POST /merge`):**
1. Check `source_branch` and `target_branch` (reject if identical). If `delete_source` is `true` and `principal.agent_id().is_some()`, return `403 Forbidden`.
2. Resolve `source_sha` and `target_sha` from `refs/heads/*`. If the caller supplies `expected_target_sha` and it differs from `target_sha`, return `409 Conflict`.
3. Check ancestry with `git merge-base --is-ancestor <target_sha> <source_sha>`:
   - If exit `0` (fast-forward possible), update `refs/heads/<target_branch>` atomically to `<source_sha>` with old OID `<target_sha>`.
   - Otherwise run `git merge-tree --write-tree --name-only --no-messages -z <target_sha> <source_sha>`.
   - If exit `1`, parse NUL-separated conflict paths after the first token and return `409` with `{ code: "merge_conflict", message, conflicts }`.
   - If exit `0`, extract `<tree_sha>`, create a 2-parent merge commit with `git commit-tree <tree_sha> -p <target_sha> -p <source_sha>`, and atomically run `git update-ref refs/heads/<target_branch> <merge_sha> <target_sha>`.
4. If `delete_source` is `true` (user token only) and `source_branch != repo.default_branch`, run `git update-ref -d refs/heads/<source_branch> <source_sha>`.

### 6. CLI (`brevity repo`, `crates/brevity-cli/src/repo.rs`)

- `brevity repo ls [app] [--tenant T]` — queries `GET /v1/apps/{app}/repos` (or `GET /v1/tenants/{tenant}/catalog` when the caller omits `app`) and prints a table of app, repo, default branch, HEAD short SHA, and clone URL.
- `brevity repo url <app> <repo> [--tenant T]` — prints `<api_url>/v1/git/<tenant>/<app>/<repo>.git`.
- `brevity repo clone <app> <repo> [dest] [--tenant T] [--branch B]` — resolves active tenant and token, runs `git -c credential.helper=!brevity repo credential-helper clone <url> [dest]` (passing `-b <B>` when specified), then writes `credential.helper = !brevity repo credential-helper` into `<dest>/.git/config` so future `git pull` and `git push` authenticate without storing secrets in `.git/config`.
- `brevity repo credential-helper [action]` — implements Git's `credential` stdin/stdout protocol. On `get`, it reads `protocol=`, `host=`, and `path=` from stdin, checks that the host matches `BREVITY_URL` (or saved config) and `path` starts with `v1/git/`, then prints credentials. On `store` and `erase`, it exits `0`.
- `brevity repo auth-setup` — runs `git config --global credential.<api_origin>.helper "!brevity repo credential-helper"` so plain `git clone <url>` authenticates automatically.

### 7. Web UI (`Code` Surface, `web/src/features/code/`)

- **Routes (`web/src/App.tsx`):**
  - `/:tenant/code`
  - `/:tenant/code/:app/:repo`
  - `/:tenant/code/:app/:repo/*`
- **Navigation (`web/src/components/AppShell.tsx` & `OverviewPage.tsx`):**
  - Add `Code` item (`GitBranch` icon) in `AppShell` sidebar and mobile `Sheet` between `Blobs` and `Database`.
  - Add `Code` summary card and repo count badge in `OverviewPage.tsx` using `catalog.apps[].repos`.
- **Responsive layout (`web/src/features/code/CodePage.tsx`, matching `007_responsive_ui_and_vnc.md`):**
  - Desktop (`>= 1024px`): `240px` left rail (repos grouped by app + branch selector + directory tree) and full-height main pane.
  - Mobile and tablet (`< 1024px`): Left rail moves into a `Sheet` drawer opened by a `Repos & Files` button. Selecting a file renders the preview or Monaco editor full height in-flow with a Back button.
- **Workspace tabs inside a selected repo:**
  - **Files:** Breadcrumb bar, `Clone` copy popover (`brevity repo clone <app> <repo>` and HTTPS URL), `New file` button, and Monaco viewer. `Edit` mode adds a commit message input and `Commit` button (with a reload banner on `409 Conflict`). Empty repos show quickstart Git commands and a `Create first file` button.
  - **Commits:** Commit list with author, relative time, short SHA, and subject. Clicking a commit opens its changed-file summary and unified diff viewer (`CodeDiffView.tsx`).
  - **Compare & Merge:** Pick `source_branch` and `target_branch`, load `GET /diff?base=&head=`, show changed files and unified diff, and provide a `Merge` button (with optional commit message and `Delete source branch` checkbox). Shows exact conflicting file paths on `409 merge_conflict`.

---

## Implementation Phases

### Phase 1 — Core Types, Manifest, Migration, and Bare Repo Provisioning · deps: none · ✅ DONE

**Deliverables:**
- Add `RepoName` and branch/path/ref validators in [ids.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/ids.rs) and [manifest.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/manifest.rs).
- Add `Capability::CodeRead` (`code:read`) and `Capability::CodeWrite` (`code:write`, implies `CodeRead`) in [auth.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/auth.rs).
- Add `BrevityError::PayloadTooLarge` (`413`) in [error.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/error.rs).
- Add `RepoSpec` and `repos` to `Manifest` and `ResolvedManifest` in [manifest.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/manifest.rs), plus `provision_repos` to [provisioner.rs](file:///home/malay/Code/brevity/crates/brevity-core/src/provisioner.rs).
- Add migration `crates/brevityd/migrations/0005_code_repos.sql` (`app_repos` table and `audit_log_surface_check` update).
- Add `git_root`, `git_bin`, and `git_max_push_bytes` to [config.rs](file:///home/malay/Code/brevity/crates/brevityd/src/config.rs), and create `crates/brevityd/src/code/git.rs` (bare repo init, version check, safe command builder).
- Wire `BackingResourceProvisioner::provision_repos`, reconcile `app_repos` and `orphaned_repo` warnings in [apply/mod.rs](file:///home/malay/Code/brevity/crates/brevityd/src/apply/mod.rs), expose `repos` in `ApplyResponse`, `AppDetailView`, and `TenantCatalogApp` ([ui/mod.rs](file:///home/malay/Code/brevity/crates/brevityd/src/ui/mod.rs)), and add `"git": "ok"` to `/healthz` in [control/mod.rs](file:///home/malay/Code/brevity/crates/brevityd/src/control/mod.rs).

**Verification:**
- `cargo test -p brevity-core` passes new tests for `RepoName`, `Capability::CodeWrite.implies(CodeRead)`, `[[repos]]` manifest parsing, duplicate repo rejection, and invalid branch name rejection.
- `cargo test -p brevityd --test p1_apply_migrations` proves `brevity apply` creates bare repos at `<git_root>/<tid>/<app>/<repo>.git` and records `app_repos` rows. It also proves omitting a repo from `.brevity` emits `orphaned_repo: <name>` without deleting disk files, and `/healthz` returns `"git": "ok"`.

**Checklist:**
- [x] `RepoName`, `Capability::CodeRead`/`CodeWrite`, `PayloadTooLarge`, and `RepoSpec` added in `brevity-core`
- [x] `0005_code_repos.sql` migration added and applied cleanly on fresh and existing DBs
- [x] `Config` git settings and `crates/brevityd/src/code/git.rs` safe command runner added
- [x] `brevity apply`, `GET /v1/apps/{app}`, `GET /v1/tenants/{tenant}/catalog`, and `/healthz` updated
- [x] Unit and integration tests pass

---

### Phase 2 — Git Smart HTTP Server and `brevity repo` CLI · deps: P1 · ✅ DONE

**Deliverables:**
- Implement `crates/brevityd/src/code/smart_http.rs`: `GitPrincipal` (Basic + Bearer auth with `WWW-Authenticate` on `401`), `/v1/git/{tenant}/{app}/{repo_seg}/info/refs`, `/git-upload-pack`, `/git-receive-pack`, `Git-Protocol` forwarding, and streaming gzip decode with `BREVITY_GIT_MAX_PUSH_BYTES` cap.
- Add per-request `-c receive.denyNonFastForwards=true -c receive.denyDeletes=true` when `principal.agent_id().is_some()`, and write `audit_log` rows (`surface: "git_http"`).
- Mount Smart HTTP routes in [control/mod.rs](file:///home/malay/Code/brevity/crates/brevityd/src/control/mod.rs) with `DefaultBodyLimit::disable()` on the Smart HTTP subrouter.
- Implement `GET /v1/apps/{app}/repos` in `crates/brevityd/src/code/rest.rs` (repo list with `head_sha`, `is_empty`, and `clone_path`) so `brevity repo ls` works independently of Phase 3.
- Implement `crates/brevity-cli/src/repo.rs` and wire `Command::Repo` (`ls`, `url`, `clone`, `credential-helper`, `auth-setup`) in [brevity-cli/src/main.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/main.rs).
- Add integration test suite `crates/brevityd/tests/p_code_git_http.rs`.

**Verification:**
- `cargo test -p brevityd --test p_code_git_http` proves with real `git` commands against a live `brevityd` listener:
  1. Empty repo clone, commit, and push over Smart HTTP with a user token (`brv_pat_...`) and with an agent token (`brv_...`).
  2. Tenant mismatch (`403`), missing `code:write` (`403`), and missing auth (`401` + `WWW-Authenticate: Basic`).
  3. Concurrent push conflict: Agent B non-fast-forward push fails, then succeeds after `git pull --rebase`.
  4. `receive-pack` rejects agent token `git push --force` and `git push origin :branch`, while user tokens succeed.
  5. Gzipped push body (>10 KB compressible file) succeeds, and push exceeding max push bytes returns `413`.
  6. `audit_log` records `git_fetch` and `git_push` rows with `agent_id`.
- `cargo test -p brevity-cli` proves `brevity repo credential-helper` matches only the configured Brevity host and `/v1/git/` path and outputs valid Git credential lines.

**Checklist:**
- [x] `GitPrincipal` Basic + Bearer extractor implemented
- [x] Smart HTTP `info/refs`, `git-upload-pack`, and `git-receive-pack` streaming handlers implemented
- [x] Agent force-push and branch-delete rejection checked
- [x] `brevity repo` CLI subcommands (`ls`, `url`, `clone`, `credential-helper`, `auth-setup`) implemented
- [x] Integration tests in `p_code_git_http.rs` and CLI tests pass

---

### Phase 3 — Code REST APIs (Browse, Diffs, Atomic File Commit, and Merge) · deps: P1, P2 · ✅ DONE

**Deliverables:**
- Extend `crates/brevityd/src/code/rest.rs` and wire the remaining 8 routes in [control/mod.rs](file:///home/malay/Code/brevity/crates/brevityd/src/control/mod.rs):
  - `GET /v1/apps/{app}/repos/{repo}/refs`
  - `GET /v1/apps/{app}/repos/{repo}/tree`
  - `GET /v1/apps/{app}/repos/{repo}/blob`
  - `GET /v1/apps/{app}/repos/{repo}/commits`
  - `GET /v1/apps/{app}/repos/{repo}/diff`
  - `POST /v1/apps/{app}/repos/{repo}/branches`
  - `PUT /v1/apps/{app}/repos/{repo}/file` (atomic plumbing commit with RAII temp index cleanup and CAS `update-ref`)
  - `POST /v1/apps/{app}/repos/{repo}/merge` (fast-forward or `git merge-tree --write-tree` 3-way merge with `409 merge_conflict` path list)
- Resolve author email cleanly for `Principal::User`, `Principal::RootAdmin` (DB lookup on `users.email`), and `Principal::Token` (`<agent_id>@brevity.local`).
- Add integration test suite `crates/brevityd/tests/p_code_rest.rs`.

**Verification:**
- `cargo test -p brevityd --test p_code_rest` proves:
  1. Empty repo returns `is_empty: true` and empty lists on `refs`, `tree`, and `commits` (no `500`).
  2. First commit on an empty repo via `PUT /file` with `expected_head_sha: null` initializes `main` and is immediately clonable via Smart HTTP.
  3. Editing an existing file via `PUT /file` succeeds on matching `expected_head_sha` and returns `409 Conflict` when `expected_head_sha` is stale.
  4. `POST /branches`, `GET /tree`, `GET /blob`, `GET /commits`, and `GET /diff` return accurate data and reject `-` prefixed refs or `..` path traversal (`400` or `422`).
  5. `POST /merge` completes both fast-forward and 3-way merges cleanly, returns `409` with exact `conflicts` paths on overlapping edits, and returns `403` when an agent token passes `delete_source: true`.

**Checklist:**
- [x] All 9 Code REST endpoints implemented and routed
- [x] Author resolution works for `User`, `RootAdmin`, and `Token`
- [x] Atomic `PUT /file` and `POST /merge` implemented with temp-index drop guard
- [x] Integration tests in `p_code_rest.rs` pass

---

### Phase 4 — Web UI `Code` Surface, Docker, Template, and Docs · deps: P3 · ✅ DONE

**Deliverables:**
- Add TypeScript API clients and types in `web/src/features/code/api.ts` and extend `TenantCatalogApp` in [web/src/lib/api.ts](file:///home/malay/Code/brevity/web/src/lib/api.ts).
- Build `web/src/features/code/CodePage.tsx` and `web/src/features/code/CodeDiffView.tsx`. Include desktop rail and `< 1024px` `Sheet` drawer, `Files` tab with Monaco viewer/editor and commit dialog, `Commits` tab with diff inspection, `Compare & Merge` tab with conflict reporting, `Clone` copy popover, and empty-repo onboarding.
- Wire `/:tenant/code` routes in [web/src/App.tsx](file:///home/malay/Code/brevity/web/src/App.tsx), `Code` nav item in [AppShell.tsx](file:///home/malay/Code/brevity/web/src/components/AppShell.tsx), and repo counts on [OverviewPage.tsx](file:///home/malay/Code/brevity/web/src/pages/OverviewPage.tsx).
- Update [deploy/brevityd/Dockerfile](file:///home/malay/Code/brevity/deploy/brevityd/Dockerfile) (install `git`, create `/var/lib/brevity/git`, set `BREVITY_GIT_ROOT`) and [docker-compose.yml](file:///home/malay/Code/brevity/docker-compose.yml) (add `brevity_git` volume).
- Add starter template `example/agents.brevity` and update [manifest.md](file:///home/malay/Code/brevity/docs/manifest.md), [auth-and-tenancy.md](file:///home/malay/Code/brevity/docs/auth-and-tenancy.md), [api-reference.md](file:///home/malay/Code/brevity/docs/api-reference.md), [cli-and-mount.md](file:///home/malay/Code/brevity/docs/cli-and-mount.md), and [how-to.md](file:///home/malay/Code/brevity/docs/how-to.md).

**Verification:**
- `npm run build` and `npm run typecheck` (or `tsc --noEmit`) pass in `web/` with zero errors.
- Live browser verification at `1440x900` and `390x844` against running local `brevityd` + `web` proves:
  1. Empty repo shows quickstart clone command and `Create first file` creates commit 1 via Monaco.
  2. Branch creation, Monaco file edits, commit diff inspection, and branch merge (clean and `409` conflict alert) work without layout overflow on desktop and mobile.
  3. Local `brevity repo clone`, local file edit, and `git push` appear immediately in the Web UI `Commits` and `Files` tabs.
- `python3 /home/malay/.agents/skills/asd-ste100/scripts/ste-lint.py` reports 0 hard violations on updated docs.

**Checklist:**
- [x] `web/src/features/code/` implemented and wired into `App.tsx`, `AppShell.tsx`, and `OverviewPage.tsx`
- [x] `web/` typecheck and production build pass
- [x] `deploy/brevityd/Dockerfile`, `docker-compose.yml`, and `example/agents.brevity` updated
- [x] `docs/` updated and STE-linted
- [x] Desktop and mobile live browser E2E verification completed

---

### Conventions (all phases)
- Write zero code comments in all Rust, SQL, TypeScript, CSS, shell, and TOML files (shebang `#!` on line 1 is the only exception).
- Apply Ponytail at full intensity: prefer standard library, native `git` flags, and existing UI components over new dependencies or speculative abstractions.
- Run `cargo test` (affected crates) and `npm run build` (for UI phases) before marking any phase done.
- Stage only files changed by the phase. Do not touch pre-existing edits under `extension/`.
- **Contract freeze:** `RepoName` rules, `Capability::CodeRead`/`CodeWrite`, `[[repos]]` schema, `app_repos` table, and `/v1/git/{tenant}/{app}/{repo}.git` URL shape freeze at Phase 1 and Phase 2. Changing them requires updating this spec first.

### Keeping this spec current
- Update the status marker on the phase heading and tick the checklist as you go.
- Update the plan to current truth. Add one brief deviation note only when behavior, scope, contracts, or phase boundaries materially change.
- After a phase lands, add only detail that would surprise the next reader. Skip anything the code already says plainly.
- Put unresolved problems in Open Decisions or a Follow-up note with enough detail to act later. Do not fix them outside the requested phase.

---

## Open Decisions

- **Server-side external mirror push (deferred):** Not built in v1. If automated GitHub backup becomes necessary later, add optional remote URL and encrypted credential storage per `app_repos` row in a separate spec.
- **`brevity-git` self-evolution skill (follow-up):** Add a shared skill in `/home/malay/Code/assistant` after Phase 4 releases, documenting per-agent worktrees and `git pull --rebase && git push`.

---

## Risks

- **Large push memory or CPU exhaustion:** Mitigated by streaming `axum::body::Body` directly into `git receive-pack` stdin, enforcing `BREVITY_GIT_MAX_PUSH_BYTES` (128 MiB) on decompressed bytes, and applying a 300-second subprocess timeout with `kill_on_drop(true)`.
- **Git command or argument injection:** Invoke `git` without a shell, strip system and global Git config, and set `core.hooksPath=/dev/null`. Reject leading `-` and `..` in refs and paths, and place `--` before every path argument.
- **Permission overlap in Option A (`code:write` across multiple apps in one token):** Mitigated by blocking agent force-push and branch delete so history stays non-destructive and auditable. If strict per-app write isolation becomes necessary later, mint separate tokens or extend token grants to per-app capabilities.
- **Concurrent web commits vs Git pushes:** Mitigated by requiring `expected_head_sha` on `PUT /file` and running atomic CAS `git update-ref`, returning `409 Conflict` instead of overwriting newer commits.
- **Unbacked bare repo storage in self-hosting:** `BREVITY_GIT_ROOT` sits outside Postgres and S3. Document backup inclusion alongside `BREVITY_FS_ROOT` and remind operators to add a `brevity_git` volume in self-hosted Compose files during rollout.
