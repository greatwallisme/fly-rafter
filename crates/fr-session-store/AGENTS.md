# fr-session-store（crates/fr-session-store/）

会话存储插件：提供 `session-persistence`（既有 store + persisted wire 面，selectors 0-1013）与 `session-data`（State Map，selectors 2000-2009）；进程内组合 `fr-session-data-persisted` provider。

## 形态与契约

- 形态：cdylib 插件（ABI v11）；纯日志插件，无 outbound vtable（null host 仍可激活）。
- 行配置：`root`、`backend`（`zstd`|`sqlite`，默认 `zstd`）、`compression`（`zstd`|`none`）、`list-concurrency`、`sqlite` 子对象（`busy-timeout-ms`/`recovery`/`cold-after-days`/`compression`/`list-concurrency`）；SQLite 通过 patch 显式启用。
- provide：`session-persistence`（selectors 0-1017：1014 `capabilities`、1015 `reserve-deletion`、1016 `reservation-delete`、1017 `reservation-release`）、`session-data`。`PERSISTED_DELETE` 先查 capabilities（`delete:false` → dsh `SESSION_DELETE_UNSUPPORTED` 措辞），预留全部成员后子代优先删除、失败释放其余预留。
- inject：无；listen：无。
- 词汇聚合：激活期经 declare-event-types 声明 durable 事件类型；重复声明 fail-closed。
- 内核 State 定义：`requestHeader`、`requestContext`（注册到 provider 的 State Map，随 checkpoint 持久化）。

## 关键文件

- `src/service.rs` — 动态通道方法面入口与 `SessionService` 状态/公共 API；`service/dispatch.rs` 方法表与 reply 编码、`service/lifecycle.rs` create/resume/fork/dispose、`service/sync.rs` outbound mirror、`service/listeners.rs` 事件类型声明与解码、`service/state_defs.rs` 内核 State 定义；测试在 `src/service/tests.rs`。
- `src/plugin_shell.rs` — C-ABI 壳：descriptor、setup（row config 校验）、call（persistence 0-1013 + session-data 2000-2009）、teardown（expire + dispose_all）。
- `tests/` — `plugin_shell_e2e`（真实 cdylib 装载）、`config_defaults`（默认表）、`residue`（临时目录零残留）。

## 数据流与状态机

- create/fork/resume：provider 建数据 → `SessionStore::create_with_data` 构造 Session 并发布 → 记录 data id → 返回 detach。普通 fork（`session/fork`/TUI `/fork` 路径）的头不写 `parentSession`（独立会话）；只有带 origin 的分类子代记录血缘。
- append：`Session` 追加 → store listener 在 announced 后 `provider.route_live` 写句柄，并推 outbound mirror。
- flush：store listener 先 `provider.flush_session` 再 mirror。
- disposed：移除 announced/data id、`provider.drop_data`、mirror、`provider.close_session`。
- `session-data`：get-state/get-states/checkpoint/hydrate/decode-checkpoint/restore-checkpoint/update-state/invalidate/expire 走 provider 的 State Map 与 `DataView`。

## 失败路径与不变量

- 只实现 v4；世代命名永不改名；日志追加式。
- create hook 失败时关闭句柄并回滚，id 可重试；announce veto 经 disposed 关闭句柄。
- 过期实例拒绝 create/open/fork；teardown 先 expire 再 dispose_all。
- `session-resume` 的写占用拒绝（进程内 claim 或跨进程 `SessionWriteLease`）以 `session/writer-held: ` 前缀返回，供 Web/auto-resume 消费 dsh 稳定码；其他打开失败文本原样。
- 未知方法按服务带拒绝（`unknown session-persistence method N` / `unknown session-data method N`）。

## 测试与合约

- `cargo test -p fr-session-store`（service 全量、plugin_shell_e2e、config_defaults、residue）。
- 主合约：`specs/generated/task-req-fr-session-data-phase3.spec.md`、`specs/generated/task-req-fr-session-backend-phase5.spec.md`。

- `session-persistence` 持久化读面新增 `METHOD_PERSISTED_IDENTITY`（`{}` → `{persistenceId}`，`[kind, root]` JSON 串）与 `METHOD_PERSISTED_LIST` 每行 `revision`（session-search provider 的索引键与增量读取输入）。
