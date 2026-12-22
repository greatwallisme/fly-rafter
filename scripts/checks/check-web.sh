#!/usr/bin/env bash
# Fly Rafter web gate: install + typecheck + vitest + vite build; with
# `--e2e`, also run the Playwright browser suite against the real fr host.
#
# 用法：./scripts/checks/check-web.sh [--e2e [playwright args...]]
#
# 说明：
# - node/npm 是 web 门禁的显式前置（2026-11-24 用户裁决维持：不进 Rust
#   check-all.sh、不成全仓硬依赖）。四关（Rust）不依赖本脚本。
# - 任一步失败即非零退出；全绿产出 web/dist/index.html 供 FR_WEB_DIST 服务。
# - 依赖解析用 npm ci（锁文件是唯一真源）：package.json 与 lock 漂移时明确失败，
#   不静默重解；首装（无 lock）才回落 npm install。
# - 同一时刻只允许一个实例（flock）：并发跑会竞写 node_modules 与 dist。
# - --e2e 前置：target/debug/fr（cargo build --workspace）、web/dist/index.html，
#   以及 Playwright Chromium（npx playwright install chromium）。
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$REPO_ROOT"

if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1; then
    echo "check-web.sh: node and npm are required for the web gate" >&2
    echo "  the toolchain pins require Node.js ^20 || ^22 || >=24" >&2
    echo "  (vitest 4 engines; install from https://nodejs.org and re-run)" >&2
    exit 2
fi

MODE=gate
if [ "${1:-}" = "--e2e" ]; then
    MODE=e2e
    shift
fi

if [ "$MODE" = "e2e" ]; then
    if [ ! -x "target/debug/fr" ]; then
        echo "check-web.sh --e2e: target/debug/fr is missing; run 'cargo build --workspace' first" >&2
        exit 2
    fi
    if [ ! -f "web/dist/index.html" ]; then
        echo "check-web.sh --e2e: web/dist/index.html is missing; run './scripts/checks/check-web.sh' first" >&2
        exit 2
    fi
    if ! npx --prefix web playwright --version >/dev/null 2>&1; then
        echo "check-web.sh --e2e: @playwright/test is not installed; run 'npm ci' in web/" >&2
        exit 2
    fi
    if ! ls "${PLAYWRIGHT_BROWSERS_PATH:-$HOME/.cache/ms-playwright}" >/dev/null 2>&1; then
        echo "check-web.sh --e2e: no Playwright browser installed; run 'npx playwright install chromium' in web/" >&2
        exit 2
    fi
fi

cd "$REPO_ROOT/web"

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

if [ "$MODE" = "e2e" ]; then
    step "npx playwright test $*"
    npx playwright test "$@"
fi

step "web gate passed"
