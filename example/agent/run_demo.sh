#!/usr/bin/env bash
set -euo pipefail

BREVITY_URL="${BREVITY_URL:-http://brevityd:8080}"
BREVITY_UI_URL="${BREVITY_UI_URL:-http://ui:6623}"
BREVITY_GRPC_URL="${BREVITY_GRPC_URL:-http://brevityd:50051}"
BREVITY_S3_URL="${BREVITY_S3_URL:-http://brevityd:9001}"
BREVITY_PG_HOST="${BREVITY_PG_HOST:-brevityd}"
BREVITY_PG_PORT="${BREVITY_PG_PORT:-5433}"
BREVITY_ROOT_KEY="${BREVITY_ROOT_KEY:-dev-root-key-change-me}"
DEMO_USER_EMAIL="${DEMO_USER_EMAIL:-demo@acme.dev}"
DEMO_USER_PASSWORD="${DEMO_USER_PASSWORD:-demo12345}"
DEMO_JOIN_TOKEN_FILE="${DEMO_JOIN_TOKEN_FILE:-/demo-shared/join.token}"
CFG_FILE="$(mktemp)"
MOUNT_PID=""
TUNNEL_PID=""

cleanup() {
  if [ -n "$TUNNEL_PID" ]; then
    kill "$TUNNEL_PID" 2>/dev/null || true
    wait "$TUNNEL_PID" 2>/dev/null || true
  fi
  if [ -n "$MOUNT_PID" ]; then
    kill "$MOUNT_PID" 2>/dev/null || true
    wait "$MOUNT_PID" 2>/dev/null || true
  fi
  rm -f "$CFG_FILE"
}
trap cleanup EXIT

echo "[1/10] Checking brevityd and UI health"
for _ in $(seq 1 60); do
  if curl -sf "${BREVITY_URL}/healthz" | jq -e '.db=="ok" and .s3=="ok" and .fs=="ok"' >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
curl -sf "${BREVITY_URL}/healthz" | jq .
curl -sf "${BREVITY_UI_URL}/healthz" | jq .

echo "[2/10] Creating tenant, demo UI user, and capability token"
brevity --config "$CFG_FILE" login --url "$BREVITY_URL" --root-key "$BREVITY_ROOT_KEY" >/dev/null
TENANT_SLUG="demo-$(date +%s)"
brevity --config "$CFG_FILE" tenant create "$TENANT_SLUG" | jq '{slug, uid, pg_db_name}'

curl -sf -X POST "${BREVITY_URL}/v1/tenants/${TENANT_SLUG}/users" \
  -H "Authorization: Bearer ${BREVITY_ROOT_KEY}" \
  -H "Content-Type: application/json" \
  -d "{\"email\":\"${DEMO_USER_EMAIL}\",\"password\":\"${DEMO_USER_PASSWORD}\",\"role\":\"owner\"}" \
  | jq '{email, role}'

USER_JWT="$(curl -sf -X POST "${BREVITY_URL}/v1/auth/login" \
  -H "Content-Type: application/json" \
  -d "{\"email\":\"${DEMO_USER_EMAIL}\",\"password\":\"${DEMO_USER_PASSWORD}\"}" \
  | jq -r '.token')"

TOKEN_JSON="$(brevity --config "$CFG_FILE" token create \
  --tenant "$TENANT_SLUG" \
  --agent demo-agent \
  --apps '*' \
  --machines '*' \
  --caps db:migrate,db:write,direct:pg,blob:read,blob:write,direct:s3,fs:read,fs:write,machine:read,machine:exec,machine:fs:read,machine:fs:write,machine:tunnel,machine:lease)"

AGENT_TOKEN="$(echo "$TOKEN_JSON" | jq -r '.token')"
S3_AK="$(echo "$TOKEN_JSON" | jq -r '.s3_access_key')"
S3_SK="$(echo "$TOKEN_JSON" | jq -r '.s3_secret_key')"
export BREVITY_URL
export BREVITY_TOKEN="$AGENT_TOKEN"

echo "[3/10] Applying /example/crm.brevity"
brevity apply /example/crm.brevity | jq '{app, schema_version, applied_migrations, buckets, dirs}'
brevity status crm | jq '{app: .app.slug, schema_version: .app.schema_version, migrations: (.migrations | length)}'

echo "[4/10] Testing DB via Auto-CRUD REST, raw SQL, and TLS PG wire proxy"
CONTACT_JSON="$(curl -sf -X POST "${BREVITY_URL}/v1/apps/crm/db/tables/contacts" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" \
  -H "Content-Type: application/json" \
  -d '{"email":"alice@example.com","full_name":"Alice Example","notes":"VIP customer"}')"
CONTACT_ID="$(echo "$CONTACT_JSON" | jq -r '.[0].id')"
echo "Inserted contact id=$CONTACT_ID"

curl -sf "${BREVITY_URL}/v1/apps/crm/db/tables/contacts?email=eq.alice@example.com" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" | jq -e 'length == 1' >/dev/null

brevity db query crm "INSERT INTO deals (contact_id, title, amount_usd) VALUES (\$1::uuid, \$2, \$3) RETURNING title" \
  --params "[\"${CONTACT_ID}\", \"Enterprise Plan\", 12000]" | jq .

PG_URL="postgresql://brevity:${AGENT_TOKEN}@${BREVITY_PG_HOST}:${BREVITY_PG_PORT}/crm?sslmode=require"
PG_COUNT="$(psql "$PG_URL" -Atc "SELECT COUNT(*) FROM contacts;")"
test "$PG_COUNT" = "1"
echo "TLS PG wire proxy query verified (contacts=$PG_COUNT)"

echo "[5/10] Testing Blob storage via HTTP API, presign, and S3 SigV4 gateway"
TMP_BLOB="$(mktemp)"
echo "hello from agent container" > "$TMP_BLOB"
brevity blob put crm attachments notes/welcome.txt "$TMP_BLOB" --content-type text/plain | jq .
PRESIGN_PATH="$(brevity blob presign crm attachments notes/welcome.txt --ttl-secs 120 | jq -r '.path')"
test "$(curl -sf "${BREVITY_URL}${PRESIGN_PATH}")" = "hello from agent container"
rm -f "$TMP_BLOB"

AWS_ACCESS_KEY_ID="$S3_AK" \
AWS_SECRET_ACCESS_KEY="$S3_SK" \
AWS_DEFAULT_REGION="us-east-1" \
S3_URL="$BREVITY_S3_URL" \
python3 - <<'PY'
import os, boto3
from botocore.config import Config

s3 = boto3.client(
    "s3",
    endpoint_url=os.environ["S3_URL"],
    config=Config(s3={"addressing_style": "path"}),
)
buckets = [b["Name"] for b in s3.list_buckets()["Buckets"]]
assert "crm--attachments" in buckets, f"missing bucket: {buckets}"
s3.put_object(Bucket="crm--attachments", Key="sdk/hello.txt", Body=b"boto3-ok")
body = s3.get_object(Bucket="crm--attachments", Key="sdk/hello.txt")["Body"].read()
assert body == b"boto3-ok", f"unexpected body: {body}"
print("boto3 S3 SigV4 verified:", buckets)
PY

echo "[6/10] Testing Filesystem via HTTP fallback and FUSE mount"
TMP_FS="$(mktemp)"
echo "via-http-fs" > "$TMP_FS"
brevity fs mkdir crm imports/batch1 >/dev/null
brevity fs put crm imports/batch1/item.txt "$TMP_FS" >/dev/null
test "$(brevity fs cat crm imports/batch1/item.txt)" = "via-http-fs"
rm -f "$TMP_FS"

if [ -e /dev/fuse ]; then
  MNT_DIR="/tmp/mnt_crm"
  mkdir -p "$MNT_DIR"
  brevity mount "$MNT_DIR" --app crm --grpc-url "$BREVITY_GRPC_URL" &
  MOUNT_PID=$!
  for _ in $(seq 1 30); do
    if [ -d "${MNT_DIR}/imports" ]; then
      break
    fi
    sleep 0.2
  done
  test "$(cat "${MNT_DIR}/imports/batch1/item.txt")" = "via-http-fs"
  echo "from-fuse" > "${MNT_DIR}/imports/batch1/fuse.txt"
  test "$(brevity fs cat crm imports/batch1/fuse.txt)" = "from-fuse"
  mkdir -p "${MNT_DIR}/repo"
  git -C "${MNT_DIR}/repo" init -q
  git -C "${MNT_DIR}/repo" config user.email "agent@brevity.local"
  git -C "${MNT_DIR}/repo" config user.name "Brevity Agent"
  echo "tracked" > "${MNT_DIR}/repo/README.md"
  git -C "${MNT_DIR}/repo" add README.md
  git -C "${MNT_DIR}/repo" commit -q -m "init"
  kill "$MOUNT_PID"
  wait "$MOUNT_PID" || true
  MOUNT_PID=""
  echo "FUSE mount POSIX + git commit verified"
else
  echo "/dev/fuse unavailable; verified HTTP FS fallback"
fi

echo "[7/10] Testing Point-in-Time Recovery (PITR)"
sleep 2
PITR_TARGET="$(psql "$PG_URL" -Atc "SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"');")"
sleep 2
curl -sf -X DELETE "${BREVITY_URL}/v1/apps/crm/db/tables/contacts?email=eq.alice@example.com" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" >/dev/null
AFTER_DEL="$(curl -sf "${BREVITY_URL}/v1/apps/crm/db/tables/contacts" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" | jq 'length')"
test "$AFTER_DEL" = "0"

JOB_ID="$(env -u BREVITY_TOKEN brevity --config "$CFG_FILE" recovery start \
  --tenant "$TENANT_SLUG" \
  --app crm \
  --target "$PITR_TARGET" | jq -r '.id')"

PITR_STATUS=""
for _ in $(seq 1 90); do
  JOB_JSON="$(env -u BREVITY_TOKEN brevity --config "$CFG_FILE" recovery status \
    --tenant "$TENANT_SLUG" "$JOB_ID")"
  PITR_STATUS="$(echo "$JOB_JSON" | jq -r '.status')"
  if [ "$PITR_STATUS" = "ready" ]; then
    break
  fi
  if [ "$PITR_STATUS" = "failed" ]; then
    echo "$JOB_JSON"
    exit 1
  fi
  sleep 1
done
test "$PITR_STATUS" = "ready"

env -u BREVITY_TOKEN brevity --config "$CFG_FILE" recovery promote \
  --tenant "$TENANT_SLUG" "$JOB_ID" | jq '{id, status, staging_name}'

AFTER_PITR="$(curl -sf "${BREVITY_URL}/v1/apps/crm/db/tables/contacts" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" | jq 'length')"
test "$AFTER_PITR" = "1"
echo "PITR restore + promote verified (contacts=$AFTER_PITR)"

echo "[8/10] Seeding rich UI workspace (deals, files, blobs, Kanban view, saved SQL query)"
BOB_ID="$(curl -sf -X POST "${BREVITY_URL}/v1/apps/crm/db/tables/contacts" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" \
  -H "Content-Type: application/json" \
  -d '{"email":"bob@helios.io","full_name":"Bob Helios","notes":"Interested in FUSE mounts"}' | jq -r '.[0].id')"
CAROL_ID="$(curl -sf -X POST "${BREVITY_URL}/v1/apps/crm/db/tables/contacts" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" \
  -H "Content-Type: application/json" \
  -d '{"email":"carol@orbit.co","full_name":"Carol Orbit","notes":"Security review in progress"}' | jq -r '.[0].id')"

curl -sf -X POST "${BREVITY_URL}/v1/apps/crm/db/tables/deals" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" \
  -H "Content-Type: application/json" \
  -d "[
    {\"contact_id\":\"${BOB_ID}\",\"title\":\"Helios Fleet Rollout\",\"amount_usd\":85000,\"stage\":\"proposal\",\"close_date\":\"2026-12-22\",\"proposal_doc\":\"fs://reports/monthly/pipeline.md\",\"meta\":{\"seats\":25,\"priority\":\"high\"}},
    {\"contact_id\":\"${CAROL_ID}\",\"title\":\"Orbit Enterprise Core\",\"amount_usd\":110000,\"stage\":\"negotiation\",\"close_date\":\"2026-12-18\",\"proposal_doc\":\"fs://reports/monthly/pipeline.md\",\"meta\":{\"seats\":40,\"priority\":\"high\"}},
    {\"contact_id\":\"${BOB_ID}\",\"title\":\"Helios Field Pilot\",\"amount_usd\":24000,\"stage\":\"qualified\",\"close_date\":\"2026-12-15\",\"proposal_doc\":\"fs://reports/monthly/pipeline.md\",\"meta\":{\"seats\":6}},
    {\"contact_id\":\"${CAROL_ID}\",\"title\":\"Orbit Starter Expansion\",\"amount_usd\":42000,\"stage\":\"won\",\"close_date\":\"2026-12-08\",\"proposal_doc\":\"fs://reports/monthly/pipeline.md\",\"meta\":{\"renewal\":true}}
  ]" >/dev/null

curl -sf -X PUT "${BREVITY_URL}/v1/apps/crm/fs/file/reports/monthly/pipeline.md" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" \
  -H "Content-Type: text/markdown" \
  --data-binary $'# Monthly CRM Pipeline\n\nGenerated by demo-agent.\n\n- Orbit Enterprise Core: $110,000 (negotiation)\n- Helios Fleet Rollout: $85,000 (proposal)\n- Orbit Starter Expansion: $42,000 (won)\n' >/dev/null

curl -sf -X PUT "${BREVITY_URL}/v1/apps/crm/fs/file/reports/monthly/chart.svg" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" \
  -H "Content-Type: image/svg+xml" \
  --data-binary '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 360 160"><rect width="360" height="160" rx="8" fill="#14181a"/><text x="18" y="30" fill="#f1f3f1" font-family="sans-serif" font-size="14" font-weight="600">CRM Pipeline by Stage</text><rect x="18" y="48" width="260" height="18" rx="4" fill="#2dd4bf"/><rect x="18" y="76" width="200" height="18" rx="4" fill="#38bdf8"/><rect x="18" y="104" width="120" height="18" rx="4" fill="#4ade80"/><rect x="18" y="132" width="75" height="14" rx="4" fill="#f6b74b"/></svg>' >/dev/null

curl -sf -X PUT "${BREVITY_URL}/v1/apps/crm/blobs/exports/2026-12/summary.json" \
  -H "Authorization: Bearer ${AGENT_TOKEN}" \
  -H "Content-Type: application/json" \
  --data-binary '{"tenant":"demo","app":"crm","deals":5,"pipeline_usd":273000}' >/dev/null

curl -sf -X POST "${BREVITY_URL}/v1/apps/crm/ui/views?tenant=${TENANT_SLUG}" \
  -H "Authorization: Bearer ${USER_JWT}" \
  -H "Content-Type: application/json" \
  -d '{"table_name":"deals","name":"Deal board","view_type":"kanban","visibility":"shared","config":{"kanban":{"stackColumn":"stage","aggregateColumn":"amount_usd","aggregateFn":"sum"}}}' >/dev/null

curl -sf -X POST "${BREVITY_URL}/v1/apps/crm/ui/views?tenant=${TENANT_SLUG}" \
  -H "Authorization: Bearer ${USER_JWT}" \
  -H "Content-Type: application/json" \
  -d '{"table_name":"deals","name":"Close calendar","view_type":"calendar","visibility":"shared","config":{"calendar":{"dateColumn":"close_date","titleColumn":"title"}}}' >/dev/null

curl -sf -X POST "${BREVITY_URL}/v1/ui/queries?tenant=${TENANT_SLUG}" \
  -H "Authorization: Bearer ${USER_JWT}" \
  -H "Content-Type: application/json" \
  -d '{"app_slug":"crm","name":"Pipeline by stage","sql":"SELECT stage, COUNT(*) AS deals, SUM(amount_usd) AS total_usd FROM deals GROUP BY stage ORDER BY total_usd DESC;","params":[],"visibility":"shared"}' >/dev/null

echo "[9/10] Testing Brevity Machines (join, exec, remote FS, service tunnel)"
JOIN_TOKEN="$(BREVITY_TOKEN="$USER_JWT" brevity machine token create \
  --tenant "$TENANT_SLUG" \
  --name demo-machine-pool \
  --ephemeral-only \
  --max-uses 5 | jq -r '.token')"
mkdir -p "$(dirname "$DEMO_JOIN_TOKEN_FILE")"
printf '%s\n' "$JOIN_TOKEN" > "$DEMO_JOIN_TOKEN_FILE"

MACHINE_READY="0"
for _ in $(seq 1 30); do
  if brevity machine ls | jq -e '.[] | select(.slug == "demo-machine" and .status == "online")' >/dev/null 2>&1; then
    MACHINE_READY="1"
    break
  fi
  sleep 1
done
test "$MACHINE_READY" = "1"
brevity machine ping demo-machine | jq '{machine, status, latency_ms}'

EXEC_OS="$(brevity machine exec demo-machine -- uname -s | tr -d '\r\n')"
test "$EXEC_OS" = "Linux"
echo "Machine exec verified (uname=$EXEC_OS)"

TMP_MFS="$(mktemp)"
echo "hello-remote-machine-fs" > "$TMP_MFS"
brevity machine fs put demo-machine tmp/demo_machine_probe.txt "$TMP_MFS" >/dev/null
rm -f "$TMP_MFS"
test "$(brevity machine fs cat demo-machine tmp/demo_machine_probe.txt)" = "hello-remote-machine-fs"
test "$(brevity machine exec demo-machine -- cat /tmp/demo_machine_probe.txt)" = "hello-remote-machine-fs"
brevity machine fs rm demo-machine tmp/demo_machine_probe.txt >/dev/null
echo "Machine remote FS verified"

brevity machine tunnel demo-machine --service demo-http --local 127.0.0.1:19999 >/tmp/demo_tunnel.json &
TUNNEL_PID=$!
TUNNEL_OK="0"
for _ in $(seq 1 20); do
  if curl -sf http://127.0.0.1:19999/ | jq -e '.service == "demo-machine-http" and .status == "ok"' >/dev/null 2>&1; then
    TUNNEL_OK="1"
    break
  fi
  sleep 0.5
done
test "$TUNNEL_OK" = "1"
kill "$TUNNEL_PID" 2>/dev/null || true
wait "$TUNNEL_PID" 2>/dev/null || true
TUNNEL_PID=""
echo "Machine service tunnel verified (demo-http)"

echo "[10/10] Checking audit trail"
env -u BREVITY_TOKEN brevity --config "$CFG_FILE" audit tail --tenant "$TENANT_SLUG" --limit 5 | jq 'length'
echo "ALL DEMO CHECKS PASSED"
echo "Tenant UI: http://127.0.0.1:6623"
echo "Tenant:    ${TENANT_SLUG} (app: crm)"
echo "Email:     ${DEMO_USER_EMAIL}"
echo "Password:  ${DEMO_USER_PASSWORD}"
