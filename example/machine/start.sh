#!/usr/bin/env bash
set -euo pipefail

python3 -c '
import json
from http.server import BaseHTTPRequestHandler, HTTPServer

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        body = json.dumps({"service": "demo-machine-http", "status": "ok"}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, fmt, *args):
        pass

HTTPServer(("127.0.0.1", 9999), Handler).serve_forever()
' &
HTTP_PID=$!

DAEMON_PID=""
cleanup() {
  if [ -n "$DAEMON_PID" ]; then
    kill -TERM "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  kill -TERM "$HTTP_PID" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

if [ -n "${BREVITY_JOIN_TOKEN:-}" ]; then
  exec brevity machine daemon -f /etc/brevity/machine.toml
fi

TOKEN_FILE="${DEMO_JOIN_TOKEN_FILE:-/demo-shared/join.token}"
LAST_TOKEN=""

while true; do
  if [ -s "$TOKEN_FILE" ]; then
    CUR_TOKEN="$(tr -d '\r\n' < "$TOKEN_FILE")"
    if [ -n "$CUR_TOKEN" ] && [ "$CUR_TOKEN" != "$LAST_TOKEN" ]; then
      if [ -n "$DAEMON_PID" ]; then
        kill -TERM "$DAEMON_PID" 2>/dev/null || true
        wait "$DAEMON_PID" 2>/dev/null || true
        DAEMON_PID=""
      fi
      LAST_TOKEN="$CUR_TOKEN"
      brevity machine daemon -f /etc/brevity/machine.toml --join-token "$CUR_TOKEN" &
      DAEMON_PID=$!
    fi
  fi
  sleep 0.5
done
