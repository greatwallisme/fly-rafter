# fr-terminal-panel（crates/fr-terminal-panel/）

`terminal-panel` 插件面（dsh `@deepseek-ai/dsh-terminal-panel`）：把 `terminal_*` 的侧栏 Agent 终端后端注册进 `terminals`、注册 `tool:pty-panel` 提示段，并提供只读用户终端工具 `user_terminal_list` / `user_terminal_read`（仅列 `control=user` 的终端）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`terminal-panel-tool`（方法 0/1/2 = list 的 execute/render/presentCall；3/4/5 = read 的 execute/render/presentCall）。
- inject：`tools`, `terminals`, `session-persistence`, `system-prompt`。
- listen：无。

## 关键文件

- `src/domain.rs` — dsh 逐字描述/参数与输出 schema、`render_user_terminals`（`id · title · cwd · command running: yes|no|unknown`）、`render_user_screen`（`[lines: a-b of n]` + `[output truncated]` + `newest_bytes` UTF-8 尾界）、子代理拒绝文案。
- `src/plugin_shell.rs` — dylib 壳：解析并校验全部 dsh 配置字段（`backend-type`/`cols`/`rows`/`preferred-shells`/`environment`/`startup-*`/`prompt-*`/`probe-interval-ms`/`idle-*`/`timeout-ms`/`max-read-bytes`/`read-user-terminals`，交叉约束逐字）；setup 注册工具（`read-user-terminals` 为真时）、经 `system-prompt#METHOD_GET_SECTION_ORDER`（11）解析 `TOOL_PTY_PANEL` 并注册 `tool:pty-panel` 段（dsh `GUIDANCE`），并经 `terminals#METHOD_REGISTER_PANEL_BACKEND`（3011）注册侧栏后端，teardown 注销后端/段/工具。execute 经 `session-persistence#PERSISTED_LIST` 判子代理（origin=subagent → 逐字拒绝），经 `terminals` 浏览器带 `METHOD_LIST`（4002）/`METHOD_ACTIVITY`（4011）/`METHOD_SCREEN_READ`（4010，带 `maxBytes`）读取；列表过滤 `control=user`；`lines` 默认 500 且必须正整数；未知 id 报 `No user terminal has id <id>; call user_terminal_list for current ids.`。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 无自有持久状态；每次调用读 `terminals` 服务当前用户终端（`control=user`）。`running`：`state != "running"` → `no`；运行中经 `METHOD_ACTIVITY`（真实 `inspectActivity`：`/proc` 前台 pgid 与 shell pgrp 比较）→ `busy`→`yes` / `idle`→`no` / 不可探测→`unknown`。后端注册后 `terminal_*` 经 `terminal-panel` 打开 Web 侧栏 Agent 终端（首键接管 `control=user`、handBack、关闭语义、子代理拒绝、策略变化拒绝）。

## 失败路径与不变量

- 无 initiating agent → `user terminal tools require an initiating agent`；子代理 → dsh 逐字文案。
- `tool:pty-panel` 段顺序经 `system-prompt#METHOD_GET_SECTION_ORDER` 读取生成表 `TOOL_PTY_PANEL`（不写字面量）；侧栏后端注册后由 `fr-shell` 持有执行体（配置与激活时机仍由本插件拥有）。`terminal/watch` 与自动开页已由 Phase 10.6 在 fr-shell/fr-web-api/Web 客户端补齐。
- 不随 shipped bundle 挂载（dsh 仅在 experimental terminal bundle 挂载）；部署 patch 加 `- id: terminal-panel; name: fr-terminal-panel` 并把 `fr-shell` 行 `terminal-backend: false`（避免内置 `shell` 后端与 terminal-panel 的 `backend-type` 重复）后启用；重复注册拒绝附带该 opt-in 提示，`doc/web-serving-runbook.md` 给出 patch 示例。

## 测试与合约

- `cargo test -p fr-terminal-panel`（11 项：描述/schema/渲染/配置/注册行/无 agent 拒绝/用户控制过滤与 maxBytes 透传/section-order 回复解析）。
- 合约：`specs/generated/task-req-fr-phase10-terminal-panel.spec.md` 与 `specs/generated/task-req-fr-tools-requirement.spec.md`。
