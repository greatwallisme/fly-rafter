#!/usr/bin/env bash
# The TUI `/` skill-face smoke (bug.md acceptance): tmux capture-pane over the
# real `fr tui` binary with a real `<FR_HOME>/skills` root and a scripted SSE
# endpoint.
#
# What it proves, end to end (no unit-test shortcuts):
#   1. `/` lists user-invocable skills next to the commands (the 1501 dispatch
#      through the artifact export table).
#   2. A partial prefix narrows the skill rows (the fuzzy gate).
#   3. Selecting a skill row and pressing Enter submits the `/name` line, the
#      agent loop starts a turn, and the request body carries the injected
#      `<skill_content>` block (the pre-step gesture).
#   4. Typing `/demo` by hand behaves the same (the unmatched-command fallback).
#   5. A local command (`/details reasoning off`) still settles locally and
#      never reaches the model.
#
# Requires: target/debug/fr (cargo build --workspace), tmux, python3.
#
# Usage: scripts/e2e/tui-skill-smoke.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
FR_BIN=${FR_BIN:-$ROOT/target/debug/fr}
SERVER=$ROOT/scripts/e2e/scripted-services.py

command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing python3" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-tui-skill-smoke-XXXXXX")
SESSION="fr-tui-skill-smoke-$$"
SERVER_PID=""

cleanup() {
    tmux kill-session -t "$SESSION" 2>/dev/null || true
    if [[ -n "$SERVER_PID" ]]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
    fi
    if [[ "${TUI_SKILL_SMOKE_KEEP:-0}" != "1" ]]; then
        rm -rf "$WORK"
    else
        echo "kept smoke workspace: $WORK" >&2
    fi
}
trap cleanup EXIT

python3 "$SERVER" tui-skill --port-file "$WORK/port" --capture "$WORK/requests.jsonl" \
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
mkdir -p "$WORK/ws" "$WORK/home/skills"

# A real skill root: `<FR_HOME>/skills` is the user-level discovery root.
# TUI_SKILL_SMOKE_HOME lets the probe reuse an operator's own skill tree
# (e.g. ~/.fly-rafter) instead of the synthetic single skill.
if [[ -n "${TUI_SKILL_SMOKE_HOME:-}" ]]; then
    cp -r "$TUI_SKILL_SMOKE_HOME/skills/." "$WORK/home/skills/"
    SKILL_NAME=${TUI_SKILL_SMOKE_NAME:?set TUI_SKILL_SMOKE_NAME with TUI_SKILL_SMOKE_HOME}
    # The prefix narrows the menu; it must be a real subsequence of the name
    # so the fuzzy gate keeps the row.
    SKILL_PREFIX=${TUI_SKILL_SMOKE_PREFIX:-${SKILL_NAME:0:3}}
    SKILL_MARKER=${TUI_SKILL_SMOKE_MARKER:-$SKILL_NAME}
else
    SKILL_NAME=demo
    SKILL_PREFIX=dem
    SKILL_MARKER=DEMO_SKILL_BODY_MARKER
    mkdir -p "$WORK/home/skills/demo"
    cat >"$WORK/home/skills/demo/SKILL.md" <<'SKILL'
---
name: demo
description: demo skill for the `/` smoke probe
---

DEMO_SKILL_BODY_MARKER: follow the demo instructions.
SKILL
fi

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

expect_absent() {
    local pattern=$1
    if snapshot | grep -qF -- "$pattern"; then
        echo "unexpectedly visible: $pattern" >&2
        snapshot >&2
        return 1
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

tmux new-session -d -s "$SESSION" -x 110 -y 34 "bash --noprofile --norc"
tmux send-keys -t "$SESSION" "cd $WORK/ws" C-m
tmux send-keys -t "$SESSION" \
    "export FR_HOME=$WORK/home DEEPSEEK_API_KEY=smoke DEEPSEEK_BASE_URL=http://127.0.0.1:$PORT TERM=xterm-256color" C-m
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui >$WORK/stdout.bin; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\n'" C-m

wait_for "idle"

# 1. A bare `/` must reach every skill by scrolling. The menu is taller than
#    one page (built-in commands + skills), and a fixed first-page view used
#    to hide every skill with no indication they existed. This walks the
#    selection past the command block and requires the skill row to appear.
tmux send-keys -t "$SESSION" "/"
sleep 0.6
expect_visible "/clear"
for _ in $(seq 1 40); do
    if snapshot | grep -qF -- "> /${SKILL_NAME}"; then
        break
    fi
    tmux send-keys -t "$SESSION" Down
    sleep 0.12
done
if ! snapshot | grep -qF -- "/${SKILL_NAME}"; then
    echo "the bare / menu never scrolled to /${SKILL_NAME}" >&2
    snapshot >&2
    exit 1
fi
tmux send-keys -t "$SESSION" C-u

# 2. A partial prefix narrows the rows to the skill.
tmux send-keys -t "$SESSION" "/${SKILL_PREFIX}"
sleep 0.6
expect_visible "/${SKILL_NAME}"
tmux send-keys -t "$SESSION" C-u

# 3. Pick the row and submit: the turn starts and the request carries the
#    skill body.
tmux send-keys -t "$SESSION" "/${SKILL_PREFIX}"
sleep 0.6
tmux send-keys -t "$SESSION" Tab
sleep 0.2
tmux send-keys -t "$SESSION" Enter
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "acknowledged" 400
if ! grep -qF "${SKILL_MARKER}" "$WORK/requests.jsonl"; then
    echo "the selected skill body never reached the model request" >&2
    tail -c 2000 "$WORK/requests.jsonl" >&2 || true
    exit 1
fi

# 4. The hand-typed path behaves the same (the unmatched-command fallback).
#    The first turn must settle before the next submit, or the second
#    message is spliced into a turn that already closed.
wait_for "acknowledged" 400
tmux send-keys -t "$SESSION" C-u
tmux send-keys -t "$SESSION" "/${SKILL_NAME} typed by hand"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
# Two injected bodies means the hand-typed line also reached the model with
# its skill; a fixed sleep could race the settle.
for _ in $(seq 1 400); do
    [[ $(grep -cF "${SKILL_MARKER}" "$WORK/requests.jsonl") -ge 2 ]] && break
    sleep 0.1
done
expect_absent "Unknown command"
if [[ $(grep -cF "${SKILL_MARKER}" "$WORK/requests.jsonl") -lt 2 ]]; then
    echo "the hand-typed skill line never started a turn" >&2
    tail -c 2000 "$WORK/requests.jsonl" >&2 || true
    exit 1
fi

# 5. A local command still settles locally.
tmux send-keys -t "$SESSION" C-u
tmux send-keys -t "$SESSION" "/details reasoning off"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Reasoning blocks hidden."
expect_absent "Unknown command"

# 5b. `/tree` is advertised in the slash menu (the local command table joins
#     the service rows) and opens the session tree overlay.
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/tree"
sleep 0.6
expect_visible "lineage tree"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/tree"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Session tree"
tmux send-keys -t "$SESSION" Escape
sleep 0.2
expect_absent "Session tree"

# 6. Clean exit and terminal restoration.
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
assert_runtime_logs_clean "$WORK/home"
if [[ -s "$WORK/stdout.bin" ]]; then
    echo "the TUI wrote to stdout" >&2
    cat "$WORK/stdout.bin" >&2
    exit 1
fi

echo "tui-skill-smoke ok"
