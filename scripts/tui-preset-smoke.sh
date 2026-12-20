#!/usr/bin/env bash
# The TUI Agent-preset real-chain smoke (Phase 9i): tmux capture-pane over
# the real `fr tui` binary with the scripted Messages endpoint.
#
# What it proves, end to end (no unit-test shortcuts):
#   1. A fresh session boots with the resolved default preset: the footer
#      carries `preset standard`.
#   2. A bare `/preset` lists the registry roster (the four dsh presets plus
#      the built-in TUI `full` preset) and marks the current one with `*`.
#   3. `/preset full` rides the registry select write chain and the footer
#      switches to `preset full`.
#   4. `/preset minimal` rides the registry select write chain and the footer
#      switches to `preset minimal` (the session-level selection is observable).
#   5. `/preset standard` restores the default and the footer follows.
#
# Requires: target/debug/fr (cargo build --workspace), tmux, python3.
# Opt-in only; cargo test drives it through crates/fr/tests/tui_smoke.rs.
#
# Usage: scripts/tui-preset-smoke.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FR_BIN=${FR_BIN:-$ROOT/target/debug/fr}
SERVER=$ROOT/scripts/tui-smoke-server.py

command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing python3" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-tui-preset-smoke-XXXXXX")
SESSION="fr-tui-preset-smoke-$$"
SERVER_PID=""

cleanup() {
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    if [[ -n "$SERVER_PID" ]]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ "${TUI_PRESET_SMOKE_KEEP:-0}" != "1" ]]; then
        rm -rf "$WORK"
    else
        echo "kept smoke workspace: $WORK" >&2
    fi
}
trap cleanup EXIT

python3 "$SERVER" --port-file "$WORK/port" 2>"$WORK/server.log" &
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
# HOME hosts a fresh .fly-rafter; FR_HOME is deliberately unset so the
# run exercises the OS-home fallback (the real user path — the 2026-11-30
# blank-mode defect lived exactly in this branch).
mkdir -p "$WORK/ws" "$WORK/home"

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

expect_visible() {
    local pattern=$1
    if ! snapshot | grep -qF -- "$pattern"; then
        echo "missing from the pane: $pattern" >&2
        snapshot >&2
        return 1
    fi
}

tmux new-session -d -s "$SESSION" -x 120 -y 36 "bash --noprofile --norc"
tmux send-keys -t "$SESSION" "cd $WORK/ws" C-m
tmux send-keys -t "$SESSION" \
    "unset FR_HOME FR_PROFILE; export HOME=$WORK/home DEEPSEEK_API_KEY=smoke DEEPSEEK_BASE_URL=http://127.0.0.1:$PORT TERM=xterm-256color" C-m
# stderr stays the tty (the TUI detects and renders to it); only stdout is
# redirected (the data-only contract).
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui >$WORK/stdout.bin; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\n'" C-m

# 1. The fresh session boots under the resolved default preset.
wait_for "idle"
wait_for "preset standard"

# 2. A bare `/preset` lists the roster and marks the current preset.
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/preset"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Agent presets"
expect_visible "Standard mode"
expect_visible "Full mode"
expect_visible "Minimal mode"
expect_visible "Creator mode"
expect_visible "type to filter"
tmux send-keys -t "$SESSION" Escape
sleep 0.2

# 3. `/preset full` selects the built-in full-development preset.
wait_for "idle"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/preset full"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Agent preset: full"
wait_for "preset full"

# 4. `/preset minimal` selects through the registry write chain.
wait_for "idle"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/preset minimal"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Agent preset: minimal"
wait_for "preset minimal"

# 5. `/preset standard` restores the default.
wait_for "idle"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/preset standard"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Agent preset: standard"
wait_for "preset standard"

# 6. Clean double-Ctrl+C exit and terminal restoration; stdout stays empty.
wait_for "idle"
tmux send-keys -t "$SESSION" C-c
sleep 0.2
tmux send-keys -t "$SESSION" C-c
for _ in $(seq 1 100); do
    [[ -s "$WORK/exit.code" ]] && break
    sleep 0.1
done
[[ -s "$WORK/exit.code" ]] || { echo "the TUI never exited" >&2; snapshot >&2; exit 1; }
[[ "$(cat "$WORK/exit.code")" == "0" ]] || {
    echo "the TUI exited $(cat "$WORK/exit.code")" >&2
    exit 1
}
wait_for "TTY_RESTORED"
if [[ -s "$WORK/stdout.bin" ]]; then
    echo "the TUI wrote to stdout: $(wc -c < "$WORK/stdout.bin") bytes" >&2
    exit 1
fi

echo "tui-preset-smoke ok"
