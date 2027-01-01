spec: task
name: "Phase 10（SDK）：时间区带、初始化扩展、resume permissionMode 与 session/query 原生命令"
tags: [requirements, sdk, phase10]
satisfies: [REQ-FR-SDK]
---

## Intent

对齐 dsh 0.4.0-rc.1 SDK JSON-RPC server 的第一批 wire 行为：每个普通 prompt 记录校验并规范化后的 `clientTimeZone`（`{kind:'user', clientTimeZone}`，缺省按进程时区采样）；`initialize` 校验 `approvalRequests` 布尔与 `capabilities.userQuestions` 能力位，并按 `startup-wait-ms` 在 MCP 首次连接未 settle 时等待有限预算；`session/resume` 只接受 `sessionId` + 可选 `permissionMode`，并在恢复前校验/应用权限预设；新增 `session/query` 高层入口识别 `/compact`、`/permission`、`/plan`、`/goal`（含中文别名与 Unicode 分隔符规范化）原生命令，普通输入保持块顺序走 prompt 分支；命令执行后经 `session.query.completed` 通知报告最终 finishReason/finalResponse（等待命令准入的用户输入完成），错误结果立即结算。

## Decisions

- `fr-time-context` MUST 提供 `canonicalize-zone`（1801）与 `process-zone`（1802）服务方法：前者按 dsh `canonicalClientTimeZone` 规则（非空、无首尾空白、`UTC` 或 `Area/Location` 形状、CLDR 别名规范化、tzdb 可用）返回规范名或缺失；后者采样当前进程时区并规范化，无 IANA 身份时返回缺失。
- `fr-sdk` MUST 在 `session/prompt` 与 `session/query` 校验 `timeZone` 必须为字符串，并在创建 Session 之前用 `timeZone must be UTC or a valid IANA Area/Location name: <JSON string>` 拒绝非法显式值；prompt 的 `source` 为 `{kind:'user'}` 或 `{kind:'user', clientTimeZone}`；`session/query` 的命令分支不记录时区。
- `fr-sdk` MUST 在 `initialize` 校验 `approvalRequests` 为布尔，解析 `capabilities.userQuestions === true` 为启用位；配置行新增 `startup-wait-ms`（0..=2147483647，默认 0），`initialize` 以单次 `mcpManager#when-settled {timeoutMs}` 原生等待直到 settle 或预算耗尽，超时记录 pending 警示并继续。
- `fr-sdk` MUST 在 `session/resume` 拒绝未知参数、空/非字符串 `permissionMode`；存在 `permissionMode` 时先经 `permission-presets#resolve` 校验，再经 `session-persistence#session-resume` 预开恢复 Session、经 `permission-presets#set` 持久化，最后以 `preopened:true` 调 `agent#resume` 挂接（发布前 setup 窗口）。
- `fr-commands` MUST 在 descriptor 列表输出可选 `definitionId`；`fr-sdk` 的 `queryCommand` 按定义身份识别四个内置能力（`fr-command-compact`/`fr-command-permission`/`fr-command-plan`/`fr-command-goal`），支持精确名优先、中文别名（压缩/权限/计划/目标）、仅命令与分隔符规则（`/compact` 无参数、`/permission <rest>`、`/plan`/`/goal` 任意输入），并只把首个 Unicode 空白替换为空格。
- `fr-sdk` MUST 校验 `session/query` 参数（仅 `sessionId`/`contentBlocks`/`timeZone`、非空 sessionId、非空内容块数组）与内容块形状（text 仅 type/text；image 带 data 时仅 type/data/mimeType/name 且 mimeType 为四种栅格；无 data 时须有对象 attachment；全空白 text 拒绝），逐字复用 dsh 错误文案；命令携带的附件仅允许编码 image 块。
- `fr-sdk` MUST 在命令执行前登记 QueryActivity 观察该 Session 事件：`command/run` 取 commandId，`agent/inbox/spliced` 的 user 插入触发输入完成等待，`assistant/message` 提取文本为 finalResponse，`turn/end`/`agent/error` 决定 finishReason，`goal/change` 跟踪 goal 首次终态；完成后发送 `session.query.completed`（`{sessionId, commandId, finishReason, finalResponse}`），错误结果立即以 `error` 结算；Session 处置结束活动并报错。
- 已知偏差（记录）：`goal-round-driver` 尚未实现，`/goal` 创建后无自动续轮；`goal/activation-changed` 的 provider 卸载路径未接入；`session/resume permissionMode` 在 `agent#resume` 返回后应用（非 setup 回调内），理论窗口见 task_plan 偏差条。

## Boundaries

### Allowed Changes
- crates/fr-wire/src/services/session.rs
- crates/fr-wire/src/services/agent.rs
- crates/fr-time-context/**
- crates/fr-commands/**
- crates/fr-sdk/**
- crates/fr-schema/**
- crates/fr-config/src/bundles/sdk/**
- crates/*/AGENTS.md
- doc/catalog/config-catalog.md
- doc/size-baseline.json
- doc/unwrap-baseline.json
- specs/generated/task-req-fr-phase10-sdk-parity.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 approval/request、user-question/ask、ACP、CLI 或其他后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`

## Completion Criteria

Scenario: 客户端时区规范化与进程时区采样
  Test:
    Package: fr-time-context
    Filter: client_zone::tests::canonical_zone_matches_dsh_and_rejects_invalid_names
  假设 UTC、区域名、CLDR 别名、空/带空白/偏移/未知名称
  当 调用 canonicalize-zone 与 process-zone 服务方法
  那么 别名规范化为目标名，非法名称与未知名称返回缺失，进程时区返回规范名或缺失

Scenario: 命令行识别与中文别名
  Test:
    Package: fr-sdk
    Filter: query::tests::query_command_recognizes_desktop_forms_and_localized_aliases
  假设 生效 descriptor 含定义身份与中文别名
  当 调用 queryCommand 识别输入文本
  那么 四个内置能力按 dsh 规则识别并规范化分隔符，其余文本与阴影替换保持普通文本

Scenario: 查询内容块校验
  Test:
    Package: fr-sdk
    Filter: query::tests::query_content_validates_blocks_and_non_blank_text
  假设 非数组、空数组、畸形 text/image 块、全空白文本
  当 校验 session/query contentBlocks
  那么 每条拒绝文案与 dsh 逐字一致，合法块保持原顺序

Scenario: 初始化扩展与启动等待
  Test:
    Package: fr-sdk
    Filter: server::tests::initialize_validates_approval_flags_and_waits_for_mcp_settlement
  假设 approvalRequests 非布尔、startup-wait-ms 配置与 mcpManager 首次连接仍在进行
  当 调用 initialize
  那么 非布尔被拒；单次 when-settled {timeoutMs} 原生等待直到 settle 或超时，并记录 pending 警示

Scenario: prompt 时区记录与非法值前置拒绝
  Test:
    Package: fr-sdk
    Filter: server::tests::prompt_records_the_canonical_time_zone_and_rejects_invalid_before_creating
  假设 显式合法/非法时区、非字符串时区与缺省时区
  当 调用 session/prompt 与 session/query
  那么 显式非法值在创建 Session 前按 dsh 文案拒绝，合法值规范化写入 user source，缺省采样或省略

Scenario: resume permissionMode 校验与应用
  Test:
    Package: fr-sdk
    Filter: server::tests::resume_applies_permission_mode_and_validates_wire_params
  假设 未知参数、非法 permissionMode、未知预置与合法预置
  当 调用 session/resume
  那么 未知参数/非法值被拒，未知预置在开会话前拒绝，合法预置按 resolve→session-resume→set→agent-resume(preopened:true) 应用

Scenario: 原生命令与普通输入双分支
  Test:
    Package: fr-sdk
    Filter: server::tests::query_runs_native_commands_and_preserves_prompt_blocks
  假设 /plan 文本、/permission 预置、带图片命令与普通多块输入
  当 调用 session/query
  那么 命令分支执行并返回 command 回执与图片附件，普通输入保持块顺序返回 prompt 回执

Scenario: 命令活动完成通知
  Test:
    Package: fr-sdk
    Filter: query::tests::query_activity_completes_after_command_admitted_input_turn
  假设 命令执行期间准入 user 输入并完成一次模型回复
  当 通知桥按序处理 session 事件与状态翻转
  那么 在 idle 状态帧之后发送 session.query.completed，finalResponse 为最终回复文本

Scenario: 命令错误结果即时结算
  Test:
    Package: fr-sdk
    Filter: query::tests::query_activity_settles_error_results_and_disposal_immediately
  假设 命令结果为 error 或 Session 在输入完成前被处置
  当 观察活动状态
  那么 错误结果立即以 error 结算文本，处置结束活动且不发送完成通知
