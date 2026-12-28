spec: task
name: "会话持久化分层与数据层（Phase 3）"
tags: [requirements, session, persistence, data-layer, projections, phase3]
satisfies: [REQ-FR-SESSION]
---

## Intent

按 dsh 0.4.0-rc.1 的会话持久化分层（`session` 库 / `session-store` 插件 / `session-data` 库 / `session-data-persisted` provider）拆分 Fly Rafter 的会话子系统，保留 v4 格式与既有 `session-persistence` wire 面；补齐数据层服务绑定/过期、State Map、投影发布帧与 stopped units、投影缓存选项，以及 `fr sessions export`/`import` 迁移命令。

## Decisions

- 分层 MUST：`fr-session` 退化为纯库（rlib：Session/SessionStore/surface/admission/fork/repair/词汇/v4 JSONL 物理层）；`fr-session-data` 为纯库（ReadonlySessionData/SessionData/SessionDataService/State Map/数组数据/服务绑定）；`fr-session-data-persisted` 为 provider 库（PersistedSessionDataService + 导入导出）；`fr-session-store` 为 cdylib 插件，provide `session-persistence`（既有 selectors 0-1013）与 `session-data`（selectors 2000-2009），进程内组合 provider。
- 消费者兼容 MUST：既有 `session-persistence` wire 方法面与回复形状不变；bundle 行 `session-persistence` 改指 `fr-session-store`；schema 行 `fr-session` 改名 `fr-session-store`；`fr-session` 不再产出 cdylib 工件。
- 数据绑定 MUST：数据绑定创建它的 `session-data` 服务实例；实例过期后 `create`/`open`/`fork` 在存储访问前以 `SESSION_DATA_SERVICE_UNAVAILABLE` 拒绝；替换服务不接管旧数据。
- State Map MUST：注册态按 key 共享同版本定义并计数；`apply` 抛错时该 key 停在已接受前缀（`meta.error`/`error`），其他 key 继续；`checkpoint`/`hydrate`/`decode-checkpoint`/`restore-checkpoint`/`update-state`/`invalidate` 经 `session-data` 服务提供；store 注册 `requestHeader`/`requestContext` 内核态。
- 投影发布 MUST：变更 feed 每帧 `{sessionId, seq, changes: [{key, val}]}`，`seq` 为日志 watermark；批量 update 只发一帧；首次可见视图发布一次；`session-projections` 的 `UPDATE` 尽力镜像到 `session-data`。
- 投影 stopped units MUST：fold 端点失败时该 unit 停在已接受前缀，`STATE_OF` 返回 `meta.error`/`error` 而非失败，`CHECKPOINT` 仍产出该行，其他 unit 继续。
- 投影缓存 MUST：`cachedPredecessorTitle` 移除；`getProjectionsFromCache(header, keys, {acceptLowerFormatVersion})` 可读低版本记录；checkpoint/hydrate 合并 `session-data` 与 `session-projections` 行。
- 迁移命令 MUST：`fr sessions export <id> [--out <path>]` 输出 canonical JSONL；`fr sessions import <path>` 物化到 sessions root 且保留源文件；重复 id 拒绝；export→import→export 逐字节一致。
- v4 格式 MUST 不变：`SESSION_FORMAT_VERSION = 4`；golden 会话重放逐字节一致。

## Boundaries

### Allowed Changes
- crates/fr-session/**
- crates/fr-session-data/**
- crates/fr-session-data-persisted/**
- crates/fr-session-store/**
- crates/fr-session-projections/**
- crates/fr-session-projection-cache/**
- crates/fr-wire/**
- crates/fr-config/**
- crates/fr-schema/**
- crates/fr/**
- crates/fr-web-api/**
- crates/fr-web-gateway/**
- crates/fr-tui/**
- crates/fr-tools-builtin/**
- crates/fr-agent-loop/**
- crates/fr-compaction/**
- doc/catalog/**
- AGENTS.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 分层 crate 与双服务插件
  Test:
    Package: fr-session-store
    Filter: dylib_artifact_loads_and_serves_the_vocabulary_service
  假设 fr-session-store 工件装载
  当 检查 descriptor 与 describe 回复
  那么 provide 含 session-persistence 与 session-data，describe 报 session-persistence 且 formatVersion 为 4

Scenario: 数据绑定服务过期拒绝
  Test:
    Package: fr-session-data
    Filter: data_binds_its_service_and_an_expired_instance_refuses_create_open_and_fork
  假设 数据由某 session-data 服务实例创建
  当 该实例过期后调用 create/open/fork
  那么 在存储访问前以 SESSION_DATA_SERVICE_UNAVAILABLE 拒绝，旧数据仍可读

Scenario: provider 过期拒绝与往返
  Test:
    Package: fr-session-data-persisted
    Filter: an_expired_service_refuses_create_open_and_fork_before_storage
  假设 provider 已创建并关闭一个会话
  当 实例过期后调用 create/open_write/open_read
  那么 均以 SESSION_DATA_SERVICE_UNAVAILABLE 拒绝

Scenario: State Map 推进与停止单元
  Test:
    Package: fr-session-data
    Filter: state_map_stops_a_failing_unit_at_its_accepted_prefix
  假设 两个注册态，其中一个 apply 抛错
  当 读取两个 key
  那么 失败 key 停在已接受前缀并报 meta.error/error，另一个 key 继续推进

Scenario: 内核 State Map 经 session-data 服务读写
  Test:
    Package: fr-session-store
    Filter: session_data_state_map_serves_kernel_states_and_checkpoints
  假设 会话追加 request/header 并推送 todos 状态
  当 调用 session-data 的 get-state/checkpoint/update-state/hydrate/expire
  那么 requestHeader 与 todos 均出现在 checkpoint rows，hydrate 返回 rows，expire 后 create 拒绝

Scenario: 投影批量发布一帧
  Test:
    Package: fr-session-projections
    Filter: a_batch_update_publishes_one_frame_with_every_changed_unit
  假设 两个可见投影单元
  当 一次批量 update 携带两个变更
  那么 只发布一帧 {sessionId, seq, changes}，changes 含两个 key

Scenario: 投影 stopped unit 不拖垮其他单元
  Test:
    Package: fr-session-projections
    Filter: a_failing_unit_stops_at_its_prefix_and_other_units_continue
  假设 一个 fold 端点失败、另一个成功
  当 读取 state-of 与 checkpoint
  那么 失败单元返回 meta.error/error，成功单元正常，checkpoint 仍含两行

Scenario: 投影缓存低版本选项
  Test:
    Package: fr-session-projection-cache
    Filter: get_projections_from_cache_accepts_lower_format_versions_only_when_asked
  假设 缓存记录为 formatVersion 3
  当 以 acceptLowerFormatVersion=false/true 读取
  那么 false 拒绝，true 返回 title 视图

Scenario: JSONL 导入导出与源文件保留
  Test:
    Package: fr
    Filter: sessions_export_and_import_round_trip_and_retain_the_source
  假设 一个已存储会话
  当 运行 fr sessions export 与 fr sessions import
  那么 export→import→export 逐字节一致，源文件保留

Scenario: provider 导入物化
  Test:
    Package: fr-session-data-persisted
    Filter: import_jsonl_materializes_a_session_and_retains_the_source
  假设 一份 canonical JSONL 文本
  当 调用 import_jsonl
  那么 会话可读、export_text 可回读，重复导入拒绝

Scenario: v4 golden 重放不变
  Test:
    Package: fr-session
    Filter: golden_dsh_log_rebuilds_the_frozen_request_messages
  假设 dsh golden v4 会话文件
  当 重建派生请求消息
  那么 与冻结消息逐字节一致

Scenario: v4 格式往返不变
  Test:
    Package: fr-session
    Filter: materialize_append_read_round_trips_plain_and_zstd
  假设 一个 v4 会话日志以 plain 与 zstd 两种编码物化
  当 重新读取该日志
  那么 事件逐条一致且格式版本仍为 4

## Questions

- [x] Source trace: doc/prd.md (resolved: REQ-FR-SESSION)
- [x] Test selectors bound to real tests (resolved: all selectors name existing tests)
