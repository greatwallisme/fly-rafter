#!/usr/bin/env bash
# Workflow Studio performance/memory acceptance: real `fr tui` over the
# scripted Messages endpoint with a live workflow run and Workflow Studio
# open under keyboard load. Samples /proc/<pid>/stat and /proc/<pid>/status
# and asserts single-core CPU peak < 15%, average < 5%, and RSS < 100MB.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
if [[ -z "${FR_BIN:-}" ]]; then
    if [[ -x "$ROOT/target/release/fr" ]]; then
        FR_BIN="$ROOT/target/release/fr"
    else
        FR_BIN="$ROOT/target/debug/fr"
    fi
fi
SERVER=$ROOT/scripts/e2e/scripted-services.py

command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing python3" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-tui-studio-perf-XXXXXX")
SESSION="fr-studio-perf-$$"
SERVER_PID=""

cleanup() {
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    if [[ -n "$SERVER_PID" ]]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ "${TUI_SMOKE_KEEP:-0}" != "1" ]]; then
        rm -rf "$WORK"
    else
        echo "kept studio perf workspace: $WORK" >&2
    fi
}
trap cleanup EXIT

python3 "$SERVER" workflow-studio --port-file "$WORK/port" 2>"$WORK/server.log" &
SERVER_PID=$!
for _ in $(seq 1 100); do
    [[ -s "$WORK/port" ]] && break
    sleep 0.05
done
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

tmux new-session -d -s "$SESSION" -x 120 -y 36 "bash --noprofile --norc"
tmux send-keys -t "$SESSION" "cd $WORK/ws" C-m
tmux send-keys -t "$SESSION" \
    "export FR_HOME=$WORK/home FR_PERMISSION_MODE=danger-full-access DEEPSEEK_API_KEY=studio DEEPSEEK_BASE_URL=http://127.0.0.1:$PORT TERM=xterm-256color" C-m
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui >$WORK/stdout.bin; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\\n'" C-m
wait_for "idle"
tmux send-keys -t "$SESSION" "start studio workflow" C-m
wait_for "workflow started"
tmux send-keys -t "$SESSION" "/workflows" C-m
wait_for "Workflow Studio · audit"
wait_for "● running" 400
# Warm up one full scheduler/allocator trim cycle before sampling steady
# load; the thresholds apply to the steady Studio surface, not boot spikes.
sleep 2

FR_PID=$(pgrep -n -f "^$FR_BIN tui" || true)
if [[ -z "$FR_PID" ]]; then
    echo "cannot locate the fr tui process" >&2
    ps -ef | grep -F "$FR_BIN" >&2 || true
    exit 1
fi

python3 - "$FR_PID" "$SESSION" <<'PY'
import json
import os
import subprocess
import sys
import time

pid = int(sys.argv[1])
session = sys.argv[2]
clk = os.sysconf(os.sysconf_names["SC_CLK_TCK"])

def cpu_ticks():
    fields = open(f"/proc/{pid}/stat", encoding="utf-8").read().split()
    return sum(int(value) for value in fields[13:15])

def rss_kb():
    for line in open(f"/proc/{pid}/status", encoding="utf-8"):
        if line.startswith("VmRSS:"):
            return int(line.split()[1])
    return 0

keys = ["2", "1", "3", "Down", "Up", "Down", "j", "k", "f", "1", "Down", "Up"]
start = time.monotonic()
last_key = start - 1.0
samples = []
index = 0
while time.monotonic() - start < 5.0:
    now = time.monotonic()
    if now - last_key >= 0.25:
        subprocess.run(
            ["tmux", "send-keys", "-t", session, keys[index % len(keys)]],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            check=False,
        )
        index += 1
        last_key = now
    time.sleep(0.1)
    now = time.monotonic()
    samples.append((now - start, cpu_ticks(), rss_kb()))

# Peak is evaluated over sliding 500ms windows so HZ=100 jiffy rounding
# does not turn a single scheduler tick into a 10% sample.
peak = 0.0
window = 0.5
for start_index, (start_t, start_ticks, _) in enumerate(samples):
    for end_t, end_ticks, _ in samples[start_index + 1 :]:
        elapsed = end_t - start_t
        if elapsed >= window:
            percent = ((end_ticks - start_ticks) / clk) / elapsed * 100.0
            peak = max(peak, percent)
            break
first_t, first_ticks, _ = samples[0]
last_t, last_ticks, _ = samples[-1]
average = ((last_ticks - first_ticks) / clk) / (last_t - first_t) * 100.0
rss_mb = max(sample[2] for sample in samples) / 1024.0
print(json.dumps({
    "samples": len(samples),
    "cpu_peak_percent": round(peak, 3),
    "cpu_average_percent": round(average, 3),
    "rss_mb": round(rss_mb, 3),
}))
if os.environ.get("FR_STUDIO_PERF_DEBUG"):
    for at, ticks, rss in samples:
        print(f"t={at:.2f}s ticks={ticks} rss={rss / 1024:.1f}MB", flush=True)
if peak >= 15.0 or average >= 5.0 or rss_mb >= 100.0:
    raise SystemExit(
        f"budget exceeded: peak={peak:.2f}% avg={average:.2f}% rss={rss_mb:.2f}MB"
    )
PY

tmux send-keys -t "$SESSION" Escape
sleep 0.3
tmux send-keys -t "$SESSION" C-c
sleep 0.2
tmux send-keys -t "$SESSION" C-c
sleep 0.5
echo "workflow-studio perf: ok"
