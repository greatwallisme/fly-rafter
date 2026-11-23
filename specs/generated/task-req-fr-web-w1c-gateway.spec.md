spec: task
name: "M5 W1-c gateway（mux 帧协议 + $events + schema gate + remote-access 机制）"
tags: [requirements, web, gateway, remote-access, w1c]
satisfies: [REQ-FR-WEB-GATEWAY, REQ-FR-WEB-REMOTE-ACCESS]
---

## Intent

M5 Web 入口的第四片（附录 v3 §6/§7/§12 W1-c）：把 `/api/remote.mux` 的协议面与 `$events` 事件流落成真实现，并把非 owner 的方法级访问控制机制（`decide`/快照/`follow`/资源解析）建成 `fr-remote-access`。socket 的物理面属载体 `fr-web`（W1-a/W1-b 判例：载体持全部 socket，含 TLS 会话与 RFC6455 帧层），本片交付协议状态机与策略机制；载体与网关以「每收一帧一次 `require` 往返」连接，网关从不持有 socket。RPC 方法注册表与业务派发桥属 W1-d，本片只定义端点注册面与未注册端点的真实拒绝语义。

## Decisions

- **socket 归属（继承 W1-a/W1-b 判例）**：跨 dylib 不能移交 `StreamOwned`（不可序列化）也不能移交裸 fd（TLS 会话层随之丢失）。故 mux 物理面留 `fr-web`（握手、读写、Ping/Pong、close 码、心跳计时），协议面留 `fr-web-gateway`（帧解析/校验、逻辑流状态机、uplink 预算、`$events`、schema gate、access 顺序）。**不引入第二条通道**。
- **逐帧往返形状**：载体每收一条 WS 文本帧 → `require(typertGateway#METHOD_MUX_FRAME, {text, bytes})` → 网关应答 `{downlinks: [<下行帧对象>], close?: {code, reason}}`。载体按 `downlinks` 逐条写文本帧；`close` 存在则按码关闭。`bytes` 是整条文本帧的 UTF-8 字节数（uplink 预算的计费单位，含 frame overhead，故由载体度量、网关不重算）。
- **帧模型（逐字对齐 dsh `stream-protocol.ts`）**：上行四型 `open{streamId,endpoint,payload}` / `item{streamId,value?}` / `end{streamId}` / `cancel{streamId}`；下行三型 `item{streamId,value?}` / `error{streamId,error{code,message,details}}` / `end{streamId}`。字段集合**精确**：`end`/`cancel` 恰 `{type,streamId}`，`item` 恰 `{type,streamId}` 或 `{type,streamId,value}`，`open` 恰 `{type,streamId,endpoint,payload}`；任一多键/缺键/`streamId` 非非空字符串即非法帧。`value` 仅接受 JSON 值（`null` 视为有值）。
- **关闭码**：binary 帧 → `1003 'text messages required'`；非 JSON / 非对象 / 未知 `type` / 非法帧 / 活跃流上的重复 `open` → `1008 'invalid Remote stream request'`。
- **流生命周期**：`open` 建档（先建 inbox 再开流，使 `open` 之后立刻到达的 item 落进 inbox 而不丢）；downlink 结算后流离开表并 `fail` inbox（未读 item 丢弃）；**已离表的流**收到 `item`/`end`/`cancel` 静默丢弃（不产生下行、不关闭 socket）——只有仍在表内的重复 `open` 才是协议违规。
- **uplink 预算**：每流 `stream-inbox-bytes`（默认 262144），按整条文本帧 UTF-8 字节累计；超预算以 `gateway/uplink-overflow` 失败、`end` 之后再来 item 以 `gateway/protocol` 失败；两者都以 `error` 帧下发（details 带 `endpoint`）并 abort 该逻辑流，**socket 不断**。
- **`$events`**：`open` 的 `payload` 必须恰为 `{args:{}}`（缺 `args` 或 `args` 非空对象均 `gateway/arguments-invalid`）；事件源未注册 → `gateway/service-unavailable`；开流即丢弃 uplink；首帧恒 `{type:'ready',clientId,host:{home}}` 先于一切事件；下行 `emit{event,args}` / `waterfall{event,eventId,agentId,request}` / `cancel{eventId}`。`$events` 与 `$events/result` 都要求 `peer.interactions === 'answer'`（否则 `gateway/interactions-forbidden`）；`$events/result` 另要求 owner principal（否则 `gateway/invocation-unavailable`）且回执 Peer 必须是持有该事件流的 Peer（否则 `gateway/interactions-forbidden`）。waterfall 结算：`{kind:'next'}` 在仍有其它投递方时不下发、`{kind:'result',value?}` 结算、`{kind:'rejected',error}` 取消；校验逐字：顶层恰 `{clientId,eventId,outcome}`，`outcome.kind==='next'` 恰 `{kind}`，`'result'` 恰 `{kind}` 或 `{kind,value}` 且 `value` 为合法 JSON，`'rejected'` 恰 `{kind,error}` 且 `error` 具 `name`（非空串）/`message`（串）、可选 `code`（串）/`details`（合法 JSON）。
- **schema gate（单一真源）**：以 `fr-schema` 为唯一校验引擎（PRD CONFIG-3 判例）。网关的 wire 描述符 `{namespace, method, mode, parameters:[{wire, required, schema}]}` 中 `schema` 为 JSON 形态描述，`WireSchema` → `fr_schema::Schema` 做**总体转换**：`string`/`integer`/`number`/`boolean`/`object`/`array`/`dict`/`union`/`any` 九种全覆盖，未知 `kind` 即构造错误（fail-loud）。`exact named args` = 按描述符白名单**剔除**未声明字段（dsh `express` 语义）后逐字段 `fr_schema::validate`；失败 `gateway/input-invalid`，details 带 `field`（首个违规的字段名）。`lookup` 身份（`agentId`/`sessionId`）按 wire 值参与资源解析但**不经** JSON 校验。SRC dev-fallback 不移植。
- **access 顺序与决策主体现状**：`assertPeerLive` → 解析描述符 → `assertExactArguments` → `validateArguments`（decode）→ **access decide** → lookup 解析/派发。access decide 的**主体**是 `remoteAccess` 服务（网关只经 `Decider` 端点询问、绝不持有策略注册表——私有注册表永远看不到业务策略，这正是 fr-wire 跨插件无壳词汇判例的理由）；W1-c 尚无真实 Peer scope，`$events` 广播只走 owner principal（owner 自答），非 owner 分支在 W1-d 接线前一律 fail-closed 为 `policy-failed`——这不是范围缩减，而是 owner-only 期间的 fail-closed 语义。非 owner 才问策略；owner 恒 allow。拒绝 → `remote-access/denied`，details `{action, reason}`；资源解析得 `None`（无效）→ `resource-invalid`，不经 decide。取消感知方法的 `signal` 由 mux 注入为最后参数，不占 wire 字段。
- **资源解析三优先级**：方法 `resources` reader（描述符声明为 `{service, method}` 端点，网关 require 取 `{resources:[id...]}`）> lookup 参数的 provider 声明 > `typert.resources` 默认字段（顶层参数字段，或首个对象参数的同名字段）；无任何来源 → `global` 单元素；**`global` 授权不外推**（每个资源独立判定）；无效 = reader require 失败 / reader 返回空列表 / 默认字段是数组 / id 非非空字符串。
- **remote-access 机制**：每 principal kind 至多一条策略（二次注册即错误，原策略保持）；`bindings()` 每次决策/过滤/快照各调一次、不跨决策缓存，**同一决策内不得二次调用**；策略的 `bindings()`/condition/`explain()` 抛错 → `policy-failed`，首失败记一条诊断，同策略后续失败静默直到 `invalidate()`（`invalidate()` 清已报告集合，并按 principal 精确唤醒对应 `follow` 生成）。
- **快照与 follow**：`snapshotFor(owner)` = `{type:'baseline',owner:true}`；非 owner = `{type:'baseline',owner:false,grants:[{resource,actions}]}`，每资源一条，动作集 = 该资源上**无参可 allow** 的动作（`event:` 前缀动作不入快照，空集无行，动作排序）；`follow` = 一条 baseline + `upsert`/`remove` 帧，只在 `invalidate()` 与策略注册/移除后重算，signal 中止即终。
- **事件帧决策**：动作名 `event:<name>`，按转发条目的 reader 命名的资源**整帧**决策；拒则对该流丢弃该帧，payload **永不修剪**；每事件至多一资源。
- **index 注入**：`__FR_REMOTE_ACCESS__` 全局行 = owner baseline，恒由 remote-access 的注入行提供（非 owner 页由业务行后置覆写，注入表顺序语义归 W1-a）。
- **`$events` 下行包 item 信封**：`$events` 的 ready/emit/waterfall/cancel 帧以 mux `item` 信封下发 `{type:'item',streamId:<生成 id>,value:<事件帧>}`（dsh `stream-server.ts:251`；客户端读 `frame.value`），因此全部下行仍是三种 mux kind，裸事件帧不上线。
- **socket 结束即回收**：载体在 mux 循环结束时调 `typertGateway#mux-close`（`{streamIds:[本 socket 打开过的全部 id]}`）；网关把每个 id 从 mux 表 settle（普通流），并把 `$events` 生成关闭、其 pending waterfall 结算——**任何流/生成/pending 都不得比开它的 socket 活得久**（否则同 id 重连被误判重复 open、`hasLiveClient` 常真）。
- **传输调参经端点**：载体经 `typertGateway#mux-config`（`{}` → `{heartbeatIntervalMs, streamInboxBytes}`）读取心跳间隔与上限；网关从自身行配置捕获（`stream-inbox-bytes` / `websocket-heartbeat-interval-ms`），端点不可达时回落默认 2000ms/262144。
- **线程纪律**：网关无自有线程（每帧一次同步 `require` 往返由载体线程发起）；`teardown` 返回前不残留任何后台线程；未知方法 `STATUS_FAILED` + JSON error 体。
- **测试替身**：帧解析/流表/预算/`$events`/schema gate/资源解析/策略/快照全部是纯函数或纯状态机，直取单测；跨面用「真状态 + 假 invoker / 假 decider」钉测（W1-b 的 real-setup + fake-vtable 判例），不 stub setup 本身。

## Boundaries

### Allowed Changes
- crates/fr-web-gateway/**
- crates/fr-remote-access/**
- crates/fr-web/**
- crates/fr-wire/**
- crates/fr-schema/**
- Cargo.toml
- Cargo.lock
- doc/catalog/config-catalog.md
- doc/requirements-intake.md
- doc/coverage-audit.md
- knowledge/requirements/req-fr-web-web-m5-httpd-rpc.md
- knowledge/requirements/req-fr-web-gateway-web-mux-m5-w1-c.md
- knowledge/requirements/req-fr-web-remote-access-web-remote-access-m5-w1-c.md
- scripts/gen-config-catalog.py
- specs/generated/task-req-fr-web-w1c-gateway.spec.md
- .planning/**

### Forbidden
- 不得删除或削弱源需求条款
- 不得实现 RPC 方法注册表与业务派发桥（W1-d）冒充本片完成
- 不得在网关内持有 socket 或复制一份载体的连接生命周期
- 不得给 `fr-web` 增加 descriptor 静态 inject，也不得改变 `fr-web-gateway` 的静态 inject 集合
- 不得手写第二套参数校验逻辑替代 `fr-schema`
- 不得改 `REQ-FR-WEB-GATEWAY` / `REQ-FR-WEB-REMOTE-ACCESS` 条款来让验证通过
- 不得放宽既有断言或 lint 配置
- 任何领域 crate 不得依赖入口 crate

## Completion Criteria

Rule: frame-protocol — 四上行/三下行与流生命周期

Scenario: 四上行与三下行逐字校验
  Test:
    Package: fr-web-gateway
    Filter: four_uplink_and_three_downlink_frames_round_trip
  层级: unit
  替身: 纯解析函数
  假设 上行文本分别为 open（带 payload）、item（带 value）、item（无 value）、end、cancel；另有三条下行帧对象
  当 逐条解析
  那么 五种上行各自归属对应变体且字段逐字取出；三条下行帧按 `item`/`error`/`end` 解析成功且字段保真

Scenario: 精确字段集合拒绝多键与缺键
  Test:
    Package: fr-web-gateway
    Filter: exact_key_sets_reject_extra_and_missing_keys
  层级: unit
  替身: 纯解析函数
  假设 上行分别为 `{"type":"end","streamId":"s1","extra":1}`、`{"type":"item","streamId":""}`、`{"type":"open","streamId":"s1","endpoint":"e"}`（缺 payload）、`{"type":"cancel"}`（缺 streamId）
  当 解析
  那么 四条都判非法帧（多键、空 id、缺 payload、缺 streamId 各一条）

Scenario: binary 与畸形帧的关闭码
  Test:
    Package: fr-web-gateway
    Filter: binary_and_malformed_frames_carry_close_codes
  层级: unit
  替身: 纯关闭码判定
  假设 载体递入 binary 帧、`not json`、`[]`（非对象）、`{"type":"bogus","streamId":"s1"}`
  当 网关应答
  那么 binary 得 `1003` 且 reason 为 `text messages required`；其余三者得 `1008` 且 reason 为 `invalid Remote stream request`

Scenario: 已结束流的后续帧静默丢弃
  Test:
    Package: fr-web-gateway
    Filter: finished_stream_frames_are_dropped_silently
  层级: unit
  替身: 纯流表
  假设 流 `s1` 已结算离表，随后到达 `item`、`end`、`cancel`
  当 流表处理
  那么 三条都无下行、无关闭（静默丢弃）；表中仍无 `s1`

Scenario: 活跃流上的重复 open 关闭 socket
  Test:
    Package: fr-web-gateway
    Filter: duplicate_open_closes_the_socket
  层级: unit
  替身: 纯流表
  假设 流 `s1` 仍活跃时再收到 `open`（同 streamId）
  当 流表处理
  那么 得 `close(1008,'invalid Remote stream request')`

Rule: uplink-budget — 每流 262144 字节预算

Scenario: 溢出与 end 后 item 都以 error 帧收场且不断 socket
  Test:
    Package: fr-web-gateway
    Filter: uplink_overflow_and_item_after_end_fail_without_closing
  层级: unit
  替身: 纯流表（小预算）
  假设 预算 64 字节；一条整帧 65 字节的 item；另一条在 `end` 之后到达的 item
  当 流表计费
  那么 前者下行 `gateway/uplink-overflow` error 帧、后者下行 `gateway/protocol` error 帧；两者都无 `close`

Scenario: 预算边界与按整帧计费
  Test:
    Package: fr-web-gateway
    Filter: uplink_budget_counts_whole_frames_and_overflow_fails_without_closing
  层级: unit
  替身: 纯流表（小预算）
  假设 预算 64 字节；一条整帧 64 字节的 item、随后一条整帧 1 字节的 item
  当 流表计费
  那么 第一条收下、第二条溢出（累计按整帧字节，而非 payload 字节）；默认预算常量为 262144

Rule: events — $events 生命周期

Scenario: ready 帧先于一切事件
  Test:
    Package: fr-web-gateway
    Filter: ready_frame_precedes_every_event
  层级: unit
  替身: 脚本化事件源
  假设 事件源已注册，客户端 open `$events` 且 payload `{args:{}}`
  当 网关开流
  那么 首个下行帧即 `{type:'ready',clientId,host:{home}}`，`clientId` 非空、`host.home` 来自注册事实

Scenario: payload 与事件源缺席的失败
  Test:
    Package: fr-web-gateway
    Filter: payload_and_source_gates_refuse
  层级: unit
  替身: 纯 payload gate
  假设 open `$events` 的 payload 分别为 `{args:{}}`、`{args:{x:1}}`、`{}`；另在无事件源时 open
  当 网关判定
  那么 `{args:{}}` 通过；`{args:{x:1}}` 与 `{}` 都是 `gateway/arguments-invalid`；无事件源是 `gateway/service-unavailable`

Scenario: interactions 与 principal 双门
  Test:
    Package: fr-web-gateway
    Filter: interactions_and_owner_gates
  层级: unit
  替身: 纯门判定
  假设 interactions=`none` 的 Peer open `$events`；interactions=`answer` 但 principal 非 owner 的 Peer 调 `$events/result`
  当 网关判定
  那么 前者 `gateway/interactions-forbidden`、后者 `gateway/invocation-unavailable`；owner + answer 的 Peer 两者都通过

Scenario: waterfall 回执必须来自同一 Peer
  Test:
    Package: fr-web-gateway
    Filter: waterfall_result_must_come_from_the_same_peer
  层级: unit
  替身: 两个 Peer 的事件流
  假设 waterfall 投递给 Peer A 的事件流，`$events/result` 由 Peer B 提交同一 `clientId`/`eventId`
  当 网关结算
  那么 跨 Peer 回执被拒（`gateway/interactions-forbidden`），该 pending 事件仍在表内

Scenario: outcome 三形与非法 outcome
  Test:
    Package: fr-web-gateway
    Filter: outcome_shapes_validate_exactly
  层级: unit
  替身: 纯校验函数
  假设 载荷分别为 `{kind:'next'}`、`{kind:'result'}`、`{kind:'result',value:1}`、`{kind:'rejected',error:{name:'E',message:'m'}}`、`{kind:'rejected',error:{name:''}}`、`{kind:'bogus'}`、缺 `clientId`
  当 校验
  那么 前四个合法；空 `name`、未知 `kind`、缺 `clientId` 三者判非法（`gateway/input-invalid`）

Scenario: socket 关闭即关闭其 $events 生成
  Test:
    Package: fr-web
    Filter: a_closed_socket_closes_its_events_generation
  层级: integration
  替身: 真监听 + 真 WS 客户端 + 假 mux-frame/mux-close 端点
  假设 客户端 open `$events`（拿到 ready 帧）后关闭 socket
  当 载体结束该 mux 循环
  那么 载体调 `typertGateway#mux-close`，`streamIds` 恰为该 socket 打开的 `$events` 流 id；网关侧该生成关闭、其 pending waterfall 结算（不残留）

Rule: schema-gate — exact named args

Scenario: 未声明字段被剔除
  Test:
    Package: fr-web-gateway
    Filter: undeclared_fields_are_stripped
  层级: unit
  替身: 纯描述符
  假设 描述符声明 `streamId: string(required)`；收到的 args 为 `{streamId:"s1", extra:1}`
  当 校验
  那么 放行且派发入参恰为 `{streamId:"s1"}`（`extra` 已剔除）

Scenario: 缺必填与类型错带 field 路径
  Test:
    Package: fr-web-gateway
    Filter: missing_and_mistyped_arguments_name_the_field
  层级: unit
  替身: 纯描述符
  假设 同描述符；args 分别为 `{}` 与 `{streamId:1}`
  当 校验
  那么 两者都失败 `gateway/input-invalid`，details 的 `field` 都是 `streamId`

Scenario: 描述符形态全覆盖与未知形态即构造错误
  Test:
    Package: fr-web-gateway
    Filter: every_wire_kind_converts_and_validates
  层级: unit
  替身: 纯转换函数
  假设 描述符使用 string/integer/number/boolean/object/array/dict/union/any 九种形态；另一描述符写 `{"kind":"date"}`
  当 构建校验器
  那么 九种都建成且各自校验行为正确（如 integer 拒小数、union 任一分支通过即通过）；未知 kind 报构造错误

Rule: assembly — 装配面

Scenario: descriptor 静态边与未知方法
  Test:
    Package: fr-web-gateway
    Filter: descriptor_static_edges_and_unknown_methods
  假设 读取 descriptor；调用方法 999
  当 检查
  那么 inject 恰 `["webServer","connection","remoteAccess"]`、provide 恰 `["typertGateway"]`；未知方法 `STATUS_FAILED` 且失败体为 JSON error

Rule: access-order — decide 在 decode 后 lookup 前

Scenario: decode 之后 decide 之前 lookup 不激活
  Test:
    Package: fr-web-gateway
    Filter: lookup_never_resolves_when_decide_denies
  层级: unit
  替身: 记录型 decider + 记录型 lookup
  假设 非 owner 调用一个声明 lookup 的端点，decider 拒绝
  当 派发
  那么 顺序为 decode → decide → (拒绝即停)；lookup 从未被激活

Scenario: 拒绝细节
  Test:
    Package: fr-web-gateway
    Filter: a_denied_call_reports_action_and_reason
  层级: unit
  替身: 脚本化 decider
  假设 非 owner 调用 `session/list` 且策略拒绝并给 reason `no-allow`
  当 派发
  那么 失败为 `remote-access/denied`，details 为 `{action:"session/list", reason:"no-allow"}`

Scenario: 无效资源不经 decide
  Test:
    Package: fr-web-gateway
    Filter: invalid_resources_are_refused_without_a_policy
  层级: unit
  替身: 记录型 decider + 抛错/空列表 reader
  假设 reader 抛错、reader 返回空列表、默认字段是数组、id 为空串四种
  当 解析资源并派发
  那么 四种都得 `resource-invalid` 且 decider 从未被调用

Scenario: owner 与 follow 恒 allow
  Test:
    Package: fr-web-gateway
    Filter: owner_bypasses_the_policy
  层级: unit
  替身: 记录型 decider
  假设 owner principal 调用任意端点；非 owner 调用 `remoteAccess/follow`
  当 派发
  那么 两者都放行且 decider 未被查询（越过策略查表）

Rule: policy — 单策略与时态

Scenario: 二次注册即错误
  Test:
    Package: fr-remote-access
    Filter: second_registration_is_refused_and_keeps_the_first
  假设 已有 kind `k` 的策略
  当 再注册一次 `k`
  那么 报错且原策略保持（后续 decide 仍走原策略）

Scenario: bindings 不跨决策缓存
  Test:
    Package: fr-remote-access
    Filter: bindings_recompute_per_decision_and_once_per_decision
  层级: unit
  替身: 计数型策略
  假设 `bindings()` 首次返回空、第二次返回允许绑定
  当 连续两次 decide
  那么 第一次拒绝、第二次允许；且同一决策内 `bindings()` 只被调用一次

Scenario: 策略失败只报一次直至 invalidate
  Test:
    Package: fr-remote-access
    Filter: a_throwing_condition_is_policy_failed_and_reported_once_until_invalidate
  层级: unit
  替身: 抛错型策略 + 记录型诊断汇
  假设 condition 持续抛错
  当 decide 三次，中间不 invalidate；随后 invalidate 再 decide
  那么 三次都是 `deny policy-failed`，但诊断只出现一次；invalidate 之后再失败诊断再次出现

Rule: resources — 三优先级与无效

Scenario: 三优先级与 global 兜底
  Test:
    Package: fr-wire
    Filter: priorities_run_reader_over_lookup_over_default
  层级: unit
  替身: 记录型 reader 端点
  假设 方法声明 reader、其 lookup 参数有 provider 资源、且存在默认字段
  当 解析资源
  那么 reader 覆盖 lookup 与默认字段；三者皆无时得 `global` 单元素

Scenario: 全局授权不外推
  Test:
    Package: fr-remote-access
    Filter: global_authorization_does_not_extend_to_scoped_resources
  假设 策略只对 `global` 资源授权动作 `a`
  当 请求动作 `a` 作用于 `session:s1`
  那么 拒绝（资源独立判定）

Rule: snapshot — 快照与 follow

Scenario: owner 与非 owner 的 baseline 形状
  Test:
    Package: fr-remote-access
    Filter: snapshot_shapes_and_event_actions_stay_out
  假设 owner 与持有两资源授权的 non-owner 分别请求快照，其中一个资源的角色只列 `event:` 动作
  当 生成
  那么 owner 得 `{type:'baseline',owner:true}`；non-owner 的 grants 里不含 `event:` 动作、动作排序、只剩 `event:` 动作的资源无行

Scenario: follow 仅在 invalidate 后重算
  Test:
    Package: fr-remote-access
    Filter: follow_recomputes_only_after_invalidate
  层级: unit
  替身: 可变策略
  假设 非 owner 的 follow 已打开，策略授权在 `invalidate()` 后变化
  当 流产生
  那么 先得一条 baseline；invalidate 之后得 `upsert`/`remove`；未 invalidate 时流无新帧

Rule: event-access — 事件帧与注入

Scenario: 事件帧整帧决策
  Test:
    Package: fr-web-gateway
    Filter: event_frames_are_decided_whole
  假设 事件携带 `session:s1` 资源，非 owner 对该资源被拒
  当 转发
  那么 该帧对该流丢弃且 payload 未被修剪；另一放行的流收到原样帧

Scenario: index 注入恒发 owner 基线
  Test:
    Package: fr-remote-access
    Filter: index_injection_emits_owner_baseline
  假设 某个 remote-access 实例处于激活态
  当 收集它的注入行时
  那么 恒有 `global` 行键 `__FR_REMOTE_ACCESS__`，值等于 owner baseline

Rule: heartbeat — 载体心跳

Scenario: 两次未响应后终止
  Test:
    Package: fr-web
    Filter: two_pings_then_terminate_without_activity
  层级: unit
  替身: 纯心跳状态机
  假设 间隔 2000ms，连续 tick 而不见活动
  当 计时
  那么 第 1、2 次 tick 各发一次 Ping 并递增未响应计数；第 3 次 tick 判终止；任一活动（Pong/收帧/需等待的下行写完成）清零计数

## Questions

- [x] RESOLVED: socket 物理面与协议面的切分——物理面留 `fr-web`，协议面留 `fr-web-gateway`，逐帧一次 `require` 往返（跨 dylib 无法移交 `StreamOwned`/裸 fd 的既定事实）。
- [x] RESOLVED: schema gate 引擎——以 `fr-schema` 为唯一真源，wire 描述符做总体转换，未知形态构造期 fail-loud。
- [x] RESOLVED: 资源 reader 的跨 FFI 形态——描述符以 `{service, method}` 端点声明 reader，网关 `require` 取 `{resources:[id...]}`（与全仓端点判例一致）。
- [x] RESOLVED: 一份合同承载两个 REQ（gateway + remote-access）——两 REQ 互为机制/使用方，共享同一批钉测；若 plan 门要求一对一，再按 REQ 拆合同。
