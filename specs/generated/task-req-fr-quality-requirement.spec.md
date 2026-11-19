spec: task
name: "质量门与命名硬约束"
tags: [requirements, generated-draft, quality, naming, ci]
satisfies: [REQ-FR-QUALITY]
---

## Intent

项目质量门零容忍：fmt / clippy / test / doc 四关全绿；命名遵循 Rust 风格硬约束；1:1 对齐以对照测试锚定。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- 质量门 MUST 四关全绿：`cargo fmt --check`、`cargo clippy -- -D warnings`（lint 配置与 dougong workspace 对齐：rust lints + clippy all/pedantic/nursery/cargo 及选定 restriction 项）、`cargo test`、`cargo doc`（无警告）。
- 工具链 MUST 与 dougong 同步钉死（1.99.1 补丁级，含 wasm32-wasip2 与 musl target）。
- 命名 MUST：Rust 标识符 snake_case/UpperCamelCase/SCREAMING_SNAKE_CASE，禁 TS 风格 camelCase；自有用户可见命名 kebab-case（CLI flag、配置键、crate 名）；环境变量 SCREAMING_SNAKE（FR_ 前缀）；dsh 协议 wire 层（会话事件、工具 schema、SDK/ACP 参数）豁免保持逐字；dsh camelCase 插件配置键转 kebab-case（serde rename 对接）。
- 对照测试 MUST：golden session 回放——构造 v4 会话文件，断言 deriveMessages 重建的冻结请求与 dsh 同场景一致；`--json` 事件流与 SDK/ACP 帧各有 wire 一致性测试；同一任务在同模型同参数下，fly-rafter 与 dsh 产出的会话日志 MUST 逐事件同型（工具名/事件类型/字段名 diff 为空）。
- 文档即生成物 MUST：tool-catalog / config-catalog 等价物由脚本从真实装配生成并校验，防文档漂移。
- MUST NOT 以放宽 lint 或断言换取绿灯；测试用例以暴露缺陷为目标。
- 服务缝名与事件名 MUST 与 dsh 逐字一致——服务缝：llm、tools、fs、shell、terminals、subprocess、sandbox、web、lsp、jobs、subagents、goals、session-title、session-persistence、spill-store、mcp-resources；事件：agent/pre-step、agent/request、agent/request-error、agent/assistant-stream、agent/turn-stopping、tools/pre-execute、tools/execute、tools/post-execute。
- Invoker 消费 MUST 统一经 `ctx.require::<Invoker>`，MUST NOT 使用 `ctx.get`；跨 dylib/wasm 边界的服务调用 MUST 一律走此通道。
- workspace MUST 按 PRD 4.5 布局（26 crate）；依赖方向 MUST：fr 只依赖 fr-config 与各入口插件，任何领域 crate MUST NOT 依赖入口 crate，全部插件 crate MUST 依赖 dougong（基座 0.3.0 crates.io 依赖，本机可叠 path 覆盖，内核改动随里程碑发版）。

## Boundaries

### Allowed Changes
- crates/**
- Cargo.toml
- rust-toolchain.toml
- scripts/**（2026-11-09 22e：golden session 物化脚本 `gen-golden-session.py` 与其 `--check` 门）

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 质量门四关通过
  Test: quality_gate_wiring_runs_fmt_with_the_lints_table_present
  假设 任意提交前
  当 运行四关命令时
  那么 fmt、clippy、test、doc 全部零警告零错误

Scenario: 工具链与 dougong 一致
  Test: toolchain_matches_the_dougong_pin
  当 读取 rust-toolchain.toml 并与 dougong 对比时
  那么 1.99.1 补丁级一致且含 wasm32-wasip2 与 musl target

Scenario: lints 配置与 dougong 对齐
  Test: workspace_lints_match_dougong_without_relaxation
  当 对比 workspace lints 配置与 dougong 的 [workspace.lints] 时
  那么 rust lints 与 clippy 组合一致且未放宽

Scenario: 配置键 kebab-case
  Test: schema_keys_stay_kebab_case
  假设 新增自有配置键
  当 校验键名时
  那么 键名为 kebab-case，dsh 协议 wire 字段豁免保持原拼写

Scenario: Rust 标识符无 camelCase
  Test: sources_contain_no_camel_case_identifiers
  当 对全部 crate 运行标识符扫描与 clippy 时
  那么 零 camelCase 标识符，serde rename 对接的 wire 原值除外

Scenario: golden session 回放一致
  Test: golden_dsh_log_rebuilds_the_frozen_request_messages
  假设 构造与 dsh 同场景的 v4 会话文件
  当 deriveMessages 重建冻结请求时
  那么 与 dsh 产出的冻结请求一致

Scenario: 会话日志逐事件同型
  Test: headless_session_log_matches_the_frozen_dsh_structure
  假设 同一任务在同模型同参数下分别由 fly-rafter 与 dsh 执行
  当 比对双方会话日志时
  那么 工具名、事件类型与字段名 diff 为空

Scenario: wire 一致性三面
  Test: json_run_completes_with_the_first_and_last_frames_pinned
  当 分别运行 --json 事件流、SDK 帧、ACP 帧的 wire 一致性测试时
  那么 三者与 dsh 基准一致

Scenario: 生成式文档无漂移
  Test: generated_docs_replay_without_drift
  当 重新生成 tool-catalog 与 config-catalog 等价物时
  那么 与入库版本 diff 为空

Scenario: 放宽 lint 的变更被拒绝
  Test: workspace_lints_match_dougong_without_relaxation
  假设 变更引入 lint 放宽或断言弱化
  当 质量门运行时
  那么 门禁失败且不得合并

Scenario: 缝名与事件名清单逐字
  Test: service_seams_and_events_match_the_prd_44_roster
  当 列举全部服务缝与事件名时
  那么 与 PRD 4.4 清单逐字一致

Scenario: ctx.get 消费被禁
  Test: ctx_get_is_never_consumed
  当 扫描全部插件 crate 源码时
  那么 不存在以 ctx.get 消费 Invoker 的用法

Scenario: 领域 crate 依赖入口即失败
  Test: no_crate_depends_on_the_entry_crates
  假设 某领域 crate 引用了入口 crate
  当 运行结构检查时
  那么 检查失败，门禁不通过

Scenario: 已知 tag 的畸形载荷不被静默降级
  Test: a_malformed_known_block_is_an_error
  假设 wire 载荷的 tag 命名一个已知变体但其字段缺失
  当 反序列化该载荷时
  那么 返回错误而非降级为不透明 Other；未知 tag 仍原样保留且往返逐字节不变

Scenario: Union 成员继承 required 语义
  Test: a_required_union_member_rejects_null
  假设 一个必填对象键的 schema 是联合类型
  当 该键取值为 null 时校验
  那么 校验失败（required 不被联合类型吞掉），可选键仍接受 null

Scenario: 整数校验与发布的 JSON Schema 文档一致
  Test: an_integral_float_is_an_integer
  假设 声明的类型为 integer 且值写作 1.0 或 1.5
  当 校验时
  那么 1.0 通过、1.5 报 expected integer，与 type integer 文档一致

Scenario: IPv4-compatible 地址段不得判为公网
  Test: ip_policy_pins_public_unicast_only
  假设 目标地址落在 ::/96 的 IPv4-compatible 段（如 ::7f00:1）
  当 判定公网性时
  那么 判为非公网，SSRF 防护不放行

Scenario: 中止信号先记录原因再发布中止
  Test: an_aborted_signal_always_carries_its_reason
  假设 定时器或上游来源中止一个 deadline 信号
  当 观察 is_aborted 与 reason 时
  那么 两者一致，先来源的记录先赢，不出现已中止但无原因的可见状态

Scenario: 丢弃的 spill 文件被删除
  Test: an_over_cap_stream_leaves_no_spill_file
  假设 一条命令的输出超过 spill 上限而被丢弃
  当 收集器结束时
  那么 私有目录不留孤儿文件；上限内完成的 spill 仍保留可读文件

Scenario: 插件行配置在激活期生效
  Test: setup_honors_the_row_config
  假设 插件行携带与内置默认不同的配置值
  当 激活该插件时
  那么 行值生效而非被校验后丢弃；非法行值拒绝激活

## Questions

- Source trace: doc/prd.md#21: 质量门、测试组织、对照测试、文档即生成物, doc/prd.md#5.1: 命名规范硬约束, doc/prd.md#1.4: 设计原则 5（质量门零容忍）, confidence: high
- Replace pending test selectors with real test names before lifecycle verification.
