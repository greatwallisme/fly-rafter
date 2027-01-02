# fr-sdk-answerer（crates/fr-sdk-answerer/）

SDK 应答端点独立激活（dsh `approval/request` / `SdkUserQuestionBridge` 的端点面，从 `fr-sdk` 拆出）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`sdk-answerer`（方法 10 approval / 11 user-question）。
- inject：`sdk-startup`, `tools`, `approval`, `user-questions`。
- listen：无。

## 关键文件

- `src/seam.rs` — 跨插件 `Seam` trait 与 `HostSeam`（`fr-host-link` 包装）。
- `src/logic.rs` — 激活期 grant/注册两个端点（失败回滚并记 stderr）；`answer()` 走 `sdk-startup` 的 `answer-begin` / `answer-poll` / `answer-cancel` 非阻塞握手；等待期间轮询 `tools#abort-state`（payload `token`）触发 tool 取消，激活失活触发 shutdown 取消；主服务不可用时 fail-closed 回退（approval `unavailable`/`cancelled`，question `ASK_ABORTED`/`PROVIDER_ERROR`）。
- `src/shell.rs` — C-ABI 导出（setup/descriptor/call/teardown）与端点方法转发。
- `src/wire.rs` — 插件名与 descriptor。
- `fr_sdk`（`fr-sdk`）的 `src/answerer.rs` 提供 `begin_answer` / `poll_answer` / `cancel_answer` 与同步测试包装；服务端 `sdk-startup` 方法 4/5/6 是该握手的 wire 面（常量在 `fr_wire::sdk`）。

## 数据流与不变量

- provider（approval/user-questions）同步调用 `sdk-answerer` 端点；本插件持有自身实例锁等待，SDK 服务器实例锁保持空闲，事件通知与并发客户端请求不被应答等待阻塞。
- 两个端点注册 fail-closed：question 注册失败时注销已注册的 approval token。
- `teardown` 尽力注销两个 token；没有插件自有线程。
- 审批/问题答复/错误映射语义由 `fr-sdk` 的 answerer 实现单点拥有。

## 测试与合约

- `cargo test -p fr-sdk-answerer`（描述符、注册/回滚/注销、轮询与 tool abort、失活回退）。
- e2e：`cargo test -p fr --test sdk_flow`（真实装配）；`task-req-fr-phase10-sdk-answerer.spec.md` / Phase 10.2 合约。
