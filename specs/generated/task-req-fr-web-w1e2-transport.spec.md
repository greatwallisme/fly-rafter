spec: task
name: "M5 W1-e-2 Web 传输客户端（fetch RPC + WS mux + 恢复梯 + $events generation + 共享 fixture）"
tags: [requirements, web, frontend, transport, w1e2]
satisfies: [REQ-FR-WEB-TRANSPORT]

---

M5 Web 入口 W1-e-2（附录 v3 §10「传输客户端」；REQ-FR-WEB-TRANSPORT 五条款）：`web/src/transport/` 四模块逐行为转写 dsh 检出 687f282e 四真源——`client/connection/src/client/rpc.ts`（fetch RPC 信封/响应校验/multipart 回填）、`client/connection.ts`（恢复梯 backoffCap/jitter/waitForReady/generation 循环）、`api/gateway/src/client/stream-client.ts`（单物理 WS 逻辑流复用）、`client/remote-events.ts`（$events 唯一 generation source）。协议事实锚落 `web/test-fixtures/` 共享 JSON（恢复梯数值表/mux 帧/$events 帧/unary 信封），Rust 钉测与 vitest 共读同一文件（2026-11-24 用户裁决：spec 验证面绑 Rust，TS 行为测试归 `scripts/check-web.sh` 独立门）。fr 单工程不移植 cordis Context/typert（附录 §10 授权）：error 帧消费为本地 carrier error、waterfall 交付已注册 UI answerer 回调。

## Constraints

- 恢复梯数值不得在 TS 或 Rust 侧各自重述：两侧钉测从 `web/test-fixtures/recovery-ladder.json` 读数断言
- `web/test-fixtures/` 每个文件被 vitest 与 Rust 两侧至少一场景读取断言（mux/$events/unary 帧样本两侧共读同一文件，键集精确校验形状与 dsh `stream-protocol.ts` 逐字同形；覆盖由 Rule: fixture-facts 五场景 + Rule: transport-modules vitest 场景承担）
- Rust 钉测落 `crates/fr/tests/web_transport_contract.rs`，通过 `fr-web-gateway` 的公开解析面（`parse_client_frame`/`parse_server_frame`/`parse_event_result`/`JsonRequest`）真实校验 fixture 帧——不做字符串包含近似断言
- Rust 钉测只读文件，不派生 node/npm 进程（四关 nodeless 全绿的既定裁定）
- 四关永不调用 web 门；TS 逻辑（fake fetch/fake WebSocket 行为钉测）由 `scripts/check-web.sh` vitest 承担，不进 agent-spec lifecycle
- 不移植 cordis Context/typert/RemoteError 类与 desktop-boot 死臂；协议常量（`/api/remote.mux`、`$events`、`$events/result`、close codes 1003/1008/4002）与 fr-wire/fr-web-gateway 已交付形状零漂移

## Decisions

- 模块布局 `web/src/transport/`：`rpc.ts`（信封/断言目标/parseConnectionResponse/parseBinaryResponse）、`recovery.ts`（ConnectionController：generation/attempt/backoffCap/backoffDelay/waitForReady/offline 闸/sink 隔离）、`mux.ts`（RemoteStreamMuxClient：单 WS+streams map+StreamInbox+ClientUplinkQueue+4002 畸形帧关闭）、`events.ts`（ClientRemoteEvents：runGeneration/pumpEvents/ready 门/三类帧分发/$events/result 回传）+ `fixtures.ts`（typed loader）
- 恢复梯数值从 fixture 读：`web/src/transport/fixtures.ts` 导出 `loadRecoveryLadder()`，ConnectionController 默认配置经 `resolveRecoveryConfig` 对表（JSON.parse at import，无 node API）
- 规范化重连计时（warn 3s 不取消 / timeout 15s abort / attempt ready 后归零 / manual reconnect attempt=0 immediate）由 `recovery-ladder.json` `semantics` 键钉住，两侧断言同值
- mux 客户端错误帧消费为本地 carrier error `{code,message,details}`（dsh RemoteError 类不移植）；流终止未 terminal 发 `cancel`；unknown streamId 合法帧静默丢弃
- `$events` generation：首帧必须 ready（键集精确），emit→分发订阅回调（listener 异常隔离）、waterfall→交付注册的 answerer 回调并经 `rpc.call('/api','$events/result',{args:{clientId,eventId,outcome}})` 回传（outcome 三形逐字）、cancel→abort 对应 eventId；generation 结束=全在途 abort+任务排空；自然 end/错误/非 ready 开场/畸形帧任一 → generation 失效重连
- WS URL 解析：`(__FR_TRANSPORT__.streamBaseUrl ?? document.baseURI)` + `/api/remote.mux`.slice(1) + https→wss（`__DSH_TRANSPORT__` 品牌名随单工程重造改为 `__FR_TRANSPORT__`）
- UUID：`crypto.getRandomValues` 版本 4（dsh random-uuid.ts 逐行；由 vitest 行为面在 rpc 信封 rpcId 形状上验证，不设 Rust 场景）
  <!-- lint-ack: precedence-fallback-coverage — 单一实现无优先级链，无场景可验；decision-coverage 同因归 TS 行为面 -->
- Rust 钉测文件 `crates/fr/tests/web_transport_contract.rs`：八探点——恢复梯表两侧同值、mux 帧 fixture 过 fr-web-gateway 真实解析、invalid 帧被拒、$events 帧 fixture 事件解析、outcome 三形与 `Outcome::to_wire_value` 同形、unary 信封 fixture 过 `JsonRequest::parse` 与 `ServerResponse` serde、路由切片规则、close codes 常量同值

## Boundaries

### Allowed Changes
- web/src/transport/**
- web/test-fixtures/**
- web/tests/transport/**
- crates/fr/tests/web_transport_contract.rs
- specs/generated/task-req-fr-web-w1e2-transport.spec.md
- .planning/2026-11-22-m5-web-entry/**

### Forbidden
- 不得改动 web/src/styles/、web/package.json、scripts/check-web.sh、scripts/check.sh（W1-e-1 已收口面）
- 不得在 TS 或 Rust 侧重述恢复梯数值（唯一事实源=fixture JSON）
- 不得把 node/npm 依赖引入 cargo test 路径
- 不得引入 dsh 之外的第三方依赖（无 runtime deps：fetch/WebSocket/crypto 全浏览器原生）

## Completion Criteria

Rule: fixture-facts — 共享事实锚

场景: 恢复梯数值两侧同值
  Test:
    Package: fr
    Filter: the_recovery_ladder_fixture_pins_both_faces
  假设 web/test-fixtures/recovery-ladder.json 就位
  当 Rust 钉测读表
  那么 defaults 五值 = 500/2/10000/3000/15000，caps 七档 = 500/1000/2000/4000/8000/10000/10000，semantics 六键与裁决逐字，vitest 同表读数

场景: mux 帧样本过网关解析
  Test:
    Package: fr
    Filter: every_mux_fixture_frame_parses_through_the_gateway_face
  假设 mux-frames.json 就位
  当 clientFrames 五型与 serverFrames 四型逐帧 parse_client_frame/parse_server_frame
  那么 全部解析成功且 streamId 与 fixture 同值；closeCodes 三项 = 1003/1008/4002 与 carrier 常量同值

场景: invalid mux 帧被拒
  Test:
    Package: fr
    Filter: every_invalid_mux_fixture_frame_is_rejected
  假设 invalidServerFrames 五样本就位
  当 parse_server_frame 校验
  那么 全部 Err（键集精确校验的负面锚）

场景: $events 帧 fixture 解析
  Test:
    Package: fr
    Filter: events_fixture_frames_match_the_gateway_event_shapes
  增加范围: 全部 $events 帧（ready/emit/waterfall/cancel）与 outcome 四形
  当 事件帧序列化往返
  那么 与 fr-web-gateway events.rs 形状逐字段同值；outcome 三形 to_wire_value 同形

场景: unary 信封 fixture 过信封门
  Test:
    Package: fr
    Filter: the_unary_envelope_fixture_passes_the_wire_gate
  假设 unary-envelope.json 就位
  当 request 过 JsonRequest::parse、responseOk/responseError 过 ServerResponse serde、routeExamples 切片规则
  那么 解析成功且四键/rpcId/method/payload 同值；routeExamples 两条映射正确；invalidTargets 四样本判 invalid RPC target 形

Rule: transport-modules — 传输四模块就位（文件面探点 + vitest 行为面归 web 门）

场景: 四模块与 fixture loader 就位
  Test:
    Package: fr
    Filter: the_transport_modules_and_fixture_loader_are_in_place
  假设 web/src/transport/ 就位
  当 检查文件面
  那么 rpc/recovery/mux/events/fixtures 五文件齐且 fixtures.ts 只用 JSON.parse 读 test-fixtures（无 node API）；recovery.ts 从 fixture 读默认值；mux.ts 含 4002 关闭与 unknown streamId 静默丢弃形状；events.ts 含 ready 门与 $events/result 回传形状

场景: vitest 行为面全绿（check-web.sh 回执，lifecycle 外部证据）
  Test:
    Package: fr
    Filter: the_transport_modules_and_fixture_loader_are_in_place
  替身: web 门自身（./scripts/check-web.sh 本地实跑回执进提交说明）
  审核: human
  假设 node/npm 可用
  当 fake fetch/fake WebSocket 行为钉测在 check-web.sh vitest 步运行
  那么 信封/rpcId 不匹配/transport failure/multipart 回填、mux 多流复用/畸形帧 4002/cancel、恢复梯 caps/jitter 区间/warn 不取消/timeout abort、$events ready 门/三类帧分发/result 回传全部通过且 vitest 与 Rust 共读同一 fixture 文件

## Questions

<!-- lint-ack: open-question — 无未决问题；本节按 parse 结构要求存在 -->
- [x] 已解决: 无未决问题（2026-11-25 勘察收口，真源对照表见 .planning findings.md）。
