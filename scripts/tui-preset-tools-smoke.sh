#!/usr/bin/env bash
# The per-preset tool-set real-chain smoke (the 2026-11-30 assurance slice).
#
# Drives the real `fr tui` binary against a provider-faithful endpoint
# (scripts/tui-preset-tools-server.py: rejects bad tool schemas, records the
# model-facing tool set per request) and asserts EACH preset actually ships
# its declared tool set on a real turn — not just that the footer switches.
#
#   standard -> the row-driven face (bash/read/write/glob/subagent/web_search/
#               web_fetch/...), no cordis inspect, no run_code
#   minimal  -> exactly {read_image}
#   ptc      -> exactly {run_code}
#   cordis   -> standard plus {cordis_inspect_list, cordis_inspect_query}
#               (it mounts tool-web too, so web_search/web_fetch ride it)
#
# Crucially it runs WITHOUT FR_HOME (the real user path: sessions under the
# OS home ~/.fly-rafter), the lesson from the 2026-11-30 blank-mode defect —
# the earlier smoke set FR_HOME and so never exercised the fallback branch.
#
# Requires: target/debug/fr, tmux, python3. Opt-in; cargo test runs it via
# crates/fr/tests/tui_smoke.rs.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FR_BIN=${FR_BIN:-$ROOT/target/debug/fr}
SERVER=$ROOT/scripts/tui-preset-tools-server.py

command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing python3" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-tui-preset-tools-XXXXXX")
SESSION="fr-tui-preset-tools-$$"
SERVER_PID=""
# HOME hosts a fresh .fly-rafter (the OS-home fallback target); FR_HOME is
# deliberately NOT set (the real user path).
FAKE_HOME="$WORK/home"
CAPTURE="$WORK/capture.jsonl"
mkdir -p "$FAKE_HOME" "$WORK/ws"

cleanup() {
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    if [[ -n "$SERVER_PID" ]]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ "${TUI_PRESET_TOOLS_SMOKE_KEEP:-0}" != "1" ]]; then
        rm -rf "$WORK"
    else
        echo "kept smoke workspace: $WORK" >&2
    fi
}
trap cleanup EXIT

python3 "$SERVER" --port-file "$WORK/port" --capture "$CAPTURE" 2>"$WORK/server.log" &
SERVER_PID=$!
for _ in $(seq 1 100); do
    [[ -s "$WORK/port" ]] && break
    sleep 0.05
done
[[ -s "$WORK/port" ]] || { echo "the endpoint never wrote its port" >&2; cat "$WORK/server.log" >&2 || true; exit 1; }
PORT=$(cat "$WORK/port")

snapshot() { tmux capture-pane -p -t "$SESSION" 2>/dev/null || true; }

wait_for() {
    local pattern=$1 tries=${2:-250}
    for _ in $(seq 1 "$tries"); do
        snapshot | grep -qF -- "$pattern" && return 0
        sleep 0.1
    done
    echo "timed out waiting for: $pattern" >&2
    snapshot >&2
    return 1
}

# Sends one user message and waits for the turn to settle, so the next
# capture line is that turn's request.
send_turn() {
    wait_for "idle"
    tmux send-keys -t "$SESSION" C-u
    sleep 0.2
    tmux send-keys -t "$SESSION" "$1"
    sleep 0.2
    tmux send-keys -t "$SESSION" Enter
    wait_for "idle"
    sleep 1.0
}

# Asserts the LATEST captured request's tool set: contains every arg in
# "$2..." (space list) and excludes every arg in the EXCLUDE env var.
latest_tools_json() { tail -n 1 "$CAPTURE"; }

assert_tool_set() {
    local preset=$1; shift
    local line; line=$(latest_tools_json)
    python3 - "$preset" "$line" "$*" "${EXCLUDE:-}" <<'PY'
import json, sys
preset, line, present, excluded = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
row = json.loads(line)
if "error" in row:
    sys.exit(f"{preset}: provider rejected the request: {row['error']}")
tools = set(row["tools"])
want_present = set(x for x in present.split() if x)
want_absent = set(x for x in excluded.split() if x)
missing = want_present - tools
leaked = want_absent & tools
if missing or leaked:
    sys.exit(f"{preset}: tool-set mismatch: missing={sorted(missing)} leaked={sorted(leaked)} got={sorted(tools)}")
print(f"{preset}: ok ({len(tools)} tools)")
PY
}

# Resets to a fresh (blank) session via /clear, then selects the preset.
# A preset switch is guarded to blank sessions (agent-preset/locked), so the
# real usage shape is: fresh session -> pick preset -> use it.
fresh_session_with_preset() {
    local preset=$1
    wait_for "idle"
    tmux send-keys -t "$SESSION" C-u; sleep 0.2
    tmux send-keys -t "$SESSION" "/clear"; sleep 0.3
    tmux send-keys -t "$SESSION" Enter
    wait_for "agent standard"   # /clear starts the default (standard) session
    wait_for "idle"
    tmux send-keys -t "$SESSION" C-u; sleep 0.2
    tmux send-keys -t "$SESSION" "/preset $preset"; sleep 0.3
    tmux send-keys -t "$SESSION" Enter
    wait_for "agent $preset"
    wait_for "idle"
}

tmux new-session -d -s "$SESSION" -x 130 -y 42 "bash --noprofile --norc"
tmux send-keys -t "$SESSION" "cd $WORK/ws" C-m
# FR_HOME is NOT set: the real user path (OS-home fallback resolves .fly-rafter).
tmux send-keys -t "$SESSION" \
    "unset FR_HOME FR_PROFILE; export HOME=$FAKE_HOME DEEPSEEK_API_KEY=smoke DEEPSEEK_BASE_URL=http://127.0.0.1:$PORT TERM=xterm-256color" C-m
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui >$WORK/stdout.bin; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\n'" C-m

# 1. Boot under the resolved default (standard) and prove its real tool set.
wait_for "idle"
wait_for "agent standard"
send_turn "standard turn"
EXCLUDE="cordis_inspect_list cordis_inspect_query run_code" \
    assert_tool_set standard bash read write glob subagent todo_write read_image web_search web_fetch

# 2. minimal (fresh session, then select, then a real turn).
fresh_session_with_preset minimal
send_turn "minimal turn"
python3 - "$(latest_tools_json)" <<'PY'
import json, sys
row = json.loads(sys.argv[1])
tools = set(row.get("tools", []))
if tools != {"read_image"}:
    sys.exit(f"minimal: expected exactly {{read_image}}, got {sorted(tools)}")
print("minimal: ok (read_image only)")
PY

# 3. ptc (fresh session, then select).
fresh_session_with_preset ptc
send_turn "ptc turn"
python3 - "$(latest_tools_json)" <<'PY'
import json, sys
row = json.loads(sys.argv[1])
tools = set(row.get("tools", []))
if tools != {"run_code"}:
    sys.exit(f"ptc: expected exactly {{run_code}}, got {sorted(tools)}")
print("ptc: ok (run_code only)")
PY

# 4. cordis (fresh session, then select).
fresh_session_with_preset cordis
send_turn "cordis turn"
EXCLUDE="run_code" \
    assert_tool_set cordis bash read web_search cordis_inspect_list cordis_inspect_query

# 5. Clean exit.
wait_for "idle"
tmux send-keys -t "$SESSION" C-c; sleep 0.2; tmux send-keys -t "$SESSION" C-c
for _ in $(seq 1 100); do [[ -s "$WORK/exit.code" ]] && break; sleep 0.1; done
[[ -s "$WORK/exit.code" ]] || { echo "the TUI never exited" >&2; snapshot >&2; exit 1; }
[[ "$(cat "$WORK/exit.code")" == "0" ]] || { echo "the TUI exited $(cat "$WORK/exit.code")" >&2; exit 1; }

echo "tui-preset-tools-smoke ok"
