# fr-credentials-local（crates/fr-credentials-local/）

文件型凭证提供方插件：`.credentials.yaml` 文档面、owner-only 权限门、watch 热发布与加锁读改写。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`credentials`。
- inject：无。
- listen：无。
- 凭证引用经启动环境层在受管文件中解析；记录面提供 CAS 投影的 modify。

## 关键文件

- `src/document.rs` — v1 文档布局解析、dsh 逐字拒绝、权限门、保留注释的编辑渲染。
- `src/plugin_shell.rs` — dylib 壳：`credentials` 服务面、flock + 锁定读改写 + 原子写、watch 热发布线程。
- `src/plugin_shell/` — `export.rs`（dylib 导出表）与 `tests.rs`（测试支撑）；服务分派在 `plugin_shell.rs`。

## 数据流与状态机

- 启动：owner-only 权限门 → 读取并解析 `.credentials.yaml`（版本校验）→ 内存文档 → watch 线程。
- 读取：引用 → 受管文件 refs 命中即返回 → 未命中回落启动环境层（process > project > user）。
- 写入：跨进程 flock → 重新读盘 → 应用 modify → 原子替换 → 热发布新文档。
- 外部编辑：watch 线程检测变更 → 重新解析 → 热发布；解析失败不得破坏上一份可用快照。

## 失败路径与不变量

- POSIX 上文件权限必须是 owner-only；权限不符直接拒绝（Windows 跳过该检查）。
- POSIX 上写入必须 flock + 锁定读改写 + 原子写；非 unix 无 flock，仅进程内串行（禁止非原子覆盖）。
- 编辑渲染必须保留用户注释；解析拒绝文案与 dsh 逐字。
- 本插件不注入任何服务；凭证值不得进入日志。

## 测试与合约

- `cargo test -p fr-credentials-local`。
- 主合约：`task-req-fr-credentials-requirement.spec.md`（REQ-FR-CREDENTIALS）。
