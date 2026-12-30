# fr-exec-host-policy（crates/fr-exec-host-policy/）

执行主机策略插件（dsh `@deepseek-ai/dsh-exec-host-policy` switch 风格）：每 Session 允许主机记录、主机选择、`working-directory/access` 校验、选中主机上下文，以及 `list_host`/`change_host` 条件工具。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`execHostPolicy`。
- inject：`agent`、`execHosts`、`fs`、`tools`、`working-directory`、`session-persistence`、`system-prompt`。
- listen：`agent/created`、`session/event`、`session/disposed`、`working-directory/access`。
- opt-in：不随 shipped bundle 挂载（对齐 dsh experimental execution-host bundle）；经部署 patch 加入。
- 仅实现 `switch` 风格；`parameter`/`prefix` 风格在 setup 拒绝（偏差记录）。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor、setup（grant system-prompt/tools、上下文注册 order 101、条件工具注册、live agent 同步）、服务方法（allowed-hosts/current-host/set-current-host/can-switch/local-alias/context-text、工具执行/渲染/presentCall）、事件监听（agent 创建、插件记录变化、会话释放）。
- `src/export.rs` — 导出表隔离。

## 数据流与状态机

- 允许主机来自会话日志最后一条 `plugin:exec-host-policy/allowed-hosts` 记录，默认仅本地；`change_host` 解析别名（本地别名 + 已注册且允许的 exec host），本地调用 `working-directory#setHost(null)`，远程调用 `setHost({id,cwd})`；`list_host` 列出可见别名。
- 工具以 `conditional` 方式注册，按 Agent 通过 `tools#set-agent-tools`（source `exec-host-policy`）在允许主机数 >1 时可见；`agent/created`、插件记录 `session/event`、`session/disposed` 同步可见性。
- 上下文仅在允许主机数 >1 时陈述当前选择。

## 失败路径与不变量

- 未知别名/空允许列表/重复机器/本地主机传 cwd 返回 `ToolArgsError`/`INVALID_ARGS`；无 agent 的 change_host 返回 `ToolContextUnavailableError`。
- 本地别名与注册 exec host handle 冲突时拒绝；工具注册失败回滚已注册项；teardown 注销工具。

## 测试与合约

- `cargo test -p fr-exec-host-policy`。
