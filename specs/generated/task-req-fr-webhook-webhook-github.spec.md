spec: task
name: "Webhook 规则运行时与 GitHub 适配器"
tags: [requirements, generated-draft, webhook, plugins, http, protocol]
satisfies: [REQ-FR-WEBHOOK]
---

## Intent

dsh 以 `packages/experimental/webhook`（`webhookRuntime` 服务：规则注册、fire-and-forget 分发、以 Workspace 为载体的 Session 创建）与 `packages/experimental/webhook-github`（精确 HTTP 路由的签名 GitHub 适配器）两包把经认证的外部事件转为可选的新根会话。PRD 19.2 条 134 将 webhook 移出 19.1 排除清单并要求行为与协议 1:1；fr 以 `fr-webhook` + `fr-webhook-github` 两个休眠 cdylib 插件落地，规则回调的跨插件端点化、取消载体、静态 preset 注册表、workspace detach 与 webServer 路由上限/注销等结构性偏差按 19.2 条 139 登记。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- fr-webhook MUST 是 dougong 插件（插件名/ schema 键 `fr-webhook`，provide `webhookRuntime`，inject `agent`/`agent-default-model`/`agentPresets`/`permission-presets`/`session-title`/`workspace`）：服务方法 describe=0、register=1、dispatch=2、release-by-owner=3；register 载荷 `{id, kind, run:{service, method}}` 校验非空 id/trimmed kind/唯一 id 与合法端点并记录 `caller_activation` 为 owner；关闭后 register/dispatch 以 `webhook runtime is closing` 拒绝；dispatch 同步校验 delivery（`kind`/`source`/`deliveryId` 非空且 trimmed、`receivedAt` 非负安全整数、`event` 存在，错误文案逐字 `webhook delivery kind must be a non-empty string` / `webhook delivery source must be a non-empty string` / `webhook delivery id must be a non-empty string` / `webhook delivery receivedAt must be a non-negative safe integer` / `webhook delivery must be lossless JSON`），随后对每个 kind 匹配规则独立启动调用并立即返回；单规则失败只告警不阻断同批其它规则，重复 delivery 再次运行规则（无去重/队列/重试/完成状态/状态监听/`whenIdle`）；release-by-owner 载荷 `{owner}`（非内核投递且 caller_activation 不等于 owner 时拒绝）隐藏并移除该 owner 的规则、置取消标志并 drain 其活跃调用；运行时 teardown 关闭并取消/join 全部活跃调用。
- 规则调用与会话创建 MUST：worker 调规则端点（载荷 `{"delivery": <VerifiedWebhookDelivery>}`）并解析 reply 为 `null` 或 Session request；reply 非对象/数组报 `webhook rule result must be null or a Session request object`；请求字段校验逐字——`workspacePath`/`title`/`prompt`/`agentPreset`/`permissionPreset` 非空字符串（错误 `webhook Session request <field> must be a non-empty string`）、`workspacePath` 绝对路径（`webhook Session request workspacePath must be absolute, got <JSON>`）、`model` 为对象（`webhook Session request model must be an object`）、`model.provider`/`model.model` 非空（`webhook Session request provider must be a non-empty string` / `... model must be a non-empty string`）、`model.maxTokens` 正安全整数（`webhook Session request model.maxTokens must be a positive safe integer`）；无 `model` 时读 `agent-default-model#currentSelection` 快照（provider/model/reasoningEffort），显式 `model` 不读默认且不传 reasoningEffort；调用顺序为 default-model（仅缺省）→ permission-presets resolve → agentPresets resolve（存在 broken 即拒绝）→ workspace create → agent create（sessionId=`webhook-<uuid>`、cwd=Workspace canonical path、meta 含 cwd/agentPreset、路由字段）→ agentPresets select（durable `agent-preset/selected` 并应用 plan）→ workspace attach → permission-presets set（无 notice 的领域 set）→ session-title rename → agent followup；每个异步等价边界检查取消；followup 为提交点（不等待 idle/结果）；消息为 user/role、uuid id、单文本块、source `{kind:"webhook", provider, source, deliveryId, ruleId, form:"notice", summary}`，summary 按 120 单元裁剪并追加 `…`。失败回滚：attach 前失败仅 dispose agent；attach 后失败（permission/title/followup）detach workspace + dispose agent；原错误保留，回滚失败告警 `webhook: Workspace detach for Session "<id>" rollback failed: <err>` / `webhook: Agent disposal for Session "<id>" rollback failed: <err>`；Workspace 创建不回滚；取消在 workspace/agent/attach 后按同规则回滚且不 prompt。
- fr-webhook-github MUST 是 dougong 插件（插件名/ schema 键 `fr-webhook-github`，provide `webhook-github`，inject `webServer`/`webhookRuntime`/`credentials`，listen `web/api/attach` 为事件 id 1）：服务方法 describe=0、handle=1；config 键 kebab-case 且全部必填 `source`/`path`/`secret-env`/`max-body-bytes`；`source` 必须 non-empty trimmed（`webhook-github source must be a non-empty trimmed string`），`path` 必须绝对非根 pathname 且无尾斜杠/query/fragment（`webhook-github path must be an absolute non-root pathname without a trailing slash, query, or fragment`），`secret-env` 必须满足 credential ref 语法 `^[A-Za-z_][A-Za-z0-9_]*$`，`max-body-bytes` 必须为正安全整数；setup 校验失败拒绝激活且不注册路由；成功后 grant `webServer` 调用 `webhook-github` 端点，路由注册延迟到 `web/api/attach` 事件（fr 载体在 web 入口 adopt 后才绑定监听器；attach 幂等一次）向 `webServer#register-route` 注册 `{kind:"exact", path, handler:{service:"webhook-github", method:1}, maxBodyBytes}`；teardown 对已注册路由调 `webServer#unregister-route` 注销。
- GitHub HTTP 契约 MUST：仅接受 POST（否则 405 + `allow: POST` + 文本 `method not allowed`）；`content-type` 仅接受 `application/json`（可带单个 `charset=utf-8`，大小写不敏感）否则 415 `content type must be application/json`；原始 body 以 `max-body-bytes` 限制（超限 413 `request body is too large`）、UTF-8 非法 400 `request body is not valid UTF-8`、读取失败/aborted 400 `request body was aborted`；要求 `x-hub-signature-256`/`x-github-delivery`/`x-github-event` 各恰一个非空值（缺失/重复/空值 400 `missing <name> header`）；每请求经 credentials resolve 读取 `secret-env`（缺值/空值 503 `GitHub webhook secret is unavailable`；解析异常/异常路径告警常量 `webhook-github: request failed` 并 503 `webhook ingress is unavailable`）；先对原始 body 做 HMAC-SHA256 常量时间校验（签名必须精确等于 `sha256=<小写 hex>`，空 payload/非法签名 401 `invalid webhook signature`）再解析 JSON（非法 JSON 400 `request body is not valid JSON`、非对象/数组 400 `GitHub webhook payload must be a JSON object`、非 lossless 数值 400 `GitHub webhook payload is not lossless JSON`）；成功构造 `{kind:"github", source, deliveryId, event:{name, payload}, receivedAt}` 并调用 `webhookRuntime#dispatch`，分发失败告警 `webhook-github: dispatch unavailable` 并 503 `webhook runtime is unavailable`，成功 202 空 body；任何告警/诊断不得包含 secret、signature 或 payload；文本响应内容类型为 `text/plain; charset=utf-8`。
- 载体与配置配套 MUST 按 PRD 19.2 条 139：fr-web 路由注册支持可选 `maxBodyBytes`（匹配路由的请求体上限覆盖默认 1 MiB 缓冲帽；超限 413 响应体为 `request body is too large` 且 `content-type: text/plain; charset=utf-8`），并提供 `webServer#unregister-route`（23）移除已注册路由；fr-wire 增 `webhookRuntime`/`webhook-github` 服务面常量、`webServer#METHOD_UNREGISTER_ROUTE`、`permission-presets#METHOD_RESOLVE/SET`（5/6）与 `workspace#METHOD_DETACH_SESSION`（15）；fr-permission-presets 的 resolve/set 与同会话 pin/command 串行化；fr-workspace detach_session 幂等移除会话账户且无变化不写；fr-schema 增 `fr-webhook` 空对象行与 `fr-webhook-github` 四必填行（键 kebab-case、未知键拒、`max-body-bytes` 正数上界 MAX_SAFE_INTEGER），两行在五入口 bundle 默认休眠不出现，经部署 patch 可真实装配，config catalog 休眠行说明与挂载指南更新。

## Boundaries

### Allowed Changes
- crates/fr-webhook/**
- crates/fr-webhook-github/**
- crates/fr-wire/src/services.rs
- crates/fr-schema/**
- crates/fr-web/**
- crates/fr-permission-presets/**
- crates/fr-workspace/**
- crates/fr/tests/**
- Cargo.toml
- Cargo.lock
- scripts/**
- doc/**

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: dispatch 快照返回且规则独立执行
  Test:
    Package: fr-webhook
    Filter: dispatch_snapshots_delivery_and_returns_before_rules_settle
  假设 注册一个延迟完成的 fixture 规则与一个会失败的规则及一个其它 kind 规则
  当 dispatch 一个 delivery 并立即返回后重复 dispatch
  那么 规则收到隔离的 delivery 快照、返回前不等待规则完成、失败不阻断同批、其它 kind 不调用、重复 delivery 再次调用

Scenario: 规则注册与 delivery 校验
  Test:
    Package: fr-webhook
    Filter: register_and_dispatch_refuse_malformed_inputs_with_verbatim_texts
  假设 以空 id/空 kind/非法 run/重复 id 注册，并以空字段或负 receivedAt 或缺失 event 分发
  当 调用 register/dispatch 时
  那么 逐字拒绝文案与 dsh 一致，关闭后 register/dispatch 报 webhook runtime is closing

Scenario: release-by-owner 隐藏取消并 drain
  Test:
    Package: fr-webhook
    Filter: release_by_owner_hides_cancels_and_drains_active_rules
  假设 一个活动规则调用阻塞在规则端点
  当 以 owner 调 release-by-owner 后再次 dispatch
  那么 释放调用等待该调用收口、新 dispatch 不再命中被释放规则、非 owner 调用拒绝、重复释放幂等

Scenario: 预检与创建顺序
  Test:
    Package: fr-webhook
    Filter: session_creation_follows_the_dsh_order_and_message_shape
  假设 规则返回完整 Session request，默认选择含 reasoningEffort
  当 运行时创建会话
  那么 调用顺序为 default-model→permission-resolve→preset-resolve→workspace-create→agent-create→preset-select→attach→permission-set→title→followup，followup 消息 source/summary 与 dsh 一致

Scenario: 显式模型与缺省模型
  Test:
    Package: fr-webhook
    Filter: explicit_model_skips_default_and_preserves_max_tokens_only
  假设 规则分别省略与显式提供 model
  当 运行时解析模型选择
  那么 缺省读 currentSelection 并携带 reasoningEffort，显式不读默认、不传 reasoningEffort 且透传 maxTokens

Scenario: 请求与 reply 畸形拒绝
  Test:
    Package: fr-webhook
    Filter: malformed_rule_results_are_rejected_before_any_side_effect
  假设 规则返回 null/数组/缺字段/相对 workspacePath/空文本/非法 model/maxTokens
  当 运行时校验
  那么 在产生任何副作用调用前按逐字文案拒绝

Scenario: 失败回滚与取消
  Test:
    Package: fr-webhook
    Filter: pre_attach_failures_dispose_and_post_attach_failures_detach_and_dispose
  假设 permission/title/followup 失败，或取消发生在 workspace/agent/attach 之后
  当 运行时收口
  那么 attach 前只 dispose agent、attach 后 detach+dispose、原错误保留且无 followup，workspace 创建保留，回滚失败告警

Scenario: 配置校验与路由注册注销
  Test:
    Package: fr-webhook-github
    Filter: config_validation_and_deferred_route_registration
  假设 配置依次含空/带空格 source、非法 path、非法 secret-env、非法 max-body-bytes 与合法配置
  当 插件激活
  那么 非法配置拒绝且不注册路由；合法配置 grant webServer 并注册 exact 路由含 maxBodyBytes；teardown 注销路由

Scenario: 签名请求验证分发 202
  Test:
    Package: fr-webhook-github
    Filter: signed_request_dispatches_and_answers_202
  假设 凭据可用且 runtime 可用，请求为合法 POST application/json 与正确 HMAC 签名
  当 适配器处理请求
  那么 返回 202 空 body 且 dispatch 收到 kind=github/source/deliveryId/event/receivedAt

Scenario: 凭据逐请求解析与签名校验
  Test:
    Package: fr-webhook-github
    Filter: secret_rotation_affects_the_next_request
  假设 secret 轮换且请求签名分别为旧/新密钥生成，或签名错误/空 body
  当 适配器处理请求
  那么 旧签名 401、新签名 202；secret 缺失/空 503；验证在 JSON 解析前发生

Scenario: 请求方法/内容类型/头/载荷拒绝
  Test:
    Package: fr-webhook-github
    Filter: invalid_methods_content_types_headers_and_payloads_are_rejected
  假设 非 POST、非 application/json（含非法参数）、缺/重复/空必需头、签名后的非法 JSON/数组/1e400
  当 适配器处理请求
  那么 分别返回 405(+allow:POST)/415/400/413 与逐字文本，不调用 dispatch

Scenario: body 上限与运输错误
  Test:
    Package: fr-webhook-github
    Filter: body_cap_utf8_and_transport_failures_answer_the_contract_texts
  假设 body 超 max-body-bytes、非法 UTF-8、凭据解析失败或 runtime dispatch 失败
  当 适配器处理请求
  那么 413/400/503 文案逐字，告警常量不泄漏 secret/signature/payload

Scenario: 载体路由上限与注销
  Test:
    Package: fr-web
    Filter: per_route_body_limit_answers_the_handler_text
  假设 fr-web 注册带 maxBodyBytes 的精确路由
  当 发送超出上限的请求体并随后注销路由
  那么 超限响应 413 且正文 request body is too large、注销后该路径 404

Scenario: schema 与休眠装配
  Test:
    Package: fr
    Filter: webhook_rows_stay_dormant_in_the_shipped_bundles
  假设 fr-schema 注册表与五入口 bundle
  当 校验两行配置并枚举默认行或部署 patch 启用
  那么 键/必填/上界正确、默认 bundle 不出现两行、patch 启用后真实 web 装配可注册路由并响应签名请求；config catalog 说明包含两行

Scenario: permission 与 workspace 支撑面
  Test:
    Package: fr-permission-presets
    Filter: resolve_and_set_expose_the_domain_methods
  假设 permission-presets 与 workspace 服务激活
  当 调用 resolve/set 与 detach_session
  那么 resolve 返回规格、set 写无 notice 事件且与初始 pin 串行；detach_session 幂等移除并可再次 attach

## Questions

- Source trace: doc/prd.md 19.2 条 134、139, dsh packages/experimental/webhook/src/{types,brand,index,session}.ts 与 tests/{runtime,session,loader-composition}.spec.ts, dsh packages/experimental/webhook-github/src/{types,body,handler,index}.ts 与 tests/{handler,body,config,loader-composition}.spec.ts, dsh packages/experimental/webhook-github/README.md、docs/subsystems/webhook.md、docs/user/guide/github-review.md, confidence: high（逐项行为移植；结构偏差登记 19.2 条 139）
- Replace pending test selectors with real test names before lifecycle verification.
