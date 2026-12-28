# fr-session（crates/fr-session/）

会话库：追加侧准入、有序 surface fold（双世代计数）、派生 LLM 历史、工具历史投影、事件词汇聚合，以及 v4 JSONL（可选 zstd）物理层（dsh `session` + `session-persistence-jsonl` 的库面）。

## 形态与契约

- 形态：纯库（rlib），无插件壳、无 descriptor、无 dougong-abi 依赖；插件壳在 `fr-session-store`，数据层在 `fr-session-data`，持久化 provider 在 `fr-session-data-persisted`。
- 关键 trait：`SessionLog`（`data_id`/`header`/`inherited_event_count`/`seq`/`events`/`append`/`flush`/`close`）——`Session` 持有 `Box<dyn SessionLog>`，数据层扩展为 `ReadonlySessionData`/`SessionData`。
- 词汇聚合：`EventVocabulary`（core + 激活期声明；`permissive()` 仅供 CLI 导入导出保留未知类型）。

## 关键文件

- `src/session.rs` — 内存会话：`Session::from_data`/`from_seed_mode`/`check_session_log`、追加日志、增量 surface fold、派生消息缓存、request-header fold。
- `src/store.rs` — live 会话 publication store：`prepare_data`/`create_with_data`/`prepare`/`enter`/`announce`/`detach` 事务与四条 listener feed。
- `src/log.rs` — `SessionLog` 日志缝。
- `src/surface.rs` — 有序 surface：eligibility、replace-op 硬约束、双世代计数。
- `src/admission.rs` — 类型化事件数据准入；seed 连续性由 `check_session_log` 执行。
- `src/repair.rs` — pending tool-result 恢复（失败 step、中断日志、fork seed）。
- `src/fork.rs` — 精确源事件前缀的 fork seed 构造。
- `src/message_projection.rs` — 插件自有事件的纯解释器，在 surface fold 内改写既有消息内容。
- `src/tool_history.rs` — 与能力无关的工具历史投影。
- `src/vocabulary.rs` — 核心类型（14 + `environment/change`）+ 激活期插件声明聚合；读取路径拒绝未知必需事件。
- `src/persist/header_line.rs` — 头行 `origin` 按取值映射（`subagent`/`side`/`rewind`），其他取值拒绝；不再把任意字串读成 `subagent`。
- `src/persist/delete.rs` — 删除成员：`reserve_deletion` → `DeletionReservation::{delete, release}`（预留期间持有写 claim 与目录租约）；`SessionPersistenceCapabilities {delete}`；旧 `delete_session` 为合并路径。
- `src/tests_sources.rs` — 新 user 消息来源（`clientTimeZone`/`session-auto-resume`/`todo-reminder`/`latest-reminder`）原样往返钉测。
- `src/persist/` — v4 JSONL（可选 zstd）持久化物理层；`persist/export.rs` 出 canonical JSONL 导出文本（写侧 `to_header_line` + `event_lines`）。

## 数据流与状态机

- append：准入校验 → surface fold（派生缓存失效/更新）→ 入 `SessionLog` → store listener 投递写缓冲（v4 落盘异步，在 fold 之后）。
- 冷读：restore 只从调用方 seed 在内存重建（不读持久化日志）；磁盘冷读是 `METHOD_PERSISTED_COLD_READ`（resume/投影腿）。fork 复制精确前缀并补 seed 边界。
- store 生命周期：prepare → enter → announce → detach；`session/created` listener 是 veto 语义（首个失败中止 announce 并回滚），只有 event/flush/disposed feed 容错。

## 失败路径与不变量

- 只实现 v4；世代命名永不改名；日志追加式，禁止原地改写历史。
- JSONL 单行有界：扫描器行缓冲超过 `fr_fs_util::SESSION_LINE_LIMIT`（64 MiB）返回 `PersistError::Corruption`；整文件读取走 `fr_fs_util::read_bounded`（64 MiB）。
- deriveMessages 每次从日志确定性重建并冻结（逐字节可比较）；`tool/ptc-dispatch*` 子调用不进模型历史。
- surface 的 replace-op 受硬约束并保护 node-0；空渲染清空语义实现在 fr-agent-loop 的 runtime-context。
- 未知必需事件在读取路径拒绝（fail-closed），不得猜测。
- append 失败必须回滚（append_rollback 判例）。
- 准入：`environment/change` 的 `id` 非空；`system/message` 来源的 dsh section admissions 规则（reset⇒sections、内容全文本、name 非空唯一、retired 无 contentIndex、索引在范围内且不重复）。
- 普通 fork 的头不写 `parentSession`/`origin`（独立会话）；只有分类子代（`subagent`/`side`/`rewind`）记录血缘。

## 测试与合约

- `cargo test -p fr-session`（admission/surface/repair/fork/golden/persist 等单测）。
- 集成：`append_rollback` / `golden_session`。
- 主合约：`task-req-fr-session-v4.spec.md`（REQ-FR-SESSION）。
