# Quickstart Guide

This guide starts a local Brevity server with Docker Compose, builds the CLI, applies the CRM example app, and connects an agent container.

## Prerequisites

- Docker and Docker Compose v2
- Optional for local CLI usage: Rust toolchain (`cargo`)
- Optional for Linux FUSE mounts: `/dev/fuse` and `fusermount3`

## 1. Start the Brevity server stack

Copy the example environment file and start all services:

```bash
cp .env.example .env
docker compose up -d --build
```

Verify that Postgres, MinIO, local filesystem storage, and Git storage are ready:

```bash
curl -sf http://127.0.0.1:8080/healthz
```

The server returns:

```json
{"db":"ok","s3":"ok","fs":"ok","git":"ok"}
```

## 2. Run the containerized agent demo

The repository includes an example CRM system in `example/`. Run the demo container:

```bash
docker compose --profile demo run --rm agent
```

The container runs `example/agent/run_demo.sh` against the live `brevityd` service and verifies:

1. Tenant creation and capability token minting
2. Applying `example/crm.brevity`
3. Auto-CRUD REST, parameterized SQL, and direct TLS `psql` on port `5433`
4. Streaming HTTP Blob upload, presigned download, and `boto3` S3 access on port `9001`
5. HTTP FS fallback and Linux FUSE `brevity mount` on port `50051` (including `git init` and `git commit`)
6. App-scoped Point-in-Time Recovery (delete, restore, promote, verify)
7. Control-plane audit log inspection

## 3. Use the CLI from your host

Build or install the `brevity` CLI:

```bash
cargo install --path crates/brevity-cli
```

Authenticate with the bootstrap root key from `.env`:

```bash
brevity login --url http://127.0.0.1:8080 --root-key dev-root-key-change-me
```

Create a tenant and mint a scoped capability token:

```bash
brevity tenant create acme
brevity token create \
  --tenant acme \
  --agent crm-bot \
  --apps crm \
  --caps db:migrate,db:write,direct:pg,blob:read,blob:write,direct:s3,fs:read,fs:write,code:read,code:write
```

Save the returned `token`, `s3_access_key`, and `s3_secret_key`. Brevity displays raw token secrets once.

Apply the example CRM manifest:

```bash
export BREVITY_URL="http://127.0.0.1:8080"
export BREVITY_TOKEN="brv_..."
brevity apply example/crm.brevity
brevity status crm
```

## 4. Access the app from an agent or script

Query the database through CLI, HTTP, or `psql`:

```bash
brevity db schema crm
brevity db query crm "SELECT count(*) FROM contacts"
psql "$(brevity db url --app crm)" -c "SELECT now()"
```

Upload and list blobs:

```bash
echo "hello" > sample.txt
brevity blob put crm attachments docs/sample.txt sample.txt --content-type text/plain
brevity blob ls crm attachments
brevity blob env --app crm
```

Mount the app filesystem on Linux:

```bash
mkdir -p /tmp/mnt-crm
brevity mount /tmp/mnt-crm --app crm --grpc-url http://127.0.0.1:50051
```

Without FUSE, use the HTTP FS CLI:

```bash
brevity fs ls crm
brevity fs put crm imports/sample.txt sample.txt
brevity fs cat crm imports/sample.txt
```

Clone and push an app Git repository (declared with `[[repos]]`, for example in `example/agents.brevity`):

```bash
brevity apply example/agents.brevity
brevity repo ls agents
brevity repo clone agents assistant /tmp/assistant
```

## 5. Open the Tenant Web UI (port `6623`)

`docker compose up -d --build` also starts the `ui` container on `http://127.0.0.1:6623` (served by Node without Nginx; `brevityd` allows cross-origin requests via `BREVITY_CORS_ORIGINS`).

Create a tenant user and sign in at `http://127.0.0.1:6623`:

```bash
curl -sf -X POST http://127.0.0.1:8080/v1/tenants/acme/users \
  -H "Authorization: Bearer dev-root-key-change-me" \
  -H "Content-Type: application/json" \
  -d '{"email":"priya@acme.dev","password":"password123","role":"owner"}'
```

The responsive Tenant Web UI works on desktop and mobile. Browse and edit app files in Monaco and inspect read-only blobs with presigned links. Manage database tables in Grid, List, Kanban, Gallery, Calendar, Form, SQL Console, and Schema ERD views. Use `Code` to browse and merge app Git repos, and use `Machines` for PTY shells, remote files, fullscreen VNC, and leases.

## Local Rust development mode

To run `brevityd` directly with `cargo run` instead of inside Docker, start only Postgres and MinIO:

```bash
docker compose -f deploy/docker-compose.yml up -d
cargo run -p brevityd
```
