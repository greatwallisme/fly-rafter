# fr-web-answerer（crates/fr-web-answerer/）

Web 交互 answerer：把 approval / user-questions 请求转成 gateway waterfall，并有界等待浏览器 `$events/result`（附录 v3 §6.1/§11.8；PRD 19.2 条 58）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`web-answerer`（0 `describe` / 1 approval-answer / 2 question-answer）。
- inject：`typertGateway`（waterfall require 目标）、`approval`、`user-questions`（attach 时 `register-answerer` 的 require 目标；descriptor 未声明会 `undeclared_dependency`）。
- listen：`web/api/attach`（`fr-web` 在全部行 commit 后 emit）。

## 关键文件

- `src/lib.rs` — 服务名与独立工件的锁序理由（`L_fw → L_gw → L_fw` 的根修）。
- `src/wait.rs` — `WireLink`、`WaitBudget`、`start_and_wait`、`start-waterfall` / `take-settled` 轮询、`approval_reply` / `question_reply`、stderr 出口诊断。
- `src/plugin_shell.rs` — descriptor、dispatch、attach 的 grant + `register-answerer` 两次、teardown stop latch、脚本化网关单测。
- `crates/fr/tests/web_lock_order.rs` — 真 cdylib 装配下的并发钉测（审批挂起 + 并发 session RPC）。

## 数据流与状态机

- attach：先 `grant(approval → web-answerer)` 与 `grant(user-questions → web-answerer)`，再分别 `register-answerer {endpoint:{service:"web-answerer", method:1|2}}`；任一步失败 attach 即失败（stderr + error 体）。
- answerer 调用：解码 request，取 `agent`；`start-waterfall {event, agentId, request}` 立即返回 `eventId`（不阻塞）；随后在本实例 call 内每 200ms `take-settled` 排空一次，按 `eventId` 配对 outcome。
- 应答映射：approval 取 `outcome.value.answer` 的非空词，否则 `{"answer":"delegate"}`；user-questions 取 `outcome.value.answers` 数组，否则 `{"delegate":true}`。
- 出口：`Answered` / `Stopped` / `Budget`（默认 600s，可注入毫秒预算）/ `Disconnected`。非 Answered 出口统一 fail-closed delegate，并写一行 stderr；离开前再排空一次，迟到回执以 stderr 点名丢弃，不静默吞掉。
- 锁序：本工件只单向 require gateway（`L_ans → L_gw`）；gateway 与 `fr-web-api` 都不 require 本工件，answerer 等待期间的结算只能由调用方 pull，不能由 gateway 回调（dougong per-instance 锁覆盖整个 foreign entry）。
- 等待只持有本实例 call 自带的 per-instance 锁；除每次 `take-settled` 的 `require` 往返外不碰 gateway 锁，也不获取其他实例锁。
- teardown 置 stop latch；在途等待不能被 teardown 打断（teardown 排在同实例 parked call 之后），实际终止靠预算或轮询时的传输失败（`provider_gone`/断连）。

## 失败路径与不变量

- 未知方法与畸形 payload fail-loud；无 host vtable 时 answerer face 拒绝（describe 仍可用），`start-waterfall` 传输失败或缺 `eventId` → `Disconnected` → delegate。
- 绝不伪造 allow：审批只有浏览器回执的非空答案词才被透传；任何缺失/超时/断连都回到 `delegate`，让下游 answerer 链继续。
- attach 的 grant/register 失败是致命错误，不允许「answerer 未注册但继续」。
- 轮询只在每次 `require` 往返内短暂持有 gateway 锁；等待本身不跨实例 park。

## 测试与合约

- `cargo test -p fr-web-answerer`（9：wait 3 + shell 6）。
- 合约：`specs/generated/task-req-fr-web-w2d-events-bridge.spec.md`（`REQ-FR-WEB-EVENTS`，Rule `events-answerer` 四场景绑定本节测试；Phase 7 回执 lifecycle 27/27 quality 1.0 / stamp true）。
- 并发钉测：`crates/fr/tests/web_lock_order.rs::a_parked_answerer_wait_does_not_break_concurrent_session_rpcs`（真装配 + 真 cdylib；审批挂起时并发 session RPC 仍成功）。
