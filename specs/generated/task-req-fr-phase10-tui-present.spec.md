spec: task
name: "Phase 10（TUI）：present 工具专用渲染"
tags: [requirements, tui, present, phase10]
satisfies: [REQ-FR-TUI]
---

## Intent

为 TUI 时间线的 `present` 工具卡补齐专用渲染：折叠卡片头从 `arguments.files[].path` 生成文件摘要（短列表列文件名、长列表报数量、80 列截断）；折叠态显示文件数或首行摘要，展开态逐文件列出 path 与 description，超限沿用 `ctrl+o expand` 与 `… +N more files` 约定；错误参数与错误结果回退现有通用工具卡体。`deliverables/presented` 持久事件保持不单独成块，由 `present` 工具卡展示同一文件集，避免重复交付物区块。

## Decisions

- `tool_argument_summary` 的 `present` 分支 MUST 解析 `arguments.files[].path`：对每个非空 path 取 basename（以 `/` 或 `\` 为分隔，兼容 Windows 路径），1–3 个文件以 `, ` 连接，超过 3 个显示 `<N> files`，再经 `truncate_to_width(..., 80)` 截断为至多 80 显示列（超宽末尾 `…`）；无可解析文件时回退现有通用参数摘要。
- `present` 折叠态（非错误）MUST 只在展开态会展示更多内容时带 `ctrl+o expand` 提示：单文件显示 `  <path>`，若有非空 description 追加 ` · ctrl+o expand`；多文件显示 `  … <N> files · ctrl+o expand`。
- `present` 展开态（非错误）MUST 逐文件输出 `  <path>`，有非空 description 时追加缩进的 `    <description>` 行；最多展示 100 个文件，超出输出 `  … +<N> more files`。
- `present` 错误态（`card.error == Some(true)`）MUST 沿用通用错误结果体（error 着色、折叠 3 行 + `ctrl+o expand`、展开 200 行），不得走交付物专用渲染；arguments 畸形或 `files` 无可用条目时 MUST 回退通用结果体（折叠行数提示、展开结果文本）。
- `deliverables/presented` MUST NOT 折叠为新的时间线块：dsh 0.4 无 TUI 入口，其 Web 交付物尾卡承载 host 打开动作，fr TUI 无该动作且 `present` 工具卡已展示同一文件集；持久事件保留在会话日志，不重复渲染。
- 已知偏差（记录）：dsh 0.4 无 TUI 参照实现，本切片按 fr TUI 既有工具卡约定（专用渲染器 + `ctrl+o expand`）实现，不改变 Session wire 或 `present` 工具协议。

## Boundaries

### Allowed Changes
- crates/fr-tui/src/ui/tool_view.rs
- crates/fr-tui/src/ui.rs
- crates/fr-tui/src/ui/present_tests.rs
- crates/fr-tui/src/model/tests.rs
- crates/fr-tui/AGENTS.md
- specs/generated/task-req-fr-phase10-tui-present.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 goal-round-driver、session-auto-resume、workspaceFiles/search、archive 监听器或其他后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得改动 `present` 工具实现、wire 协议或 `deliverables/presented` 事件载荷

## Completion Criteria

Scenario: 短文件名列表与多文件计数构成 present 摘要
  Test:
    Package: fr-tui
    Filter: present_summary_lists_short_file_names_and_counts_many
  假设 present 卡的 arguments.files 含两个不同目录的路径与五个文件
  当 生成工具卡参数摘要
  那么 两文件摘要为 basename 逗号连接（`report.md, data.csv`），五文件摘要为 `5 files`

Scenario: 超长 present 路径摘要截断到 80 显示列
  Test:
    Package: fr-tui
    Filter: present_summary_truncates_long_paths_to_eighty_columns
  假设 present 卡的单文件 path 由超长文件名组成（超过 80 显示列）
  当 生成工具卡参数摘要
  那么 摘要显示宽度不超过 80 且以 `…` 结尾

Scenario: present 卡折叠显示预览提示且展开逐文件列出路径与描述
  Test:
    Package: fr-tui
    Filter: present_collapsed_body_shows_preview_hint_and_expands_each_file
  假设 present 卡 arguments.files 含带 description 的单文件与两个文件两种形态（且非错误）
  当 分别渲染折叠态与展开态工具卡
  那么 单文件折叠态含 `report.md` 与 `ctrl+o expand`、展开态含 `report.md` 与缩进的 description；两文件折叠态含 `2 files · ctrl+o expand`、展开态逐行含两个 path

Scenario: present 展开态对大文件列表封顶并给出剩余提示
  Test:
    Package: fr-tui
    Filter: present_expanded_body_caps_large_file_lists
  假设 present 卡含 105 个文件的 arguments.files 且无 description
  当 渲染展开态工具卡
  那么 展示前 100 个 path 行并追加 `… +5 more files`，不输出第 101 个 path

Scenario: present 错误结果与畸形参数回退通用工具卡体
  Test:
    Package: fr-tui
    Filter: present_error_and_malformed_arguments_keep_the_generic_body
  假设 present 卡的 error 为 true 且结果为多行错误文本，同时另一张非错误卡的 arguments 缺少 files 数组
  当 分别渲染折叠态与展开态工具卡
  那么 错误卡使用 error 色结果行并带 `ctrl+o expand` 提示，畸形参数卡回退通用行数提示与展开结果文本，均不出现交付物列表行

Scenario: deliverables/presented 事件不重复新增时间线块
  Test:
    Package: fr-tui
    Filter: present_event_does_not_add_a_duplicate_timeline_block
  假设 时间线应用一条 `deliverables/presented` 未知类型事件
  当 检查折叠后的时间线块
  那么 不新增任何块（交付物由 present 工具卡展示，事件仅保留在会话日志）
