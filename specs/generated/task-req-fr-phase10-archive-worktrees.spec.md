spec: task
name: "Phase 10 切片：archive-worktrees（归档触发 worktree 清理与 retain-on-archive）"
tags: [requirements, web, workspace, worktree, archive, phase10]
satisfies: [REQ-FR-WEB-WORKSPACE, REQ-FR-WEB]
---

## Intent

实施 dsh 0.4.0-rc.1 对齐 Phase 10 的 `archive-worktrees`：`fr-workspace` 在派发 `workspace/session-archived` 时携带当前归档集合；`fr-worktree` 监听归档/取消归档事件与 `working-directory/access`，为新配置 `retain-on-archive`（默认 false）为关闭时为归档会话自身创建的第一个 worktree 登记后台清理；清理仅在没有任何未归档会话（含未被归档祖父母覆盖的子代理）通过创建记录或工作目录引用它时，经路径锁二次检查后以不带 force 的 `git worktree remove` 移除（保留分支与提交），取消归档取消未获准删除并等待已获准删除结束；`cleanupOf` 服务方法与 `worktree/cleanup` 事件暴露尝试状态，失败只记录警告且不撤销归档。

## Decisions

- `fr-worktree` MUST：`Config` 增加布尔键 `retain-on-archive`（默认 false；非布尔值在激活验证与 schema 双双拒绝），schema 行与 `doc/catalog/config-catalog.md` 同步；`retain-on-archive=true` 时归档事件不登记任何清理尝试。Phase 10.4 起监听 `settings/applied`：`name=fr-worktree` 的更新经 `Worktrees::apply_config` 实时翻转 `retain-on-archive` 原子开关（无需重启；非法更新记 stderr 保留旧值；其他字段仍激活期静态）。
- `fr-worktree` MUST：descriptor `listen` 仅声明 `workspace/session-archived` 与 `workspace/session-unarchiving`（parallel 事件）；`fr-worktree` MUST NOT 监听 `working-directory/access`——其 create/enter/exit 同步调用 working-directory，而同激活重入事件在 dougong 实例锁下自锁（worktree_e2e 实测挂起），故删除期间不阻塞其他会话的 ensure/set/setHost（记录为 task_plan 偏差）；静态 inject 不新增可选服务，`session-persistence` 沿用既有依赖读取会话列表/日志，`agent`/`workspace` 不加入静态依赖。
- `fr-worktree` MUST：`plugin:worktree/created` 记录按 dsh 严格形状校验（仅四个非空字符串键 `path`/`branch`/`baseCommit`/`repositoryRoot`，缺键、空串、额外键或非对象都跳过），`seq >= inheritedEventCount` 的记录 `owned=true`、继承前缀内 `owned=false`；工作目录折叠为 header `cwd ?? null` 再被 `workspace-root/change` 的 `data.cwd` 覆盖（忽略退休的 `working-directory/change`），未记录目录的会话视为不在任何目录，不回落到默认目录。
- `fr-worktree` MUST：归档事件收到 `archivedSessionIds` 时以其替换本地归档集合，缺省时仅把 `sessionId` 加入集合（保留既有本地集合）；活会话同步只读其当前日志判断自有创建（无自有创建时不登记尝试），冷会话登记 `scheduled` 占位并在后台经 `SESSION_READ` 优先、`PERSISTED_COLD_READ` 回退观察一次；冷会话无自有创建时移除占位且 `cleanupOf` 返回 null；不把冷会话变活或恢复运行。
- `fr-worktree` MUST：每次归档为第一个 `owned=true` 的创建登记一个递增 `revision` 的尝试，状态按 `scheduled → retained | removed | failed` 收束；`worktree/cleanup` 事件在登记（已解析出候选后）与收束各发一次 `{sessionId, path, cleanup:{revision, status}}`；`worktrees#cleanupOf {sessionId, revision?}` 在 revision 缺省时立即读、给定时等待该 revision 收束，尝试缺失/revision 不匹配/服务停止后返回 null，否则回 `{revision, status}`。
- `fr-worktree` MUST：`unused` 检查遍历 `PERSISTED_LIST` 的全部会话（含活会话 pending 条目）；跳过归档集合内会话与任一 `origin=="subagent"` 祖先在归档集合内的会话（沿 `parentSession` 链带 visited 环路保护，未知父视为未归档）；对每个未归档会话读取其工作目录与全部创建记录，若目录位于候选路径内或任一创建记录路径等于候选路径则保留；归档自身始终视为已归档。
- `fr-worktree` MUST：删除前在路径锁内做第二次 `unused` 检查；删除前再次确认尝试未被取消；`remove_checkout` 在沙箱外以 Host 用户执行（不调用 `sandbox.confine`，不读取任何 sandbox policy），环境清除 `GIT_DIR`/`GIT_CONFIG*` 等选择器并设置 `GIT_TERMINAL_PROMPT=0`、`GIT_LFS_SKIP_SMUDGE=1`、`GIT_NO_LAZY_FETCH=1`；仅在身份/注册/分支/干净状态/无子模块模块目录均满足时以 `git worktree remove -- <path>` 移除，分支不删除；任一检查不满足返回 `retained`，Git 命令失败返回 `failed` 并记录警告文案（含 session、path 与 `branch was retained`），归档状态不回退。
- `fr-worktree` MUST：删除判定包含：resolved `repositoryRoot`/`path` 回显相等、`pool` 在 root 内且 target 在 pool 内且不等于 pool 本身、`git rev-parse --show-toplevel` 与 root target key 相等、`fs.lstat` 为目录、`git worktree list --porcelain -z` 中匹配 target 的 registration 含精确 `branch refs/heads/<branch>` 且无 `detached`/`locked*`/`prunable*`、`git symbolic-ref HEAD` 等于 `refs/heads/<branch>`、`git status --porcelain=v1 -z --untracked-files=all --ignore-submodules=none` 无任何记录（超界按有记录）、`git rev-parse --git-path modules` 路径不存在（已初始化子模块保留）；检查 stdout 使用固定大上限（不随 `max-output-bytes` 失败），stderr 沿用 `max-output-bytes`。
- `fr-worktree` MUST：`workspace/session-unarchiving` 置取消标记并等待当前尝试完成（含已获准的删除），随后移除尝试与归档集合中的该 id；无尝试时也移除归档 id 且不报错；未获准删除返回 `retained`。同一路径的清理尝试经路径锁串行；服务 dispose 后释放等待者。
- `fr-worktree` MUST：服务 dispose 置停止标志、取消全部尝试、通知等待者、等待全部清理线程退出后清空尝试表；teardown 先于 vtable 失效完成该等待。
- `fr-workspace` MUST：`ArchiveAdmission::archived` 携带写后归档集合快照，plugin_shell 在 `workspace/session-archived` 负载中增加 `archivedSessionIds`（保留 `sessionId`）；`fr-workspace` registry 写入语义、`stop`/`unarchiving` 负载与既有调用顺序不变。
- 不引入新 crate、跨 crate 直接依赖、`#[path]` 或新的内联 `#[cfg(test)] mod`；新增生产逻辑分置于新模块文件，既有超阈值文件不增长。

## Boundaries

### Allowed Changes
- crates/fr-worktree/src/archive.rs
- crates/fr-worktree/src/archive_host.rs
- crates/fr-worktree/src/archive_tests.rs
- crates/fr-worktree/src/removal.rs
- crates/fr-worktree/src/config.rs
- crates/fr-worktree/src/lib.rs
- crates/fr-worktree/src/outbound.rs
- crates/fr-worktree/src/plugin_shell.rs
- crates/fr-worktree/src/service.rs
- crates/fr-worktree/AGENTS.md
- crates/fr-wire/src/services/agent.rs
- crates/fr-workspace/src/plugin_shell.rs
- crates/fr-workspace/src/registry.rs
- crates/fr-workspace/src/registry/archive.rs
- crates/fr-workspace/src/seams.rs
- crates/fr-workspace/src/support.rs
- crates/fr-workspace/src/tests.rs
- crates/fr-workspace/AGENTS.md
- crates/fr-schema/src/registry/rows_runtime.rs
- doc/catalog/config-catalog.md
- doc/size-baseline.json
- specs/generated/task-req-fr-phase10-archive-worktrees.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得实现 goal-round-driver、session-auto-resume 或旧 web 客户端兼容垫片删除
- 不得把 fr-worktree 的 `agent`/`workspace`/`session-query` 加入静态 inject，不得让 headless 组合下的 worktree 创建/进入/退出失效
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`

## Completion Criteria

Scenario: 归档移除干净 worktree 并发出 scheduled/removed 事件
  Test:
    Package: fr-worktree
    Filter: archive_removes_clean_worktree_and_emits_scheduled_and_removed
  假设 一个已归档会话拥有一个自有创建且所有引用检查通过、fake host 报告移除成功
  当 触发归档事件并等待清理收束
  那么 发出 `scheduled` 与 `removed` 两次 `worktree/cleanup` 事件，`cleanupOf` 返回 `{removed}`，归档集合保留该会话

Scenario: retain-on-archive 开启或仅有继承创建时不登记尝试
  Test:
    Package: fr-worktree
    Filter: archive_retain_switch_and_non_owned_creations_register_nothing
  假设 retain-on-archive 为 true，以及另一个仅含继承创建记录的会话
  当 分别触发归档事件
  那么 `cleanupOf` 均为 null、无 cleanup 事件；取消归档后归档集合移除该 id

Scenario: 未归档 fork、目录借用者与子代理祖先阻止删除
  Test:
    Package: fr-worktree
    Filter: archive_retains_while_unarchived_fork_or_borrower_refers_and_skips_archived_ancestors
  假设 存在携带创建记录的未归档 fork、工作目录位于候选内的借用者、父为已归档会话的子代理与父为未知会话的子代理
  当 分别执行归档清理
  那么 fork/借用者/未知父场景返回 retained 且不调用删除；已归档父之下的子代理视为已归档并允许 removed

Scenario: 冷创建者经一次观察解析且空冷会话收束为 null
  Test:
    Package: fr-worktree
    Filter: archive_cold_creator_is_observed_once_and_cold_empty_settles_to_none
  假设 一个未在活会话集合中的创建者与一个同样冷且无自有创建的会话
  当 分别触发归档事件并等待收束
  那么 创建者被观察一次后 removed，空冷会话的占位被移除且 cleanupOf 最终返回 null，二者均不被激活

Scenario: 取消归档取消未获准删除并等待已获准删除
  Test:
    Package: fr-worktree
    Filter: unarchiving_cancels_unadmitted_removal_and_waits_for_admitted_removal
  假设 fake host 在删除检查前或获准后阻塞
  当 在阻塞期间触发取消归档
  那么 取消归档调用等待到阻塞释放；未获准删除以 retained 收束且不移除，已获准删除完成后尝试被移除且 cleanupOf 为 null

Scenario: 归档集合快照替换与缺省回退
  Test:
    Package: fr-worktree
    Filter: archive_snapshot_replaces_local_archive_set_and_falls_back_to_session_id
  假设 已归档事件先携带完整快照、后仅携带 sessionId，且随后触发取消归档
  当 分别调用归档与取消归档入口
  那么 快照替换本地集合，缺省时只加入当前 id 保留既有项，取消归档移除该 id

Scenario: 删除失败结算为 failed 并记录警告
  Test:
    Package: fr-worktree
    Filter: failed_removal_settles_failed_and_logs_warning
  假设 fake host 的 `remove_checkout` 返回错误
  当 归档事件触发清理
  那么 尝试状态为 failed、cleanup 事件发出 failed、警告包含 session/path/branch was retained，取消归档后尝试移除

Scenario: 创建记录严格校验与 owned 判定
  Test:
    Package: fr-worktree
    Filter: created_records_with_invalid_payloads_are_skipped_and_inherited_are_unowned
  假设 日志含有效创建、空字符串/缺键/额外键创建、继承前缀内创建与 `workspace-root/change` 目录变更
  当 折叠创建记录与工作目录
  那么 非法记录被跳过，继承前缀内 owned=false 而自身日志内 owned=true，目录变更覆盖 header cwd，无 cwd 时为 null

Scenario: 删除前检查保留不满足条件的检出目录
  Test:
    Package: fr-worktree
    Filter: removal_inspection_retains_dirty_detached_locked_mismatched_and_outside_pool
  假设 fake fs/git 分别构造干净、脏工作区、分离 HEAD、锁定 registration、分支不匹配、pool 外路径与已初始化子模块
  当 执行删除检查与删除
  那么 仅干净且身份/注册/分支/模块检查全满足的目录调用 `git worktree remove -- <path>`，其余返回 retained 且不调用 remove，命令失败传播为错误

Scenario: 配置与 schema 校验 retain-on-archive
  Test:
    Package: fr-worktree
    Filter: config_retain_on_archive_defaults_false_and_rejects_non_boolean
  假设 空配置、`retain-on-archive: true` 与非法字符串/数字值
  当 Config 解析与 fr-schema 插件配置校验
  那么 默认 false、true 被接受、非布尔值双端拒绝

Scenario: shell 分派 cleanupOf 并声明归档监听
  Test:
    Package: fr-worktree
    Filter: shell_serves_cleanup_of_and_pins_archive_listeners
  假设 使用空尝试表构造 shell 状态
  当 调用 cleanupOf 方法并读取 descriptor
  那么 未知会话回答 `{cleanup:null}`，descriptor listen 含 archived/unarchiving 且 listen id 互不冲突
