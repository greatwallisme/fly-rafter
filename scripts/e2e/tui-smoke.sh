#!/usr/bin/env bash
# M2 TUI acceptance 4 (PRD 18.2 / 20): tmux capture-pane smoke over the real
# `fr tui` binary and a scripted Messages SSE endpoint. Covers the
# ask_user_question digits, the approval card y/a/n with the session
# allowlist prefix skip, the streaming markdown table holdback, the adopted
# session's backfill plus followup turn (the resume-route root fix), the P2
# read-only `/plugins` `/config` `/mcp` / `/key` / `/changes` probes, a clean
# double-Ctrl+C exit, the empty stdout stream, and terminal restoration.
#
# Requires: target/debug/fr (cargo build --workspace), tmux, python3.
# Opt-in only; cargo test drives it through crates/fr/tests/tui_smoke.rs.
#
# Usage: scripts/e2e/tui-smoke.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
FR_BIN=${FR_BIN:-$ROOT/target/debug/fr}
SERVER=$ROOT/scripts/e2e/scripted-services.py

command -v tmux >/dev/null || { echo "missing tmux" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing python3" >&2; exit 2; }
[[ -x "$FR_BIN" ]] || { echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2; exit 2; }

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-tui-smoke-XXXXXX")
SESSION="fr-tui-smoke-$$"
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
        echo "kept smoke workspace: $WORK" >&2
    fi
}
trap cleanup EXIT

python3 "$SERVER" tui-smoke --port-file "$WORK/port" 2>"$WORK/server.log" &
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
    tmux capture-pane -p -S -200 -t "$SESSION" >"$WORK/pane-dump.txt" 2>/dev/null || true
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

tmux new-session -d -s "$SESSION" -x 100 -y 32 "bash --noprofile --norc"
tmux send-keys -t "$SESSION" "cd $WORK/ws" C-m
tmux send-keys -t "$SESSION" \
    "export FR_HOME=$WORK/home DEEPSEEK_API_KEY=smoke DEEPSEEK_BASE_URL=http://127.0.0.1:$PORT TERM=xterm-256color" C-m
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui >$WORK/stdout.bin; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\n'" C-m

# 1. The first prompt starts the turn; the scripted model then asks the
#    question. The full-screen dialog carries 1-9 digits and Other.
wait_for "idle"
tmux send-keys -t "$SESSION" "run the TUI smoke scenario" C-m
wait_for "AskUserQuestion"
expect_visible "Pick a color"
expect_visible "1. Red"
expect_visible "2. Blue"
expect_visible "Other"
tmux send-keys -t "$SESSION" "1"

# 2. Approval y: the card meta and the three verbatim options.
wait_for "echo smoke-one"
expect_visible "Yes, proceed (y)"
expect_visible "Yes, and don't ask again this session (a)"
expect_visible "No, don't run it (n)"
expect_visible "tool: bash"
tmux send-keys -t "$SESSION" "y"

# 3. Approval a: the command enters the session allowlist.
wait_for "echo smoke-two"
expect_absent "echo smoke-two --more"
tmux send-keys -t "$SESSION" "a"

# 4. The prefix command is auto-allowed (no card); the next distinct command
#    asks, which proves the allowlist skip without a key press.
wait_for "printf smoke-denied"
tmux send-keys -t "$SESSION" "n"

# 5. Streaming markdown holdback: the half table is withheld, then appears
#    once the closing chunk arrives.
wait_for "Here is the table:"
expect_absent "half | table"
wait_for "All done."
expect_visible "half"
expect_visible "a"

# 5b. Content-area noise audit (2026-11-10 ruling): the pane never shows
#     foreign stderr diagnostics, and injected context renders as the dim
#     context card — never as a user prompt line.
expect_absent "spill-local:"
expect_absent "Current runtime context"
# The runtime-context snapshot sits above the later time-context reading
# and tool cards, so it can be one viewport up at the bottom-follow edge.
tmux send-keys -t "$SESSION" PageUp
wait_for "Context · runtime-context"
tmux send-keys -t "$SESSION" C-End

# 5c. The /plan probe (2026-11-12 projection-registration wiring): the
#     plan-mode SET rides the turnBoundary STATE_OF cold read, whose fold
#     call lands on the agent-loop's fold endpoint. Before the registration
#     existed this exact step failed fail-closed with "plan-mode requires
#     the turnBoundary session projection". Ctrl+U first: every probe here
#     starts from a clean line.
wait_for "idle"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/plan"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Plan mode on. Use /plan off to leave."
expect_absent "plan-mode requires"

# 5d. The /details probe (2026-11-12 reasoning display): the local
#     command settles on the UI thread — toggle off, the verbatim
#     notice, the unknown-argument usage error, then toggle back on.
wait_for "idle"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/details reasoning off"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Reasoning blocks hidden."
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/details collapsed"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for 'Unknown /details argument "collapsed".'
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/details reasoning on"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Reasoning blocks shown."

# 5d-bis. The P0/P1 command face (2026-12-11 TUI gaps):
#     /status, /model, /resume, /schedule, /queue, /rename, /pin and
#     /attach all settle locally against the real composed services.
#     Each probe starts from a clean line (Ctrl+U).
printf 'attach me\n' >"$WORK/ws/smoke.txt"
wait_for "idle"
for probe in \
    "/status|plan mode" \
    "/model deepseek-official/deepseek-flash|Model route: deepseek-official/deepseek-flash" \
    "/schedule|No active reminders for this session." \
    "/queue|The queue is empty." \
    "/plan show|No submitted plan is in this session." \
    "/rename smoke title|Session title: smoke title" \
    "/pin|Session pinned." \
    "/archive|Session archived." \
    "/unarchive|Session restored from the archive."
do
    line=${probe%%|*}
    expected=${probe#*|}
    tmux send-keys -t "$SESSION" C-u
    sleep 0.2
    tmux send-keys -t "$SESSION" "$line"
    sleep 0.3
    tmux send-keys -t "$SESSION" Enter
    wait_for "$expected"
done

# 5d-ter. The picker face: bare commands must open a navigable overlay,
#     never ask the operator to type an opaque id. Escape cancels, Enter
#     applies, and the editor is never polluted by picker keystrokes.
#     `/resume` with only the current live session is the honest empty
#     notice (the current session is deliberately not resumable).
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/resume"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "No stored sessions in"

# `/model` opens the model picker; Esc cancels without changing the route.
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/model"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Select a model route"
wait_for "enter confirm"
tmux send-keys -t "$SESSION" Escape
sleep 0.2
expect_absent "Select a model route"

# `/fork` opens the checkpoint picker; the end row is the pre-selected
# default (Enter would fork at the end, Esc cancels without forking).
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/fork"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Fork at a durable point"
wait_for "Fork at the end"
tmux send-keys -t "$SESSION" Escape
sleep 0.2
expect_absent "Fork at a durable point"

# `/files` opens the browser; typing filters the row list, Esc closes.
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/files"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Files ·"
wait_for "smoke.txt"
tmux send-keys -t "$SESSION" "smoke"
wait_for "1 of 1"
tmux send-keys -t "$SESSION" Escape
sleep 0.2
expect_absent "Files ·"

# `/attach` uses the same browser; Enter writes the `@` mention to the
# draft (not a send). The direct `/attach <path>` form still works.
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/attach"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Attach a file ·"
tmux send-keys -t "$SESSION" "smoke"
wait_for "1 of 1"
tmux send-keys -t "$SESSION" Enter
wait_for "Added @smoke.txt to the prompt"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/attach smoke.txt"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "Added @smoke.txt to the prompt"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "/files read smoke.txt"
sleep 0.3
tmux send-keys -t "$SESSION" Enter
wait_for "File ·"
wait_for "attach me"
tmux send-keys -t "$SESSION" q
sleep 0.2

# 5d2. P2 management probes: the read-only inventory/config/MCP faces, the
#      masked credential prompt, and the empty changes notice. Each starts
#      from a clean input line. The terminal attach is its own script
#      (`tui-terminal-smoke.sh`) because it needs danger-full-access.
wait_for "idle"
for probe in "/plugins" "/config" "/mcp" "/key" "/changes"; do
    tmux send-keys -t "$SESSION" C-u
    sleep 0.2
    tmux send-keys -t "$SESSION" "$probe"
    sleep 0.2
    tmux send-keys -t "$SESSION" Enter
    sleep 0.4
    case "$probe" in
        /plugins) wait_for "No plugin rows are available" ;;
        /config) wait_for "Settings namespaces" ;;
        /mcp) wait_for "No MCP servers" ;;
        /key) wait_for "Provider credentials" ;;
        /changes) wait_for "No workspace changes" ;;
    esac
    tmux send-keys -t "$SESSION" Escape
    sleep 0.2
done
# 5e. The adopted-session backfill probe (2026-11-13 session restore): two
#     headless runs persist a session log; a third TUI run adopts it via
#     --session-id and must render the persisted transcript on the first
#     frame, before any new prompt.
wait_for "idle"
tmux send-keys -t "$SESSION" C-c
sleep 0.2
tmux send-keys -t "$SESSION" C-c
for _ in $(seq 1 100); do
    [[ -s "$WORK/exit.code" ]] && break
    sleep 0.1
done
[[ -s "$WORK/exit.code" ]] || { echo "the pre-backfill TUI never exited" >&2; snapshot >&2; exit 1; }
wait_for "TTY_RESTORED"
: >"$WORK/exit.code"
# The seed runs and the adopt run share the smoke FR_HOME; the baked
# chain (FR_HOME plus `sessions`) resolves both sides to the same root.
( cd "$WORK/ws" && \
  FR_HOME="$WORK/home" \
  DEEPSEEK_API_KEY=smoke DEEPSEEK_BASE_URL="http://127.0.0.1:$PORT" \
  "$FR_BIN" headless --json "say one" >"$WORK/adopt1.out" 2>"$WORK/adopt1.log" ) || true
# A failed scripted turn still leaves a durable log; the seed only needs
# the persisted transcript the adopt run replays.
FIRST_OUT=$(cat "$WORK/adopt1.out")
ADOPT_ID=$(printf '%s' "$FIRST_OUT" | grep -oE 'session-[0-9a-f-]+' | head -1 || true)
[[ -n "$ADOPT_ID" ]] || {
    echo "could not capture the seeded session id from: $FIRST_OUT" >&2
    cat "$WORK/adopt1.log" >&2 || true
    exit 1
}
( cd "$WORK/ws" && \
  FR_HOME="$WORK/home" \
  DEEPSEEK_API_KEY=smoke DEEPSEEK_BASE_URL="http://127.0.0.1:$PORT" \
  "$FR_BIN" headless --json "say two" --session-id "$ADOPT_ID" >"$WORK/adopt2.out" 2>"$WORK/adopt2.log" ) || true
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui --session-id $ADOPT_ID >$WORK/adopt-stdout.bin; echo \$? >$WORK/adopt-exit.code ); printf 'ADOPT_RESTORED\n'" C-m
wait_for "say one"
expect_visible "say two"
if [[ -s "$WORK/adopt-exit.code" ]]; then
    echo "the adopted TUI exited before the probe finished: $(cat "$WORK/adopt-exit.code")" >&2
    snapshot >&2
    exit 1
fi
# 5f. The adopted session accepts a new prompt (Phase 38 root fix): the
#     resume carried the configured route, so the followup starts a real
#     turn. Before the fix the footer stayed on `1 queued` and the
#     scripted endpoint received no request.
wait_for "idle"
tmux send-keys -t "$SESSION" C-u
sleep 0.2
tmux send-keys -t "$SESSION" "adopt followup after resume" C-m
wait_for "adopt followup answered"
expect_absent "queued ·"
tmux send-keys -t "$SESSION" C-c
sleep 0.2
tmux send-keys -t "$SESSION" C-c
for _ in $(seq 1 100); do
    [[ -s "$WORK/adopt-exit.code" ]] && break
    sleep 0.1
done
[[ "$(cat "$WORK/adopt-exit.code" 2>/dev/null || echo missing)" == "0" ]] || {
    echo "the adopted TUI exited non-zero" >&2
    snapshot >&2
    exit 1
}
wait_for "ADOPT_RESTORED"
if [[ -s "$WORK/adopt-stdout.bin" ]]; then
    echo "the adopted TUI wrote to stdout: $(wc -c < "$WORK/adopt-stdout.bin") bytes" >&2
    exit 1
fi
# Re-enter the fresh-session loop for the exit-anchor step below.
tmux send-keys -t "$SESSION" \
    "( $FR_BIN tui >$WORK/stdout.bin; echo \$? >$WORK/exit.code ); printf 'TTY_RESTORED\n'" C-m
wait_for "idle"

# 6. Idle double Ctrl+C exits with code 0 and restores the terminal; stdout
#    stays data-only for the whole run. The exit anchor is the exit-code
#    file: LeaveAlternateScreen restores the main screen (and the launcher
#    echo) before the host teardown finishes, so pane text is not an exit
#    signal.
wait_for "idle"
tmux send-keys -t "$SESSION" C-c
sleep 0.2
tmux send-keys -t "$SESSION" C-c
for _ in $(seq 1 100); do
    [[ -s "$WORK/exit.code" ]] && break
    sleep 0.1
done
if [[ ! -s "$WORK/exit.code" ]]; then
    echo "the TUI never wrote its exit code" >&2
    snapshot >&2
    exit 1
fi
wait_for "TTY_RESTORED"
assert_runtime_logs_clean "$WORK/home"

if [[ "$(cat "$WORK/exit.code" 2>/dev/null || echo missing)" != "0" ]]; then
    echo "the TUI exited non-zero: $(cat "$WORK/exit.code" 2>/dev/null || echo missing)" >&2
    snapshot >&2
    exit 1
fi
if [[ -s "$WORK/stdout.bin" ]]; then
    echo "the TUI wrote to stdout: $(wc -c < "$WORK/stdout.bin") bytes" >&2
    exit 1
fi

echo "tui smoke: ok"
