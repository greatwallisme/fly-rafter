# fr-ptc（crates/fr-ptc/）

PTC 执行插件：`run_code` 传输（scoped-REPL 私有 Node 子进程、按 stateOwner 保留、内嵌子运行时、子调度驱动车道、`tools:sdk` 声明生成、显式 `inspect`/`Image` 输出与截断）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`ptc`, `ptcRuntime`（后者为 dsh `ctx.ptcRuntime` 的 fr 载体面，方法带 100–104：describe/start/poll/cancel/parse，供 fr-workflow-ptc 经绑定端点复用 PTC 运行时；见 PRD 19.2 条 140）。
- inject：`tools`, `system-prompt`, `approval`, `sandbox`, `sandbox-policy`, `working-directory`, `session-persistence`, `agent`。
- listen：`session/event-sandbox`。

## 关键文件

- `src/runtime.rs` — 宿主侧 execute 主循环：校验 bindings、arm 墙钟、解析 Node 可执行、启动子进程、驱动一次 run；bootstrap protocol 6 握手、image token、`{value, inspection?}` 绑定回包、`outputTruncated`。
- `src/ptc_runtime.rs` — `ptcRuntime` 通用运行服务：绑定端点（`{runTag,args}`、wait 10ms 轮询）、run handle 管理/取消/会话失效取消与 Node 解析检查。
- `src/lane.rs` — 每次 run 一条有序子调度车道（dispatch-start append、prepare 门、commit/finalize、context deferral、settle）。
- `src/channel.rs` — 4 字节大端长度前缀 JSON 帧；硬帧帽、跨 chunk 增量解析、有界写队列。
- `src/wire.rs` — 扁平前序 token 传输（不递归序列化 JSON）。
- `src/child.rs` — 内嵌 JS 子运行时资产组装（`include_str!`）。
- `src/kernels.rs` — 持久内核表：每个 state owner 一个保留 Node REPL。
- `src/ledger.rs` — 单 run 文本/图片输出与完成值/失败诊断共享字节帽：输出溢出截断前缀并置 `outputTruncated` 继续执行；completion 超帽才是 output-limit。
- `src/local.rs` — PATH 可执行解析与私有子进程 spawn（控制管道 fd 7）。
- `src/bindings.rs` / `src/calls.rs` / `src/declarations.rs` — binding 校验、call 串行化、`tools:sdk` 生成。
- `src/escalation.rs` / `src/diagnostics.rs` — 沙箱升级腿与 runner 失败分类（fr-sandbox 同源移植）。
- `src/plugin_shell.rs` — dylib 壳：解析 ABI v7 行 config、装配持久表与调用准入、安装 `run_code` 传输、注册 prompt sections、grant 消费者、`ptc-runtime/state-lost` 事件与 pre-step reminder 读取面（method 7）。

## 数据流与状态机

- 模型调用 `run_code` → 宿主校验 bindings（按外层 `tool_step` 固定）→ 有 stateOwner 时复用保留内核，否则启动临时子进程 → flat token 帧 → 子运行时 scoped-REPL 执行 → 子调度调用经 lane 回到宿主工具管线（嵌套调用携带 `tool_step`）→ 结果/输出/图片汇总 → 字节帽截断或回包。
- 每次 run 一条 lane；取消会中止该 run 的已准入调用；sandbox/mode 变化中止运行中的 call；caller 取消映射 ABORTED。

## 失败路径与不变量

- 帧有硬上限；写入队列满即拒绝，不得无界缓冲。
- JSON 传输必须扁平前序，避免递归爆栈。
- 输出 ledger 溢出必须截断并标记 `outputTruncated`，继续执行；completion 超帽才 fail-closed 为 output-limit。
- 无升级请求不询问审批（用户裁 A）；escalation 的 ask 只在真正请求时发生。
- teardown 中止全部已准入调用并处置全部保留内核。

## 测试与合约

- `cargo test -p fr-ptc`（runtime/channel/wire/ledger/kernels/bridge 单测）。
- e2e：`cargo test -p fr --test ptc_run`（7 场景，scoped-REPL/inspect）。
- 主合约：`task-req-fr-ptc-run-code-ptc.spec.md`（REQ-FR-PTC）。
