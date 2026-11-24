#!/usr/bin/env bash
# Fly Rafter web frontend gate: install + typecheck + vitest + vite build.
#
# 用法：./scripts/check-web.sh
#
# 说明：
# - node/npm 是 web 门禁的显式前置（2026-11-24 用户裁决维持：不进 Rust check.sh、
#   不成全仓硬依赖）。四关（Rust）不依赖本脚本。
# - 任一步失败即非零退出；全绿产出 web/dist/index.html 供 FR_WEB_DIST 服务。
# - 依赖解析用 npm ci（锁文件是唯一真源）：package.json 与 lock 漂移时明确失败，
#   不静默重解；首装（无 lock）才回落 npm install。
# - 同一时刻只允许一个实例（flock）：并发跑会竞写 node_modules 与 dist。
set -euo pipefail

cd "$(dirname "$0")/../web"

if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1; then
    echo "check-web.sh: node and npm are required for the web gate" >&2
    echo "  the toolchain pins require Node.js ^20 || ^22 || >=24" >&2
    echo "  (vitest 4 engines; install from https://nodejs.org and re-run)" >&2
    exit 2
fi

# Serialise against other gate instances (GitHub: util-linux flock; macOS: absent).
if command -v flock >/dev/null 2>&1; then
    exec 9>.fr-gate.lock
    if ! flock -n 9; then
        echo "check-web.sh: another gate instance is already running (web/.fr-gate.lock)" >&2
        exit 3
    fi
fi

step() {
    printf '\n==> %s\n' "$*"
}

step "npm ci (lockfile is the source of truth; first run falls back to install)"
if [ -f package-lock.json ]; then
    npm ci --no-audit --no-fund
else
    npm install --no-audit --no-fund
fi

step "npm run typecheck (tsc --noEmit)"
npm run typecheck

step "npm run test (vitest run)"
npm run test

step "npm run build (vite build into a fresh dist)"
rm -rf dist
npm run build

test -f dist/index.html || {
    echo "check-web.sh: vite build produced no dist/index.html (check build.outDir)" >&2
    exit 1
}

step "web gate passed"
