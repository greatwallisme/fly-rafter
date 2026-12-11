#!/usr/bin/env bash
# P2 terminal-page tmux smoke: `/terminal new` under the danger-full-access
# mode (the terminal backend is sandbox-confined; workspace-write refuses
# the PTY device), attach, type one command, observe output, detach, exit.
#
# Requires: target/debug/fr (cargo build --workspace), tmux.
# Usage: scripts/tui-terminal-smoke.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FR_BIN=${FR_BIN:-$ROOT/target/debug/fr}
command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-tui-term-XXXXXX")
SESSION="fr-tui-term-$$"
cleanup() {
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    if [[ "${TUI_SMOKE_KEEP:-0}" != "1" ]]; then
        rm -rf "$WORK"
    else
        echo "kept smoke workspace: $WORK" >&2
    fi
}
trap cleanup EXIT
mkdir -p "$WORK/home" "$WORK/ws"

snapshot() { tmux capture-pane -p -t "$SESSION" 2>/dev/null || true; }
wait_for() {
    local pattern=$1 tries=${2:-200}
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
    "export FR_HOME=$WORK/home FR_PERMISSION_MODE=danger-full-access TERM=xterm-256color" C-m
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\n'" C-m

wait_for "idle"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/terminal new"
sleep 0.2
tmux send-keys -t "$SESSION" Enter
wait_for "Shells"
tmux send-keys -t "$SESSION" Enter
wait_for "Terminal ·"
tmux send-keys -t "$SESSION" "echo tui-term"
sleep 0.2
tmux send-keys -t "$SESSION" Enter
wait_for "tui-term"
tmux send-keys -t "$SESSION" Escape
sleep 0.2
tmux send-keys -t "$SESSION" C-c
sleep 0.2
tmux send-keys -t "$SESSION" C-c
for _ in $(seq 1 100); do
    [[ -s "$WORK/exit.code" ]] && break
    sleep 0.1
done
[[ "$(cat "$WORK/exit.code" 2>/dev/null || echo missing)" == "0" ]] || {
    echo "the terminal TUI exited non-zero" >&2
    snapshot >&2
    exit 1
}
wait_for "TTY_RESTORED"
echo "tui terminal smoke: ok"
