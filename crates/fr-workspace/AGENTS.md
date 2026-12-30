# fr-workspace（crates/fr-workspace/）

Web 工作域：工作区注册表（CRUD/排序/归档/pin + follow 重连快照）与 `workspaceFiles` 文件读面（附录 v3 §8.5/§9.1，W4-a）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`workspace`（20 方法 0-19，含 environments v3 的 get/setResources/unavailable）、`workspaceFiles`（3000+ band：describe/read/readBytes/stat/list）。
- inject：`fs`（path canon + 文件面）、`session-query`（附录行表面）、`session-persistence`（persisted-list 头读）、`storage-domain`（workspace 域 v3：global state + workspaces/environments 表）。
- listen：`domain/changed`（1；advisory——增量帧由 registry 自身写入路径入队）、`session/created`（2；自动 attach 队列）。

## 关键文件

- `src/domain.rs` — WorkspaceRecord/WorkspaceDomainState/PendingMutation（dsh spec.ts 1:1，camelCase wire 键）。
- `src/registry.rs` — 注册表全操作：create（realpath canon+幂等+pendingMutation 两写）、rename/delete/insertBefore/insertSessionBefore、attach_session（dsh entity.attachSession 链）、archive/unarchive/pin/unpin（互斥 + dsh 文本逐字）、baseline、follow_poll（水位线游标增量队列）、start（恢复+校验+bootstrap 归组+头索引）。
- `src/instant.rs` — ISO-8601 canonical instant（schedule 域同算法复制）。
- `src/seams.rs` — PathResolver/WorkspaceStorage/SessionHeaders/ChangePublisher/Clock 五 trait。
- `src/plugin_shell.rs` — dylib 壳：两阶段域 open+commit（行/全局形状校验 fail-closed）、四 wire seams、serve_workspace 双 band dispatch、teardown 关域（同进程再激活可重开）。

## 数据流与状态机

- 激活序：两阶段域 open → registry.start（pendingMutation 恢复 → 状态校验 → 冷启动 bootstrap[按头 cwd canonical 分组、组内 newestAt 降序+id tiebreak、每组建行] → 重建 canonical-cwd 头索引）。
- 写路径：Mutex 串行链（dsh enqueueOperation）；record 写经 mutate_record（updatedAt 戳 + 候选修剪 + upsert 帧；无变化不写不发帧）；全局写 fan 出 order/archived/pinned 帧；environment 写发 `environment` 帧 + 归属 workspace 的 `upsert`；新建 workspace 先发默认环境 `environment` 帧再发 `upsert`；删除 workspace 发 `remove` + `environmentRemoved` + `order`。
- follow：水位线递增队列；adapter-poll 尾型（webApi#stream-poll 16ms tick → METHOD_FOLLOW_POLL drain）；`baseline` 回包含 `items`/`environments`（与 items 同序）/`archivedSessionIds`/`pinnedSessionIds`。

## 失败路径与不变量

- 未知方法 fail-loud；域行/全局状态形状违规 → 两阶段 open REFUSE → 激活拒绝 fail-closed。
- pendingMutation 恢复臂：order 无该 id → 补 record 删除 + 清 marker；order 有该 id → fail-loud（不猜方向）。
- archive 的 session-activity/stop provider 在 fr 为空集（dsh「无 provider 自由归档」逐字）；archiving 同写清 pin。
- 候选过滤：canonical-cwd 索引失配的头不返回（视图过滤；接受性 mutation 落盘修剪）。
- 注册表为 ShellState 每激活持有（非进程单例）；teardown `storage-domain CLOSE` 使同进程再激活可重开。

## 测试与合约

- `cargo test -p fr-workspace`（28：域 5 + registry 22 + 壳 4；scripted seams 全双臂）。
- 主合约：`task-req-fr-web-w4a-workspace.spec.md`（REQ-FR-WEB-WORKSPACE，22 场景 lifecycle passed q1.0）；0.4 环境 wire 合约：`task-req-fr-phase10-web-wire.spec.md`。
- 适配器：`fr-web-api::roster`（workspace 十法 + `updateEnvironment`/`checkResources` + baseline 转发、workspaceFiles 四法、follow/changes stream、错误码映射）。
