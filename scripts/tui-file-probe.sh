#!/usr/bin/env bash
# The @-mention file-consumption probe (LLM-14): a real `fr tui` assembly
# against a scripted Messages endpoint that only settles the turn when the
# posted body carries the projected handle text and no `file` block. The
# probe fails exactly like the 2026-11-22 incident when the projection is
# unwired (the endpoint answers UNSUPPORTED_CONTENT and the turn errors).
#
# Requires: target/debug/fr (cargo build --workspace), tmux, python3.
# Usage: scripts/tui-file-probe.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FR_BIN=${FR_BIN:-$ROOT/target/debug/fr}
command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing python3" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-file-probe-XXXXXX")
SESSION="fr-file-probe-$$"
SERVER_PID=""
RESULT=1

cleanup() {
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    if [[ -n "$SERVER_PID" ]]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ "${FILE_PROBE_KEEP:-0}" != "1" ]]; then
        rm -rf "$WORK"
    else
        echo "kept probe workspace: $WORK" >&2
    fi
}
trap cleanup EXIT

mkdir -p "$WORK/ws" "$WORK/home"
printf 'line one of the probed file\nline two of the probed file\n' > "$WORK/ws/probe-note.txt"

cat > "$WORK/endpoint.py" <<'PY'
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT_FILE = sys.argv[1]
POSTED = sys.argv[2]


def sse(body_text: str) -> bytes:
    frames = [
        'event: message_start\ndata: {"type":"message_start","message":{"id":"msg_1","model":"deepseek-flash","usage":{"input_tokens":5,"output_tokens":1}}}\n\n',
        'event: content_block_start\ndata: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}\n\n',
        'event: content_block_delta\ndata: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"PROBE_OK the handle text arrived"}}\n\n',
        'event: content_block_stop\ndata: {"type":"content_block_stop","index":0}\n\n',
        'event: message_delta\ndata: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}\n\n',
        'event: message_stop\ndata: {"type":"message_stop"}\n\n',
    ]
    return "".join(frames).encode()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):  # noqa: A002
        sys.stderr.write("%s - %s\n" % (self.address_string(), format % args))

    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length).decode("utf-8", "replace")
        with open(POSTED, "a", encoding="utf-8") as handle:
            handle.write(body + "\n")
        if "Create a concise title" in body:
            self.send_response(500)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        has_file_block = '"type":"file"' in body
        has_handle = "verbatim read-only copy saved at" in body
        if has_file_block or not has_handle:
            # The unwired-projection failure shape: the serializer refuses.
            payload = json.dumps({
                "type": "error",
                "error": {
                    "type": "invalid_request_error",
                    "message": "DeepSeek Messages cannot represent user/tool-result content file",
                },
            })
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(payload.encode())
            self.wfile.flush()
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(sse(body))
        self.wfile.flush()


server = HTTPServer(("127.0.0.1", 0), Handler)
with open(PORT_FILE, "w", encoding="utf-8") as handle:
    handle.write(str(server.server_port))
server.serve_forever()
PY

python3 "$WORK/endpoint.py" "$WORK/port" "$WORK/posted.log" >> "$WORK/server.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 1 100); do
    [[ -s "$WORK/port" ]] && break
    sleep 0.05
done
if [[ ! -s "$WORK/port" ]]; then
    echo "the scripted endpoint never wrote its port" >&2
    cat "$WORK/server.log" >&2 || true
    exit 1
fi
PORT=$(cat "$WORK/port")

snapshot() { tmux capture-pane -p -t "$SESSION" 2>/dev/null || true; }

wait_for() {
    local pattern=$1 tries=${2:-250}
    for _ in $(seq 1 "$tries"); do
        if snapshot | grep -qF -- "$pattern"; then
            return 0
        fi
        sleep 0.1
    done
    echo "timed out waiting for: $pattern" >&2
    snapshot >&2
    return 1
}

tmux new-session -d -s "$SESSION" -x 100 -y 32 "bash --noprofile --norc"
tmux send-keys -t "$SESSION" "cd $WORK/ws" C-m
tmux send-keys -t "$SESSION" \
    "export FR_HOME=$WORK/home DEEPSEEK_API_KEY=probe DEEPSEEK_BASE_URL=http://127.0.0.1:$PORT TERM=xterm-256color" C-m
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui >$WORK/stdout.bin; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\n'" C-m
wait_for "idle"

# The @ mention of a real file in the workspace (the incident's submit
# path); completion adds the full path when we type the whole name.
tmux send-keys -t "$SESSION" "@probe-note.txt read the note" C-m

wait_for "PROBE_OK the handle text arrived"
wait_for "idle"

# The second followup turn proves the durable file block keeps projecting
# (deriveMessages rebuilds it every request).
tmux send-keys -t "$SESSION" "and again" C-m
wait_for "PROBE_OK the handle text arrived"
wait_for "idle"

tmux send-keys -t "$SESSION" C-c
sleep 0.3
tmux send-keys -t "$SESSION" C-c
wait_for "TTY_RESTORED"

RESULT=0
echo "PASS: the @-file turn settled twice through the projected handle text"
if [[ "${FILE_PROBE_KEEP:-0}" == "1" ]]; then
    echo "posted bodies: $WORK/posted.log" >&2
fi
exit "$RESULT"
