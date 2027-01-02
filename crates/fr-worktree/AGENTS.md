# fr-worktree（crates/fr-worktree/）

Git worktree 服务插件（dsh `packages/experimental/worktree` 1:1；PRD 19.2 条 134）：创建新分支与检出、进入既有 worktree、退出回源 checkout（经 working-directory 服务），把 `plugin:worktree/created` / `plugin:worktree/entered` 记录进会话日志，并在会话归档时后台清理该会话自己创建的第一个 worktree（保留分支与提交）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`worktrees`。
- inject：`working-directory`, `fs`, `subprocess`, `sandbox`, `sandbox-policy`, `session-persistence`, `tools`（tools 为 fr 线缆取消探针载体；dsh 进程内 `AbortSignal` 不可跨动态通道）。
- listen：`workspace/session-archived`（1）、`workspace/session-unarchiving`（2）、`settings/applied`（3，`name=fr-worktree` 时热更新 `retain-on-archive`）。
- 服务面常量单点在 `fr_wire::services::worktrees`（`cleanupOf`=4）；消费方不得链接本插件 rlib。

## 关键文件

- `src/config.rs` — 配置 rail 与构造期断言（kebab-case 键，dsh 默认值/文案；`retain-on-archive` 默认 false）。
- `src/outbound.rs` — copied-vtable require seam 与六个消费服务面调用（含 `cleanupOf` 的会话过滤读、persisted-list 与 `worktree/cleanup` 事件发射）。
- `src/service.rs` — 创建/进入/退出状态机：`create`（resolve → ensure → 策略 → Git → Node 目录分配 → reset → set → `plugin:worktree/created`）、`enter`（名字校验 → ensure → `rev-parse --show-toplevel` → pool/target → `git worktree list --porcelain -z` 匹配 → set → `plugin:worktree/entered`）、`exit`（ensure → 读 created/entered 记录取最长包含目录 → set 回 `repositoryRoot`）；typed `WorktreeError` 码（`WORKTREE_INVALID_ARGUMENT`/`WORKTREE_NOT_FOUND`/`WORKTREE_NOT_ENTERED`/`WORKTREE_COMMAND_FAILED`）；`dispose` 同时排空归档清理。
- `src/archive.rs` — 归档清理域（dsh `archive.ts`）：`Reclamation` 尝试表/递增 revision、`on_archived`/`on_unarchiving`/`cleanup_of`/`wait_for_access`/`dispose`；`plugin:worktree/created` 严格折叠与 `owned` 判定、`workspace-root/change` 目录折叠、祖先归档判定。
- `src/archive_host.rs` — 生产 `ReclamationHost`：过滤日志观察（`plugin:worktree/created` + `workspace-root/change`）、无沙箱 Git 运行器、`worktree/cleanup` 事件发射与失败警告。
- `src/removal.rs` — 归档删除判定（dsh `removal.ts`）：身份/池/登记/分支/HEAD/干净状态/子模块检查与非 force `git worktree remove -- <path>`。
- `src/plugin_shell.rs` — dylib 壳：descriptor、setup 配置校验、服务分派（describe/create/enter/exit/cleanupOf）、归档/取消归档事件入口、teardown 中止并等待在途与在途清理。
- `src/archive_tests.rs` — 归档清理与删除判定单测（scripted host/fs/git）。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 激活：解析配置并校验（相对目录、name-prefix 可用、可执行非空、正整数 ≤ 2^31-1）。
- `create({agent, request?, token?, tool_call?})`：校验取消/生命周期 → 解析分支（缺省 `name-prefix` + UUID）与本地修订（缺省 `HEAD`）→ working-directory ensure → sandbox-policy resolve → `git check-ref-format` / `rev-parse --show-toplevel` / `rev-parse --verify <rev>^{commit}` / `show-ref` 分支存在性 / `fs.lstat` 路径存在性 → Node 目录独占分配（新建 pool 写 `.gitignore: "*\n"`）→ `git worktree add --no-checkout -b <branch> -- <path> <commit>` → 禁用 filter（clean/smudge/process/required）的 `reset --hard` → working-directory set → 返回 `{path, branch, baseCommit, repositoryRoot}`。
- 所有命令走 `subprocess` 且经 `sandbox.confine`（`danger-full-access` 直通），环境清除 Git 选择器并设置 `GIT_TERMINAL_PROMPT=0`、`GIT_LFS_SKIP_SMUDGE=1`、`GIT_NO_LAZY_FETCH=1`。
- 取消：每 50ms wait slice 之间探测 `tools.abort-state`；超时按命令级别 `WORKTREE_TIMEOUT`；teardown 置 lifetime 中止并等待在途操作结束。

## 失败路径与不变量

- 既有分支/路径拒绝；不 fetch、不复制未提交文件、不自动清理失败产物（错误带分支与路径，提示已保留）。
- 失败于 Git 设置之后的错误使用 dsh 包装文案 `Could not finish worktree ... Any created checkout and branch are retained.`。
- 子进程清理 guard：离开命令作用域前 terminate → 等待 settled（grace + slack）→ dispose。
- 无列表/删除/合并工具面；仅创建、进入与退出。
- 归档清理：`retain-on-archive=true` 不登记尝试；活会话同步读取自有创建（无则跳过），冷会话登记 `scheduled` 占位并后台观察一次（无创建则移除占位）；`unused` 跳过归档集合与已归档子代理祖先，检查所有未归档会话的目录与创建记录；锁定路径内二次检查后由 `remove_checkout` 以 `git worktree remove` 删除（无沙箱、保留分支）；失败记警告并结算 `failed`，不回退归档；取消归档取消未获准删除并等待已获准删除。
- fr 适配偏差：归档事件负载附加 `archivedSessionIds` 快照（避免回调 workspace）；`retain-on-archive` 为运行期 volatile 字段（`settings/applied` 事件经 `Worktrees::apply_config` 实时更新原子开关，其他行字段仍激活期静态；非法更新记 stderr 保留旧值）；归档检查 Git stdout 以 `stdio.stdout="pipe"` spawn 并经 `subprocess#readStream` 流式读到 EOF（移除 64 MiB 固定采集上限，跨块 UTF-8 在完整字节缓冲后解码；`GitOutput.lossy` 仅存量测试替身使用）；无 `worktree` 投影注册（清理直接折叠过滤日志）；冷会话不回读投影缓存；不监听 `working-directory/access`（本插件 create/enter/exit 同步调用 working-directory，同激活重入事件会在 dougong 实例锁下自锁），删除期间不阻塞其他会话的 ensure/set/setHost（仅同路径清理串行 + 锁定前二次 `unused` 检查缩窗）。

## 测试与合约

- `cargo test -p fr-worktree`。
- e2e：`cargo test -p fr --test worktree_e2e`（需先 `cargo build --workspace`）。
- 配置 schema：`fr-schema` 的 `fr-worktree` 行；catalog 常量由 `scripts/source/sync-from-dsh.py tool-catalog` 生成。

## 0.4 对齐（Phase 9 切片 2 / Phase 10）
- 省略 name 时生成 `dsh-<Session UUID 前 8 hex>-<4 随机 hex>`（无 UUID 时 `dsh-<8 随机 hex>`）；`name-prefix` 默认 `dsh-`。
- Phase 10 归档清理：`retain-on-archive`（默认 false）+ `workspace/session-archived`/`workspace/session-unarchiving` 驱动清理、`cleanupOf` 服务方法与 `worktree/cleanup` 事件、无沙箱非 force 移除。
