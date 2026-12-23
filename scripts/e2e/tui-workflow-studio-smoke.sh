#!/usr/bin/env bash
# Workflow Studio tmux acceptance: /workflows opens the plugin-provided
# surface, pause/resume/restart/stop/save route through workflowEngine,
# saved scripts register as /<name> commands, and a cold session reopen
# replays the durable observation records into the same Studio view.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
FR_BIN=${FR_BIN:-$ROOT/target/debug/fr}
SERVER=$ROOT/scripts/e2e/scripted-services.py

command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing python3" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-tui-workflow-studio-XXXXXX")
SESSION="fr-studio-smoke-$$"
SERVER_PID=""
TMUX_RUNNING=0

cleanup() {
    if [[ "$TMUX_RUNNING" == "1" ]]; then
        tmux kill-session -t "$SESSION" 2>/dev/null || true
    fi
    if [[ -n "$SERVER_PID" ]]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ "${TUI_SMOKE_KEEP:-0}" != "1" ]]; then
        rm -rf "$WORK"
    else
        echo "kept studio smoke workspace: $WORK" >&2
    fi
}
trap cleanup EXIT

python3 "$SERVER" workflow-studio --port-file "$WORK/port" --capture "$WORK/requests.jsonl" 2>"$WORK/server.log" &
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
mkdir -p "$WORK/ws" "$WORK/home"

snapshot() { tmux capture-pane -p -t "$SESSION" 2>/dev/null || true; }

wait_for() {
    local pattern=$1 tries=${2:-600}
    for _ in $(seq 1 "$tries"); do
        if snapshot | grep -qF -- "$pattern"; then
            return 0
        fi
        sleep 0.1
    done
    echo "timed out waiting for: $pattern" >&2
    tmux capture-pane -p -S -300 -t "$SESSION" >"$WORK/pane-dump.txt" 2>/dev/null || true
    snapshot >&2
    return 1
}

expect_visible() {
    local pattern=$1
    if ! snapshot | grep -qF -- "$pattern"; then
        echo "missing from the pane: $pattern" >&2
        snapshot >&2
        return 1
    fi
}

launch_tui() {
    local extra=${1:-}
    tmux new-session -d -s "$SESSION" -x 120 -y 36 "bash --noprofile --norc"
    TMUX_RUNNING=1
    tmux send-keys -t "$SESSION" "cd $WORK/ws" C-m
    tmux send-keys -t "$SESSION" \
        "export FR_HOME=$WORK/home FR_PERMISSION_MODE=danger-full-access DEEPSEEK_API_KEY=studio DEEPSEEK_BASE_URL=http://127.0.0.1:$PORT TERM=xterm-256color" C-m
    tmux send-keys -t "$SESSION" \
        "( $FR_BIN tui $extra >$WORK/stdout.bin; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\\n'" C-m
    wait_for "idle"
}

launch_tui

# 1. Start a background workflow with two delayed child agents.
tmux send-keys -t "$SESSION" "start studio workflow" C-m
wait_for "workflow started"

# 2. Open the Studio surface for the live run.
tmux send-keys -t "$SESSION" "/workflows" C-m
wait_for "Workflow Studio · audit"
wait_for "● running"
expect_visible "Scan"
expect_visible "1 board"

# 3. Pause and resume through the engine control endpoints.
tmux send-keys -t "$SESSION" "p"
wait_for "⏸ paused"
tmux send-keys -t "$SESSION" "p"
for _ in $(seq 1 100); do
    if snapshot | grep -qF "● running"; then
        break
    fi
    sleep 0.1
done

# 4. Synchronized views and Inspector.
tmux send-keys -t "$SESSION" "2"
wait_for "Timeline ·"
tmux send-keys -t "$SESSION" "3"
wait_for "phase flow"
tmux send-keys -t "$SESSION" "1"
wait_for "board"
tmux send-keys -t "$SESSION" "Down"
tmux send-keys -t "$SESSION" "Enter"
wait_for "attempts"
expect_visible "prompt"
tmux send-keys -t "$SESSION" "Enter"

# 5. Restart the selected agent (two-step confirm), then stop it.
tmux send-keys -t "$SESSION" "r"
wait_for "Restart this agent"
tmux send-keys -t "$SESSION" "r"
wait_for "restarted"
tmux send-keys -t "$SESSION" "x"
wait_for "Stop agent?"
tmux send-keys -t "$SESSION" "x"
wait_for "stopped"

# 6. Save the script to the project library and confirm the file.
tmux send-keys -t "$SESSION" "s"
wait_for "Save workflow script"
expect_visible "s / enter save"
tmux send-keys -t "$SESSION" "s"
for _ in $(seq 1 100); do
    [[ -f "$WORK/ws/.fly-rafter/workflows/audit.js" ]] && break
    sleep 0.1
done
[[ -f "$WORK/ws/.fly-rafter/workflows/audit.js" ]] || {
    echo "saved workflow script missing" >&2
    snapshot >&2
    exit 1
}
grep -q "export const meta =" "$WORK/ws/.fly-rafter/workflows/audit.js"
wait_for "Saved workflow script"

# 7. Esc closes Studio; the saved script is a /<name> command that starts a
#    background run.
tmux send-keys -t "$SESSION" Escape
wait_for "idle"
tmux send-keys -t "$SESSION" "/audit" C-m
wait_for "Started workflow audit"
wait_for "idle" 400

# 8. Two runs show the run list first; Esc unwinds list -> transcript.
tmux send-keys -t "$SESSION" "/workflows" C-m
wait_for "Workflow Studio · runs"
expect_visible "audit"
tmux send-keys -t "$SESSION" "Enter"
wait_for "Workflow Studio · audit"
tmux send-keys -t "$SESSION" Escape
wait_for "Workflow Studio · runs"
tmux send-keys -t "$SESSION" Escape
wait_for "idle"

# 9. Exit and cold-reopen the same session; durable obs records replay the
#    run and its script into Studio.
tmux send-keys -t "$SESSION" C-c
sleep 0.2
tmux send-keys -t "$SESSION" C-c
sleep 0.8
tmux kill-session -t "$SESSION" 2>/dev/null || true
TMUX_RUNNING=0

SID=$(python3 - "$WORK/home/sessions" <<'PY'
import os, subprocess, sys
root = sys.argv[1]
for base, _dirs, files in os.walk(root):
    for name in files:
        if not name.startswith("session.v4.jsonl"):
            continue
        path = os.path.join(base, name)
        try:
            if path.endswith(".zstd"):
                raw = subprocess.check_output(["zstd", "-dc", path])
            else:
                raw = open(path, "rb").read()
        except Exception:
            continue
        if b"workflow-obs/run" in raw:
            print(os.path.basename(base))
            raise SystemExit(0)
PY
)
if [[ -z "$SID" ]]; then
    echo "could not find the workflow parent session id" >&2
    find "$WORK/home/sessions" -type f -print >&2 || true
    exit 1
fi

launch_tui "--session-id $SID"
tmux send-keys -t "$SESSION" "/workflows" C-m
wait_for "Workflow Studio · runs"
expect_visible "audit"
tmux send-keys -t "$SESSION" "Enter"
wait_for "Workflow Studio · audit"
expect_visible "Scan"
tmux send-keys -t "$SESSION" Escape
wait_for "Workflow Studio · runs"
tmux send-keys -t "$SESSION" Escape
wait_for "idle"

# Clean exit from the cold-replay session.
tmux send-keys -t "$SESSION" C-c
sleep 0.2
tmux send-keys -t "$SESSION" C-c
sleep 0.5
wait_for "TTY_RESTORED"
[[ "$(cat "$WORK/exit.code" 2>/dev/null || true)" == "0" ]]

echo "workflow-studio smoke: ok"
