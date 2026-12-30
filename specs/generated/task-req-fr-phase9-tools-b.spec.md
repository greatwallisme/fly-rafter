spec: task
name: "Phase 9 切片 2：错误码 / 附件 / LLM / workspace-changes 超时 / 沙箱 / worktree 命名 / SSH 协议"
tags: [requirements, tools, llm, attachment, worktree, ssh, phase9]
satisfies: [REQ-FR-LLM, REQ-FR-TOOLS, REQ-FR-CONFIG, REQ-FR-WEB-API]
---

## Intent

实施 dsh 0.4.0-rc.1 对齐 Phase 9 切片 2：`INVALID_TOOL_ARGUMENTS`、`shell-fs-tool-error-codes`、`attachment-error-codes`/`attachment-read-access`、`pi-image-resize-defaults`/`pi-image-dimensions`、`llm-error-builtin-codes`/`llm-request-purpose-declarations`、`model-listing-refresh`、`workspace-changes-timeout`、`generated-worktree-names`、SSH 协议版本 3；`sandbox-unsupported-policy-error` 与 `llm-type-map-declarations` 核对为不适用并记录，`archive-worktrees` 归档清理挂入 Phase 10（归档事件管线）。

## Decisions

- `INVALID_TOOL_ARGUMENTS` MUST：已完成工具参数不是单个 JSON 对象时（DeepSeek Messages 在 `message_stop` 且非 max-tokens；pi-ai 系在工具调用关闭且非 length）以 `INVALID_TOOL_ARGUMENTS` 失败，消息 `Tool call "<name>": <problem>\n\nReceived arguments:\n<raw>`（pi-ai 走修复路径，空/空白视为 `{}`）；`MALFORMED_RESPONSE` 只覆盖协议/流形状；默认 normal retry 列表包含 `INVALID_TOOL_ARGUMENTS`。
- `llm-error-builtin-codes` MUST：`LlmError::try_new` 只接受内置 failure code 或 `HTTP_<digits>`；任意 provider code 经 `LlmError::from_failure`/`failure_from_code` 重抛；`LLM_FAILURE_CODES` 与 dsh 清单一致。
- `llm-request-purpose-declarations` MUST：`fr-llm` 不再声明共享 `CallPurpose` 联合；`GenerateOptions.purpose: Option<String>` 由 producer 常量声明（`fr-compaction::COMPACTION_PURPOSE`、`fr-session-title-llm::SESSION_TITLE_PURPOSE`），wire 原样透传未知 purpose。
- `shell-fs-tool-error-codes` MUST：bash/pwsh 在无沙箱执行器时收到 `sandbox_permissions`/`justification`（含单字段与非空 justification）以及 `run_in_background: true` 且 `enable-run-in-background: false` 时以 `ToolArgsError`/`INVALID_ARGS` + `invalid arguments: ` 前缀拒绝；shell 参数校验错误同用 `ToolArgsError`/`INVALID_ARGS`；write/edit/apply_patch 无沙箱后端收到升级字段同用 `INVALID_ARGS` 与 `(no sandboxing filesystem to escalate)` 文案；`read_image` 在无图像输入路由上返回 `ImageInputError`/`MODEL_DOES_NOT_SUPPORT_IMAGES`。
- `attachment-error-codes` MUST：模型请求因附件读取失败时 `turn/end` 记录 `AttachmentError` 的具体 code（`ATTACHMENT_*`/`INVALID_IMAGE`/`IMAGE_TOO_LARGE` 等）而非 `TRANSPORT`/`UNKNOWN`；`read_image` 等工具逃逸的附件错误保留 `AttachmentError` code。
- `attachment-read-access` MUST：`session/attachment` 接受 `{sessionId, attachment: ImageAttachmentRef}`（完整引用），不再读取 Session 日志、不检查 membership 或 Session 存在；`{sessionId, attachmentId}` 形状与不完整引用以 `gateway/bad-request` 拒绝；附件错误以 `session/attachment-invalid` + 具体 code/message 映射；web 客户端发送完整引用。
- `pi-image-resize-defaults` MUST：`ImageRequestTarget` 区分 `maxImageBytes`（硬上限）与 `imageTargetBytes`（软目标），要求 `imageTargetBytes <= maxImageBytes`；请求图片按质量阶梯编码，超过硬上限时按 `max(minShrinkFactor, sqrt(bytes/(byteHeadroom*maxImageBytes)))` 缩小，1x1 仍超限时以 `IMAGE_REQUEST_TOO_LARGE` 失败；transform version 升至 `request-image-v7` 且描述符包含两项目标与 resize 控制；DeepSeek 目录字段改名 `imageTargetBytes`（默认 2 MiB，硬上限 32 MiB，超限拒绝）；附件配置新增 `request-image-min-shrink-factor`（默认 1.1，>1）与 `request-image-byte-headroom`（默认 0.95，(0,1]）。
- `pi-image-dimensions` MUST：pi-ai 系 profile 未指定维度时默认宽高上限 2000px；新增 `request-image-budget-count`（默认 20，要求 `count <= floor(maxRequestImageBytes/4)`）与 `request-image-max-dimension`；每图有效硬上限 `min(floor(maxRequestImageBytes/budgetCount/4)*3, requestImageMaxBytes)` 且软目标等于硬上限。
- `model-listing-refresh` MUST：DeepSeek 路由首次访问 `/models` 等待一次加载，之后按 `models-max-age-ms`（默认 600000）后台自动刷新，失败保留上次成功列表并只告警一次失败串，成功变化触发 changed 回调；`models-timeout-ms` 默认 5000；列表条目按 id 去重、无可用能力条目隐藏；列出的能力覆盖内置目录并遵守 `leading-only` 取消继承；未认证时保留内置目录。
- `workspace-changes-timeout` MUST：`fr-changes` 默认 `timeout-ms` 为 3000，schema 行与 web/tui bundle 同步。
- `generated-worktree-names` MUST：省略 name 时生成 `dsh-<Session UUID 前 8 hex>-<4 随机 hex>`（无 UUID 时 `dsh-<8 随机 hex>`），`name-prefix` 默认 `dsh-`。
- `environment-protocol-1` MUST：fr-ssh helper 协议版本升至 3（客户端/helper/嵌入 PTC worker 共享）。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`。

## Boundaries

### Allowed Changes
- crates/fr-llm/**
- crates/fr-llm-deepseek/**
- crates/fr-llm-openai/**
- crates/fr-llm-anthropic/**
- crates/fr-compaction/**
- crates/fr-session-title-llm/**
- crates/fr-agent-loop/**
- crates/fr-attachment/**
- crates/fr-tools-builtin/**
- crates/fr-web-api/**
- crates/fr-changes/**
- crates/fr-worktree/**
- crates/fr-ssh/**
- crates/fr-ssh-helper-runtime/**
- crates/fr-schema/**
- crates/fr-config/**
- web/src/components/**
- crates/fr/tests/**
- doc/catalog/**
- doc/size-baseline.json
- doc/unwrap-baseline.json
- doc/dependency-baseline.json
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase9-tools-b.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目（agent-team/im/ralph/cua/telemetry/account/shared-texture/device-hub/remote-config/host-auth/plugin-market）
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件、深层 tests 目录或新的内联 `#[cfg(test)] mod`
- 不得把 Phase 10 项（archive-worktrees 清理/归档事件/goal-round-driver/session-auto-resume/mcpManager.watch/侧栏 Agent 终端/旧 web 垫片）提前混入本切片

## Completion Criteria

Scenario: 构造器只接受内置 code 且 from_failure 接受任意 code
  Test:
    Package: fr-llm
    Filter: builtin_codes_only_for_the_constructor_and_any_code_for_from_failure
  假设 用自定义 code 调 `LlmError::try_new`，再用同一 code 经 `from_failure` 重抛
  当 构造器与重抛路径分别执行
  那么 构造器返回 `NonBuiltinCode`，`from_failure` 成功并保留 code/status

Scenario: 工具参数错误消息与 dsh 一致
  Test:
    Package: fr-llm
    Filter: invalid_tool_arguments_message_matches_dsh
  假设 已完成工具参数为非对象 `[]` 与截断 JSON `{"tasks": [`
  当 构造 `INVALID_TOOL_ARGUMENTS`
  那么 非对象消息为 `Tool call "read": Tool arguments must be a JSON object\n\nReceived arguments:\n[]`，截断 JSON 消息包含 raw 且以 Received arguments 结尾

Scenario: DeepSeek 非法工具参数按 INVALID_TOOL_ARGUMENTS 拒绝
  Test:
    Package: fr-llm-deepseek
    Filter: message_stop_settlement_arms
  假设 message_stop 时工具参数为截断 JSON 或数组，或 stop 为 max_tokens
  当 settle 校验
  那么 非 max-tokens 以 `INVALID_TOOL_ARGUMENTS` 拒绝，max-tokens 保留截断调用

Scenario: OpenAI chat 非法工具参数在非截断时失败
  Test:
    Package: fr-llm-openai
    Filter: invalid_completed_tool_arguments_fail_unless_truncated
  假设 完成的工具调用参数为截断 JSON 或 `[1]`，或 finish_reason 为 length
  当 end_of_stream 结算
  那么 非 length 返回 `INVALID_TOOL_ARGUMENTS` 且不发 block-end，length 保持截断且不报错

Scenario: OpenAI responses 非法工具参数在终态失败
  Test:
    Package: fr-llm-openai
    Filter: responses_stream::tests::invalid_completed_tool_arguments_fail_unless_truncated
  假设 function_call item 完成参数为 `[1]` 或截断 JSON
  当 response.completed / response.incomplete(max_output_tokens) 到达
  那么 completed 以 `INVALID_TOOL_ARGUMENTS` 失败，incomplete 保留截断

Scenario: Anthropic 非法工具参数在非 length 时记录失败
  Test:
    Package: fr-llm-anthropic
    Filter: invalid_completed_tool_arguments_fail_unless_length
  假设 content_block_stop 的工具参数为 `[1]` 或截断 JSON，stop_reason 为 tool_use 或 max_tokens
  当 关闭块并结算
  那么 tool_use 记录 `INVALID_TOOL_ARGUMENTS` 且不发 block-end，max_tokens 不记录错误

Scenario: 默认重试列表包含 INVALID_TOOL_ARGUMENTS
  Test:
    Package: fr-llm
    Filter: retry_policy_defaults_and_local_delay
  假设 retryPolicy 省略
  当 解析 normal 默认策略
  那么 retryable codes 为 6 项且第二项为 `INVALID_TOOL_ARGUMENTS`

Scenario: purpose 由 producer 声明并原样透传
  Test:
    Package: fr-llm
    Filter: generate_options_purpose_values
  假设 构造 `GenerateOptions` 并设置 `compaction`/`session-title` 字符串
  当 读写 purpose 字段
  那么 值原样保留（无共享枚举）

Scenario: shell 未广告升级字段与禁用后台为 INVALID_ARGS
  Test:
    Package: fr-tools-builtin
    Filter: unadvertised_escalation_and_disabled_background_are_invalid_args
  假设 组合无沙箱执行器时传入升级字段（含单 justification），或 `enable-run-in-background: false` 时传 `run_in_background: true`
  当 bash 执行参数校验
  那么 以 `ToolArgsError`/`INVALID_ARGS` 与 `invalid arguments: ` 前缀拒绝

Scenario: shell 参数校验错误使用 ToolArgsError
  Test:
    Package: fr-tools-builtin
    Filter: validation_refusals_pin_the_texts
  假设 command 为空或 timeoutMs 为 0，或存在执行器但升级字段配对缺失
  当 bash 执行参数校验
  那么 空命令/零超时为 `invalid arguments: invalid ...`，缺配对保持 `invalid escalation: ...`

Scenario: fs 工具无沙箱后端时升级字段为 INVALID_ARGS
  Test:
    Package: fr-tools-builtin
    Filter: fs_sandbox::tests::refusal_arms_pin_the_texts
  假设 write 调用在 `advertised=false` 时携带升级对或单 justification
  当 resolve_policy
  那么 返回 `ToolArgsError`/`INVALID_ARGS` 与 `(no sandboxing filesystem to escalate)` 文案

Scenario: read_image 无图像路由返回 MODEL_DOES_NOT_SUPPORT_IMAGES
  Test:
    Package: fr-tools-builtin
    Filter: route_gate_refuses_the_unresolvable_and_imageless_models
  假设 当前路由只声明 text 输入
  当 read_image 执行
  那么 错误 code 为 `MODEL_DOES_NOT_SUPPORT_IMAGES`、name 为 `ImageInputError`

Scenario: 请求图片硬上限触发缩小与 IMAGE_REQUEST_TOO_LARGE
  Test:
    Package: fr-attachment
    Filter: hard_limit_shrinks_and_reports_image_request_too_large
  假设 64x64 图片以软目标 16、硬上限 1024 请求，再以硬上限 1 请求
  当 request image pipeline 生成版本
  那么 第一次输出字节 <= 1024，第二次以 `IMAGE_REQUEST_TOO_LARGE` 与 1x1 文案失败

Scenario: 请求图片目标校验拒绝倒置与零值
  Test:
    Package: fr-attachment
    Filter: validate_target_pins_positive_messages
  假设 target 的宽/高/maxImageBytes/imageTargetBytes 为 0，或 imageTargetBytes > maxImageBytes
  当 validate_target
  那么 依声明顺序报 positive integer，倒置报 `Image request imageTargetBytes must not exceed maxImageBytes.`

Scenario: 请求图片描述符升级到 v7 并含双目标与 resize 控制
  Test:
    Package: fr-attachment
    Filter: descriptor_and_variant_id_pin_dsh_identity
  假设 附件与 target(32,32,512,512) 及默认 resize policy
  当 计算 variant id
  那么 摘要为 `sha256:262e04f7...`（v7 描述符）

Scenario: DeepSeek imageTargetBytes 超 32 MiB 被拒绝
  Test:
    Package: fr-llm-deepseek
    Filter: image_target_bytes_rejects_over_the_provider_hard_limit
  假设 目录模型声明 `imageTargetBytes = 32 MiB + 1`
  当 resolve_adapter_options
  那么 拒绝文案为 `... imageTargetBytes must be a positive safe integer no greater than 32 MiB`

Scenario: pi-ai 预算计数与维度默认值和校验
  Test:
    Package: fr-llm-openai
    Filter: image_budget_count_and_dimension_defaults_and_bounds
  假设 profile 省略新键，或 budget-count 超过 max-request-image-bytes/4
  当 resolve_route_profile
  那么 默认 20/None/1 MiB，超限报 `max-request-image-bytes must allow four base64 bytes per request-image-budget-count`

Scenario: pi-ai 路由目标使用分配上限与 2000px 默认维度
  Test:
    Package: fr-llm-openai
    Filter: route_image_target_uses_allocated_cap_and_default_dimensions
  假设 4096x2048 图片与 20 MiB/20 分配、2 MiB 上限的 profile
  当 route_image_target
  那么 maxImageBytes/imageTargetBytes 为 786432，尺寸为 2000x1000

Scenario: Anthropic 路由目标使用分配上限与 2000px 默认维度
  Test:
    Package: fr-llm-anthropic
    Filter: route_image_target_uses_allocated_cap_and_default_dimensions
  假设 4096x2048 图片与 20 MiB/20 分配、2 MiB 上限的 profile
  当 route_image_target
  那么 maxImageBytes/imageTargetBytes 为 786432，尺寸为 2000x1000

Scenario: session/attachment 读取完整引用且不读日志
  Test:
    Package: fr-web-api
    Filter: attachment_reads_an_image_from_the_supplied_reference_without_log_access
  假设 调用携带 `{sessionId, attachment: 完整 ImageAttachmentRef}`
  当 attachment 端点执行
  那么 仅调用 attachments#read-image 并原样转发引用，返回 data/attachment

Scenario: session/attachment 不检查 Session 存在或 membership
  Test:
    Package: fr-web-api
    Filter: attachment_does_not_check_session_existence_or_membership
  假设 调用携带不存在的 sessionId 与任意完整引用
  当 attachment 端点执行
  那么 读取成功并返回附件

Scenario: session/attachment 拒绝旧形状与不完整引用
  Test:
    Package: fr-web-api
    Filter: attachment_requires_a_complete_reference
  假设 调用使用 `{sessionId, attachmentId}` 或缺少字段的 attachment
  当 attachment 端点执行
  那么 返回 `gateway/bad-request` 且不调用附件服务

Scenario: session/attachment 映射附件错误码与消息
  Test:
    Package: fr-web-api
    Filter: attachment_maps_an_attachment_error_to_invalid
  假设 附件服务返回 `{attachmentError:{code,message}}`
  当 attachment 端点执行
  那么 返回 `session/attachment-invalid`，message 为附件消息、reason 为附件 code

Scenario: DeepSeek 模型列表解析与去重
  Test:
    Package: fr-llm-deepseek
    Filter: parse_model_listing_decodes_usable_and_unusable_entries
  假设 `/models` 响应含可用条目、不可用条目、重复 id 与无 id 行
  当 parse_model_listing
  那么 保留两个唯一 id 条目、skipped=2，可用条目事实正确解码

Scenario: DeepSeek 模型列表缺少 data 或空列表被拒绝
  Test:
    Package: fr-llm-deepseek
    Filter: parse_model_listing_refuses_missing_data_and_empty_entries
  假设 响应无 data 数组或没有可用条目
  当 parse_model_listing
  那么 以 `INVALID_RESPONSE` 拒绝

Scenario: DeepSeek 列表端点只取 origin
  Test:
    Package: fr-llm-deepseek
    Filter: model_listing_url_keeps_only_the_origin
  假设 Messages root 含路径/查询
  当 model_listing_url
  那么 返回 `scheme://authority/models`

Scenario: DeepSeek 列表层叠到内置目录并隐藏不可用条目
  Test:
    Package: fr-llm-deepseek
    Filter: listing_layers_over_the_supported_catalog_and_hides_unusable_entries
  假设 列表包含同名条目（text-only、leading-only、addition-only）、新条目与不可用条目
  当 resolve_listed_catalog
  那么 同名条目覆盖名称/窗口/maxTokens 上限/模态并移除继承更新能力与图片上限，不可用条目隐藏，新条目保留

Scenario: DeepSeek 列表缓存首次加载与过期后台刷新
  Test:
    Package: fr-llm-deepseek
    Filter: first_access_loads_and_stale_access_refreshes_in_the_background
  假设 首次访问加载列表，随后在 maxAge 前后再次访问
  当 view 执行
  那么 首次等待加载、新鲜期不重复加载、过期先返回旧列表并后台加载第二次

Scenario: DeepSeek 列表加载失败保留上次成功列表
  Test:
    Package: fr-llm-deepseek
    Filter: a_failed_load_keeps_the_last_successful_listing
  假设 首次加载成功，后续加载失败
  当 view 执行
  那么 失败不抛错且保留（或未建立时为空）的上次列表

Scenario: DeepSeek 列表刷新时间配置默认值与边界
  Test:
    Package: fr-llm-deepseek
    Filter: listing_timing_defaults_and_bounds
  假设 省略配置、timeout=0、maxAge 超安全整数、maxAge=0
  当 resolve_adapter_options
  那么 默认 5000/600000，越界拒绝，0 允许

Scenario: workspace-changes 默认超时为 3000ms
  Test:
    Package: fr-changes
    Filter: default_timeout_is_three_seconds
  假设 使用默认 ChangesConfig
  当 读取 timeout_ms
  那么 为 3000

Scenario: 生成的 worktree 名称带 Session UUID 前缀与随机后缀
  Test:
    Package: fr-worktree
    Filter: resolve_validates_names_and_revisions
  假设 省略 name，Session id 含 UUID 或不含 UUID
  当 resolve
  那么 生成 `dsh-<8hex>-<4hex>` 或 `dsh-<8hex>`，显式非法名称保持拒绝

Scenario: SSH helper 握手声明协议版本 3
  Test:
    Package: fr-ssh-helper-runtime
    Filter: direct_helper_handshake_verifies_identity_and_ptc_launch
  假设 直接启动 helper 并完成 hello 握手
  当 检查 hello 回复
  那么 protocol 为 3 且身份/PTC 校验通过
