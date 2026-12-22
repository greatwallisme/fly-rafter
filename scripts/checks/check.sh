#!/usr/bin/env bash
# Fly Rafter 全量质量门：构建前置 + Rust 四关 + 合约/知识门禁。
#
# 用法：
#   FR_DSH_SOURCE=<deepseek-harness checkout> ./scripts/checks/check.sh
#
# 说明：
# - 提示词文本与工具/CLI 目录由脚本从 dsh 源抽取生成，测试需要 FR_DSH_SOURCE
#   指向一份 deepseek-harness 检出（抽取面钉测按设计在其缺席时失败）。
# - 必须先 build 再 test：多个 e2e 套件加载真实 cdylib 插件工件，缺工件时
#   按设计失败并提示 `cargo build --workspace`。
# - guard（合约守卫）按既有判例不纳入本脚本：其报告含既定 pending 队列项，
#   真门=本脚本四关 + lifecycle 直跑；guard 单独跑并人工分类。
set -euo pipefail

cd "$(dirname "$0")/../.."

if [ -z "${FR_DSH_SOURCE:-}" ]; then
    echo "check.sh: set FR_DSH_SOURCE to a deepseek-harness checkout" >&2
    echo "  e.g. FR_DSH_SOURCE=~/project/reference/cordis/deepseek-harness $0" >&2
    exit 2
fi

step() {
    printf '\n==> %s\n' "$*"
}

step "cargo build --workspace (cdylib artifact prerequisite)"
cargo build --workspace

step "cargo fmt --all -- --check"
cargo fmt --all -- --check

step "structural ratchets (size / duplicate deps / unwrap audit / doc links)"
python3 scripts/checks/check-size.py
python3 scripts/checks/check-deps.py
python3 scripts/checks/check_unwraps.py
python3 scripts/checks/check-doc-links.py

step "cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

step "cargo test --workspace"
cargo test --workspace

step "cargo doc --workspace --no-deps"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

step "agent-spec knowledge gates"
agent-spec lint-knowledge --knowledge knowledge --gate
agent-spec requirements graph --knowledge knowledge --format json --gate
agent-spec requirements plan --knowledge knowledge --specs specs/generated --format json --gate

step "all gates passed"
