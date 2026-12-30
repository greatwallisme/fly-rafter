# fr-terminal-panel（crates/fr-terminal-panel/）

`terminal-panel` 工具面（dsh `@deepseek-ai/dsh-terminal-panel` 的只读工具半）：`user_terminal_list` / `user_terminal_read`，读取用户在侧栏控制的终端。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`terminal-panel-tool`（方法 0/1/2 = list 的 execute/render/presentCall；3/4/5 = read 的 execute/render/presentCall）。
- inject：`tools`, `terminals`, `session-persistence`。
- listen：无。

## 关键文件

- `src/domain.rs` — dsh 逐字描述/参数与输出 schema、`render_user_terminals`（`id · title · cwd · command running: yes|no|unknown`）、`render_user_screen`（`[lines: a-b of n]` + `[output truncated]` + `newest_bytes` UTF-8 尾界）、子代理拒绝文案。
- `src/plugin_shell.rs` — dylib 壳：配置 `read-user-terminals`（默认 true；false 时不注册两工具）与 `max-read-bytes`（默认 262144）；execute 经 `session-persistence#PERSISTED_LIST` 判子代理（origin=subagent → 逐字拒绝），经 `terminals` 浏览器带 `METHOD_LIST`（4002）/`METHOD_ACTIVITY`（4011）/`METHOD_SCREEN_READ`（4010）读取；`lines` 默认 500 且必须正整数；未知 id 报 `No user terminal has id <id>; call user_terminal_list for current ids.`。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 无自有持久状态；每次调用读 `terminals` 服务当前用户终端。`running`：`state != "running"` → `no`；运行中经 `METHOD_ACTIVITY`（`/proc` 前台 pgid 与 shell pgrp 比较）→ `busy`→`yes` / `idle`→`no` / 不可探测→`unknown`。

## 失败路径与不变量

- 无 initiating agent → `user terminal tools require an initiating agent`；子代理 → dsh 逐字文案。
- fr 偏差（记入 task_plan Phase 8→Phase 10）：dsh 的 Agent 终端进入侧栏、用户接管/交还（control=agent|user）与 terminal_* 工具改走侧栏后端的部分未实现（需统一 `TerminalRegistry` 与 `BrowserTerminals` 及 Web 侧栏）；fr 侧栏终端均为用户终端，故 list 返回全部侧栏终端。配置字段 `backend-type`/`cols`/`rows`/`preferred-shells`/`environment`/`startup-*`/`prompt-*`/`probe-interval-ms`/`idle-*`/`timeout-ms` 仅接受（schema 对齐）暂不生效。
- 不随 shipped bundle 挂载（dsh 仅在 experimental terminal bundle 挂载）；部署 patch 加 `- id: terminal-panel; name: fr-terminal-panel` 启用。

## 测试与合约

- `cargo test -p fr-terminal-panel`（8 项：描述/schema/渲染/配置/注册行/无 agent 拒绝）。
- 合约：`specs/generated/task-req-fr-tools-requirement.spec.md`（REQ-FR-TOOLS）与 dsh 0.4 对齐记录。
