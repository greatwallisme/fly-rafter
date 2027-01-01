spec: task
name: "Phase 10.1：协议、入口与事件面补齐（forwarded events / initializeDefaultModel / sdk-preset help / --add-dir）"
tags: [requirements, protocol, entry, phase10]
satisfies: [REQ-FR-HEADLESS, REQ-FR-SDK, REQ-FR-LLM, REQ-FR-WEB-API, REQ-FR-WEB-EVENTS, REQ-FR-WEB-COMPONENTS, REQ-FR-CONFIG, REQ-FR-SANDBOX]
---

## Intent

补齐 dsh 0.4.0-rc.1 在协议、入口与事件面的缺口：把 `llm/models-updated`、`plugin-manager/update-state`、`web/providers-changed` 三个缺失转发事件补入白名单（含真实生产者与死源分类），同步 Web 前端行表与订阅；把 `models/initializeDefaultModel` 对齐为 dsh 的「只初始化 deepseek-account、返回 void」语义；让 `fr sdk-preset --help` 按 profile 配置渲染自身 usage；给 Web `standard` preset 补回 `tool-cordis` 行；把 `headless --add-dir` 从会话级运行时注册改为 `sandbox-policy` 行配置级额外可写根（含 `ctx.headlessStartup.additionalWritableRoots` 条件求值、缺失配置拒绝文案、子代理继承）；核对并钉住 `mcp-manager/status` 不进入浏览器转发白名单。

## Decisions

- `fr-wire` `FORWARDED_EVENTS` MUST 按 dsh 0.4 `API_REMOTE_FORWARDED_EVENTS` 顺序补齐 32 行（2 waterfall + 30 emit）：`llm/models-updated`（Emit/global/Live）、`web/providers-changed`（Emit/global/Live）、`plugin-manager/update-state`（Emit/global/Dead，fr 无 updateBundle/插件市场生产者）；`mcp-manager/status` MUST 保持不在白名单（dsh 0.4 表无此事件）。
- `fr-llm-deepseek` MUST 在模型 listing 变更回调发射 `llm/models-updated`，payload 为 `{args:["deepseek-official"]}`（dsh `('llm/models-updated', provider)` 参数形状）；`fr-tools-builtin` MUST 在激活期 web providers 注册完成后发射 `web/providers-changed`（`{args:[]}`，dsh 无参数）；`fr-llm-deepseek` 的 `ModelListingCache::dispose` MUST 等待在途 load 与 `changed` 回调完成后再返回（teardown 前 host vtable 生命周期安全）。
- Web 前端 MUST 同步 32 行事件表：`llm/models-updated` 与 `web/providers-changed` 进入 live emit 订阅集合（Timeline 路由），`plugin-manager/update-state` 进入 dead 名称表；设置页与 Plugins 刷新订阅 MUST 包含 `llm/models-updated`。
- `fr-web-api` `models/initializeDefaultModel` MUST 对齐 dsh：先经 `llm#listConfigurableProviders` + `settings#listNamespaces` + `credentials#describe` 检查是否存在已配置 API key 的既有 provider（跳过 `deepseek-account`；settings 读取不可用答 `models/provider-credentials-unavailable`，credentials 读取失败传播 `gateway/internal` 原消息）；存在即返回 void；否则读取 `deepseek-account` 组首模型，缺失答 `models/provider-models-unavailable` 且消息为 `provider "deepseek-account" has no available models`、details 为 `{provider:"deepseek-account"}`；已保存默认正是该组已列出模型时返回 void；需要改写默认时因 fr 无 `saveSelection` MUST fail-closed 返回 `gateway/internal`（偏差记录）。
- `fr-sdk` 行配置 MUST 新增可选字符串 `profile`（默认 `sdk`；非字符串拒绝）；`sdk-preset` bundle MUST 设置 `profile: sdk-preset`；`--help` 与实际 usage 文本 MUST 使用 `Usage: fr <profile> [--help]`（`sdk` profile 保持 `Usage: fr sdk [--help]`）；`fr-schema` `fr-sdk` 行同步声明 `profile`（默认 `sdk`）。
- `fr-config` Web presets `standard` 插件表 MUST 在 `tool-web` 后（`present` 前）补入 `tool-cordis`（`name: fr-tools-builtin/cordis`），使 standard 与 cordis 的差异只剩 Office 工具（对齐 dsh 0.4 `standard.patch.yml`）。
- `fr-config` 受限条件子集 MUST 支持 `ctx.headlessStartup.additionalWritableRoots` 操作数（返回去重后的绝对目录数组或 null；无 facts 时 null）；`EvalContext` 携带上一次 headless 启动 facts；`fr-config::startup::headless_startup_facts` MUST 以保守扫描解析 `--add-dir` 值（重复/附加形式、跳过其他取值选项、遇 `--` 停止、缺失值/未知选项/help/非绝对路径/含 NUL 一律不回填配置）。
- Headless bundle 的 `sandbox` 行 MUST 声明 `additional-writable-roots: !!js ctx.headlessStartup.additionalWritableRoots`；`fr-schema` `fr-sandbox` 行 MUST 声明可选字符串数组 `additional-writable-roots`。
- `fr-headless` runner MUST 在读取任务前预检 `--add-dir`：经 `sandbox-policy#resolve {}` 读取配置级 `additional_writable_roots`，任一请求目录缺失 MUST 以 dsh 文案 `headless --add-dir requires the sandbox-policy row to include headlessStartup.additionalWritableRoots; check the profile overlays` 失败；不再经 `sandbox-policy#register-writable-root` 做会话级注册（配置级根因此对子代理子会话继承生效）。
- 已知偏差（记录）：`models/initializeDefaultModel` 需要写入默认选择时无 `saveSelection` 实现（PRD 19.2 条 79），返回 `gateway/internal`；`deepseek-account` 按 Q3 排除，因此 shipped 组合下该分支不可达。

## Boundaries

### Allowed Changes
- crates/fr-wire/**
- crates/fr-llm/**
- crates/fr-llm-deepseek/**
- crates/fr-tools-builtin/**
- crates/fr-web-api/**
- crates/fr-web-gateway/**
- crates/fr-config/**
- crates/fr-schema/**
- crates/fr-headless/**
- crates/fr-sandbox/**
- crates/fr-sdk/**
- crates/fr-agent-preset/**
- crates/fr/src/assembly.rs
- crates/fr/tests/web_entry.rs
- crates/fr/tests/web_components_contract.rs
- crates/fr/tests/web_components_phase10.rs
- crates/fr/tests/sdk_flow.rs
- web/src/api/events.ts
- web/src/components/settings/SettingsPage.tsx
- web/src/components/plugins/PluginsMainPanel.tsx
- web/tests/components/components.test.ts
- web/tests/components/plan-goal.test.ts
- doc/catalog/config-catalog.md
- specs/generated/task-req-fr-phase10-1-protocol-entry.spec.md
- specs/generated/task-req-fr-phase10-cli-parity.spec.md
- specs/generated/task-req-fr-phase10-sdk-preset.spec.md
- specs/generated/task-req-fr-web-w2b-session.spec.md
- crates/*/AGENTS.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 Phase 10.2–10.8 的工作混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得用 `--write-baseline` 无理由增长基线

## Completion Criteria

Scenario: 转发白名单补齐 32 行并保持 dsh 顺序
  Test:
    Package: fr-wire
    Filter: services::tests::the_forwarded_event_whitelist_matches_the_dsh_source
  假设 读取 FORWARDED_EVENTS 全表
  当 与 dsh 0.4 remote-events.ts 的 32 行（2 waterfall + 30 emit）逐行比对
  那么 事件名、mode 与 session 资源声明逐项一致，新增三行位于 dsh 顺序

Scenario: 转发事件供给分类与可转发 emit 计数
  Test:
    Package: fr-wire
    Filter: services::tests::each_forwarded_event_provision_is_one_of_the_four_kinds
  假设 检查每行 EventProvision
  当 统计 is_forwarded_emit 为真的行
  那么 llm/models-updated 与 web/providers-changed 为 Live，plugin-manager/update-state 为 Dead，共 16 条可转发 emit

Scenario: mcp-manager/status 不转发
  Test:
    Package: fr-wire
    Filter: services::tests::mcp_manager_status_is_not_a_forwarded_event
  假设 查询 forwarded_events::lookup("mcp-manager/status")
  当 遍历 FORWARDED_EVENTS
  那么 该事件不存在于白名单

Scenario: 模型 listing 变更发射 llm/models-updated 带 provider 参数
  Test:
    Package: fr-llm-deepseek
    Filter: plugin_shell::tests::models_updated_notifier_emits_the_provider_argument
  假设 记录型假 host vtable
  当 调用 listing changed 通知器
  那么 emit 事件名为 llm/models-updated，JSON payload 为 {"args":["deepseek-official"]}

Scenario: listing cache 释放等待在途 load 与 changed 回调
  Test:
    Package: fr-llm-deepseek
    Filter: listing_tests::dispose_waits_for_an_in_flight_load_and_its_change_callback
  假设 首次加载与 changed 回调被通道阻塞
  当 另一个线程调用 dispose
  那么 dispose 在加载与 changed 都完成前不返回，释放后正常返回

Scenario: web provider 注册后发射 web/providers-changed
  Test:
    Package: fr-tools-builtin
    Filter: plugin_shell::extra_tests::setup_announces_the_web_providers_change
  假设 记录型 host vtable 经 HostLink 调用 web provider 变更发射辅助
  当 检查其 emit 记录
  那么 包含 web/providers-changed 且 payload 为 {"args":[]}

Scenario: 新转发事件按 dsh 参数形状桥接且死事件不转发
  Test:
    Package: fr-web-api
    Filter: interaction::tests::new_forwarded_events_forward_with_dsh_argument_shapes
  假设 payload 为 {"args":["deepseek-official"]} 与 {"args":[]}
  当 bridge_action 处理 llm/models-updated、web/providers-changed 与 plugin-manager/update-state
  那么 前两者转发并保留参数数组，后者返回 None

Scenario: initializeDefaultModel 配置了 provider key 时返回 void
  Test:
    Package: fr-web-api
    Filter: models::tests::initialize_default_model_skips_when_a_provider_key_is_configured
  假设 可配置 provider 的 api-key-env 经 credentials#describe 返回 configured:true
  当 models/initializeDefaultModel 执行
  那么 返回 void 且不查询 deepseek-account 目录

Scenario: initializeDefaultModel 缺省 api-key-env 取 schema 默认
  Test:
    Package: fr-web-api
    Filter: models::tests::initialize_default_model_reads_the_schema_default_api_key_env
  假设 provider 的设置命名空间 value 省略 api-key-env 而 schema 声明默认 DEFAULT_KEY，credentials 返回 configured:true
  当 models/initializeDefaultModel 执行
  那么 调用 credentials#describe 的引用为 DEFAULT_KEY 并返回 void

Scenario: initializeDefaultModel 无 account 模型时拒绝
  Test:
    Package: fr-web-api
    Filter: models::tests::initialize_default_model_rejects_an_empty_account_catalog
  假设 无可配置 API key 且目录不含 deepseek-account 组
  当 models/initializeDefaultModel 执行
  那么 失败码 models/provider-models-unavailable，消息为 provider "deepseek-account" has no available models，details 含 provider

Scenario: initializeDefaultModel 保留已列出的 account 默认
  Test:
    Package: fr-web-api
    Filter: models::tests::initialize_default_model_keeps_a_listed_account_default
  假设 currentSelection 为 deepseek-account/second-model 且该模型在目录中
  当 models/initializeDefaultModel 执行
  那么 返回 void 不触发保存路径

Scenario: initializeDefaultModel 设置缺失时报凭据服务不可用
  Test:
    Package: fr-web-api
    Filter: models::tests::initialize_default_model_reports_provider_credentials_unavailable
  假设 settings#listNamespaces 调用失败
  当 models/initializeDefaultModel 执行
  那么 失败码 models/provider-credentials-unavailable，消息 provider credentials are unavailable

Scenario: initializeDefaultModel 传播 credentials 读取失败
  Test:
    Package: fr-web-api
    Filter: models::tests::initialize_default_model_surfaces_credential_read_failure
  假设 credentials#describe 返回错误 credential read failed
  当 models/initializeDefaultModel 执行
  那么 失败消息保留 credential read failed（gateway/internal）

Scenario: initializeDefaultModel 无 saveSelection 时 fail-closed
  Test:
    Package: fr-web-api
    Filter: models::tests::initialize_default_model_fails_closed_without_save_selection
  假设 无可配置 key、account 首模型与已保存默认不同且需要改写
  当 models/initializeDefaultModel 执行
  那么 返回 gateway/internal 并说明无法保存默认选择

Scenario: fr-sdk profile 配置默认 sdk 并接受显式值
  Test:
    Package: fr-sdk
    Filter: config::tests::profile_defaults_to_sdk_and_parses_the_declared_profile
  假设 空配置、profile:"sdk-preset" 与非字符串 profile
  当 Config::parse 解析
  那么 缺省为 sdk、显式值保留、非字符串拒绝

Scenario: sdk-preset 真实入口 help 显示 profile 名
  Test:
    Package: fr
    Filter: sdk_preset_profile_help_and_dump
  假设 真实 fr 进程与临时 FR_HOME
  当 运行 fr sdk-preset --help 与 dump-config --profile sdk-preset
  那么 help 输出 Usage: fr sdk-preset [--help]，dump 含 sdk-entry/fr-sdk/profile: sdk-preset/agent-presets: true

Scenario: standard 与 cordis 共享 cordis_inspect 且只差 Office 工具
  Test:
    Package: fr-agent-preset
    Filter: executor::tests::standard_and_cordis_share_cordis_inspect_without_the_office_rows
  假设 编译 web presets 的 standard 与 cordis 插件行
  当 比较两者的工具 allow 集合
  那么 两者都含 cordis_inspect，cordis 等于 standard 去掉 document_* 工具

Scenario: headlessStartup 额外可写根条件表达式
  Test:
    Package: fr-config
    Filter: cond::tests::headless_startup_additional_writable_roots_expression
  假设 EvalContext 携带与不携带 facts
  当 求值 ctx.headlessStartup.additionalWritableRoots
  那么 有 facts 返回绝对目录数组、无 facts 返回 null，未知 ctx 路径拒绝

Scenario: startup facts 扫描合法 add-dir 调用
  Test:
    Package: fr-config
    Filter: headless_startup_facts_scan_add_dir_values
  假设 argv 同时含重复/附加/独立 --add-dir 与其他取值选项
  当 headless_startup_facts 扫描
  那么 去重保留首次顺序并跳过其他选项的操作数

Scenario: 非法或 help 调用不回填 add-dir 配置
  Test:
    Package: fr-config
    Filter: headless_startup_facts_drop_invalid_or_help_invocations
  假设 argv 含 --help、相对路径、含 NUL 路径、缺失值或未知选项
  当 headless_startup_facts 扫描
  那么 additional_writable_roots 为空

Scenario: headless --add-dir 在配置缺失时于读取任务前拒绝
  Test:
    Package: fr-headless
    Filter: runner::tests::headless_add_dir_missing_from_sandbox_config_fails_the_run
  假设 sandbox-policy#resolve 返回不含 /tmp/extra 的 additional_writable_roots
  当 run_values 以 --add-dir /tmp/extra 执行
  那么 返回 dsh 文案错误且不读取 stdin、不创建 Agent、不 followup

Scenario: headless --add-dir 通过预检且不再会话级注册
  Test:
    Package: fr-headless
    Filter: runner::tests::headless_permission_flags_apply_before_the_run_interval
  假设 sandbox-policy#resolve 返回包含 /tmp/extra 的配置级根
  当 run_values 以权限/审批/add-dir flags 执行
  那么 resolve 先于 create，resolve 请求空 payload，且不调用 register-writable-root

Scenario: sandbox 配置级额外可写根对每个会话继承
  Test:
    Package: fr-sandbox
    Filter: policy::tests::configured_additional_writable_roots_are_shared_by_every_session
  假设 PolicyHome 配置 additional-writable-roots=["/tmp/shared"]
  当 分别解析两个不同会话的 policy
  那么 两者都包含该额外可写根，且与运行时注册互相独立

Scenario: sandbox 配置行声明 additional-writable-roots
  Test:
    Package: fr-schema
    Filter: registry::tests::sandbox_rail_declares_the_additional_writable_roots_key
  假设 读取 fr-sandbox 行 schema
  当 校验额外可写根键
  那么 接受字符串数组与 null，拒绝非字符串元素

Scenario: fr-schema sdk 行声明 profile
  Test:
    Package: fr-schema
    Filter: registry::tests::sdk_rail_declares_the_profile_key
  假设 读取 fr-sdk 行 schema
  当 校验 profile 键
  那么 可选字符串缺省 sdk，非字符串被拒绝

Scenario: 网关广播监听表包含新增 live 事件
  Test:
    Package: fr-web-gateway
    Filter: plugin_shell::tests::broadcast_listened_events_carries_the_schedule_edge
  假设 读取 broadcast_listened_events 与 descriptor listen
  当 提取全部转发监听项
  那么 共 16 项且包含 llm/models-updated 与 web/providers-changed

Scenario: Web 合约事件表投影 32 行白名单
  Test:
    Package: fr
    Filter: the_forwarded_event_registry_projects_the_fr_wire_whitelist
  假设 读取 web/src/api/events.ts 与 FORWARDED_EVENTS
  当 比对行名、live 订阅集合与 dead 名称表
  那么 32 个事件名逐字存在、16 条 live emit 被订阅、死事件不注册
