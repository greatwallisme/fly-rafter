#!/usr/bin/env bash
# Multi-subagent resource soak for the real `fr tui` binary.
#
# Drives one parent turn that starts 4 continuable subagents in parallel and
# keeps both the parent and all children streaming + calling tools for the
# soak window while the TUI subagent panel is open (the workload shape that
# makes the descendant catalog refresh and session tail reads run). Samples
# /proc/<pid> through scripts/e2e/resource-budget.py and enforces:
#   single-core CPU peak < 60%, average < 10%, RSS < 150MB,
#   bounded thread-stack guard growth (unjoined worker stacks leak),
#   bounded live-thread growth, and a clean runtime log.
#
# Usage:
#   FR_BIN=/opt/fr/fr scripts/e2e/tui-subagents-soak.sh
# Defaults to 300s (5 minutes); FR_SOAK_SECONDS overrides for short local runs.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
if [[ -z "${FR_BIN:-}" ]]; then
    if [[ -x "$ROOT/target/x86_64-unknown-linux-musl/release/fr" ]]; then
        FR_BIN="$ROOT/target/x86_64-unknown-linux-musl/release/fr"
    elif [[ -x "$ROOT/target/release/fr" ]]; then
        FR_BIN="$ROOT/target/release/fr"
    else
        FR_BIN="$ROOT/target/debug/fr"
    fi
fi
SERVER=$ROOT/scripts/e2e/scripted-services.py
BUDGET=$ROOT/scripts/e2e/resource-budget.py
SOAK_SECONDS=${FR_SOAK_SECONDS:-300}
WARMUP_SECONDS=${FR_SOAK_WARMUP:-3}
CHILDREN=${FR_SOAK_CHILDREN:-4}

command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing python3" >&2; exit 2; }
command -v zstd >/dev/null || { echo "missing zstd" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN" >&2; exit 2; }
[[ -f "$BUDGET" ]] || { echo "missing budget sampler at $BUDGET" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-tui-subagents-soak-XXXXXX")
SESSION="fr-subagents-soak-$$"
SERVER_PID=""
FR_PID=""

cleanup() {
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    if [[ -n "$FR_PID" ]] && kill -0 "$FR_PID" 2>/dev/null; then
        kill -TERM "$FR_PID" 2>/dev/null || true
        for _ in $(seq 1 50); do
            kill -0 "$FR_PID" 2>/dev/null || break
            sleep 0.1
        done
        kill -KILL "$FR_PID" 2>/dev/null || true
    fi
    if [[ -n "$SERVER_PID" ]]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ "${FR_SOAK_KEEP:-0}" != "1" ]]; then
        rm -rf "$WORK"
    else
        echo "kept soak workspace: $WORK" >&2
    fi
}
trap cleanup EXIT

python3 "$SERVER" subagents-soak \
    --port-file "$WORK/port" \
    --children "$CHILDREN" \
    --chunks "${FR_SOAK_CHUNKS:-8}" \
    --chunk-delay-ms "${FR_SOAK_CHUNK_DELAY_MS:-25}" \
    --duration-ms $(( (SOAK_SECONDS + 60) * 1000 )) \
    2>"$WORK/server.log" &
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
        if snapshot | grep -qF -- "$pattern"; then return 0; fi
        sleep 0.1
    done
    echo "timed out waiting for: $pattern" >&2
    snapshot >&2
    return 1
}

child_session_count() {
    local count=0
    local file
    local first
    shopt -s nullglob
    for file in \
        "$WORK/home/sessions"/*/*/session.v4.jsonl.zstd \
        "$WORK/home/sessions"/*/*/session.v4.jsonl; do
        if [[ "$file" == *.zstd ]]; then
            first=$(zstd -dc "$file" 2>/dev/null | head -1 || true)
        else
            first=$(head -1 "$file" 2>/dev/null || true)
        fi
        if [[ "$first" == *'"origin":"subagent"'* ]]; then
            count=$((count + 1))
        fi
    done
    shopt -u nullglob
    echo "$count"
}

tmux new-session -d -s "$SESSION" -x 140 -y 40 "bash --noprofile --norc"
tmux send-keys -t "$SESSION" "cd $WORK/ws" C-m
tmux send-keys -t "$SESSION" \
    "export FR_HOME=$WORK/home FR_PERMISSION_MODE=danger-full-access DEEPSEEK_API_KEY=soak DEEPSEEK_BASE_URL=http://127.0.0.1:$PORT TERM=xterm-256color ${FR_SOAK_KERNEL_DEBUG:+FR_KERNEL_DEBUG=1} ${FR_SOAK_EXTRA_ENV:-}" C-m
tmux send-keys -t "$SESSION" \
    "( echo \$BASHPID >$WORK/fr.pid; exec $FR_BIN tui >$WORK/stdout.bin ); echo \$? >$WORK/exit.code; printf 'TTY_RESTORED\\n'" C-m
wait_for "idle"
tmux send-keys -t "$SESSION" "SOAK_PARENT start multi subagent soak" C-m

for _ in $(seq 1 240); do
    if [[ "$(child_session_count)" -ge "$CHILDREN" ]]; then break; fi
    sleep 0.25
done
ACTIVE_CHILDREN=$(child_session_count)
if [[ "$ACTIVE_CHILDREN" -lt "$CHILDREN" ]]; then
    echo "expected $CHILDREN subagent sessions, saw $ACTIVE_CHILDREN" >&2
    snapshot >&2
    exit 1
fi
# Open the docked subagent catalog (Ctrl+R), mirroring the operator watching
# the 6 children run; this keeps the descendant refresh path live.
tmux send-keys -t "$SESSION" C-r
sleep 1

FR_PID=$(cat "$WORK/fr.pid" 2>/dev/null || true)
if [[ -z "$FR_PID" ]] || ! kill -0 "$FR_PID" 2>/dev/null; then
    echo "cannot locate the fr tui process" >&2
    snapshot >&2
    exit 1
fi
sleep "$WARMUP_SECONDS"

echo "soak: pid=$FR_PID children=$ACTIVE_CHILDREN seconds=$SOAK_SECONDS" >&2
python3 "$BUDGET" \
    --pid "$FR_PID" \
    --seconds "$SOAK_SECONDS" \
    --report "$WORK/report.json" \
    --thread-breakdown \
    --max-peak-percent 60 \
    --max-average-percent 10 \
    --max-rss-mb 150 \
    --max-stack-growth 64 \
    --max-thread-growth 64

# Confirm the workload actually ran: every child and the parent logged steps.
python3 - "$WORK" "$CHILDREN" <<'PY'
import glob
import json
import os
import subprocess
import sys

work = sys.argv[1]
children = int(sys.argv[2])
files = sorted(
    glob.glob(os.path.join(work, "home", "sessions", "*", "*", "session.v4.jsonl.zstd"))
    + glob.glob(os.path.join(work, "home", "sessions", "*", "*", "session.v4.jsonl"))
)
parent_steps = 0
child_rows = []
for path in files:
    if path.endswith(".zstd"):
        raw = subprocess.run(["zstd", "-dc", path], capture_output=True).stdout
    else:
        raw = open(path, "rb").read()
    lines = raw.splitlines()
    if not lines:
        continue
    header = json.loads(lines[0])
    steps = raw.count(b'"type":"step/start"')
    if header.get("origin") == "subagent":
        child_rows.append((header.get("id", "?"), steps))
    else:
        parent_steps += steps
if len(child_rows) < children:
    raise SystemExit(f"only {len(child_rows)} child sessions logged (need {children})")
for child_id, steps in child_rows:
    if steps < 2:
        raise SystemExit(f"child {child_id} logged only {steps} steps")
if parent_steps < 2:
    raise SystemExit(f"parent logged only {parent_steps} steps")
print(
    f"workload: parent_steps={parent_steps} "
    f"children={len(child_rows)} child_steps={sorted(s for _, s in child_rows)}",
    file=sys.stderr,
)
PY

# Stop the fr process cleanly before scanning its runtime log.
kill -TERM "$FR_PID" 2>/dev/null || true
for _ in $(seq 1 50); do
    kill -0 "$FR_PID" 2>/dev/null || break
    sleep 0.1
done
FR_PID=""

shopt -s nullglob
LOGS=("$WORK/home/logs"/*.log)
shopt -u nullglob
if [[ "${#LOGS[@]}" -eq 0 ]]; then
    echo "no runtime log found under $WORK/home/logs" >&2
    exit 1
fi
BAD='reentrancy_cycle|route image pricing answered|session event decode failed|output exceeds the [0-9]+ byte ABI reply ceiling|shape-dispatch-log payload is not valid|schedule: reminders .* were not acknowledged|no configurable plugin entry|missing field `(message|sub_call_id)`'
if HITS=$(grep -HnE "$BAD" "${LOGS[@]}" 2>/dev/null); then
    echo "runtime log contains forbidden error signatures:" >&2
    echo "$HITS" >&2
    exit 1
fi

echo "subagents soak: ok"
