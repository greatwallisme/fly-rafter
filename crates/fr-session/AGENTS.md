# fr-session（crates/fr-session/）

会话日志子系统：追加侧准入、有序 surface fold（双世代计数）、派生 LLM 历史、工具历史投影与事件词汇聚合。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；纯日志插件，无 outbound vtable（null host 仍可激活）。
- provide：`session-persistence`（selectors 0-1013）。
- inject：无。
- listen：无。
- 词汇聚合：插件激活期经 declare-event-types 声明 durable 事件类型；重复声明按装配错误 fail-closed。

## 关键文件

- `src/session.rs` — 内存会话：追加日志、增量 surface fold、派生消息缓存、request-header fold。
- `src/store.rs` — live 会话 publication store：prepare/enter/announce/detach 事务与四条 listener feed。
- `src/surface.rs` — 有序 surface：eligibility、replace-op 硬约束、双世代计数。
- `src/admission.rs` — 类型化事件数据准入；seed 连续性由 `src/session.rs` 的 `append_seed_event`/`from_seed_parts` 执行。
- `src/repair.rs` — pending tool-result 恢复（失败 step、中断日志、fork seed）。
- `src/fork.rs` — 精确源事件前缀的 fork seed 构造。
- `src/message_projection.rs` — 插件自有事件的纯解释器，在 surface fold 内改写既有消息内容。
- `src/tool_history.rs` — 与能力无关的工具历史投影。
- `src/vocabulary.rs` — 核心类型 + 激活期插件声明聚合；读取路径拒绝未知必需事件。
- `src/service.rs` — 动态通道方法面入口与 `SessionService` 状态/公共 API；`src/service/dispatch.rs` 方法表与 reply 编码、`service/lifecycle.rs` create/resume/fork/dispose、`service/sync.rs` unstored suffix/checkpoint/outbound mirror、`service/listeners.rs` 事件类型声明与解码；测试在 `src/service/tests.rs`。Q43-A outbound drain lane 在 sync/dispatch 间协作。
- `src/persist/` — v4 JSONL（可选 zstd）持久化后端；`persist/export.rs` 出 canonical JSONL 导出文本（写侧 `to_header_line` + `event_lines`，供 `PERSISTED_EXPORT_TEXT` 选择子）。

## 数据流与状态机

- append：准入校验 → surface fold（派生缓存失效/更新）→ 入内存日志 → listener 投递写缓冲（v4 落盘异步，在 fold 之后）。
- 会话根：rail config 的显式 `root` 覆盖整条环境链；未配置时 `FR_SESSIONS_ROOT` > `FR_HOME/sessions` > OS home 的 `.fly-rafter/sessions`；根缺席视为新部署，不是错误。
- 冷读：restore 只从调用方 seed 在内存重建（不读持久化日志）；磁盘冷读是 `METHOD_PERSISTED_COLD_READ`（resume/投影腿）。fork 复制精确前缀并补 seed 边界。
- store 生命周期：prepare → enter → announce → detach；`session/created` listener 是 veto 语义（首个失败中止 announce 并回滚），只有 event/flush/disposed feed 容错。

## 失败路径与不变量

- 只实现 v4；世代命名永不改名；日志追加式，禁止原地改写历史。
- JSONL 单行有界：扫描器行缓冲超过 `fr_fs_util::SESSION_LINE_LIMIT`（64 MiB）返回 `PersistError::Corruption`；整文件读取走 `fr_fs_util::read_bounded`（64 MiB）。
- deriveMessages 每次从日志确定性重建并冻结（逐字节可比较）；`tool/ptc-dispatch*` 子调用不进模型历史。
- surface 的 replace-op 受硬约束并保护 node-0；空渲染清空语义实现在 fr-agent-loop 的 runtime-context。
- 未知必需事件在读取路径拒绝（fail-closed），不得猜测。
- shell 层词汇无需额外锁（宿主按插件实例串行化外部调用）；组装后的运行时把词汇放进 `Arc<Mutex>` 供持久化后端跨线程共享，投影注册表已迁至 fr-session-projections。
- append 失败必须回滚（append_rollback 判例）。

## 测试与合约

- `cargo test -p fr-session`（admission/surface/repair/fork/golden 等单测）。
- 集成：`cargo test -p fr-session` 的 `append_rollback` / `config_defaults` / `golden_session` / `plugin_shell_e2e` / `residue`。
- 主合约：`task-req-fr-session-v4.spec.md`（REQ-FR-SESSION）。

- fr-own `METHOD_PERSISTED_DELETE=1013`（`{id}->{deleted}`）：`persist/delete.rs` 在跨进程 `SessionWriteLease` 下清空目录（`session.lock` 最后才 unlink/rmdir，避免并发新锁 inode 竞态），并清理无日志残留目录；live/pending 拒绝；错误归因到具体 id。`persist/lookup.rs` 共享 generation 查找与 `session_dirs_for` 残留扫描；服务层删除前拒绝 live，并级联删除 `origin=subagent` 后代目录（fork 子会话保留）；dylib shell admission 必须登记该 selector；TUI 删除成功后经 `session-projections METHOD_INVALIDATE=1010` 清投影 cell。
