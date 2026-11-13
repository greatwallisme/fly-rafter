# Fly Rafter（飞椽）

以 [dougong](https://crates.io/crates/dougong) 组合内核为基座的 Rust 版 AI agent
harness，行为与协议 1:1 对标 deepseek-harness。全部组件均为插件；宿主二进制
`fr` 只承担声明式装配、事件泵与入口分发。

## 当前状态（2026-11-13）

- 已完成里程碑：M1 headless、M2 TUI、M3 ACP、M4 SDK（入口：`fr headless`、
  `fr tui`、`fr acp`、`fr sdk`）
- M5 Web 延后（PRD 18.5 仅能力清单，详案未立）
- workspace 44 个 crate（宿主 + 43 个插件），edition 2024，版本 0.1.0
- 需求真源：`doc/prd.md`；合约体系：`knowledge/requirements/` →
  `specs/generated/`（agent-spec 七步合约流）

## 构建与运行

需要本机 Rust 工具链（edition 2024）与一份 deepseek-harness 检出：

```sh
# 提示词文本与目录校验测试从 dsh 源抽取生成，全量测试需要：
export FR_DSH_SOURCE=<本机 deepseek-harness checkout 路径>

cargo build --workspace   # 先构建：e2e 测试依赖真实 cdylib 插件工件
cargo run --bin fr -- --version
cargo run --bin fr -- headless --help
```

## 质量门（零警告零错误）

提交前在本地跑全量门（构建前置 + 四关 + 知识门禁）：

```sh
FR_DSH_SOURCE=<dsh checkout> ./scripts/check.sh
```

等价分拆命令：

```sh
cargo build --workspace   # 前置：e2e 依赖真实 cdylib 工件
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
FR_DSH_SOURCE=<dsh checkout> cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

注意：

- 必须先 `cargo build --workspace` 再跑测试（多个 e2e 套件加载真实插件
  dylib，缺工件时按设计失败并提示）。
- 全量并行测试存在已知负载型 flake 族（如 headless_run/provider_wiring/
  host_boot），隔离复跑是既有判据；不要因此放宽断言或只用 `--test-threads=1`
  掩盖。
- 合约守卫：`agent-spec guard --spec-dir specs/generated --code . --min-score 0.7`。

## 已知限制

- 无 CI：四关与合约门禁为本地执行回执，提交前必须本地跑通。
- 排除清单（PRD 19.1）不实现：语音输入、Agent Teams、浏览器、遥测、
  插件市场、Python SDK、会话 v0-v3 迁移等。
- `lsp` 工具当前为诚实空壳（返回 `LSP_UNAVAILABLE`），三包实现已立项
  （Phase 36g）。
