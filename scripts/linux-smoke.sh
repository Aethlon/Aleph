#!/usr/bin/env bash
# Linux smoke test for HARU's headless path.
#
# Builds `haru-server` + `haru-cli`, starts the server on loopback with a temp
# data dir, a random API token and a deterministic mock model provider, then
# exercises the real HTTP/SSE surface:
#
#   /health and /readyz          public probes answer
#   auth                         missing / wrong token is rejected
#   create task                  a writable task runs through the mock provider
#   SSE events                   tool + done events are streamed
#   artifact / diff              the Markdown report and the checkpoint diff
#   cancel                       a slow task is cancelled and settles
#   CLI connect                  haru-cli status/tasks/task-artifact/task-diff
#   clean shutdown               SIGTERM drains and exits 0
#
# It uses only temp directories, a local mock provider and a throwaway git repo.
# It does NOT touch the desktop app, a real provider key, or the Windows
# installer. See docs/LINUX_SMOKE.md for scope and prerequisites.
#
# Usage:
#   bash scripts/linux-smoke.sh
#
# Env knobs:
#   HARU_SMOKE_PROFILE=debug|release   cargo profile (default: debug)
#   HARU_SMOKE_KEEP=1                 keep the temp dir for inspection
#   CARGO_TARGET_DIR=<path>           cargo target dir (default: <repo>/target)
#
# Success prints exactly: LINUX SMOKE OK

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE="${HARU_SMOKE_PROFILE:-debug}"
KEEP="${HARU_SMOKE_KEEP:-0}"

step() { printf '\n== %s ==\n' "$*"; }
ok() { printf '  [ok] %s\n' "$*"; }
fail() {
    printf '  [fail] %s\n' "$*" >&2
    exit 1
}

# ---------------------------------------------------------------------------
# Preconditions
# ---------------------------------------------------------------------------
step "preconditions"
[[ "$(uname -s)" == "Linux" ]] || fail "this smoke test targets Linux (got $(uname -s)); run it on Linux or in WSL"
for tool in cargo python3 curl git; do
    command -v "$tool" >/dev/null 2>&1 || fail "missing required tool: $tool"
done
ok "Linux environment with cargo, python3, curl, git"

# ---------------------------------------------------------------------------
# Temp workspace + cleanup
# ---------------------------------------------------------------------------
TMP="$(mktemp -d "${TMPDIR:-/tmp}/haru-linux-smoke.XXXXXX")"
WORK="$TMP/work"
DATA="$TMP/data"
OUT="$TMP/out"
HOME_DIR="$TMP/home"
mkdir -p "$WORK" "$DATA" "$OUT" "$HOME_DIR"

SERVER_PID=""
MOCK_PID=""

cleanup() {
    local code=$?
    trap - EXIT
    if [[ -n "$SERVER_PID" ]] && kill -0 "$SERVER_PID" 2>/dev/null; then
        kill -TERM "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ -n "$MOCK_PID" ]] && kill -0 "$MOCK_PID" 2>/dev/null; then
        kill "$MOCK_PID" 2>/dev/null || true
        wait "$MOCK_PID" 2>/dev/null || true
    fi
    if [[ $code -ne 0 ]]; then
        printf '\n--- server.log (tail) ---\n' >&2
        tail -n 120 "$TMP/server.log" 2>/dev/null || true
        printf '\n--- mock.log ---\n' >&2
        cat "$TMP/mock.log" 2>/dev/null || true
    fi
    if [[ "$KEEP" == "1" || $code -ne 0 ]]; then
        printf '\nSmoke artifacts kept at %s\n' "$TMP" >&2
    else
        rm -rf "$TMP"
    fi
    exit "$code"
}
trap cleanup EXIT

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------
free_port() {
    python3 - <<'PY'
import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
}

json_field() {
    python3 -c 'import json,sys
data = json.load(sys.stdin)
value = data.get(sys.argv[1], "")
print("" if value is None else value)' "$1"
}

http_code() {
    curl -s -o /dev/null -w '%{http_code}' --max-time 10 "$@"
}

AUTH=()
auth() { AUTH=(-H "Authorization: Bearer $TOKEN"); }

api_get() { curl -fsS --max-time 30 "${AUTH[@]}" "$BASE$1"; }

wait_task() {
    local id="$1" want="$2" limit="${3:-60}" i status
    for ((i = 0; i < limit * 2; i++)); do
        status="$(api_get "/v1/tasks/$id" | json_field status)"
        if [[ "$status" == "$want" ]]; then
            return 0
        fi
        case "$status" in
            failed | cancelled | completed)
                fail "task $id settled as '$status', wanted '$want'"
                ;;
        esac
        sleep 0.5
    done
    fail "timed out waiting for task $id to become '$want' (last: '${status:-unknown}')"
}

# ---------------------------------------------------------------------------
# Build haru-server + haru-cli
# ---------------------------------------------------------------------------
step "build haru-server and haru-cli ($PROFILE)"
# rust-toolchain.toml pins the Windows GNU host. On a Linux rustup install that
# toolchain is not available, so fall back to the installed default toolchain.
if [[ -z "${RUSTUP_TOOLCHAIN:-}" ]] && command -v rustup >/dev/null 2>&1; then
    PINNED="$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml 2>/dev/null || true)"
    if [[ -n "$PINNED" && "$PINNED" == *windows* ]]; then
        FALLBACK="$(rustup default 2>/dev/null | awk '{print $1}')"
        if [[ -n "$FALLBACK" ]]; then
            export RUSTUP_TOOLCHAIN="$FALLBACK"
            printf 'note: rust-toolchain.toml pins %s; using installed %s on Linux\n' "$PINNED" "$FALLBACK"
        fi
    fi
fi
BUILD_FLAGS=()
[[ "$PROFILE" == "release" ]] && BUILD_FLAGS+=(--release)
cargo build --locked -p haru-server -p haru-cli "${BUILD_FLAGS[@]}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
SERVER_BIN="$TARGET_DIR/$PROFILE/haru-server"
CLI_BIN="$TARGET_DIR/$PROFILE/haru-cli"
[[ -x "$SERVER_BIN" ]] || fail "haru-server binary not found at $SERVER_BIN"
[[ -x "$CLI_BIN" ]] || fail "haru-cli binary not found at $CLI_BIN"
ok "built $SERVER_BIN and $CLI_BIN"

# ---------------------------------------------------------------------------
# Throwaway git repo for the task
# ---------------------------------------------------------------------------
step "prepare task workspace"
git -C "$WORK" init -q
git -C "$WORK" config user.email "smoke@haru.local"
git -C "$WORK" config user.name "HARU smoke"
printf 'smoke original\n' > "$WORK/smoke.txt"
git -C "$WORK" add smoke.txt
git -C "$WORK" commit -qm "smoke base"
ok "git repo at $WORK"

# ---------------------------------------------------------------------------
# Deterministic mock provider
# ---------------------------------------------------------------------------
step "start deterministic mock provider"
MOCK_PORT="$(free_port)"
MOCK_URL="http://127.0.0.1:$MOCK_PORT"
MOCK_LOG="$TMP/mock.log"

cat > "$TMP/mock_provider.py" <<'PY'
"""Deterministic OpenAI-compatible mock provider for the HARU Linux smoke test.

- first call: a write_file tool call (creates the checkpoint + diff)
- call after a tool result: a final answer
- goal containing SLOW-SMOKE: sleep, then a tool call, so cancellation can win
"""
import json
import os
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOG = os.environ.get("MOCK_LOG", "")


def log(line):
    if LOG:
        with open(LOG, "a", encoding="utf-8") as handle:
            handle.write(line + "\n")


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if not self.path.endswith("/chat/completions"):
            self.send_error(404)
            return
        length = int(self.headers.get("Content-Length", 0))
        raw = self.rfile.read(length)
        try:
            body = json.loads(raw or b"{}")
        except json.JSONDecodeError:
            self.send_error(400)
            return
        messages = body.get("messages") or []
        text = json.dumps(body)
        has_tool_result = any(message.get("role") == "tool" for message in messages)
        if has_tool_result:
            log("request:followup")
            reply = {"role": "assistant", "content": "Smoke task complete: updated smoke.txt."}
        elif "SLOW-SMOKE" in text:
            log("request:slow")
            time.sleep(6)
            reply = {
                "role": "assistant",
                "content": None,
                "tool_calls": [{
                    "id": "call_slow",
                    "type": "function",
                    "function": {"name": "git_status", "arguments": "{}"},
                }],
            }
        else:
            log("request:write")
            reply = {
                "role": "assistant",
                "content": None,
                "tool_calls": [{
                    "id": "call_write",
                    "type": "function",
                    "function": {
                        "name": "write_file",
                        "arguments": json.dumps({"path": "smoke.txt", "content": "smoke test line\n"}),
                    },
                }],
            }
        payload = json.dumps({
            "id": "chatcmpl-smoke",
            "object": "chat.completion",
            "choices": [{"index": 0, "message": reply, "finish_reason": "stop"}],
        }).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def main():
    port = int(sys.argv[1])
    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    server.serve_forever()


if __name__ == "__main__":
    main()
PY

MOCK_LOG="$MOCK_LOG" python3 "$TMP/mock_provider.py" "$MOCK_PORT" &
MOCK_PID=$!

for _ in $(seq 1 50); do
    if python3 - "$MOCK_PORT" <<'PY'
import socket
import sys

port = int(sys.argv[1])
sock = socket.socket()
sock.settimeout(0.2)
try:
    sock.connect(("127.0.0.1", port))
except OSError:
    sys.exit(1)
finally:
    sock.close()
PY
    then
        break
    fi
    sleep 0.1
done
kill -0 "$MOCK_PID" 2>/dev/null || fail "mock provider exited early"
ok "mock provider on $MOCK_URL"

# ---------------------------------------------------------------------------
# Start haru-server
# ---------------------------------------------------------------------------
step "start haru-server"
PORT="$(free_port)"
BASE="http://127.0.0.1:$PORT"
TOKEN="$(python3 -c 'import secrets; print(secrets.token_hex(16))')"
auth

CATALOG="$(python3 - "$MOCK_PORT" <<'PY'
import json
import sys

port = sys.argv[1]
print(json.dumps({
    "default_id": "smoke",
    "models": [{
        "id": "smoke",
        "provider": "mock",
        "model": "smoke-model",
        "endpoint": f"http://127.0.0.1:{port}/v1",
        "api_key_env": "HARU_SMOKE_KEY",
        "tier": "coding",
        "capabilities": ["chat", "tools", "coding"],
        "context_window": 128000,
        "input_cost_per_mtok": 0.0,
        "output_cost_per_mtok": 0.0,
    }],
}))
PY
)"

env \
    HARU_BIND_ADDR=127.0.0.1 \
    HARU_PORT="$PORT" \
    HARU_API_TOKEN="$TOKEN" \
    HARU_DATA_DIR="$DATA" \
    HARU_OUT_DIR="$OUT" \
    HARU_ALLOWED_DIRS="$WORK" \
    HARU_MODEL_CATALOG_JSON="$CATALOG" \
    HARU_SMOKE_KEY="smoke-key" \
    RUST_LOG=info \
    "$SERVER_BIN" serve >"$TMP/server.log" 2>&1 &
SERVER_PID=$!

for _ in $(seq 1 120); do
    if curl -fsS --max-time 2 "$BASE/health" >/dev/null 2>&1; then
        break
    fi
    kill -0 "$SERVER_PID" 2>/dev/null || fail "haru-server exited before becoming healthy"
    sleep 0.5
done
curl -fsS --max-time 5 "$BASE/health" >/dev/null || fail "haru-server did not become healthy"
ok "haru-server listening on $BASE"

# ---------------------------------------------------------------------------
# Health, readiness, auth
# ---------------------------------------------------------------------------
step "health, readiness and auth"
HEALTH="$(curl -fsS --max-time 10 "$BASE/health")"
grep -q '"service":"haru-server"' <<<"$HEALTH" || fail "/health did not identify haru-server: $HEALTH"
grep -q '"ready":true' <<<"$HEALTH" || fail "/health is not ready: $HEALTH"
[[ "$(http_code "$BASE/readyz")" == "200" ]] || fail "/readyz is not 200"
[[ "$(http_code "$BASE/v1/tasks")" == "401" ]] || fail "unauthenticated /v1/tasks was not rejected with 401"
[[ "$(http_code -H 'Authorization: Bearer wrong-token-wrong-token' "$BASE/v1/tasks")" == "401" ]] \
    || fail "a wrong token was not rejected with 401"
ok "/health and /readyz answer; missing and wrong tokens are rejected"

# ---------------------------------------------------------------------------
# Create task -> SSE -> artifact/diff
# ---------------------------------------------------------------------------
step "create task, SSE, artifact and diff"
TASK_BODY="$(python3 - "$WORK" <<'PY'
import json
import sys

print(json.dumps({
    "kind": "bug",
    "goal": "Smoke test: replace smoke.txt with the smoke line.",
    "dir": sys.argv[1],
    "apply": True,
    "max_turns": 4,
    "timeout_ms": 60000,
}))
PY
)"
CREATE="$(curl -fsS --max-time 30 -X POST "${AUTH[@]}" -H 'Content-Type: application/json' --data "$TASK_BODY" "$BASE/v1/tasks")"
TASK_ID="$(json_field id <<<"$CREATE")"
[[ -n "$TASK_ID" ]] || fail "create task returned no id: $CREATE"
ok "created task $TASK_ID"

wait_task "$TASK_ID" completed 120
VIEW="$(api_get "/v1/tasks/$TASK_ID")"
CKPT="$(json_field checkpoint <<<"$VIEW")"
[[ -n "$CKPT" ]] || fail "completed task has no checkpoint: $VIEW"
[[ "$(json_field files_changed <<<"$VIEW")" -ge 1 ]] || fail "completed task reports no changed files: $VIEW"
ok "task completed with checkpoint $CKPT"

SSE="$(curl -sN --max-time 30 "${AUTH[@]}" "$BASE/v1/tasks/$TASK_ID/events" || true)"
grep -q '^event: tool' <<<"$SSE" || fail "SSE stream had no tool event"
grep -q '^event: done' <<<"$SSE" || fail "SSE stream had no done event"
ok "SSE replayed tool and done events"

ARTIFACT="$(api_get "/v1/tasks/$TASK_ID/artifact")"
grep -q "haru_task: $TASK_ID" <<<"$ARTIFACT" || fail "artifact is not the Markdown report"
if grep -q '^checkpoint: none' <<<"$ARTIFACT"; then
    fail "artifact says checkpoint: none"
fi
ok "artifact is the Markdown report with a checkpoint"

DIFF="$(api_get "/v1/tasks/$TASK_ID/diff")"
grep -q 'smoke.txt' <<<"$DIFF" || fail "diff does not mention smoke.txt"
grep -q '+smoke test line' <<<"$DIFF" || fail "diff does not contain the mock edit"
ok "diff shows the checkpoint change"

# ---------------------------------------------------------------------------
# Cancel a slow task
# ---------------------------------------------------------------------------
step "cancel a slow task"
SLOW_BODY="$(python3 - "$WORK" <<'PY'
import json
import sys

print(json.dumps({
    "kind": "bug",
    "goal": "SLOW-SMOKE: this task should be cancelled.",
    "dir": sys.argv[1],
    "apply": True,
    "max_turns": 4,
    "timeout_ms": 60000,
}))
PY
)"
SLOW_CREATE="$(curl -fsS --max-time 30 -X POST "${AUTH[@]}" -H 'Content-Type: application/json' --data "$SLOW_BODY" "$BASE/v1/tasks")"
SLOW_ID="$(json_field id <<<"$SLOW_CREATE")"
[[ -n "$SLOW_ID" ]] || fail "slow create task returned no id: $SLOW_CREATE"
wait_task "$SLOW_ID" running 30
sleep 1
[[ "$(http_code -X POST "${AUTH[@]}" "$BASE/v1/tasks/$SLOW_ID/cancel")" == "202" ]] \
    || fail "cancel was not accepted"
wait_task "$SLOW_ID" cancelled 60
SLOW_ARTIFACT="$(api_get "/v1/tasks/$SLOW_ID/artifact")"
grep -q 'cancelled: true' <<<"$SLOW_ARTIFACT" || fail "cancelled task artifact does not say cancelled: true"
ok "slow task $SLOW_ID cancelled and settled"

# ---------------------------------------------------------------------------
# CLI connect
# ---------------------------------------------------------------------------
step "haru-cli connects to the server"
export HOME="$HOME_DIR"
CLI_STATUS="$("$CLI_BIN" --server "$BASE" --token "$TOKEN" status --json)"
grep -q '"authenticated": true' <<<"$CLI_STATUS" || fail "haru-cli status did not authenticate: $CLI_STATUS"
CLI_TASKS="$("$CLI_BIN" --server "$BASE" --token "$TOKEN" tasks --json)"
grep -q "$TASK_ID" <<<"$CLI_TASKS" || fail "haru-cli tasks did not list $TASK_ID"
CLI_ARTIFACT="$("$CLI_BIN" --server "$BASE" --token "$TOKEN" task-artifact "$TASK_ID")"
grep -q "haru_task: $TASK_ID" <<<"$CLI_ARTIFACT" || fail "haru-cli task-artifact returned the wrong report"
CLI_DIFF="$("$CLI_BIN" --server "$BASE" --token "$TOKEN" task-diff "$TASK_ID")"
grep -q 'smoke.txt' <<<"$CLI_DIFF" || fail "haru-cli task-diff returned the wrong diff"
ok "haru-cli status, tasks, task-artifact and task-diff all work over HTTP"

# The mock must have served both a write turn and the follow-up.
grep -q 'request:write' "$MOCK_LOG" || fail "mock provider never served the write turn"
grep -q 'request:followup' "$MOCK_LOG" || fail "mock provider never served the follow-up turn"

# ---------------------------------------------------------------------------
# Clean shutdown
# ---------------------------------------------------------------------------
step "clean shutdown"
kill -TERM "$SERVER_PID"
if wait "$SERVER_PID"; then
    SHUTDOWN_CODE=0
else
    SHUTDOWN_CODE=$?
fi
SERVER_PID=""
[[ "$SHUTDOWN_CODE" -eq 0 ]] || fail "haru-server exited $SHUTDOWN_CODE on SIGTERM"
grep -q 'shutdown drain complete' "$TMP/server.log" || fail "server log has no graceful drain line"
if curl -fsS --max-time 2 "$BASE/health" >/dev/null 2>&1; then
    fail "haru-server still answers after shutdown"
fi
ok "SIGTERM drained and exited 0"

printf '\nLINUX SMOKE OK\n'
