#!/usr/bin/env bash
# Fly Rafter web browser-e2e gate (appendix v3 §13 item 8).
#
# 用法：./scripts/check-web-e2e.sh [playwright args...]
#
# 说明：
# - 这是浏览器门：真 `fr --profile web` 宿主 + 真 Chromium（Playwright），覆盖
#   附录 §13 的浏览器面（18.5 面 + roster + TLS + 反代部署）。它**不进**
#   Rust 四关（node 不是 cargo test 的依赖，2026-11-24 用户裁决维持）。
# - 前置：`cargo build --workspace`（真 cdylib 工件）+ `scripts/check-web.sh`
#   （产出 web/dist）。两者缺席时本脚本 fail-loud，不静默跳过。
# - 前置：`npx playwright install chromium`（浏览器二进制）。缺席时 Playwright
#   自己报错，本脚本把它转成可读的前置提示。
# - 同一时刻只允许一个实例（flock）：并行跑会争端口与 CPU，且 trace 目录互踩。
# - 每个用例自行 `--port 0` 启停宿主（W6-e 判例：固定端口会与残留进程冲突）。
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1; then
    echo "check-web-e2e.sh: node and npm are required for the browser gate" >&2
    echo "  (install from https://nodejs.org and re-run)" >&2
    exit 2
fi

if [ ! -x "target/debug/fr" ]; then
    echo "check-web-e2e.sh: target/debug/fr is missing; run 'cargo build --workspace' first" >&2
    exit 2
fi

if [ ! -f "web/dist/index.html" ]; then
    echo "check-web-e2e.sh: web/dist/index.html is missing; run './scripts/check-web.sh' first" >&2
    exit 2
fi

if ! npx --prefix web playwright --version >/dev/null 2>&1; then
    echo "check-web-e2e.sh: @playwright/test is not installed; run 'npm ci' in web/" >&2
    exit 2
fi

if ! ls "${PLAYWRIGHT_BROWSERS_PATH:-$HOME/.cache/ms-playwright}" >/dev/null 2>&1; then
    echo "check-web-e2e.sh: no Playwright browser installed; run 'npx playwright install chromium' in web/" >&2
    exit 2
fi

cd web

if command -v flock >/dev/null 2>&1; then
    exec 9>.fr-e2e.lock
    if ! flock -n 9; then
        echo "check-web-e2e.sh: another e2e gate instance is already running (web/.fr-e2e.lock)" >&2
        exit 3
    fi
fi

echo "==> npx playwright test $*"
npx playwright test "$@"
