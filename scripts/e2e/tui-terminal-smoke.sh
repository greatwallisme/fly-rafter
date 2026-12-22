#!/usr/bin/env bash
# P2 terminal-page tmux smoke: `/terminal new` under the danger-full-access
# mode (the terminal backend is sandbox-confined; workspace-write refuses
# the PTY device), attach, exercise line editing/backspace, screen clearing,
# resize propagation, Ctrl+C delivery, detach, and clean exit.
#
# Requires: target/debug/fr (cargo build --workspace), tmux.
# Usage: scripts/e2e/tui-terminal-smoke.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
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
wait_for_count() {
    local pattern=$1 count=$2 tries=${3:-200}
    for _ in $(seq 1 "$tries"); do
        if (( $(snapshot | grep -cF -- "$pattern" || true) >= count )); then
            return 0
        fi
        sleep 0.1
    done
    echo "timed out waiting for $count occurrences of: $pattern" >&2
    snapshot >&2
    return 1
}
assert_absent() {
    local pattern=$1 message=$2
    if snapshot | grep -qF -- "$pattern"; then
        echo "$message" >&2
        snapshot >&2
        exit 1
    fi
}


assert_runtime_logs_clean() {
    local log_root=$1
    local logs=()
    shopt -s nullglob
    logs=("$log_root"/logs/*.log)
    shopt -u nullglob
    if [ "${#logs[@]}" -eq 0 ]; then
        echo "no runtime log found under $log_root/logs" >&2
        exit 1
    fi
    local bad='reentrancy_cycle|route image pricing answered|session event decode failed|output exceeds the [0-9]+ byte ABI reply ceiling|shape-dispatch-log payload is not valid|schedule: reminders .* were not acknowledged|no configurable plugin entry|missing field `(message|sub_call_id)`'
    local hits
    if hits=$(grep -HnE "$bad" "${logs[@]}" 2>/dev/null); then
        echo "runtime log contains forbidden error signatures:" >&2
        echo "$hits" >&2
        exit 1
    fi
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
wait_for "fr>"
wait_for "esc detach"

# Line editing: the shell deletes the suffix, and the rendered screen must
# show the edited line rather than appending stale characters.
tmux send-keys -t "$SESSION" "echo tui-XED"
sleep 0.3
tmux send-keys -t "$SESSION" BSpace BSpace BSpace
sleep 0.3
tmux send-keys -t "$SESSION" "OK"
wait_for "echo tui-OK"
assert_absent "XED" "backspace did not remove the stale text from the rendered terminal"
tmux send-keys -t "$SESSION" Enter
wait_for_count "tui-OK" 2

# Cursor-addressed screen output (clear) must replace the old viewport.
# The echoed command spells the expression, not its expansion, so the marker
# below appears only once the command has actually run.
tmux send-keys -t "$SESSION" "clear; echo SCREEN-\$((40+2))-OK"
sleep 0.2
tmux send-keys -t "$SESSION" Enter
wait_for "SCREEN-42-OK"
assert_absent "tui-OK" "clear did not repaint the terminal viewport"

# Window resize must propagate to the PTY and keep the shell responsive.
tmux resize-window -t "$SESSION" -x 120 -y 36
sleep 0.5
tmux send-keys -t "$SESSION" "echo RESIZE-OK"
sleep 0.2
tmux send-keys -t "$SESSION" Enter
wait_for_count "RESIZE-OK" 2

# Ctrl+C is forwarded as 0x03 to the child process (not consumed locally).
tmux send-keys -t "$SESSION" "sleep 30"
sleep 0.2
tmux send-keys -t "$SESSION" Enter
sleep 0.3
tmux send-keys -t "$SESSION" C-c
sleep 0.4
tmux send-keys -t "$SESSION" "echo CTRL-C-OK"
sleep 0.2
tmux send-keys -t "$SESSION" Enter
wait_for_count "CTRL-C-OK" 2

tmux send-keys -t "$SESSION" C-]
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
assert_runtime_logs_clean "$WORK/home"
echo "tui terminal smoke: ok"
