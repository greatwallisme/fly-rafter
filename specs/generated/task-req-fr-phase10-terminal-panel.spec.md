spec: task
name: "Phase 10 切片 2b（terminal-panel）：侧栏 Agent 终端、接管/交还与后端配置字段"
tags: [requirements, web, terminal, phase10]
satisfies: [REQ-FR-WEB, REQ-FR-TOOLS]
---

## Intent

补齐 dsh 0.4.0-rc.1 `terminal-panel` 的侧栏 Agent 终端行为：`terminal_*` 工具经 `terminal-panel` 注册的 `terminals` 后端打开 Web 侧栏终端；用户首次键盘输入将 `control` 从 `agent` 切为 `user`，Agent 发送被逐字拒绝；侧栏可把终端交还 Agent（前台非 shell 时需确认）；子代理被拒绝；`terminal_close` 对用户控制的终端只释放（不杀进程），对 Agent 控制的终端杀进程并移除侧栏；`fr-terminal-panel` 的全部后端配置字段生效；`user_terminal_*` 只列出用户控制的终端并使用真实 `inspectActivity` 与 `max-read-bytes`。

## Decisions

- `fr-shell` MUST：`BrowserTerminals` 直接持有 `LocalPtySession`，`WebTerminalInfo` 携带 `origin`/`control`/`agentReleased`/`sandboxMode`；`attach` 输入命令支持 `typed`，用户首键把 Agent 终端的 `control` 切为 `user` 并广播 `state` 帧。
- `fr-shell` MUST：新增 `terminal-panel` 后端（`PanelTerminalBackend`）及配置解析/校验（`backend-type`/`cols`/`rows`/`preferred-shells`/`environment`/`startup-*`/`prompt-*`/`probe-interval-ms`/`idle-*`/`timeout-ms`/`max-read-bytes`），子代理以 dsh 逐字文案拒绝；启动等待使用 silence/timeout/probe 阈值；发送使用 prompt/idle/timeout/probe 阈值并在策略变化时以 `POLICY_CHANGED` 拒绝；`control=user` 时以 `TAKEN_OVER` 拒绝；启动失败按 closeOrRelease 清理。
- `fr-shell` MUST：`terminals` 服务新增 `METHOD_REGISTER_PANEL_BACKEND`/`METHOD_UNREGISTER_PANEL_BACKEND`（3011/3012），`terminals` 浏览器带新增 `METHOD_HAND_BACK`（4012）与整名单 watch（`METHOD_WATCH_OPEN`/`METHOD_WATCH_POLL` = 4013/4014，Phase 10.6 补齐）；`terminal` 快照（3000 带）携带 `control`。
- `fr-terminal-panel` MUST：注入 `system-prompt`，注册 `tool:pty-panel` 段（order 1710，dsh GUIDANCE 逐字）；激活时用解析后的配置注册侧栏后端，teardown 释放后端/段/工具；`user_terminal_list` 只保留 `control=user` 的终端；`user_terminal_read` 传 `maxBytes`。
- Web MUST：`terminal/handBack` 描述符与适配器转发；客户端 `terminalHandBack`、`WebTerminalInfo` 扩展字段、`typed` 输入标记、TerminalPage 手势窗口与 Agent/沙箱徽标、`TerminalHandBack` 浮层与确认 Modal。
- 已知偏差（记录）：`terminal/watch` 活体名单流与 Agent 终端自动打开新标签页已由 Phase 10.6 补齐（`task-req-fr-phase10-6-terminal-worktree-archive.spec.md`）；`fr-terminal-panel` 保持 opt-in（dsh 仅 experimental terminal bundle 挂载），部署 patch 需同时关闭 `fr-shell` 的 `terminal-backend` 内置 `shell` 后端再挂 `fr-terminal-panel`，重复注册拒绝会附带该提示且 `doc/web-serving-runbook.md` 给出 patch 示例。

## Boundaries

### Allowed Changes
- crates/fr-shell/**
- crates/fr-terminal-panel/**
- crates/fr-tools-builtin/**
- crates/fr-web-api/**
- crates/fr-schema/**
- crates/fr-wire/src/services/session.rs
- crates/fr/tests/web_components_phase10.rs
- crates/*/AGENTS.md
- web/src/api/terminal.ts
- web/src/components/TerminalPage.tsx
- web/src/components/TerminalHandBack.tsx
- web/src/styles/terminal-jobs.css
- web/tests/api/terminal.test.ts
- doc/catalog/tool-catalog.md
- doc/size-baseline.json
- doc/unwrap-baseline.json
- specs/generated/task-req-fr-phase10-terminal-panel.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 SDK/ACP/CLI 或其他后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`

## Completion Criteria

Scenario: 后端配置默认值与交叉字段校验
  Test:
    Package: fr-shell
    Filter: terminal_panel::tests::config_defaults_match_dsh_and_validate_cross_field_bounds
  假设 空配置与非法字段（维度、字节界、时间关系）
  当 解析 PanelConfig
  那么 默认值与 dsh 一致且非法字段逐项拒绝

Scenario: 子代理与非法标题在生成进程前拒绝
  Test:
    Package: fr-shell
    Filter: terminal_panel::tests::backend_refuses_subagents_and_invalid_titles_before_spawning
  假设 subagent 检查为真或标题超过 120 字符
  当 调用侧栏后端 spawn
  那么 返回 dsh 逐字子代理拒绝或标题拒绝且不创建终端

Scenario: 环境、受限历史文件与发送阈值生效
  Test:
    Package: fr-shell
    Filter: terminal_panel::tests::backend_honors_environment_workspace_history_and_send_thresholds
  假设 workspace-write 策略、配置 environment 与 preferred-shells
  当 spawn 后发送读取环境变量的命令
  那么 输出包含配置值与 /tmp/fr-agent-history- 前缀，发送在阈值内 settled 且可关闭

Scenario: 侧栏 Agent 终端经 wire 完整流转
  Test:
    Package: fr-shell
    Filter: service::tests::panel_backend_serves_agent_sidebar_terminals_through_wire
  假设 注册 terminal-panel 后端并发起 terminal_open
  当 typed 侧栏输入、handBack、Agent send、用户控制下 terminal_close、Agent 控制下 terminal_close
  那么 首键切换 control=user 且 Agent 发送被 TAKEN_OVER 拒绝；handBack 返回 returned；用户控制下关闭释放并保留 control=user/agentReleased=true；Agent 控制下关闭移除侧栏终端；注销返回 removed=true

Scenario: 策略变化拒绝与前台程序交还确认
  Test:
    Package: fr-shell
    Filter: service::tests::panel_policy_change_refuses_and_hand_back_confirms_foreground_program
  假设 沙箱模式切换后发送，并且前台由 sleep 占用后用户接管
  当 调用 send 与未确认/已确认 handBack
  那么 发送报 POLICY_CHANGED 文案；未确认返回 needs-confirmation；已确认返回 returned

Scenario: 用户终端工具过滤与字节界透传
  Test:
    Package: fr-terminal-panel
    Filter: user_terminal_tools_list_only_user_controlled_terminals_and_pass_max_bytes
  假设 侧栏同时有用户控制与 Agent 控制终端
  当 user_terminal_list 与 user_terminal_read 执行
  那么 列表只含 control=user 终端且仅对其探测 activity；读屏携带 maxBytes 且 Agent 控制 id 被拒绝

Scenario: terminal-panel 插件配置解析
  Test:
    Package: fr-terminal-panel
    Filter: the_config_defaults_and_refuses_invalid_values
  假设 默认/完整配置与越界配置
  当 resolve_config 解析
  那么 字段落位且交叉约束逐项拒绝

Scenario: terminal_list 渲染 control
  Test:
    Package: fr-tools-builtin
    Filter: render_read_and_list_match_the_templates
  假设 带 control=agent/user 的终端快照
  当 render_list 渲染
  那么 行尾追加 control=agent|user

Scenario: plain 投影在滚动缓冲轮转后重新同步
  Test:
    Package: fr-shell
    Filter: plain_attach_resynchronizes_after_scrollback_rotation
  假设 一个 plain attach 流先看到超过滚动缓冲行数的输出，随后又有新输出
  当 轮询 attach 流
  那么 轮转后的新输出 ROTATE_MARK 仍到达流（以最后已交付屏幕文本做 diff 并在非前缀时重发整屏）

Scenario: Web API handBack 适配器转发与拒绝映射
  Test:
    Package: fr-web-api
    Filter: terminal_hand_back_forwards_the_outcome_and_projects_refusals
  假设 terminals 服务回答 handBack outcome 或 value 形 unavailable 拒绝
  当 terminal_dispatch 处理 handBack
  那么 成功 outcome 原样透传且方法被调用一次；拒绝映射为 terminal/unavailable RPC 错误

Scenario: Web 终端交还与 typed 输入面
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_terminal_hand_back_face
  假设 读取 terminal.ts/TerminalPage/TerminalHandBack/stylesheet
  当 检查 handBack API、typed 手势窗口、徽标与交还确认
  那么 各锚点与接线存在
