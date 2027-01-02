# fr-web（crates/fr-web/）

Web 入口载体：httpd + static + runtime（PRD 18.5 / §19.2，B 案第 1 行）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：web-startup、webServer、webApp（一个工件三面；web-startup 是宿主入口事实中转，webServer 是 httpd 控制面）。
- inject：无（connection 经激活期惰性 ctx.inject 消费；装配探点钉无静态环）。
- listen：无（注册面取代 dsh 的 `webserver/index-inject` emit）。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor（三 provide、零静态 inject）、web-startup 的 ADOPT_FACTS 事实中转（Mutex 快照，headless 先例）、`webServer` 控制面（listen/info/register/claim/render/stop）与 `VtableCaller`（端点 require over copied vtable）；attach payload 携 `surfaceContext`（连接行据此注册 `FR_WEB_URL`）。
- `src/addr.rs` — bind 字面量校验（域名/通配拒绝逐字文案）、IPv4-mapped 归一、dotted-quad 尾改写、URL host 形与 origin。
- `src/config.rs` — 激活行 config 解析（`entryConfig` 段优先；host/port/tls/gzip/runtime 键）。
- `src/tls.rs` — TLS 材料一次性装载（四种失败 fail-closed，绝不回落明文）。
- `src/gzip.rs` — gzip 协商（q 值）与豁免规则（content-range/event-stream/multipart）。
- `src/routes.rs` — 路由双表、fallback 单席位、upgrade 表、index contributors/taps 注册面。
- `src/index_inject.rs` — index 注入表渲染（结构化行 → boot-ready 尾；`<`/属性转义）。
- `src/static_files.rs` — dist 面（traversal 403、MIME 白名单、index 渲染与 base 标签）。
- `src/http/head.rs` — httparse 头解析 + 协议硬化（行/块/头数上限，CL+TE/重复 CL 拒绝，keep-alive，100-continue，upgrade 识别）。
- `src/http/body.rs` — 路由体读取（fixed/chunked，1 MiB 缓冲帽 413）。
- `src/http/response.rs` — 响应拼装（gzip/HEAD/bodyless，vary 与 content-length）。
- `src/http/listener.rs` — 阻塞监听器（accept 线程 + 每连接 worker、keep-alive 派发、upgrade、teardown join）。
- `src/stream.rs` — 连接流（plain / rustls `StreamOwned`）与 RFC6455 握手座。
- `src/ws.rs` — WS 单帧/单消息上限。
- `src/heartbeat.rs` — 心跳状态机（2000ms 间隔、`MAX_MISSED_HEARTBEATS=2`、活动清零）。
- `src/mux.rs` — `/api/remote.mux` 物理半：握手后逐帧 `require(typertGateway#mux-frame, {text, bytes})`、下行帧写出、binary→1003、网关 close 指令、超时 Ping 节拍。
- `src/endpoints.rs` — 端点调用面（`Caller` trait；route/rows/tap/index-gate）。
- `src/documents.rs` — 线文档（`RouteRequest`/`RouteReply`，body base64）。

## 数据流与状态机

- 每请求：accept → (TLS 握手) → `read_head`（预算/硬化）→ `read_body`（1 MiB 帽）→ 路由派发（upgrade → exact/最长前缀 → fallback 静态）→ `write_response`（gzip/HEAD）→ keep-alive 或关闭。
- upgrade：`Head.wire` 原始头字节交 `WsSeat::accept` 握手；注册的 mux 升级把 `Stream` 从 worker 的 `Option` 槽 `take()` 进 mux 循环（TLS 单所有者，不能 clone），worker 返回 `Detached`；其它注册升级答 501。
- 端点派发：worker 线程 `require(endpoint, document)`（`VtableCaller` 走 copied host vtable，growable buffer 协议），失败 → 每请求 400。
- index 渲染：每次按注册序 `require` contributors 取当前行 → `render_index_injections` → taps → `<base href="./">`。
- teardown：停 accept、销毁在册连接（含 upgrade/TLS 握手中）、join worker（ABI v3 线程纪律）。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- bind：域名/通配地址加载期拒绝（文案逐字），材料失败先于绑定（fail-closed）。
- 每请求失败 = 单请求 400 + stderr 警告，进程与监听循环继续；headers 已发则销毁连接。
- 服务名常量 owner 侧以测试钉住（附录 v3 §9.1 行表）。
- descriptor 静态 inject 与附录行表逐字一致；装配探点钉无环。
- 路由重复注册 / 第二家 fallback / 重复 upgrade 路径均加载期错误。

## 测试与合约

- `cargo test -p fr-web`（内联单测 + `tests/listener.rs` + `tests/mux_wiring.rs`）。
- 合约：`specs/generated/task-req-fr-web-w1a-httpd.spec.md`（W1-a httpd 切片；satisfies `REQ-FR-WEB` 伞层功能需求）。W0 装配切片 `task-req-fr-web-w0-assembly.spec.md` satisfies `REQ-FR-WEB-ASSEMBLY`（2026-11-23 逐切片需求拆分）。
- 单元测试：`addr`/`config`/`gzip`/`index_inject`/`routes`/`http/*`/`static_files`/`tls`/`endpoints`/`plugin_shell`（每模块内联）。
- 集成测试：`tests/listener.rs`（真 TCP/TLS 监听器：路由优先级、站点席位、index 注入、硬化族、TLS、gzip、管线化、100-continue、WS 上限、teardown）。
- TLS 夹具：`tests/fixtures/`（自签 CA + `localhost` 叶证书，月签一份；客户端以 `tls-ca.pem` 为唯一信任锚）。
- 集成测试：`tests/mux_wiring.rs`（真 WS 客户端：单文本帧往返、binary→1003、网关 close 指令、客户端关闭后监听器继续服务）。
- 落地面：W1-a 载体栈与静态面；W1-b connection；W1-c mux 物理半（握手/逐帧往返/心跳/close 码）+ `tests/mux_wiring.rs`；W1-d RPC 面、runtime URL 行分别归后续切片。

## Phase 10.5 per-call 取消

- `src/cancel.rs` 新增 `CallCancellation` 登记表（rpcId → 时刻，300s TTL）；`/api/rpc-cancel`（`web_server::RPC_CANCEL_PATH`，POST `{rpcId}`）在 listener 的 `/api` 鉴权之后、网关派发之前处理（绕过被目标调用持有的网关/适配器实例锁），记录取消并答 200；畸形请求答 400/405。
- `webServer#METHOD_CALL_CANCELLED = 24`（`{rpcId}` → `{cancelled}`）由 `ShellState` 持有的同一登记表回答（`Listener::install_cancellation` 把该表交给已绑定 listener）；空 id/无 listener 答 false。Web transport 在 `AbortSignal` abort 时向 `api/rpc-cancel` 宣告 `rpcId`。
