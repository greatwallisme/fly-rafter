# fr-changes（crates/fr-changes/）

M5 workspace-changes 域：按顶层 turn 汇总 git 工作树快照的改动文件，并在文件工具编辑前后做整文件捕获（dsh `@deepseek-ai/dsh-workspace-changes` 逐包移植；附录 v3 §8.5 deliverables 行 / W5-g）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`workspaceChanges`（0 `describe` / 1 `summary` / 2 `diff` / 3 `capture-before`）。
- inject：`session-persistence`（头读、live/cold append、事件类型声明）、`builtin-tools`（D31 grant 目标；静态边只保证 loader 先 commit 目标，消费方不声明反向边）。`webApi` 不在静态 inject：web bundle 的 webApi 行先激活，setup 以 10×10ms 探针确认在场后才 grant；探针全失败（TUI）跳过 grant，激活继续。消费者 `fr-web-api` 必须静态 inject `workspaceChanges`；此处的 grant 与该消费者边共同完成 `/api/changes.summary|diff`，缺一边即网关返回 undeclared_dependency（K7 判例）。
- listen：`session/event-turn`（`turn/start` / `turn/end`）、`session/disposed`。
- 装配：web 与 tui 两个 bundle 都有 `workspace-changes` 行（`fr-changes`），默认五帽；headless/ACP/SDK 不装此域，`capture-before` 通道退化为 no-op。TUI 的 `/changes` 消费同一 `workspaceChanges SUMMARY/DIFF` 面。

## 关键文件

- `src/lib.rs` — `ChangesConfig` 五帽与 dsh 默认值；`from_value` 对每个字段做正安全整数校验。
- `src/plugin_shell.rs` — dylib 壳：descriptor、setup 序列、`workspaceChanges` 四方法、两条事件监听、live→cold append seam、teardown dispose 全部 recorder。
- `src/recorder.rs` — 每会话 `TurnRecorder`：一个 OS 线程串行 start/capture/end/dispose，turn 状态、baseline、captures、按事件 seq 存 records，`summary`/`diff` 读取。
- `src/git.rs` — scrubbed-env runner（超时/输出帽）、仓库定位与私有 object store、`snapshot_tree`、`diff_trees`、blob 读取、gitlink/ignore 判定。
- `src/capture.rs` — 内容寻址整文件捕获（`Absent` / `Oversized` / `File`），前 8000 字节 NUL probe 判 binary。
- `src/compare.rs` — `similar` Myers diff，3 行 context；无公共行时整文件替换并置 `coarse`。
- `src/numstat.rs` / `src/paths.rs` — `diff-tree --numstat -z` 解析；路径分类与 `path`/`display` 两种展示。
- `build.rs` — 本包链接加 `--allow-multiple-definition`（本地 `DOUGONG_PLUGIN_EXPORTS` 先于依赖 rlib 的强符号）。

## 数据流与状态机

- 激活序：复制 host vtable → config decode（失败拒绝）→ `declare-event-types` 确保 `workspace/changes`（失败拒绝）→ `GitRunner::locate`（不可用仅 stderr 降级）→ D31 grant `builtin-tools`（失败拒绝）→ `webApi` 有界探针（在场则 grant 失败即拒绝；缺席跳过）→ recorder 表。
- `turn/start`：按存储头 cwd 惰性 spawn 该会话 recorder（`origin == "subagent"` 或 `delegationDepth > 0` 不记录），fresh turn state + baseline snapshot。
- 文件工具写/改前同步 `capture-before`（`fr-tools-builtin` 的五个洞察点）；同一路径本 turn 只捕获第一次 before，工具无论捕获成败都继续写。
- `turn/end`：after snapshot + `diff-tree` 得 git 覆盖文件；captured 但未被 git 覆盖的路径用 before/after 整文件比较补入；同一路径以 git 行优先；空列表不记录、不发事件；按 `display` 排序，`files` 截断到 `max-files`，`total`/`added`/`deleted` 仍统计全量。
- 记录成功才 append durable `workspace/changes {turn}`；事件 seq 作为 records 键，`summary`/`diff` 按 seq + index 读。append 先走 live `session-persistence#append`，失败再走 cold `persisted-cold-append`（单写租约；两臂错误合并且保留原文）。
- dispose/teardown：丢弃 records、停 shell 线程、删除 `fr-workspace-changes-*` scratch 目录；`residue` 钉测守住临时目录零残留。

## 失败路径与不变量

- 未知方法/畸形 payload fail-loud；`summary`/`diff` 无记录答 `{}`，web 路由映射 404，不伪造空摘要成功。
- git 不可用是唯一降级：只汇总文件工具 capture；无 snapshot 的 summary 没有 `snapshot` 键。
- binary/oversized 在记录期定性为 `FileDiff::Binary` / `Oversized`，不读内容做行比较；capture 超过 `max-file-bytes` 标 Oversized。
- 子代理会话、gitlink（嵌套仓库/子模块）内容、workspace 外临时根下的文件不进入 summary；ignored 文件仅在 capture 覆盖时进入。
- 现状边界：`ChangesConfig` 五字段都校验，但运行期只把 `max-files`/`max-file-bytes` 下传 recorder；`timeout-ms`/`output-max-bytes` 仍用 `GitRunner::locate` 的 30s/8MiB 固定值，`diff-timeout-ms` 未下传 compare（阻塞 Myers 无墙钟超时；`compare.rs` 记录该映射）。改接线时同步本节，勿在文档上假装已生效。

## 测试与合约

- `cargo test -p fr-changes`（33：paths/numstat/capture/compare/git/recorder 各面 + webApi 可选 grant 的三条 setup 测试；git 用例用 `scratch::TempDir` 守卫清理）。
- 路由合约：`specs/generated/task-req-fr-web-w1d-api.spec.md`（`/api/changes.summary` / `/api/changes.diff` 的 400/404/500、五字段投影、`cache-control: no-store`）；消费面：W5-e3 交付物卡 `specs/generated/task-req-fr-web-w5e3-components.spec.md`。
- 装配回执：W5-g 收口记录于 `.planning/2026-11-22-m5-web-entry/`；`crates/fr/tests/residue.rs` 钉 `fr-changes-` 临时目录零残留。

## 0.4 对齐（Phase 9 切片 2）
- `timeout-ms` 默认值 30000 → 3000（`DEFAULT_TIMEOUT_MS`、`GitLimits`、schema 行、web/tui bundle、catalog）。
