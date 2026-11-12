#!/usr/bin/env bash
# Real-LLM smoke scenario: one fixed task over a temporary workspace that
# covers fs/search/bash tools, MCP, and compaction, run against DeepSeek's
# three API formats with the same DEEPSEEK_API_KEY.
#
# Requires: target/debug/fr (cargo build --workspace), python3, zstd,
# DEEPSEEK_API_KEY. Opt-in only; never part of cargo test.
#
# Usage:
#   DEEPSEEK_API_KEY=... scripts/smoke-real-llm.sh
#   SMOKE_PROVIDERS=deepseek scripts/smoke-real-llm.sh
#   SMOKE_KEEP=1 DEEPSEEK_API_KEY=... scripts/smoke-real-llm.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FR_BIN=${FR_BIN:-$ROOT/target/debug/fr}
MCP_SERVER=$ROOT/scripts/smoke-mcp-server.py
CHECKER=$ROOT/scripts/smoke-check.py
PROVIDERS=${SMOKE_PROVIDERS:-"deepseek openai anthropic"}

TASK='审计当前项目：1) 用 grep 或 glob 找出所有 TODO 与 FIXME 并计数；2) 读取 README.md 与 src 下至少两个文件并概括；3) 用 bash 执行 wc -c data/large.log 与 sha256sum data/large.log；4) 调用 MCP 工具 echo 回显 "smoke-ok"；5) 读取 data/large.log 并提炼错误码分布；6) 把结论写入 REPORT.md（含 TODO 计数、错误码分布、文件校验和）。'

if [[ ! -x "$FR_BIN" ]]; then
    echo "missing fr binary at $FR_BIN; run: cargo build --workspace" >&2
    exit 2
fi
if [[ -z "${DEEPSEEK_API_KEY:-}" ]]; then
    echo "DEEPSEEK_API_KEY is required (same key works for all three formats)" >&2
    exit 2
fi
for tool in python3 zstd; do
    command -v "$tool" >/dev/null || { echo "missing $tool" >&2; exit 2; }
done

WORK=$(mktemp -d "${TMPDIR:-/tmp}/fr-smoke-XXXXXX")
echo "smoke workspace: $WORK"
if [[ "${SMOKE_KEEP:-0}" != "1" ]]; then
    trap 'rm -rf "$WORK"' EXIT
fi

make_workspace() {
    local ws=$1
    mkdir -p "$ws/src" "$ws/data"
    cat > "$ws/README.md" <<'EOF'
# Smoke Audit Target

A tiny repository used by the real-LLM smoke scenario.

- src/a.js and src/b.js hold JavaScript helpers.
- src/c.rs, src/d.rs hold Rust helpers.
- data/large.log holds a synthetic service log with error codes.
EOF
    local file
    for file in a.js b.js e.js f.js; do
        cat > "$ws/src/$file" <<EOF
// TODO: tighten the $file helper
// FIXME: the $file retry budget is a placeholder
export function helper_${file//./_}() {
  return "ok";
}
EOF
    done
    for file in c.rs d.rs; do
        cat > "$ws/src/$file" <<EOF
// TODO: cover the $file edge cases
// FIXME: replace the $file fallback
pub fn helper() -> &'static str {
    "ok"
}
EOF
    done
    python3 - "$ws/data/large.log" <<'PY'
import sys

path = sys.argv[1]
codes = ["E100", "E200", "E300", "E400", "E500"]
with open(path, "w", encoding="utf-8") as handle:
    for index in range(600):
        code = codes[index % len(codes)]
        handle.write(
            f"2026-11-09T12:{index % 60:02d}:00Z level=error code={code} "
            f"request=req-{index:04d} message= synthetic failure for the smoke audit\n"
        )
PY
}

write_patch() {
    local provider=$1
    local home=$2
    local mcp_log=$3
    {
        case "$provider" in
            deepseek)
                cat <<'EOF'
- id: llm-primary
  config:
    provider: deepseek-official
    model: deepseek-flash
    defaultContextWindow: 131072
EOF
                ;;
            openai)
                cat <<'EOF'
- id: llm-primary
  config:
    provider: openai
    model: deepseek-flash
- id: llm-openai
  config:
    providers:
      openai:
        api: openai-completions
        base-url: https://api.deepseek.com
        api-key-env: DEEPSEEK_API_KEY
        models:
          - id: deepseek-flash
            contextWindow: 131072
EOF
                ;;
            anthropic)
                cat <<'EOF'
- id: llm-primary
  config:
    provider: anthropic
    model: deepseek-flash
- id: llm-anthropic
  config:
    providers:
      anthropic:
        api: anthropic-messages
        base-url: https://api.deepseek.com/anthropic
        api-key-env: DEEPSEEK_API_KEY
        models:
          - id: deepseek-flash
            contextWindow: 131072
EOF
                ;;
            *)
                echo "unknown provider $provider" >&2
                return 1
                ;;
        esac
        cat <<EOF
- id: compaction
  config:
    threshold-ratio: 0.15
    headroom-tokens: 4096
    max-tokens: 4096
    auto: true
    compaction-retries: 1
- insert:
    - id: mcp-demo
      name: fr-mcp
      config:
        transport: stdio
        server-name: demo
        command: python3
        args:
          - "$MCP_SERVER"
          - "$mcp_log"
EOF
    } > "$home/fr.patch.yml"
}

failed=0
for provider in $PROVIDERS; do
    home="$WORK/home-$provider"
    ws="$WORK/ws-$provider"
    mkdir -p "$home"
    make_workspace "$ws"
    mcp_log="$home/mcp.log"
    write_patch "$provider" "$home" "$mcp_log"
    echo "=== $provider ==="
    if [[ "${SMOKE_DRY_RUN:-0}" == "1" ]]; then
        if ! ( cd "$ws" && FR_HOME="$home" "$FR_BIN" dump-config --profile headless >"$home/dump.yml" 2>"$home/dump.err" ); then
            echo "FAIL $provider: the generated patch does not compile" >&2
            cat "$home/dump.err" >&2 || true
            failed=1
            continue
        fi
        echo "DRY-RUN OK $provider"
        continue
    fi
    set +e
    (
        cd "$ws"
        FR_HOME="$home" FR_LOG=warn "$FR_BIN" headless --json "$TASK" \
            >"$home/stdout.jsonl" 2>"$home/stderr.log"
    )
    code=$?
    set -e
    session=$(find "$home/sessions" -name 'session.v4.jsonl.zstd' -o -name 'session.v4.jsonl' 2>/dev/null | sort | tail -1)
    if [[ -z "$session" ]]; then
        echo "FAIL $provider: no session log under $home/sessions (exit $code)" >&2
        tail -20 "$home/stderr.log" >&2 || true
        failed=1
        continue
    fi
    if python3 "$CHECKER" \
        --provider "$provider" \
        --session "$session" \
        --workspace "$ws" \
        --mcp-log "$mcp_log" \
        --stderr "$home/stderr.log"; then
        echo "PASS $provider"
    else
        echo "FAIL $provider (artifacts under $home)" >&2
        failed=1
    fi
done

if [[ "$failed" -ne 0 ]]; then
    if [[ "${FR_SMOKE_KEEP:-0}" == "1" ]]; then
        echo "smoke failed; workspace kept at $WORK" >&2
        trap - EXIT
    else
        echo "smoke failed (artifacts deleted; set FR_SMOKE_KEEP=1 to keep $WORK)" >&2
    fi
    exit 1
fi
echo "smoke passed"
