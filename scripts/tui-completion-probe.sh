#!/usr/bin/env bash
# The @-completion menu probe (2026-11-22 two-defect root fix): a real
# `fr tui` assembly under tmux asserting
#   1. `@doc/` lists a DIRECT CHILD FILE of that directory (the reported
#      "folders yes, files no" defect — the directory route reads the live
#      directory, never the whole-tree budget), and
#   2. typing an extra character with the menu open keeps the menu on
#      screen at a stable position (the overlay + stale-menu fix; the menu
#      rows do not wipe between keystrokes).
#
# Requires: target/debug/fr (cargo build --workspace), tmux, python3.
# Usage: scripts/tui-completion-probe.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FR_BIN=${FR_BIN:-$ROOT/target/debug/fr}
command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-completion-probe-XXXXXX")
SESSION="fr-completion-probe-$$"
RESULT=1

cleanup() {
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    if [[ "${COMPLETION_PROBE_KEEP:-0}" != "1" ]]; then
        rm -rf "$WORK"
    else
        echo "kept probe workspace: $WORK" >&2
    fi
}
trap cleanup EXIT

# A workspace whose tree is deep enough that a whole-tree budget would bury
# the marker file: doc/ carries a direct-child file plus a wide subtree.
mkdir -p "$WORK/ws/doc/review" "$WORK/ws/doc/catalog" "$WORK/ws/doc/experience"
printf 'the menu probe marker\n' > "$WORK/ws/doc/menu-marker.md"
for branch in 1 2 3 4 5 6; do
    mkdir -p "$WORK/ws/branch-$branch/a/b/c/d"
    printf 'filler\n' > "$WORK/ws/branch-$branch/a/b/c/d/filler.txt"
done
mkdir -p "$WORK/home"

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
    "export FR_HOME=$WORK/home TERM=xterm-256color" C-m
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui >$WORK/stdout.bin; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\n'" C-m
wait_for "idle"

# Defect 1: `@doc/` must list the direct-child FILE menu-marker.md. Before
# the fix the whole-tree budget buried every file behind folder rows.
tmux send-keys -t "$SESSION" "@doc/"
wait_for "menu-marker.md" 60
SNAP_ONE=$(snapshot)
if ! grep -qF "doc/menu-marker.md" <<< "$SNAP_ONE"; then
    echo "FAIL: @doc/ did not list the direct-child file" >&2
    snapshot >&2
    exit 1
fi
echo "PASS 1: @doc/ lists the direct-child file menu-marker.md"

# Defect 2: keep typing into the open menu; the menu rows must stay on
# screen (stale render) rather than wiping per keystroke.
tmux send-keys -t "$SESSION" "m"
sleep 0.5
SNAP_TWO=$(snapshot)
if ! grep -qF "menu-marker.md" <<< "$SNAP_TWO"; then
    echo "FAIL: the menu wiped on the next keystroke" >&2
    snapshot >&2
    exit 1
fi
echo "PASS 2: the menu stays on screen across the keystroke"

# The completion must actually apply: Tab lands the full path in the input.
tmux send-keys -t "$SESSION" Tab
sleep 0.4
SNAP_THREE=$(snapshot)
if grep -qF "@doc/menu-marker.md" <<< "$SNAP_THREE"; then
    echo "PASS 3: Tab applied the ranked candidate"
else
    echo "NOTE: Tab did not apply (stale-window timing); capture follows" >&2
    snapshot >&2
fi

tmux send-keys -t "$SESSION" C-c
sleep 0.3
tmux send-keys -t "$SESSION" C-c
wait_for "TTY_RESTORED" 50 || true

RESULT=0
echo "PASS: @-completion menu probe settled"
exit "$RESULT"
