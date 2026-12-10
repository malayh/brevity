#!/usr/bin/env bash
set -euo pipefail

BREVITY_URL="${BREVITY_URL:-http://brevityd:8080}"
BREVITY_GRPC_URL="${BREVITY_GRPC_URL:-http://brevityd:50051}"
BREVITY_S3_URL="${BREVITY_S3_URL:-http://brevityd:9001}"
BREVITY_PG_HOST="${BREVITY_PG_HOST:-brevityd}"
BREVITY_PG_PORT="${BREVITY_PG_PORT:-5433}"
BREVITY_ROOT_KEY="${BREVITY_ROOT_KEY:-dev-root-key-change-me}"
CFG_FILE="$(mktemp)"
MOUNT_PID=""

cleanup() {
  if [ -n "$MOUNT_PID" ]; then
    kill "$MOUNT_PID" 2>/dev/null || true
    wait "$MOUNT_PID" 2>/dev/null || true
  fi
  rm -f "$CFG_FILE"
}
trap cleanup EXIT

echo "[1/8] Checking brevityd health"
for _ in $(seq 1 60); do
  if curl -sf "${BREVITY_URL}/healthz" | jq -e '.db=="ok" and .s3=="ok" and .fs=="ok"' >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
curl -sf "${BREVITY_URL}/healthz" | jq .

echo "[2/8] Creating tenant and minting capability token"
brevity --config "$CFG_FILE" login --url "$BREVITY_URL" --root-key "$BREVITY_ROOT_KEY" >/dev/null
TENANT_SLUG="demo-$(date +%s)"
brevity --config "$CFG_FILE" tenant create "$TENANT_SLUG" | jq '{slug, uid, pg_db_name}'

TOKEN_JSON="$(brevity --config "$CFG_FILE" token create \
  --tenant "$TENANT_SLUG" \
  --agent demo-agent \
  --apps '*' \
  --caps db:migrate,db:write,direct:pg,blob:read,blob:write,direct:s3,fs:read,fs:write)"

AGENT_TOKEN="$(echo "$TOKEN_JSON" | jq -r '.token')"
S3_AK="$(echo "$TOKEN_JSON" | jq -r '.s3_access_key')"
S3_SK="$(echo "$TOKEN_JSON" | jq -r '.s3_secret_key')"
export BREVITY_URL
export BREVITY_TOKEN="$AGENT_TOKEN"

echo "[3/8] Applying /example/crm.brevity"
brevity apply /example/crm.brevity | jq '{app, schema_version, applied_migrations, buckets, dirs}'
brevity status crm | jq '{app: .app.slug, schema_version: .app.schema_version, migrations: (.migrations | length)}'

echo "[4/8] Testing DB via Auto-CRUD REST, raw SQL, and TLS PG wire proxy"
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

echo "[5/8] Testing Blob storage via HTTP API, presign, and S3 SigV4 gateway"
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

echo "[6/8] Testing Filesystem via HTTP fallback and FUSE mount"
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

echo "[7/8] Testing Point-in-Time Recovery (PITR)"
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

echo "[8/8] Checking audit trail"
env -u BREVITY_TOKEN brevity --config "$CFG_FILE" audit tail --tenant "$TENANT_SLUG" --limit 5 | jq 'length'
echo "ALL DEMO CHECKS PASSED"
