spec: task
name: "M5 W2-a Web RPC 派发桥（/api 信封 + schema gate + access + 聚合派发 + multipart 投影）"
tags: [requirements, web, rpc, w2]
satisfies: [REQ-FR-WEB-RPC]
---

## Intent

M5 Web 入口 W2 的传输骨架（附录 v3 §8.6/§12 W2）：把浏览器对 `/api/<namespace>/<method>` 的 POST 请求落成 dsh 对位的 unary RPC——网关在 `/api` prefix 座位上完成信封精确校验、端点描述符解析、exact named args 键集校验与 `fr-schema` 值校验、access 决策（在派发之前，fail-closed），再把已校验参数派发给聚合适配器 `fr-web-api`，并按 `{type:'server-response',rpcId,result}` 封套作答（binary 结果按 `multipart/form-data` 投影，大体积结果以 `bodyStream` 游标交载体分块拉取）。本片只交付**传输与校验骨架**：各 namespace 的业务方法（session 19 方法等）、上传两路与 `$events` 事件桥归后续切片；适配器对本片未实现的 namespace 如实答 `gateway/invocation-unavailable`，不伪造业务结果。
<!-- lint-ack: output-mode-coverage — 本片产出是 HTTP 信封与错误码（协议字节面），无 CLI 的 stdout/JSON/file-output 模式；可见输出由信封形状与状态族两组场景逐条钉住 -->

## Decisions

- **座位归属（继承 W1 判例）**：`/api` 的 RPC 座位由网关在 `webServer` 上注册 `prefix` 形状路由（`path="/api"`），其 handler 端点为网关自有选择子 `typertGateway#rpc-dispatch`。载体 `fr-web` 的既有派发链（`api_route` → `snapshot.match_route`）先命中 exact 路由（`/api/file` 等，W1-d），未命中才落到这条 prefix——exact 优于 prefix 是 W1-a 已钉的语义，本片不改载体派发逻辑，只在既有 `RouteRequest` 上增加一个可选 `peer` 字段承载已准入的 Peer。
- **Peer 传递（单次准入）**：载体在 `/api` 请求上已完成 `connection#admit`（403/401/peer 三选一，W1-b）。为避免网关二次做 HMAC 校验，载体把 `early_api_gate` 得到的 peer 文档写进 `RouteRequest.peer`（`{id, principal, interactions}`，`serde(default)` + `skip_serializing_if`，exact 路由忽略它）。网关不信任请求体自报的身份：`peer` 缺席即 `gateway/peer-disposed`（fail-closed），principal/interactions 只从该字段读。
- **信封与状态族逐字移植 dsh `rpc-host.ts` `rpcFetchHandler`**：非 `POST` 或端点段不合法（空段、`.`、`..`、或含 `[A-Za-z0-9_$.-]` 之外字符）→ 404 `not found`；`content-type` 去参数后非 `application/json` → 415 `content type must be application/json`；体非 JSON → 400 `body is not JSON`。信封级失败（非法信封、`method` 与端点不一致）不是 HTTP 错误：按 dsh `errorResponse`/`fullResponse` 的语义答 **200** + `{type:'server-response',rpcId,result:{ok:false,error:{code:'gateway/bad-request',...}}}`；`rpcId` 能从体里解出字符串就用它，否则用常量 `invalid-request`；`details.issues` 是校验失败条目数组（本片以 `{path,message}` 形状给出解析错误的位置与原因）。
- **封套形状**：成功 `{type:'server-response',rpcId,result:{ok:true,value?}}`——业务结果为 void/缺席时**不带** `value` 键（JSON 无 `undefined`，可选槽是唯一的缺席表示）；失败 `{type:'server-response',rpcId,result:{ok:false,error:{code,message,details}}}`，适配器给出的业务错误码**原样透传**（网关不改写业务错误）。
- **描述符注册（注册期即证明）**：适配器在 attach 后经 `typertGateway#register-endpoint` 逐条注册 `{namespace,method,mode,parameters:[{wire,required,schema}],resources?,cancellation?}`。注册时把每个参数的 wire schema 总体转换为 `fr_schema::Schema` 并跑一遍（未知 `kind` 是注册期错误，端点保持未注册）。同一 `namespace/method` 重复注册即错误（不静默覆盖）。
- **校验顺序（dsh `prepareInvocation`）**：`Peer 存活 → 描述符解析 → exact named args → fr-schema 校验 → access decide → 派发`。`args` 非对象 → `gateway/internal`（dsh `remoteRequest` 的普通错误，非信封错）；键集精确校验（dsh `assertExactArguments`）：未声明键或缺必填键 → `gateway/arguments-invalid`（`details.field` = 首个违规键），**不**剔除；类型不符 → `gateway/input-invalid`（`details.field` = 首个违规 wire 字段，`details.endpoint` 恒带规范端点）；未注册端点 → `gateway/invocation-unavailable`；`mode=stream` 描述符走 unary 派发（或反之）→ `gateway/signature-invalid`。校验逻辑**只有** `fr-schema` 一份实现（PRD CONFIG-3 判例），网关不手写第二套类型判定。
- **access 决策（fail-closed）**：owner principal 恒放行且不询问策略；非 owner 经 `remoteAccess#decide` 端点（网关静态 inject 的 `remoteAccess`，W1-c 建立的 `Decider` 抽象在此换成真实服务调用）：服务不可达或抛错 → `remote-access/denied` + `details.reason='policy-failed'`；策略拒绝 → `remote-access/denied` + `details={action, reason}`；描述符声明的 `resources` reader 无法解析（读者不可达/回复畸形）→ `remote-access/denied` + `details.reason='resource-invalid'`（不经策略）。被拒调用**绝不**触达适配器。
- **资源解析范围（本片）**：描述符的 `resources` 读者（`{service, method}` + 读者的 `args` 形参）经网关 vtable 调用，回复 `{resources: [{kind, id}]}` 或按 kind 分组的 id 列表；读者回复空集即 `resource-invalid`（事件语义的反面：调用不因无资源而放宽）。`lookup:agent`/`lookup:session`（Host 侧解析）归 W2-b，本片不声明 lookup 参数。
- **派发与投影（单一定义源）**：网关调 `webApi#rpc-call`，载荷 `{endpoint, args, principal, rpcId}`；适配器答 `{ok:true, value?, attachments?, bodyStream?}` 或 `{ok:false, error}`。投影函数（信封 + `attachments` → `content-type` 与字节）放在 `fr_wire::web` 的纯函数里，网关与适配器共用**一份**（大体积时适配器用同一函数产字节并交自身光标表，答 `bodyStream`，网关原样转交 `RouteReply.bodyStream`）。无附件且无光标 → `application/json`；有附件 → `multipart/form-data; boundary=<b>`，`metadata` 部件是信封 JSON，`attachments` 表在**顶层**（dsh `fullResponse`：`{...body, attachments:[{path, codec:'bytes', part:'bytes-<i>'}]}`，浏览器 `parseBinaryResponse` 读 `envelope.attachments`），每个字节部件以 `bytes-<i>` 命名。适配器不可达 → `gateway/service-unavailable`；适配器应答不可解析 → `gateway/internal`。
- **装配与授权次序（三条 grant，全部由提供方发起、在消费者首次 require 之前）**：(1) `fr-web`（webServer 拥有者）在 `web/api/attach` emit **之前**把 `webServer` 授予 `webApi` 与 `typertGateway`（二者在 attach 里 `register-route`）；(2) `fr-web-api` 在 attach 里先 `grant('webServer','webApi')`+`grant('typertGateway','webApi')` 再注册（网关日后 `webApi#rpc-call`）；(3) `fr-web-gateway` 在 `register_api_seat` 里先 `grant('webServer','typertGateway')` 再注册 `/api` prefix（载体日后派发时 `require typertGateway`）。网关的 `OwnerOnlyDecider` 退出（改真实 `remoteAccess`），`broadcast_event` 与 `rpc-dispatch` 共用同一决策面；两端静态 inject 集合不变（网关 `webServer`/`connection`/`remoteAccess`，适配器 `connection`/`typertGateway`/`fs`/`attachments`/`session-persistence`）。
- **本片顺带修复的两处 W1 遗留装配缺陷**（e2e 探点首次暴露，假 vtable 测试掩盖）：(a) `fr-web` 从不在 attach 前把 `webServer` 授予 `webApi`/`typertGateway`，导致 `register-route` 在真机被 `undeclared_dependency` 拒绝——改为在 emit 之前 grant（emit 的监听器在事件派发内运行）；(b) `fr-web-connection` 的凭据读面把 `credentials#read-record` 的 `null`（记录不存在的哨兵）当成「存在但格式错」，导致每次真机启动都拒绝——改为 `null` 即 `None`。两处都补了回归钉测。
- **测试替身**：网关侧用「真 ShellState + 假 vtable」钉测（vtable 的 `require` 按 `(service,method)` 脚本化应答：`remoteAccess#decide`、读者端点、`webApi#rpc-call`）；适配器侧用其既有 `Services` trait 替身。端到端一条：真装 web profile 的 `crates/fr/tests/web_entry.rs` 增一条探点，断言网关的 `/api` prefix 路由已注册到载体的路由表且 exact 优先。

## Boundaries

### Allowed Changes
- crates/fr-web-gateway/**
- crates/fr-web-api/**
- crates/fr-web/**
- crates/fr-web-connection/**
- crates/fr-wire/**
- crates/fr/**
- doc/requirements-intake.md
- doc/coverage-audit.md
- knowledge/requirements/req-fr-web-web-m5-httpd-rpc.md
- knowledge/requirements/req-fr-web-rpc-web-rpc-m5-w2-a.md
- specs/generated/task-req-fr-web-w2a-rpc-bridge.spec.md
- .planning/**

### Forbidden
- 不得实现 session/commands/goals 等任何 namespace 的具体业务方法冒充本片完成（未实现即 `gateway/invocation-unavailable`）
- 不得实现上传两路或 `$events` 事件桥
- 不得手写第二套参数校验逻辑替代 `fr-schema`
- 不得让网关信任请求体自报的 principal/interactions（只从载体交来的 `peer` 读；缺席即拒绝）
- 不得在被 access 拒绝后仍调用适配器
- 不得改变网关或适配器的 descriptor 静态 inject 集合
- 不得改 `REQ-FR-WEB-RPC` 条款来让验证通过
- 不得放宽既有断言或 lint 配置
- 任何领域 crate 不得依赖入口 crate

## Completion Criteria

Rule: rpc-seat — /api 座位与信封

Scenario: 非 POST 与非法端点的 404
  Test:
    Package: fr-web-gateway
    Filter: rpc_seat_rejects_non_post_and_malformed_endpoints
  层级: unit
  替身: 纯路径/方法判定
  假设 请求分别为 `GET /api/session/list`、`POST /api/session//list`、`POST /api/session/../list`、`POST /api/ses sion/list`
  当 网关的 /api 座位处理
  那么 全部 404 `not found`，且不解析信封（适配器未被调用）

Scenario: content-type 与体解析的 415/400
  Test:
    Package: fr-web-gateway
    Filter: rpc_seat_answers_415_and_400_for_media_type_and_body
  层级: unit
  替身: 脚本化适配器
  假设 请求分别带 `content-type: text/plain`、带 `application/json; charset=utf-8` 但体为 `not json`
  当 处理
  那么 前者 415 `content type must be application/json`；后者 400 `body is not JSON`

Scenario: 信封精确键集与 bad-request 封套
  Test:
    Package: fr-web-gateway
    Filter: invalid_envelopes_answer_an_error_envelope_with_the_rpc_id
  层级: unit
  替身: 脚本化适配器
  假设 体分别为缺 `type`、多带一个键、`type` 为 `server-response`、`rpcId` 为数字、rpcId 合法但 `payload` 缺失
  当 处理
  那么 全部 HTTP 200 且 `result.ok=false`、`error.code='gateway/bad-request'`、`error.details.issues` 非空；`rpcId` 可解出时回显，否则为 `invalid-request`

Scenario: method 与端点不一致
  Test:
    Package: fr-web-gateway
    Filter: envelope_method_must_match_the_endpoint
  层级: unit
  替身: 脚本化适配器
  假设 信封 `method` 为 `session/list`、路径端点为 `session/page`
  当 处理
  那么 `gateway/bad-request`，message 为 `method "session/list" does not match endpoint "session/page"`

Rule: schema-gate — 描述符注册与参数校验

Scenario: 注册期拒绝未知 wire kind
  Test:
    Package: fr-web-gateway
    Filter: descriptor_registration_rejects_an_unknown_wire_kind
  层级: unit
  替身: 真实注册表
  假设 描述符参数 schema 为 `{"kind":"bogus"}`
  当 注册
  那么 注册失败，随后对该端点的调用答 `gateway/invocation-unavailable`（端点未注册）

Scenario: 重复注册即错误
  Test:
    Package: fr-web-gateway
    Filter: duplicate_descriptor_registration_fails
  层级: unit
  替身: 真实注册表
  假设 同一 `namespace/method` 注册两次
  当 第二次注册
  那么 失败且原描述符保持可用

Scenario: exact named args 键集校验与 input-invalid
  Test:
    Package: fr-web-gateway
    Filter: exact_named_args_reject_extra_and_report_the_first_bad_field
  层级: unit
  替身: 真实描述符
  假设 描述符声明必填 string `sessionId`；调用分别为「仅 `sessionId`」、带额外字段 `extra:1`、缺 `sessionId`、`sessionId` 为数字、`args` 为数组
  当 校验
  那么 仅声明字段那一次成功并原样派发 `sessionId`；额外字段与缺必填均 `gateway/arguments-invalid`（dsh `assertExactArguments` 拒绝键集，不剔除）且 `details.field` 分别为 `extra` 与 `sessionId`；类型不符 `gateway/input-invalid`（`details.field='sessionId'`）；`args` 非对象为 `gateway/internal`（dsh `remoteRequest` 普通错误）

Scenario: 未注册端点与 mode 不符
  Test:
    Package: fr-web-gateway
    Filter: unknown_endpoint_and_mode_mismatch_are_refused
  层级: unit
  替身: 真实注册表
  假设 调用未注册的 `session/bogus`；对 `mode=stream` 端点走 unary 派发
  当 处理
  那么 前者 `gateway/invocation-unavailable`；后者 `gateway/signature-invalid`

Rule: access — 决策顺序与 fail-closed

Scenario: owner 恒放行且不询问策略
  Test:
    Package: fr-web-gateway
    Filter: owner_calls_never_consult_the_policy
  层级: unit
  替身: 计数式假 vtable
  假设 载体交来 owner peer，调用已注册端点
  当 派发
  那么 适配器被调用一次，`remoteAccess#decide` 调用次数为 0

Scenario: 非 owner 策略失败与拒绝
  Test:
    Package: fr-web-gateway
    Filter: non_owner_decisions_fail_closed
  层级: unit
  替身: 脚本化假 vtable
  假设 非 owner；策略端点分别抛错、回复 `{allow:false, reason:'no-grant'}`、回复 `{allow:true}`
  当 派发
  那么 依次 `remote-access/denied`（`details.reason='policy-failed'`）、`remote-access/denied`（`details.action` 与 `details.reason='no-grant'`）、放行并调用适配器一次

Scenario: 决策在参数校验之后
  Test:
    Package: fr-web-gateway
    Filter: argument_validation_precedes_the_access_decision
  层级: unit
  替身: 计数式假 vtable
  假设 非 owner 且 args 违反描述符
  当 处理
  那么 `gateway/input-invalid` 且 `remoteAccess#decide` 调用次数为 0

Scenario: 资源读者失败即 resource-invalid
  Test:
    Package: fr-web-gateway
    Filter: unresolvable_resource_reader_denies_without_asking_policy
  层级: unit
  替身: 脚本化假 vtable
  假设 非 owner，描述符声明 `resources` 读者且读者端点失败
  当 处理
  那么 `remote-access/denied`（`details.reason='resource-invalid'`），且 `remoteAccess#decide` 调用次数为 0

Scenario: 已释放 Peer 拒绝
  Test:
    Package: fr-web-gateway
    Filter: a_request_without_an_admitted_peer_is_refused
  层级: unit
  替身: 脚本化适配器
  假设 请求文档不带 `peer`
  当 处理
  那么 `gateway/peer-disposed`，适配器未被调用

Rule: dispatch — 派发与结果投影

Scenario: 聚合派发携带端点与已校验参数
  Test:
    Package: fr-web-gateway
    Filter: dispatch_carries_the_endpoint_and_the_validated_arguments
  层级: unit
  替身: 捕获式假 vtable
  假设 一次带额外字段的合法调用
  当 派发
  那么 适配器收到 `{endpoint:'<ns>/<method>', args:<无额外字段>, principal, rpcId}`

Scenario: 成功封套的 value 缺席语义
  Test:
    Package: fr-web-gateway
    Filter: a_void_result_carries_no_value_key
  层级: unit
  替身: 脚本化假 vtable
  假设 适配器分别答 `{ok:true,value:{items:[]}}` 与 `{ok:true}`
  当 作答
  那么 前者封套带 `value`；后者封套**不带** `value` 键

Scenario: binary 结果 multipart 投影
  Test:
    Package: fr-web-gateway
    Filter: attachments_project_as_multipart_with_metadata_and_bytes_parts
  层级: unit
  替身: 脚本化假 vtable
  假设 适配器答 `{ok:true, value:{}, attachments:[{path:['data'], bytes:<base64>}]}`
  当 作答
  那么 `content-type` 为 `multipart/form-data; boundary=<b>`；体含 `metadata` 部件（`result.attachments[0]` 为 `{path:['data'],codec:'bytes',part:'bytes-0'}`）与 `bytes-0` 字节部件，且 `bytes-0` 的字节逐字节等于原字节

Scenario: 失败封套透传与适配器故障
  Test:
    Package: fr-web-gateway
    Filter: adapter_failures_and_business_errors_are_reported_verbatim
  层级: unit
  替身: 脚本化假 vtable
  假设 适配器分别答 `{ok:false,error:{code:'session/x',message:'m',details:{k:1}}}`、传输失败、不可解析文档
  当 作答
  那么 依次：业务错误封套原样（code 未改写）、`gateway/service-unavailable`、`gateway/internal`

Rule: assembly — 装配与适配器归属

Scenario: exact 路由优先于 /api 前缀
  Test:
    Package: fr-web
    Filter: an_exact_api_route_wins_over_the_rpc_prefix
  层级: integration
  替身: 真实路由表 + 脚本化端点
  假设 路由表同时注册 exact `/api/file` 与 prefix `/api`
  当 请求 `/api/file` 与 `/api/session.list`
  那么 前者命中 exact 路由；后者回落到 `/api` prefix（最长前缀/exact 优先的既有语义未被本片削弱）

Scenario: 适配器未实现 namespace 如实拒绝
  Test:
    Package: fr-web-api
    Filter: unimplemented_namespaces_answer_invocation_unavailable
  层级: unit
  替身: 纯派发表
  假设 适配器收到 `{endpoint:'session.list', ...}`（本片未实现任何业务方法）
  当 `webApi#rpc-call`
  那么 答 `{ok:false, error:{code:'gateway/invocation-unavailable'}}`，不伪造任何 value

Scenario: 真装后 /api 座位落在活路由表
  Test:
    Package: fr
    Filter: web_assembly_registers_the_api_rpc_prefix_seat
  层级: e2e
  替身: 真装 web profile + 真实 cdylib 工件
  假设 web profile 真装启动（listener 绑 OS 分配端口）
  当 启动完成后读载体的活路由表
  那么 `/api` prefix 已注册（网关 attach 时注册，`emit` 的异步派发落入表内），且 `/api/file`/`/api/session.export` 仍是 exact（不被 prefix 遮蔽）

Scenario: 派发面形状与授权次序
  Test:
    Package: fr-web-api
    Filter: the_rpc_call_face_is_registered_after_the_grant
  层级: unit
  替身: 真实 ShellState + 假 grant
  假设 attach 事件处理
  当 依次执行
  那么 先 `grant('typertGateway','webApi')` 成功后才逐条注册描述符；descriptor 静态 inject 不变
