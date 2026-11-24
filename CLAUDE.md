# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 项目

Fly Rafter（飞椽，命令 `fr`）：以 Dougong 为基座的 Rust 版 agent harness 系统，行为与协议 1:1 对标 deepseek-harness（下称 dsh）。全部组件均为 Dougong 插件（agent 主循环也是插件）；宿主二进制只做装配器 + 事件泵 + 入口分发。

基座与参照：
- dougong：crates.io https://crates.io/crates/dougong ，本机 `~/project/dougong`（内核设计裁决见其 `doc/research/dougong-design.md`）
- deepseek-harness：https://github.com/deepseek-ai/deepseek-harness.git ，本机 `~/project/reference/cordis/deepseek-harness`（行为权威规格：其 `docs/architecture.md`、`docs/tool-catalog.md`、`docs/config-catalog.md`）

## 当前阶段（2026-11-15）

M1-M4 已交付（headless / TUI / ACP / SDK 四入口），M5 Web 延后（PRD 18.5 仅能力清单）。Phase 36（review 清单全批，36a-36i）、Phase 37（TUI 缺陷回潮根修）、Phase 38（TUI 采纳会话 followup 根修）均已收口；下一入口待用户裁决。各切片账见 `.planning/2026-10-21-agent-spec-contracts-from-prd/task_plan.md`。质量基线：workspace 四关全绿（最新回执 116 个测试二进制；`FR_DSH_SOURCE` 硬依赖），合约 lifecycle 除既定队列外 0 fail；guard 余项=既定裁决队列（config time-context 2、session-v4 1）。绑定回放脚本：`scripts/bind-session-tests.py` / `bind-config-tests.py` / `bind-prompt-tests.py` / `bind-tui-tests.py`（draft-specs 全量重生成后必须重放，其余切片的绑定随各切片提交内联维护；非目标 spec 可 HEAD 恢复+脚本幂等复放验证）。注意：workspace 测试门与 PROMPT lifecycle 需 `FR_DSH_SOURCE=<本机 dsh checkout>`（缺席时 extract-prompts --check 钉测按设计 fail）；长测试任务按「全量落盘 /tmp、单实例、只跑一次」纪律。无 CI：四关与合约门禁为本地执行回执，提交前必须本地跑通 `scripts/check.sh`，回执写入提交说明。入口顺序 headless → TUI → ACP → SDK → web（PRD 第 20 节里程碑 M1-M5）。

## 文档地图（真源优先级）

1. `doc/prd.md` —— 唯一需求真源（23 节，含决策记录、偏差治理规则）
2. `doc/coverage-audit.md` —— PRD 与合约的覆盖度审计（16 处缺口即 6 大 10 小，及后续八节审计记录）
3. `doc/requirements-intake.md` —— KLL 导入源（23 个 `<!-- agent-spec:requirement id=... -->` 标记块）；`doc/requirements-deferred-web.md` —— Web 块（M5 延后，用户裁决）
4. `knowledge/requirements/` —— 23 个 accepted 需求（201 条 MUST 条款），由 intake 导入生成的派生物
5. `specs/generated/` —— 任务合约（`satisfies: [REQ-*]`；`pending_*` 测试选择器待对应里程碑绑定真实测试）
6. `doc/m1-acceptance.md` —— M1 六条验收标准的证据索引与 criterion 基准数字（复现命令同文件）
7. `doc/catalog/` —— 生成式目录文档（tool-catalog 真实装配快照 / config-catalog 四 profile 合并），`--check` 门随 quality 合约

## 常用命令

合约体系门禁（agent-spec CLI，任何需求或合约改动后必须全绿）：

```bash
agent-spec lint-knowledge --knowledge knowledge --gate                          # 0 errors 才算通过；warning 是 advisory
agent-spec requirements graph --knowledge knowledge --format json --gate
agent-spec requirements plan --knowledge knowledge --specs specs/generated --format json --gate
```

修改需求后的再生成序列（需求真源在 intake；KLL 与草稿是派生物，不要手改）：

```bash
# import 是全量再生（每个知识文件都被重写）：必须先过漂移闸，否则手工维护的正文会被
# 机械覆盖。闸脚本在临时目录跑 import，与在仓副本逐文件比对（status 行除外），意外
# 漂移即失败；--apply 在检查通过后落盘。有意修订某需求时才 --expect-drift <file> 点名。
python3 scripts/check-import-drift.py --apply
# import 会把 status 重置为 proposed，需重新核准（依据用户确认）：
agent-spec requirements transition REQ-FR-<ID> --to accepted
rm -rf specs/generated && agent-spec requirements draft-specs --knowledge knowledge --out specs/generated
python3 scripts/refine-drafts.py   # 依赖行清理 + PRD 4.5 真实 crate 边界 + 共享 Forbidden
# 生成器会把需求 id 误写进草稿 frontmatter depends:（该字段只接受 spec 名），必须删除：
sed -i '/^depends: \[REQ-FR-/d' specs/generated/*.spec.md
# draft-specs 全量重生成会把 Test 选择器回退为 pending_*；已实现切片须重放幂等绑定脚本：
python3 scripts/bind-session-tests.py && python3 scripts/bind-config-tests.py   # 重放后核对 lifecycle 基线：既定队列外 0 fail（config time-context 2、session-v4 1）
agent-spec requirements questions --knowledge knowledge --specs specs/generated --format json   # 反向访谈问题（blocking 才需处理）
agent-spec trace REQ-FR-<ID> --specs specs/generated --code .                                   # satisfies 追溯与 liveness
```

Rust 质量门四关（PRD 第 21 节定义，实现开始后生效；零警告零错误，禁止放宽 lint 或断言换绿灯）：

```bash
FR_DSH_SOURCE=<dsh checkout> ./scripts/check.sh   # 全量门：构建前置+四关+知识三门（提交前必跑）
cargo fmt --check && cargo clippy -- -D warnings && cargo test && cargo doc
cargo test -p <crate> <test_name>   # 运行单个测试
```

全量门要点（2026-11-13 P0-2 可复现性裁决）：

- `FR_DSH_SOURCE` 为硬依赖：提示词/工具目录/CLI help 由脚本从 dsh 源抽取生成，其缺席时对应钉测按设计失败。固定参考检出：deepseek-ai/deepseek-harness，抽取面验证基于 commit `687f282e8625c6b8d11ff58211a90524be2e4317`（本机 `~/project/reference/cordis/deepseek-harness`）。
- 必须先 `cargo build --workspace` 再跑测试：e2e 套件加载真实 cdylib 插件工件（check.sh 已固化该顺序）。
- 全量并行存在已知负载型 flake 族（headless_run/provider_wiring/host_boot/sdk_flow 等）；判例形状=全量门 + 隔离复跑回执，第一嫌疑永远是自己代码，禁止 `--test-threads=1` 掩盖。
- `agent-spec guard` 按判例（结构性不可过）不纳入 check.sh：单独跑并人工分类既有队列项。
- **不得装回 pre-commit 钩子**（2026-11-16 用户裁定）。`agent-spec install-hooks` 会写入 `.git/hooks/pre-commit` 强制每次提交跑 guard，但 guard 按上述判例结构性不可过，钩子的硬门禁与「人工分类既有队列项」的执行方式直接冲突，且实测在 `detected N staged change(s)` 后不再返回、阻塞全部提交。该钩子已删除；需要跑守卫时按第 5 步手动执行。若某次操作把它装回来，先删掉再提交。

## 长时间测试任务纪律（2026-11-13 用户裁定，违反=执行错误）

适用于 `agent-spec guard` / `cargo test --workspace` / `cargo doc --workspace` / tmux 冒烟等单次耗时数分钟以上的任务。**核心：单实例、全量留盘、只跑一次、解析脚本与测试运行解耦。**

1. **全量输出落盘 /tmp**：任何长测试命令必须用 `> /tmp/<任务>.log 2>&1` 把**完整 stdout+stderr** 写进 /tmp 日志文件（禁止只留 `| tail` 截断、禁止只看退出码）。写解析脚本读该日志即可，**解析写错只需重写解析脚本，绝不再重跑测试**。
2. **单实例**：同一长任务同时只允许一个在跑。发起新实例前必须 `ps` 确认旧实例已退出；已完成/被杀掉的不再重跑，直接读它的 /tmp 日志。
3. **不许无脑重跑**：一条命令按 1 落盘跑完后，后续需求一律通过新写/改解析脚本消费已有日志；测试本身只跑那一次。
4. **前台等待不轮询**：用 `run_in_background` + 完成通知等待结果，不用前台 sleep 轮询。
5. flake 复现：先同日志路径重跑 3 次（每次一个新日志文件，不覆盖），按并发 flake 第一嫌疑=自己代码排查；不得用 `--test-threads=1` 掩盖，不得放宽断言。

## 开发工作流（agent-spec 七步合约流，2026-10-22 起强制）

需求层三开关（`lint-knowledge` / `requirements graph` / `requirements plan`，见上文）之外，每个实现任务必须按七步合约流闭环：

| 步 | 所有者 | 命令 | 要点 |
| ---- | ---- | ---- | ---- |
| 1 写合同 | 人 | `agent-spec init` 后手写四要素 | 异常场景 ≥ 正常场景 |
| 2 质量门 | 机器 | `agent-spec lint <spec> --min-score 0.7` | 对合同做代码审查 |
| 3 读合同 | agent | `agent-spec contract <spec>` | 决策、边界、完成条件三重约束 |
| 4 自检循环 | agent | `agent-spec lifecycle <spec> --code . --format json` | fail → 读证据 → 修码 → 重跑，不许改合同 |
| 5 守卫 | 机器 | `agent-spec guard --spec-dir specs/generated --code . --min-score 0.7` | 全仓合同一次验证；**手动执行，不做 pre-commit 阻断**（守卫结构性不可过，见「常用命令」节的裁定；守卫非递归扫描，必须直指 specs/generated；skipped 计 not passing；质量分阈值与第 2 步同为 0.7，不用工具默认 0.6） |
| 6 验收 | 人 | `agent-spec explain <spec> --format markdown` | 读合同级摘要，不读 diff |
| 7 盖章归档 | 机器 | `agent-spec stamp <spec> --dry-run` / `agent-spec archive` | Git trailer 建立合同↔提交溯源 |

**第 4 步纪律**：lifecycle 失败时，义务是修代码，不是改合同——改合同让验证变绿是谄媚（sycophancy）不是修复；确需修改合同（合同本身错误或场景缺失）必须先与用户沟通裁决后才可改动。

## 架构要点（需要跨文件理解的部分）

- **1:1 口径 = 行为与协议对齐**：工具名、提示词文本、会话格式、SDK/ACP wire 逐字对齐 dsh；内部结构按 dougong 插件模型重造，不镜像 dsh 的 TypeScript 模块划分
- **crate 地图**：宿主 `crates/fr`（`src/main.rs`：装配器+事件泵+入口分发）；入口插件 `fr-headless` / `fr-tui` / `fr-acp` / `fr-sdk`；主循环 `fr-agent-loop`；跨插件契约常量 `fr-wire`；配置 `fr-config`（分层/patch）+ `fr-schema`（rail 声明）；会话日志 `fr-session` + 投影 `fr-session-projections`；其余 48 个 crate：41 个导出 cdylib（插件），7 个纯 rlib 支撑件（`fr-config`/`fr-schema`/`fr-timeout`/`fr-wire`/`fr-credentials`/`fr-mcp-core`/`fr-session-title-llm`）。每个 crate 目录的 `CLAUDE.md` 是该 crate 的局部契约卡（provide/inject/listen、关键文件、数据流、失败面、测试与合约）。
- **装配完备性纪律**（2026-11-12 /plan 缺陷判例，全文见 `doc/experience/2026-11-12-why-assembly-wiring-gaps-cross-every-gate.md`）：wire 架构下接线义务没有对象引用强制，装配错误表现为运行时 `None` 而非构造期崩溃——必须主动补载体：
  1. 勘察义务=读 dsh 对位包 `index.ts` 的**激活期 effect 全集**（register/grant/declare/listen/provide/setFactory），不是只读要移植的函数；
  2. 合同场景凡消费服务 X 的投影/状态，必须携带「提供方激活期注册 X」场景——消费方存在即注册义务存在；
  3. 跨插件接线的测试判例=**真实 setup + fake vtable** 钉测（可以 stub 服务应答，不许 stub setup 本身）；命令面 EXECUTE 走真装配链探点（tmux 冒烟）；
  4. 五道门全是合同的投影：门验证「写了的写得对」，完备性只有合同全集与真机探点两个来源——两者缺一即是盲区。
- **命名硬约束**：Rust 标识符 snake_case（禁 camelCase）；自有用户可见命名（CLI flag、配置键、crate 名）kebab-case；环境变量 `FR_` 前缀 SCREAMING_SNAKE；dsh 的 camelCase 配置键转 kebab-case；协议 wire 层（会话事件字段、工具 schema、SDK/ACP 参数）豁免、保持逐字
- **协议即会话日志**：会话只实现 v4（追加式 JSONL + 可选 zstd，世代命名永不改名）；每次 LLM 请求由 deriveMessages 从日志确定性重建并冻结（逐字节可重现，对照测试锚点）；`tool/ptc-dispatch*` 子调用不进模型历史
- **fail-closed**：审批应答链缺席或失败 → `'unavailable'`（唯一授予值 `'allowed-once'`，无持久 allow-list）；沙箱后端缺失 → `sandbox-unavailable`；绝不静默放行
- **dougong 事实**：loader 只接受整份 JSON 文档（无分层/行覆盖/YAML）——`fr.patch.yml` 分层语义由 fr-config 重建后编译为 loader JSON 再 reconcile；wasm 插件零能力 WASI（fuel/epoch/内存帽）；Invoker 消费统一 `ctx.require`，禁 `ctx.get`
- **依赖方向**（PRD 4.5）：`fr` 只依赖 fr-config 与入口插件；任何领域 crate 不得依赖入口 crate；全部插件 crate 依赖 dougong
- **范围红线**：PRD 19.1 排除清单一律不实现（语音输入、Agent Teams、浏览器、遥测、插件市场、Python SDK、会话 v0-v3 迁移链等）；发现新的不可避免偏差先记录到 PRD 19.2 并经用户确认后才可落地
- **提示词文本**：除身份句（`You are an AI agent powered by Fly Rafter.`）外全部逐字取自 dsh，且必须由脚本从 dsh 源文件抽取生成常量，禁止手抄

## 技能

most important skill: `dougong-plugin-dev`（任何 dougong 插件、ABI、WIT、loader 相关工作必用）

其他项目技能：合约工作流 `agent-spec-tool-first` / `agent-spec-intent-compiler` / `agent-spec-authoring`；文件规划 `planning-with-files`（当前计划 PLAN_ID=2026-10-21-agent-spec-contracts-from-prd，位于 `.planning/`）
