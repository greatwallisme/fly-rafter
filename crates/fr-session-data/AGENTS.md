# fr-session-data（crates/fr-session-data/）

会话数据层：`ReadonlySessionData`/`SessionData` 视图、State Map（注册态与 per-data cell）、数组数据、服务绑定/过期与 fork 创建（dsh `session-data` 1:1）。

## 形态与契约

- 形态：纯库（rlib），无插件壳、无 descriptor、无 dougong-abi 依赖。
- 关键类型：`ReadonlySessionData`（扩展 `fr_session::SessionLog`）、`SessionData`、`SessionDataService`、`SessionStateDefinition`/`SessionStateRegistration`/`SessionStateHandle`、`SessionStateRegistry`（State Map）、`ArraySessionData`/`ReadonlyArraySessionData`、`DataView`、`SessionDataServiceCore`/`ServiceLifetime`、`build_fork_creation`/`build_fork_creation_from_log`。
- 错误码：`SESSION_DATA_CORRUPT`/`SESSION_DATA_READONLY`/`SESSION_DATA_SERVICE_UNAVAILABLE`/`SESSION_STATE_INVALID_PERSISTED_FORM`/`SESSION_STATE_UNREGISTERED`/`SESSION_STATE_VERSION_CONFLICT`/`SESSION_STATE_LOG_GAP`（`SessionDataError::code()`）。

## 数据流与状态机

- 数据绑定创建它的服务实例（`Arc<SessionDataServiceCore>`）；`ServiceLifetime::expire` 后 `create`/`open`/`fork` 在存储访问前以 `SESSION_DATA_SERVICE_UNAVAILABLE` 拒绝；替换服务不接管旧数据。
- State Map：`retain` 共享同 key 同版本定义并计数；`advance` 按注册顺序推进；`apply` 抛错时该 key 停在已接受前缀（`meta.error`/`error`），其他 key 继续；`restore_from_checkpoint` 播种并折到日志末尾，失败行丢弃；`push_state` 镜像 registrant 推送态；`drop_data` 在会话处置时清 cell。
- `build_fork_creation` 校验边界（含 `persisted_event_count`），子头继承 cwd、`is_seeded: true`、`parent_source.end_seq = at + 1`；普通 fork（无 meta）的头不含 `parentSession`/`origin`（独立会话），分类子代按 meta 记录。
- 错误码新增 `SESSION_PERSISTENCE_NOT_FOUND`/`SESSION_FORK_PREFIX_NOT_PERSISTED`/`SESSION_FORK_INHERITED_COUNT_MISMATCH`（fork 继承前缀的拒绝码）。

## 失败路径与不变量

- 数组数据 `fork` 拒绝（`SESSION_DATA_SERVICE_UNAVAILABLE`）；只读 `append` 拒绝（`SESSION_DATA_READONLY`）。
- `state_version` 与 `state_schema` 必须成对；版本冲突同步拒绝。
- 不复制 `fr-session` 的 surface/admission 逻辑：种子校验走 `fr_session::check_session_log`。

## 测试与合约

- `cargo test -p fr-session-data`（State Map、数组数据、服务绑定过期、fork 创建）。
- 主合约：`specs/generated/task-req-fr-session-data-phase3.spec.md`。
