spec: task
name: "Phase 9 切片 3b/3c：workspace environments v3 / session-environment / working-directory host 与 access / sandbox 可写根 / exec-host policy 与 change_host、list_host"
tags: [requirements, tools, workspace, sandbox, exec-host, config, phase9]
satisfies: [REQ-FR-TOOLS, REQ-FR-CONFIG, REQ-FR-WEB]
---

## Intent

实施 dsh 0.4.0-rc.1 对齐 Phase 9 切片 3b/3c：workspace 域升级到 environments v3（含 v2 记录启动迁移与 environments 表），新增 `session-environment` 生产者（turn start 记录 `environment/change`、注册可写根、模型上下文）；`working-directory` 增加 host/setHost/access waterfall 与 `workspace-root/change.host` 写入；`sandbox-policy` 支持额外可写根与运行时注册；新增 opt-in 的 `execHosts` 元数据注册表与 `execHostPolicy`（switch 风格 allowed hosts、选中主机上下文、`list_host`/`change_host` 条件工具）。

## Decisions

- workspace 域 MUST：`DOMAIN_VERSION=3`、`compatibleVersions=[2]`、`tables=["workspaces","environments"]`；`WorkspaceRecord` v3 字段 `title/defaultEnvironmentId/sessionIds/createdAt/updatedAt`（不存 path），环境记录 `resources/createdAt/updatedAt`（首个资源为主目录）；启动时恢复 pending mutation、将 v2 `path` 记录重写为 v3 + 默认环境、清理无主环境；创建/删除 workspace 同步创建/删除默认环境；`resolveBySession`、`environments.get/setResources/unavailable` 服务方法与 `environment/change` 事件可读。
- `session-environment` MUST：provide `session-environment`（context-text 端点）；inject `fs`/`sandbox-policy`/`system-prompt`/`session-persistence`/`workspace`；监听 `agent/created`/`agent/pre-step`/`session/disposed`；turn start 无记录时经 `workspace#resolveBySession`（子代理回退父会话）取得默认环境并追加 `environment/change`；列出环境资源去掉 header cwd，经 fs 校验存在目录并按包含关系去重；变化时先注销旧 token 再经 `sandbox-policy#registerWritableRoot` 注册；上下文文本为 `Other directories of this session: [...]`（无目录为空）。
- `working-directory` MUST：从 `workspace-root/change` 折叠可选 `host`；`host` 读取与 `setHost` 写入（无目录移动、同选择不写、无 notice）；`set`/`ensure`/`setHost` 提交前派发 `working-directory/access` waterfall（请求含 agent/path/host 省略或 null），监听器拒绝即失败；`set` 移动本地时清除 host 并发送 changed notice；`ensure` 恢复保留当前 host。
- `sandbox-policy` MUST：`additionalWritableRoots` 配置与每 Session 运行时 `registerWritableRoot`/unregister token；resolve 结果合并配置与注册项（去重、绝对路径无 NUL 校验）；`workspace-write` 上下文附额外目录声明；seatbelt/bwrap/landlock/fs fence 使用额外根（物理目录、拒绝符号链接拼写）；SSH policy 携带 `additionalWritableRoots`。
- `exec-host-policy` MUST：provide `execHostPolicy`；`execHosts` 提供注册表 list/get/register/unregister；每 Session allowed hosts 由日志最后一条 `plugin:exec-host-policy/allowed-hosts` 记录决定（默认仅 local，非空、机器不重复）；`currentHost`/`setCurrentHost`/`canSwitchHosts`/`localAlias`/上下文（order 105 的字面量 101）；`list_host`/`change_host` 以 `conditional` 工具注册并按 Agent source 可见（仅允许主机数 >1 时可见）；change_host 校验别名/本地 cwd 拒绝/远程 cwd 绝对路径，调用 `working-directory#setHost`，render 文案与 presentCall 对齐 dsh；`on_event` 回显负载。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`。

## Boundaries

### Allowed Changes
- crates/fr-workspace/**
- crates/fr-session-environment/**
- crates/fr-working-directory/**
- crates/fr-sandbox/**
- crates/fr-fs-domain/**
- crates/fr-ssh/**
- crates/fr-ssh-helper-runtime/**
- crates/fr-exec-host/**
- crates/fr-exec-host-policy/**
- crates/fr-wire/**
- crates/fr-schema/**
- crates/fr-config/**
- crates/fr-system-prompt/**
- crates/fr/**
- doc/prd.md
- doc/catalog/**
- doc/size-baseline.json
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase9-tools-d.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件、深层 tests 目录或新的内联 `#[cfg(test)] mod`
- 不得把 Phase 10 项（Web workspace environments 帧/API、Web exec-host UI）提前混入本切片

## Completion Criteria

Scenario: workspace 创建默认环境并支持 setResources/unavailable/resolveBySession
  Test:
    Package: fr-workspace
    Filter: environments_v3_create_set_resources_and_resolve_by_session
  假设 创建 workspace 后读取默认环境、修改资源列表、查询不可用目录与按 Session 解析
  当 registry 环境方法执行
  那么 默认环境含主目录，setResources 校验重复/不存在，unavailable 返回缺失项，resolveBySession 返回所属 workspace

Scenario: workspace v2 记录启动重写为 environments v3
  Test:
    Package: fr-workspace
    Filter: version_two_records_rewrite_to_environments_on_start
  假设 存储中只有 v2 path 记录
  当 registry.start
  那么 行改为 defaultEnvironmentId 且无 path，生成环境行，baseline path 正确

Scenario: session-environment 描述符与目录过滤规则
  Test:
    Package: fr-session-environment
    Filter: tests::descriptor_provides_and_injects_the_environment_plugin
  假设 读取 descriptor
  当 解析 JSON
  那么 provide/inject/listen 与切片契约一致

Scenario: session-environment other directories 顺序与排除 cwd
  Test:
    Package: fr-session-environment
    Filter: tests::other_directories_exclude_the_header_cwd_in_order
  假设 环境资源含 header cwd 与其他目录
  当 other_directories
  那么 按环境顺序排除 cwd

Scenario: session-environment usable 目录过滤
  Test:
    Package: fr-session-environment
    Filter: tests::usable_directories_filter_missing_nested_and_main_roots
  假设 候选根含主目录、嵌套、缺失与相对路径
  当 usable_from
  那么 仅保留独立存在目录

Scenario: session-environment 上下文文本
  Test:
    Package: fr-session-environment
    Filter: tests::context_text_names_exactly_the_registered_directories
  假设 已注册目录列表
  当 context_text
  那么 空列表为空串，否则输出 `Other directories of this session: [...]`

Scenario: working-directory setHost 写入选择且不移动目录
  Test:
    Package: fr-working-directory
    Filter: core::tests::set_host_records_the_selection_without_moving_the_directory
  假设 已提交本地目录
  当 setHost(build) 与 setHost(null)
  那么 host 读回一致、目录不变、无 notice、同选择不写日志

Scenario: working-directory access waterfall 拒绝提交
  Test:
    Package: fr-working-directory
    Filter: core::tests::access_refusal_blocks_set_ensure_and_set_host
  假设 access 监听器返回拒绝
  当 set/ensure/setHost
  那么 均返回拒绝且不写日志

Scenario: working-directory 从日志折叠 host 且 set 清除 host
  Test:
    Package: fr-working-directory
    Filter: core::tests::host_folds_from_workspace_root_change_and_set_clears_it
  假设 已选择非本地 host
  当 本地 set 移动目录
  那么 host 清除并追加本地变更事件

Scenario: sandbox 运行时可写根注册叠加配置根
  Test:
    Package: fr-sandbox
    Filter: policy::tests::writable_root_registrations_layer_over_configured_roots
  假设 配置 additionalWritableRoots 与会话注册
  当 resolve
  那么 会话注册叠加且仅对该会话可见，unregister 后移除，非法根拒绝

Scenario: sandbox 额外根物理校验
  Test:
    Package: fr-sandbox
    Filter: policy::tests::workspace_writable_roots_validate_additional_directories
  假设 存在/不存在额外目录
  当 workspace_writable_roots
  那么 存在目录加入，缺失目录报错

Scenario: exec-host 注册表往返
  Test:
    Package: fr-exec-host
    Filter: tests::register_list_get_and_unregister_round_trip
  假设 注册 build 主机
  当 list/重复注册/unregister
  那么 列表返回元数据，重复拒绝，注销后为空

Scenario: exec-host-policy 配置与工具 schema 对齐 dsh
  Test:
    Package: fr-exec-host-policy
    Filter: tests::config_defaults_to_switch_style_and_local_alias
  假设 默认/parameter/空 alias 配置
  当 resolve_config
  那么 默认 switch/local，parameter 拒绝，空 alias 拒绝

Scenario: exec-host-policy 工具行与描述对齐 dsh
  Test:
    Package: fr-exec-host-policy
    Filter: tests::tool_rows_carry_the_dsh_names_and_schemas
  假设 工具注册行
  当 读取 list_host/change_host 行
  那么 名称、conditional、required 与描述逐字一致

Scenario: exec-host-policy allowed hosts 机器唯一性
  Test:
    Package: fr-exec-host-policy
    Filter: tests::allowed_hosts_validate_machine_uniqueness
  假设 重复 local 或空列表
  当 set_allowed_hosts
  那么 按 dsh 文案拒绝，合法列表通过

Scenario: exec-host-policy change_host 渲染与卡片对齐 dsh
  Test:
    Package: fr-exec-host-policy
    Filter: tests::render_and_present_call_match_the_dsh_text
  假设 成功选择远程主机或本地主机
  当 render/presentCall
  那么 文本与卡片标题对齐 dsh

Scenario: exec-host-policy 工具错误信封
  Test:
    Package: fr-exec-host-policy
    Filter: tests::body_error_envelopes_carry_name_code_and_message
  假设 参数错误与缺上下文错误
  当 生成信封
  那么 name/code/message 与 dsh 族一致
