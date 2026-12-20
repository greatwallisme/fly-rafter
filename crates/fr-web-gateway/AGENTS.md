# fr-web-gateway（crates/fr-web-gateway/）

Web 网关：`/api/remote.mux` 协议面 + `$events` + schema gate + access 决策点（附录 v3 §6/§9.1 B 案第 3 行）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：typertGateway。
- inject：webServer、connection、remoteAccess。
- listen：无（注册面取代事件监听）。

## 关键文件

- `src/frames.rs` — 四上行 / 三下行帧词汇与逐字校验（exact key sets）、关闭码（1003/1008）与原因逐字、`$events` 端点名与空 payload 常量。
- `src/mux.rs` — 每流 uplink 预算（262144，按整帧字节）、逻辑流表、重复 `open` 关 socket、已结束流静默丢弃、`gateway/uplink-overflow` / `gateway/protocol` error 帧不断 socket。
- `src/events.rs` — `$events` 生成器：ready 先于一切事件、payload exact `{args:{}}`、interactions=answer 门、owner + 同 Peer 回执门、`parse_event_result` 三形 exact 校验、pending waterfall 重放与 cancel 结算。
- `src/schema_gate.rs` — wire 描述符 → `fr-schema::Schema` 总体转换（九种 kind，未知 kind 构造错误）、exact named args 剔除未声明字段 + 逐字段校验、`gateway/input-invalid` 带 field。
- `src/access.rs` — access 决策点（decode 后、lookup 前）、`Decider` trait（走 `remoteAccess` 服务，网关不持有策略注册表）、`decide_call`/`decide_event`、`remote-access/denied {action,reason}`、`resource-invalid` 不经 decide、服务失败 fail-closed 为 `policy-failed`。
- `src/resource_reader.rs` — `ReaderRef` + 共享资源词汇（re-export `fr_wire::access`）。
- `src/plugin_shell.rs` — dylib 壳入口/公共 re-export：descriptor + `mux-frame`/`register-endpoint`/`register-events`/`broadcast-event`/`event-result`/`has-live-client`。子模块：`plugin_shell/activation.rs`（setup/teardown/call/on_event/接线）、`plugin_shell/gateway_state.rs`（Gateway/ShellState 与准入辅助）、`plugin_shell/events.rs`（事件广播/流投影/端点注册）、`plugin_shell/transport.rs`（mux 帧/open/poll/close/downlink）、`plugin_shell/streams.rs`（事件流与 waterfall 结算）、`plugin_shell/tests.rs`。

## 数据流与状态机

- 每帧往返：载体持 socket → 每收一条文本帧 `require(typertGateway#mux-frame, {text, bytes})` → 网关应答 `{downlinks:[frame], close?:{code,reason}}`。`$events` open 在 `feed` 之前分流到 EventHub。
- uplink 计费：`bytes` 由载体按整条文本帧 UTF-8 长度度量（含 frame overhead），网关不重算。
- 决策顺序：peer 活性 → 描述符解析 → exact named args → codec 校验（fr-schema）→ access decide → lookup 解析/派发。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- binary 帧 1003、畸形/重复 open 1008，原因逐字。
- uplink 溢出与 end 后 item 以 error 帧下发、socket 不断；已结束/已取消流后续帧静默丢弃。
- 网关绝不持有 socket，也不持有连接生命周期；也**绝不**持有策略注册表（wire 词汇经 `fr_wire::access` 共享，decide 经 `Decider` 走服务——私有注册表永远看不到业务策略）。
- W1-c 只定义端点注册面与未注册拒绝语义；RPC 业务派发桥与真实 Peer scope 归 W1-d。

## 测试与合约

- `cargo test -p fr-web-gateway`。
- 合约：`specs/generated/task-req-fr-web-w1c-gateway.spec.md`（W1-c；satisfies `REQ-FR-WEB-GATEWAY` + `REQ-FR-WEB-REMOTE-ACCESS`）。
- 单元测试：`frames`（四上行三下行往返、exact key sets、关闭码）、`mux`（预算、溢出、end 后 item、静默丢弃、重复 open）、`events`（ready 先行、payload/源门、interactions/owner 门、同 Peer 回执、outcome 三形、重放与 cancel）、`schema_gate`（剔除、field、九种 kind、未知 kind）、`access`（invalid 不经 decide、denied 细节、owner 绕过、事件整帧）、`plugin_shell`（descriptor 边、1008、重复 open、unknown wire kind、$events ready、malformed outcome）。
- 落地面：W1-c 落协议状态机与策略机制；W1-d 落 RPC 方法注册表与业务派发桥。
