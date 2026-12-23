# fr-workflow-library（crates/fr-workflow-library/）

保存工作流脚本库与动态 `/<name>` 命令端点插件（五入口 bundle 全部挂载）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；provide `workflowLibrary`；inject `fs`, `workflowEngine`, `commands`, `working-directory`；listen 空。
- 服务方法：describe=0 / list=1 / save=2 / read=3 / run=4 / command=5（`fr_wire::services::workflow_library`）。
- setup 向 `commands` grant `workflowLibrary`；激活时扫描进程 cwd 项目库与 `$FR_HOME/workflows` 并注册已有脚本命令。

## 关键文件

- `src/library.rs` — 领域实现：项目 `.fly-rafter/workflows` 与 `$FR_HOME/workflows` 发现/校验（`export const meta = {...};` + 原始 body、`split_saved_script`）、经 `fs` 的目录/读/建目录/原子写（已存在默认 `create-if-absent`，覆盖需显式 `overwrite:true`）、meta/名称校验（`[a-z][a-z0-9_-]*`；保留名 `workflows` 留给 Studio）、拒绝自带 meta 语句/非法 scope、`LIST` 支持 `scope` 过滤（`project`/`user` 可分别列举被遮蔽的同名条目；请求 `userDir` 不覆盖 `$FR_HOME`）、经 `commands REGISTER` 注册 `/<name>` 命令（仅成功后缓存 token；保存先预检注册/写失败回滚注销，注册失败不缓存并在 LIST 条目附 `commandError`）、fs 目录错误显式上抛、endpoint 执行解析 agent cwd 并以 `record:true` + 后台 job（`maxResultChars=50000`）调用 `workflowEngine START`；动态 `LibraryHost` 抽象支持单测。
- `src/plugin_shell.rs` — ABI 壳、grant、scan_initial、teardown；`src/tests.rs` — 库单测（解析/列表/保存/拒绝/命令执行/RUN/READ）。

## 失败路径与不变量

- 非法 meta/name、未知 scope、自带 meta 语句、fs/engine/目录扫描错误均显式返回或写入 `error` 条目，不静默成功；`commands REGISTER` 失败不缓存且 LIST 附 `commandError`；`save` 在写文件前预检注册（避免冲突名/保留名落盘后伪装成功），写入失败回滚新注册。
- 列表按项目优先、user 兜底、名字去重（`scope` 单域列举不做跨域去重）；重复扫描幂等；`workflows` 保留给 Workflow Studio 命令。
- 动态命令端点在 `commands` 的同步 require 中运行，不在 setup 期间阻塞长任务；无新增常驻线程。

## 测试与合约

- `cargo test -p fr-workflow-library`；tmux 验收见 `scripts/e2e/tui-workflow-studio-smoke.sh`。
