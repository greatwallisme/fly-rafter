spec: task
name: "Phase 10.3：可选依赖降级与 dougong ABI v11 optional 对齐"
tags: [requirements, web-api, sdk, acp, headless, phase10]
satisfies: [REQ-FR-WEB-API, REQ-FR-SDK, REQ-FR-ACP, REQ-FR-HEADLESS]
---

## Intent

收口 dsh 0.4 的 `ctx.get(...)` 可选服务语义：把 fr-web-api（`auxiliaryModel`/`subprocess`）、fr-sdk（`permission-presets`）、fr-acp（`fs`/`session-projections`）与 fr-headless（`permission-presets`/`approval`/`sandbox-policy`）的静态必需依赖迁移到 dougong ABI v11 descriptor `optional`（能力声明不产生依赖边，provider 缺席时不阻塞激活、撤回不 drain、`require` 答 `inactive_dependency`），并按 dsh 语义在各调用点降级或报运行期缺服务错误。`fr-sdk` 的 `approval`/`user-questions` 可选应答者由 Phase 10.2 的独立 `fr-sdk-answerer` 激活承担；terminal-panel 侧栏后端执行体属 fr-shell 的实现位置差异（外部行为一致），保持既有 `terminals#3011/3012` 服务缝并记录。

## Decisions

- dougong 依赖升 `0.13.0`（ABI v11，D38）：descriptor `optional` 名字只进入激活 `require` 能力基准（`inject ∪ optional`，绕过 grant 表），不进入内核依赖边；缺席答 `STATUS_INACTIVE`/`inactive_dependency`；畸形 `optional` 在加载期以 `plugin_load` 拒绝。
- `fr-wire` MUST 提供 `outbound::is_inactive_dependency(detail)` 识别内核 `inactive_dependency` 拒绝文本供各可选消费方共享。
- `fr-web-api` descriptor MUST 将 `auxiliaryModel`/`subprocess` 从 inject 迁至 optional：`auxiliaryModel` 缺席时 `models/catalog` 静默省略 `auxiliarySlots`/`auxiliaryAutomatic`（dsh `ctx.get` 缺失）；`subprocess` 缺席时 `workspaceFiles/search` 答 `workspace-file/search-failed` 且消息为 `Workspace file search requires a subprocess provider`（其余 launch/read 失败保持既有措辞）。
- `fr-sdk` descriptor MUST 将 `permission-presets` 迁至 optional：`session/resume` 带 `permissionMode` 但服务缺席时答 `session/resume permissionMode requires the permission-presets service`；不带 `permissionMode` 的恢复照常工作。`approval`/`user-questions` 不在 `fr-sdk` 静态边。
- `fr-acp` descriptor MUST 将 `session-projections`/`fs` 迁至 optional：`fs` 缺席时 `session/new` 保留请求 cwd 原拼写（dsh `fs === undefined`）；`session-projections` 缺席时 `modelSelection` 读取按无记录选择回落部署兜底（`recorded_selection` 答 `Ok(None)`）。
- `fr-headless` descriptor MUST 将 `permission-presets`/`approval`/`sandbox-policy` 迁至 optional：预检阶段缺服务分别报 `headless --permission-mode requires the permissionPresets service`、`headless --approval-policy requires the approval service`、`headless --add-dir requires the sandbox-policy row to include headlessStartup.additionalWritableRoots; check the profile overlays`；无对应 flag 时 headless 照常运行；`--add-dir` 仅在请求根非空时校验。
- `fr-commands` descriptor MUST 将 `permission-presets` 迁至 optional（仅 `/permission` 命令使用），使 SDK 组合在缺该 provider 时真实 boot 并通过 `sdk-entry` 激活（/permission 执行时返回服务拒绝）。
- boot join 对非必需行只给共享 2s 窗口：可选 provider 若慢于窗口，消费方按缺席降级/报错（dsh headless 会 await loader 完成；记录为时机差异，非默认 shipped bundle 行为）。
- 已知偏差（记录）：terminal-panel 侧栏后端执行体仍在 fr-shell（`terminals#3011/3012` 配置/注册/注销），不改外部行为；`fr-sdk-answerer` 行仍静态声明 `approval`/`user-questions`（缺任一 provider 时该行 Pending，`fr-sdk` 主服务仍激活可用）；`fr-agent-loop`/`fr-tools-builtin` 等兄弟行仍静态依赖部分 provider（完整裁减组合仍 park/fail，需后续切片）。

## Boundaries

### Allowed Changes
- crates/fr-wire/src/outbound.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/src/models.rs
- crates/fr-web-api/src/models/tests.rs
- crates/fr-web-api/src/roster/search.rs
- crates/fr-web-api/src/roster/search_tests.rs
- crates/fr-sdk/src/wire.rs
- crates/fr-sdk/src/server.rs
- crates/fr-sdk/src/server/tests.rs
- crates/fr-acp/src/wire.rs
- crates/fr-acp/src/server.rs
- crates/fr-acp/src/server/handler_tests.rs
- crates/fr-acp/src/model_control.rs
- crates/fr-headless/src/plugin_shell.rs
- crates/fr-headless/src/runner/run_flow.rs
- crates/fr-headless/src/runner/tests.rs
- crates/fr-commands/src/plugin_shell.rs
- crates/fr-commands/AGENTS.md
- crates/fr/tests/optional_deps_boot.rs
- doc/prd.md
- crates/*/AGENTS.md
- Cargo.toml
- Cargo.lock
- specs/generated/task-req-fr-phase10-3-optional-deps.spec.md
- .planning/**

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖（rlib 支撑件除外）、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: 可选拒绝识别 helper
  Test:
    Package: fr-wire
    Filter: inactive_dependency_detection_matches_host_and_detail_shapes
  假设 宿主 require 失败文本（带 detail JSON）、裸 code 文本、undeclared 与普通失败
  当 `is_inactive_dependency` 判定
  那么 仅 `inactive_dependency` 形态返回 true。

Scenario: web-api descriptor 将 auxiliaryModel/subprocess 声明为 optional
  Test:
    Package: fr-web-api
    Filter: attach_event_registers_exact_routes_without_a_webserver_static_edge
  假设 web-api descriptor 被解析
  当 检查 inject/optional 表
  那么 optional 精确为 `auxiliaryModel`/`subprocess`，二者不在 inject，webServer 仍不在静态边。

Scenario: auxiliaryModel 缺席时 catalog 静默省略 auxiliary 字段
  Test:
    Package: fr-web-api
    Filter: model_catalog_omits_auxiliary_fields_when_the_service_is_unavailable
  假设 auxiliaryModel#list 返回 inactive_dependency 拒绝
  当 models/catalog 执行
  那么 `auxiliarySlots` 与 `auxiliaryAutomatic` 均省略。

Scenario: subprocess 缺席时搜索答 dsh 缺 provider 文案
  Test:
    Package: fr-web-api
    Filter: search_dispatch_classifies_exit_codes_and_launch_failures
  假设 subprocess#resolveExecutable 返回 inactive_dependency 拒绝
  当 workspaceFiles/search 执行
  那么 失败码 `workspace-file/search-failed` 且消息为 `Workspace file search requires a subprocess provider`。

Scenario: sdk descriptor 将 permission-presets 声明为 optional
  Test:
    Package: fr-sdk
    Filter: descriptor_pins_the_provider_face_injections_and_listeners
  假设 fr-sdk descriptor 被解析
  当 检查 inject/optional 表
  那么 permission-presets 在 optional 且不在 inject。

Scenario: sdk resume permissionMode 缺服务答 dsh 运行期错误
  Test:
    Package: fr-sdk
    Filter: resume_permission_mode_requires_the_permission_presets_service
  假设 permission-presets#resolve 返回 inactive_dependency
  当 session/resume 分别携带与省略 permissionMode
  那么 携带时答 `session/resume permissionMode requires the permission-presets service` 且不打开历史，省略时恢复成功。

Scenario: acp descriptor 将 fs/session-projections 声明为 optional
  Test:
    Package: fr-acp
    Filter: descriptor_pins_the_provider_face_injections_and_listeners
  假设 fr-acp descriptor 被解析
  当 检查 inject/optional 表
  那么 optional 精确为 `session-projections`/`fs` 且二者不在 inject。

Scenario: acp 缺 fs 时保留请求 cwd
  Test:
    Package: fr-acp
    Filter: new_session_keeps_the_requested_cwd_when_fs_is_absent
  假设 fs#resolve 返回 inactive_dependency
  当 session/new 创建会话
  那么 会话头 cwd/meta.cwd 保持请求拼写。

Scenario: acp 缺 session-projections 时回落部署选择
  Test:
    Package: fr-acp
    Filter: missing_session_projections_degrades_to_the_deployment_fallback
  假设 session-projections#state-of 返回 inactive_dependency
  当 recorded_selection 与 ModelControl.current 读取
  那么 recorded_selection 答 None，current 返回部署兜底。

Scenario: headless descriptor 将三个 flag 服务声明为 optional
  Test:
    Package: fr-headless
    Filter: descriptor_declares_the_runner_surface
  假设 fr-headless descriptor 被解析
  当 检查 inject/optional 表
  那么 permission-presets/approval/sandbox-policy 在 optional 且不在 inject。

Scenario: headless 缺可选 flag provider 报 dsh 运行期错误
  Test:
    Package: fr-headless
    Filter: headless_missing_optional_flag_providers_report_the_dsh_errors
  假设 permission-presets/approval/sandbox-policy 分别返回 inactive_dependency
  当 传入对应 flag 运行 run_values
  那么 各自返回 dsh 缺服务错误且不读 stdin。

Scenario: headless 服务在场时 flag 仍按序生效
  Test:
    Package: fr-headless
    Filter: headless_permission_flags_apply_before_the_run_interval
  假设 三个 provider 在场
  当 传入 permission/approval/add-dir flag 运行
  那么 预检先于 create，策略写入按既有顺序执行。

Scenario: commands descriptor 将 permission-presets 声明为 optional
  Test:
    Package: fr-commands
    Filter: descriptor_declares_the_commands_face
  假设 fr-commands descriptor 被解析
  当 检查 inject/optional 表
  那么 permission-presets 在 optional 且不在 inject，其余命令依赖不变。

Scenario: sdk 组合缺 permission-presets 真实 boot 激活
  Test:
    Package: fr
    Filter: sdk_profile_boots_without_the_optional_permission_presets_provider
  假设 sdk profile 经 overlay 禁用 permission-presets 行
  当 真实 cdylib 装配 boot
  那么 permission-presets 服务缺席而 sdk-startup 激活成功。

Scenario: headless 组合缺 permission-presets 真实 boot 激活
  Test:
    Package: fr
    Filter: headless_profile_boots_without_the_optional_permission_presets_provider
  假设 headless profile 经 overlay 禁用 permission-presets 行
  当 真实 cdylib 装配 boot
  那么 permission-presets 服务缺席而 headless-startup 激活成功。

Scenario: web 组合缺 auxiliary-model 真实 boot 激活
  Test:
    Package: fr
    Filter: web_profile_boots_without_the_optional_auxiliary_model_provider
  假设 web profile 经 overlay 禁用 auxiliary-model 行（端口 0）
  当 真实 cdylib 装配 boot
  那么 auxiliaryModel 服务缺席而 webApi 激活成功。
