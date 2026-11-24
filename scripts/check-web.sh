#!/usr/bin/env bash
# Fly Rafter web frontend gate: install + typecheck + vitest + vite build.
#
# 用法：./scripts/check-web.sh
#
# 说明：
# - node/npm 是 web 门禁的显式前置（2026-11-24 用户裁决维持：不进 Rust check.sh、
#   不成全仓硬依赖）。四关（Rust）不依赖本脚本。
# - 任一步失败即非零退出；全绿产出 web/dist/index.html 供 FR_WEB_DIST 服务。
set -euo pipefail

cd "$(dirname "$0")/../web"

if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1; then
    echo "check-web.sh: node and npm are required for the web gate" >&2
    echo "  install Node.js >= 20 (https://nodejs.org) and re-run" >&2
    exit 2
fi

step() {
    printf '\n==> %s\n' "$*"
}

step "npm install (idempotent)"
npm install --no-audit --no-fund

step "npm run typecheck (tsc --noEmit)"
npm run typecheck

step "npm run test (vitest run)"
npm run test

step "npm run build (vite build)"
npm run build

test -f dist/index.html || {
    echo "check-web.sh: vite build produced no dist/index.html" >&2
    exit 1
}

step "web gate passed"
