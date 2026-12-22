# fr-worktree（crates/fr-worktree/）

Git worktree 服务插件（dsh `packages/experimental/worktree` 1:1；PRD 19.2 条 134）：创建新分支与检出，并经 working-directory 服务进入新目录。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`worktrees`。
- inject：`working-directory`, `fs`, `subprocess`, `sandbox`, `sandbox-policy`, `tools`（tools 为 fr 线缆取消探针载体；dsh 进程内 `AbortSignal` 不可跨动态通道）。
- listen：无。
- 服务面常量单点在 `fr_wire::services::worktrees`；消费方不得链接本插件 rlib。

## 关键文件

- `src/config.rs` — 配置 rail 与构造期断言（kebab-case 键，dsh 默认值/文案）。
- `src/outbound.rs` — copied-vtable require seam 与六个消费服务面调用。
- `src/service.rs` — 创建状态机：resolve → working-directory ensure → 策略解析 → Git 命令序列 → 目录分配（Node 子进程）→ reset（过滤禁用）→ working-directory set；取消/超时/子进程生命周期。
- `src/plugin_shell.rs` — dylib 壳：descriptor、setup 配置校验、服务分派（describe/create）、teardown 中止并等待在途操作。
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
- 无列表/删除/合并工具面；仅创建与进入。

## 测试与合约

- `cargo test -p fr-worktree`。
- e2e：`cargo test -p fr --test worktree_e2e`（需先 `cargo build --workspace`）。
- 配置 schema：`fr-schema` 的 `fr-worktree` 行；catalog 常量由 `scripts/source/sync-from-dsh.py tool-catalog` 生成。
