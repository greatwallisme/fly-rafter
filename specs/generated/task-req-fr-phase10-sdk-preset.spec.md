spec: task
name: "Phase 10（CLI/SDK）：sdk-preset profile 与 SDK 会话 preset 组合"
tags: [requirements, sdk, cli, phase10]
satisfies: [REQ-FR-HEADLESS, REQ-FR-SDK]
---

## Intent

对齐 dsh 0.4.0-rc.1 的 `sdk-preset` profile：`fr --profile sdk-preset` / `fr sdk-preset` 以 SDK 入口（stdio JSON-RPC）启动，并在 SDK 会话上组合 registry 的 agent preset：创建会话解析 registry 默认 preset 并写入会话头 `meta.agentPreset`，resume 读取会话记录（头或 `agent-preset/selected`）的 preset（未记录时回落 registry 默认）、校验存在并显式挂载；未知 preset 或缺失默认按 dsh 文案拒绝，且失败的恢复释放已恢复的 Agent。未启用该 profile 的 `sdk` 会话保持宿主平面组合（不写 `meta.agentPreset`、不调用 agentPresets）。

## Decisions

- `fr-config` MUST 增加 `sdk-preset` profile：`EntryKind::SdkPreset`（入口插件/入口行/服务与 `sdk` 相同），条目 bundle 仍为 `sdk`，并以额外内置层 `sdk-preset` 覆盖 `sdk-entry` 行（保留 `max-tokens-as-success` 的环境映射并设 `agent-presets: true`）；`profile_template_bundles("sdk-preset")` 为 `Some(&[])`，`SHIPPED_PROFILE_NAMES` 含 `sdk-preset`。
- `sdk-preset` 额外层 MUST 同时在宿主 `subagent` 行启用 `model-discovery: true`（保留 `provider: spawn` 与 `interrupt: false`）：fr 的 preset 执行器以「全局工具 + allow 掩码」实现，standard/ptc/cordis 行的 `tool-subagent{modelSelection:true}` 允许表含 `list_subagent_models`，宿主行须注册该工具（dsh 由预设子树声明）；偏差记录：工具全局注册、由 preset allow 掩码对外。
- `fr-schema` 的 `fr-sdk` 行 MUST 声明 `agent-presets` 布尔键（默认 false）与 `profile` 可选字符串键（默认 `sdk`）；`doc/catalog/config-catalog.md` 随之再生成。
- `fr-sdk` 的 `Config` MUST 解析 `agent-presets`（缺省 false；非布尔拒绝）与 `profile`（缺省 `sdk`；非字符串拒绝）；`sdk-preset` bundle 设 `profile: sdk-preset`，`--help` 与实际 usage 文本 MUST 渲染 `Usage: fr <profile> [--help]`；`fr-sdk` descriptor MUST 静态 inject `agentPresets` 服务（随 shipped sdk/sdk-preset bundle 的 `agent-preset-registry` 行）。
- `agent-presets: true` 时创建会话 MUST 在 `agent#create` 前经 `agentPresets#resolve {}` 解析默认 preset（错误主体 `{error:{code,message}}` 解包为 dsh 文案，如 `Unknown agent preset: <id>`），create 载荷携带 `meta: {cwd, agentPreset}`；create 成功后 MUST 经 `agentPresets#mount {sessionId, agentPreset}` 同步挂载同一 preset（失败时 dispose 已建 Agent 并拒绝创建，不登记会话记录）。
- `agent-presets: true` 时 resume MUST 在 `agent#resume` 后经 `session-persistence#session-read {id, types:["agent-preset/selected"], includeSurface:false}` 读取会话头 `agentPreset` 与选择事件（畸形选择事件拒绝）：有记录则校验该 id、无记录则解析 registry 默认 id，然后显式挂载该 id；校验/挂载失败 MUST dispose 已恢复的 Agent 并拒绝恢复且不登记会话记录；resume 不追加 `agent-preset/selected`（由 fr-agent-preset 的 running 记录钩子在首个 turn 前写入）。
- `agent-presets: false`（`sdk` profile）MUST 保持既有行为：create 载荷不携带 `meta.agentPreset`，不调用 agentPresets resolve/mount。
- `fr-agent-preset` 的 `METHOD_MOUNT` MUST 接受可选 `agentPreset` 显式 id（dsh `presets.mount(agentCtx, id)`）：按 registry 解析并挂载该定义（未知/损坏返回与 select 同构的 `agent-preset/not-found`/`invalid` 错误 JSON），记录 composed 事实；缺省 payload 保持原「按投影/头读取，缺失时 mounted:false」语义。
- 已知偏差（记录）：fr 的 preset 组合沿用 fr-agent-preset 的 per-session 工具限制执行器（不改动 dsh 的 preset 子树挂载模型，PRD 19.2 条 52(e)）；`sdk-minimal` profile 不在 fr 范围（`sdk-minimal-checkpoints` 记为 N/A）。
- Phase 10.1 更新：web presets `standard` 行已补 `tool-cordis`（`fr-tools-builtin/cordis`），`sdk-preset` 的 `standard` 会话与 `cordis` 一样暴露 `cordis_inspect`；`fr sdk-preset --help` 渲染 `Usage: fr sdk-preset [--help]`。

## Boundaries

### Allowed Changes
- crates/fr-config/**
- crates/fr-schema/**
- crates/fr-sdk/**
- crates/fr-agent-preset/**
- crates/fr-wire/src/services/misc.rs
- crates/fr/tests/sdk_flow.rs
- crates/fr/src/main.rs
- doc/catalog/config-catalog.md
- doc/size-baseline.json
- crates/fr-sdk/AGENTS.md
- crates/fr-agent-preset/AGENTS.md
- specs/generated/task-req-fr-phase10-sdk-preset.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 goal-round-driver、session-auto-resume、workspaceFiles/search、archive 监听器、TUI present 或其他后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: sdk-preset profile 在 sdk 条目上叠加 preset 层
  Test:
    Package: fr-config
    Filter: sdk_preset_profile_layers_the_preset_bundle_over_the_sdk_entry
  假设 解析 `sdk-preset` profile 的内置层并与 sdk 条目 bundle 组合
  当 检查 EntryKind 映射、模板清单与合成后的 `sdk-entry` 行
  那么 EntryKind 为 SdkPreset（入口 bundle 名为 sdk、额外层为 sdk-preset）、模板存在且合成行 `agent-presets` 为 true 并保留 `max-tokens-as-success` 环境映射

Scenario: fr-sdk 行声明 agent-presets 键
  Test:
    Package: fr-schema
    Filter: registry::tests::sdk_rail_declares_the_agent_presets_key
  假设 读取 `fr-sdk` 行的 schema 声明
  当 校验 `agent-presets` 键
  那么 键存在且默认 false，非布尔值被拒绝

Scenario: agent-presets 配置解析与 schema 默认一致
  Test:
    Package: fr-sdk
    Filter: config::tests::agent_presets_flag_parses_with_the_schema_default
  假设 空配置、`agent-presets: true` 与非法类型
  当 `Config::parse` 解析
  那么 空配置缺省 false、true 被接受、非布尔被拒绝

Scenario: preset 失败文本解包宿主传输信封
  Test:
    Package: fr-sdk
    Filter: server::tests::preset_error_message_unwraps_transport_envelopes
  假设 失败文本为结构化 `{error:{code,message}}` 文档、带 `require ... host status` 前缀的信封或 `service_error` 信封
  当 解包 preset 错误消息
  那么 三种形状都还原为 dsh 文案 `Unknown agent preset: retired`，纯文本原样返回

Scenario: sdk-preset 创建会话解析并挂载默认 preset
  Test:
    Package: fr-sdk
    Filter: server::tests::preset_profile_create_resolves_and_mounts_the_default
  假设 server 启用 `agent-presets`，resolve 默认返回 `{agentPreset:"standard"}`
  当 客户端发送首个 prompt
  那么 agentPresets resolve `{}` 先于 agent#create，create 载荷的 `meta` 为 `{cwd:"/work",agentPreset:"standard"}`，agentPresets mount `{sessionId,agentPreset:"standard"}` 在 followup 前调用且 SDK 不追加 agent-preset/selected

Scenario: sdk-preset resume 挂载记录 preset
  Test:
    Package: fr-sdk
    Filter: server::tests::preset_profile_resume_mounts_the_recorded_preset
  假设 session 记录的 agentPreset 为 ptc，agent#resume 成功
  当 调用 session/resume
  那么 session-read 读取 header 与选择事件后 resolve `{agentPreset:"ptc"}`、mount `{sessionId:"saved",agentPreset:"ptc"}`；顺序为 resume 先于 mount，不请求默认 resolve

Scenario: sdk-preset resume 无记录会话回落默认并记录 composed
  Test:
    Package: fr-sdk
    Filter: server::tests::preset_profile_resume_of_unrecorded_session_mounts_the_default
  假设 session 头无 agentPreset 且无选择事件
  当 调用 session/resume
  那么 解析默认 preset 并显式 mount 该 id，SDK 不追加 agent-preset/selected（留给 running 记录钩子）

Scenario: sdk-preset 拒绝未知记录 preset 并释放 Agent
  Test:
    Package: fr-sdk
    Filter: server::tests::preset_profile_rejects_an_unknown_recorded_preset_and_disposes
  假设 session 记录 agentPreset=retired 且 registry resolve 返回 `Unknown agent preset: retired` 的结构化错误
  当 调用 session/resume
  那么 返回该文案错误、调用 agent#dispose 且不登记会话记录

Scenario: sdk-preset 缺失默认 preset 在创建前拒绝
  Test:
    Package: fr-sdk
    Filter: server::tests::preset_profile_create_refuses_a_missing_default_before_create
  假设 registry 默认 resolve 返回 `Unknown agent preset: missing`
  当 客户端发送首个 prompt
  那么 返回该文案错误且未调用 agent#create

Scenario: sdk profile 未启用 preset 时保持宿主平面组合
  Test:
    Package: fr-sdk
    Filter: server::tests::sdk_profile_without_presets_keeps_the_host_plane_composition
  假设 server 使用缺省配置（agent-presets false）
  当 客户端发送首个 prompt
  那么 create 载荷无 `meta.agentPreset` 且不调用 agentPresets 任何方法

Scenario: 显式 mount 挂载指定 preset 并拒绝未知 id
  Test:
    Package: fr-agent-preset
    Filter: plugin_shell::tests::explicit_mount_applies_the_named_preset_and_refuses_unknown_ids
  假设 脚本化 host 的 registry 声明 minimal 与 standard
  当 以 `{sessionId,agentPreset:"minimal"}` 与 `{sessionId,agentPreset:"ghost"}` 调用 METHOD_MOUNT
  那么 minimal 返回 mounted true/agentPreset minimal，ghost 返回含 `Unknown agent preset: ghost` 的 `agent-preset/not-found` 错误

Scenario: sdk-preset 真实协议流程记录默认 preset 并应用工具限制
  Test:
    Package: fr
    Filter: sdk_preset_profile_composes_sessions_from_the_preset_registry
  假设 真实 fr 进程以 `sdk-preset` profile 启动并用 mock SSE 完成一次 prompt
  当 检查首条模型请求的工具表与落盘会话头
  那么 会话头 `agentPreset` 为 `standard`，首条模型请求含 `bash` 与 `list_subagent_models`，且掩码掉 allow 表外工具（如 `terminal_open`）

Scenario: 真实入口下 sdk-preset help 与 dump 选择 preset 层
  Test:
    Package: fr
    Filter: sdk_preset_profile_help_and_dump
  假设 真实 fr 进程与临时 FR_HOME
  当 运行 `fr sdk-preset --help` 与 `fr dump-config --profile sdk-preset --default-only`
  那么 help 退出 0 并打印 `Usage: fr sdk-preset [--help]`，dump 含 `sdk-entry`、`fr-sdk`、`profile: sdk-preset` 与 `agent-presets: true` 且不含 headless/acp 入口行
