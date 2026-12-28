<p align="center">
  <img src="assets/fr.svg" alt="Fly Rafter 图标" width="140" />
</p>

<h1 align="center">Fly Rafter（飞椽）</h1>

<p align="center">
  <strong>以 dougong 组合内核为基座的 Rust 版 AI agent harness。</strong><br />
  <a href="README.md">English</a> | 简体中文
</p>

Fly Rafter（飞椽，命令 `fr`）是以 [dougong](https://crates.io/crates/dougong) 组合内核为基座的 Rust 版 AI agent harness，行为与协议 1:1 对标 [deepseek-harness](https://github.com/deepseek-ai/deepseek-harness)（dsh）。全部组件均为 dougong 插件（包括 agent 主循环）；宿主二进制 `fr` 只承担声明式装配、事件泵与入口分发。

<p align="center">
  <img src="assets/tui_screenshot.png" alt="Fly Rafter TUI 截图" width="100%" />
</p>

<p align="center">
  <img src="assets/web_screenshot.png" alt="Fly Rafter Web 截图" width="100%" />
</p>

## 当前状态

- **里程碑：** M1–M5 已交付，入口包括 headless、TUI、ACP、SDK 与 Web。
- **工作区：** 83 个 crate，包括宿主 `fr`、70 个 cdylib 插件 crate 与 12 个 rlib 支撑 crate（Rust edition 2024，版本 0.1.0）。
- **需求：** `doc/prd.md` 是唯一需求真源（v1.3，2026-12-17）。当前范围包含 SSH 远程访问、Claude Code / Codex hooks 桥、workflow、`create_worktree`、webhook，以及 terminal / persistent-shell / LSP 工具族。
- **目录：** 生成式目录显示 headless 组合下共有 46 个面向模型的工具，覆盖五个随仓 profile（`headless`、`tui`、`acp`、`sdk`、`web`）。
- **合约：** 需求与任务合约遵循 `agent-spec` 七步合约流（`doc/requirements-intake.md` → `knowledge/requirements/` → `specs/generated/`）。

## 开发纪律

**所有后续开发均在 `develop` 分支上进行。** `master` 仅作为已验收的发布/里程碑快照，禁止直接提交日常开发改动。完整开发纪律（分支、门禁、基线、评审、CI）见 [`doc/develop.md`](doc/develop.md)，提交模板见 [`doc/commit-template.txt`](doc/commit-template.txt)。

```sh
git switch develop
git pull --ff-only github develop
# 开发、验证、提交后：
git push github develop
```

## 入口

| 入口 | 命令 | 说明 |
| --- | --- | --- |
| Headless | `fr headless` | 非交互式运行器，支持 JSON 输出。 |
| TUI | `fr tui` | 全屏终端界面，支持审批、提问、选择器与会话管理。 |
| ACP | `fr acp` | 基于 stdio 的 ACP v1 JSON-RPC 服务器。 |
| SDK | `fr sdk` | 基于 stdio 的 JSON-RPC 2.0 SDK 服务器。 |
| Web | `fr --profile web` | 浏览器界面与 HTTP/WebSocket 服务器（默认 `http://127.0.0.1:3080`）。 |

`fr <profile>` 是 `fr --profile <profile>` 的简写。`fr dump-config` 与 `fr dump-config-schema` 可在不启动插件的情况下查看组合后的配置。

## 特性

- **处处插件化。** 所有能力均为 dougong 插件（服务、监听器、事件与生命周期）；跨插件契约集中在 `fr-wire`，宿主只保留装配器、事件泵与入口分发。
- **协议即会话日志。** 会话使用追加式 v4 JSONL 日志（可选 zstd 压缩）；每次模型请求都由日志确定性重建，且逐字节可复现。
- **模型与上下文管理。** DeepSeek、OpenAI、Anthropic 适配器，以及重试、压缩、token 计量、时间上下文与工作目录上下文。
- **工具与集成。** Shell（`bash`/`pwsh`）、文件读写编辑、搜索、web fetch/search、MCP、子代理、plan/goal 工具、schedule、jobs、terminal、持久 shell、LSP、worktree、附件与 `present`。
- **Web UI。** `web/` 下为 React 18 + Vite 6 + TypeScript SPA，由 `fr-web` 服务。包含基于 WebSocket mux 的会话流式输出、设置、工作区/文件、schedule、terminal、jobs、反馈、插件清单、token/cookie 认证、信任围栏、TLS 与 fail-closed 审批。
- **Hooks 与 Webhooks。** Claude Code / Codex hooks 桥与 GitHub webhook 适配器以插件形式提供。
- **分层配置。** `fr.patch.yml` 分层组合内置 bundle、profile、家目录 patch 与 `--patch` overlay；支持 `.env` 分层以及 `fr dump-config` / `fr dump-config-schema` 部署检查。
- **默认 fail-closed。** 审批应答链缺席或失败时返回 `unavailable`；沙箱后端缺失时报 `sandbox-unavailable`；未知必需会话事件会被拒绝。

## 架构

- `crates/fr` — 宿主二进制：声明式装配、事件泵与入口分发。
- 入口插件 — `fr-headless`、`fr-tui`、`fr-acp`、`fr-sdk`、`fr-web`。
- 核心 — `fr-agent-loop`（agent 主循环）、`fr-session` 与 `fr-session-projections`（会话 v4 日志与投影）、`fr-system-prompt`、`fr-tools` / `fr-tools-builtin`、`fr-llm` 与各 provider 适配器。
- 契约与配置 — `fr-wire`（跨插件服务/事件常量）、`fr-config`（分层 patch）、`fr-schema`（配置 schema）。
- Web 栈 — `fr-web`（HTTP/静态资源/运行时）、`fr-web-connection`、`fr-web-gateway`、`fr-web-api`、`fr-web-answerer`，以及 `fr-settings`、`fr-workspace`、`fr-schedule`、`fr-agent-preset` 等领域插件。
- 依赖方向：`fr` 只依赖 `fr-config` 与入口插件；领域 crate 不得依赖入口 crate；所有插件 crate 依赖 dougong。

每个 crate 目录的 `AGENTS.md` 是该 crate 的局部契约卡（provide/inject/listen、关键文件、数据流、失败路径、测试）；`web/AGENTS.md` 覆盖前端，根目录 `AGENTS.md` 覆盖仓库级规则。`CLAUDE.md` 是内容为 `@AGENTS.md` 的兼容指针。

## 构建与运行

### 前置条件

- Rust 工具链按 `rust-toolchain.toml` 固定（edition 2024，含 `rustfmt` 与 `clippy`）。
- 一份 [deepseek-harness](https://github.com/deepseek-ai/deepseek-harness) 检出，作为 `FR_DSH_SOURCE`。提示词、工具目录与 CLI help 测试从该源抽取；全量测试门需要它。
- Node.js 与 npm 仅在构建 Web 前端时需要。

### 构建

```sh
export FR_DSH_SOURCE=/path/to/deepseek-harness

# 先构建全部插件与宿主：e2e 测试会加载真实 cdylib 工件。
cargo build --workspace

cargo run --bin fr -- --version
cargo run --bin fr -- headless --help
cargo run --bin fr -- tui
cargo run --bin fr -- --profile web
```

release 构建同样需要构建整个 workspace，确保插件 cdylib 工件为最新：

```sh
cargo build --workspace --release
cargo run --bin fr --release -- --profile tui
```

只运行 `cargo run --bin fr --release` 只会重建宿主，插件工件仍为旧版或缺失，装载时会报 ABI 不匹配或找不到工件。

### TUI 全功能 preset

`fr tui` 内置 `full` Agent preset，覆盖全部托管工具（terminal、LSP、worktree、session query、持久 shell、workflow、cordis inspect 及标准工具集）。启动 TUI 后执行 `/preset full` 即可（默认仍为 `standard`）。TUI 的 `tui-presets` 层同时挂载 worktree 服务/工具与 stdio LSP provider（默认 `rust-analyzer`，可用 `FR_LSP_COMMAND` 覆盖）；Claude Code/Codex hooks 桥与 SSH 远程执行在设置环境变量前保持禁用（`FR_HOOKS_CLAUDE_CONFIG`、`FR_HOOKS_CODEX_CONFIG`、`FR_SSH_HOST` 及 helper 变量）。若希望默认即 `full`，把 [`example/patch/fr.patch.tui-full.example.yml`](example/patch/fr.patch.tui-full.example.yml) 合并进 `<FR_HOME>/fr.patch.yml`（preset 注册表不读 `--patch` overlay）。

### Web 前端

```sh
cd web
npm ci
npm run build        # 产出 web/dist
npm run typecheck    # tsc --noEmit
npm run test         # vitest run
```

`fr --profile web` 按 `--dist` → `FR_WEB_DIST` → `web/dist` 的顺序解析构建产物。启动旗标、TLS、端口冲突与远程访问排障见 [`doc/web-serving-runbook.md`](doc/web-serving-runbook.md)。

## 质量门

每次改动都必须基于 `develop` 并通过本地质量门；`.github/workflows/quality.yml` 在每次 push/pull_request 时复用同一 `scripts/checks/check.sh` + `scripts/checks/check-web.sh`。回执写入提交说明，强制规则见 [`doc/develop.md`](doc/develop.md)。

```sh
# 全量门：workspace 构建 + fmt + clippy + tests + docs + agent-spec 知识门禁
FR_DSH_SOURCE=/path/to/deepseek-harness ./scripts/checks/check.sh

# 等价的分拆命令
cargo build --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
FR_DSH_SOURCE=/path/to/deepseek-harness cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# Web 门禁
./scripts/checks/check-web.sh       # npm ci -> tsc -> vitest -> vite build（flock 单实例）
./scripts/checks/check-web.sh --e2e # 对着真实 fr --profile web 宿主跑 Playwright e2e

# 结构门禁（check.sh 已包含；单独运行看明细）
python3 scripts/checks/check-size.py
python3 scripts/checks/check-deps.py
python3 scripts/checks/check_unwraps.py
```

知识与合约门禁：

```sh
agent-spec lint-knowledge --knowledge knowledge --gate
agent-spec requirements graph --knowledge knowledge --format json --gate
agent-spec requirements plan --knowledge knowledge --specs specs/generated --format json --gate
agent-spec lifecycle <spec> --code . --format json
```

注意：

- 必须先 `cargo build --workspace` 再跑测试；e2e 套件加载真实 cdylib 插件工件。
- 全量并行测试存在已知负载型 flake 族；失败时先隔离复跑，并优先排查自身改动。禁止用 `--test-threads=1` 或放宽断言掩盖。
- `agent-spec guard` 手动执行并按既定队列分类；**不得安装 pre-commit 钩子**。
- 长时间测试任务应单实例运行，并把完整输出保存到 `/tmp`。

## 文档

| 文档 | 用途 |
| --- | --- |
| [`doc/prd.md`](doc/prd.md) | 需求、决策、偏差与范围排除的唯一真源。 |
| [`doc/develop.md`](doc/develop.md) | 开发纪律、结构红线、基线规则与评审清单。 |
| [`doc/requirements-intake.md`](doc/requirements-intake.md) | KLL 需求导入源（导入到 `knowledge/requirements/`）。 |
| [`doc/dsh-web-reference/`](doc/dsh-web-reference/) | 真机 dsh web 参照：截图、DOM 快照与 102 条 LEDGER 台账。 |
| [`doc/web-serving-runbook.md`](doc/web-serving-runbook.md) | Web 启动、端口、TLS 与远程访问运维规程。 |
| [`doc/catalog/tool-catalog.md`](doc/catalog/tool-catalog.md) | 生成式模型工具目录。 |
| [`doc/catalog/config-catalog.md`](doc/catalog/config-catalog.md) | 五个 profile 的生成式配置目录。 |
| [`AGENTS.md`](AGENTS.md)、`crates/*/AGENTS.md`、[`web/AGENTS.md`](web/AGENTS.md) | 仓库与各 crate 的局部契约卡。 |
| [`README.md`](README.md) | 英文 README。 |

## 范围与已知限制

- CI（`.github/workflows/quality.yml`）复用本地 `scripts/checks/check.sh` 与 `scripts/checks/check-web.sh` 门禁；每次 push 前本地回执仍为强制要求。
- 明确不实现（PRD 19.1）：语音输入、Agent Teams、浏览器/计算机使用自动化工具、ralph、遥测、HMR/插件市场、Electron 桌面端、实验性 PTC Python 后端、Python SDK、会话 v0–v3 格式迁移、claude-code/codex 子代理委派桥，以及 auto-review 动态钩子。
- 除 TUI 的 `tui-presets` 层外，若干随仓插件行在默认 profile 中处于休眠状态，经部署 patch 启用：LSP stdio provider、worktree 工具、Claude Code/Codex hooks 桥与 webhooks。MCP 客户端行（以及外部 ACP 子代理 provider）由用户插入，默认不随随仓 profile 组合。
- 0.1.0 版本仍处于 pre-1.0 阶段；协议与配置细节以 `doc/prd.md` 为准。

## 许可

MIT OR Apache-2.0（见 `Cargo.toml`）。
