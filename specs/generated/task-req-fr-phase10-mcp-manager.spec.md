spec: task
name: "Phase 10 切片 2b（mcpManager）：watch/restart/probe Remote 面、清理失败保留与设置页命名空间"
tags: [requirements, web, mcp, settings, phase10]
satisfies: [REQ-FR-MCP, REQ-FR-WEB]
---

## Intent

补齐 dsh 0.4.0-rc.1 `mcpManager` 的 Web 管理面：管理器保留清理失败记录（dsh `ManagedRecord.failure`）并阻止替换/probe；提供 `mcpManager/watch` 的完整列表快照/合并变更流与 `restart`/`probe` 的 Remote 转发；Web 客户端暴露 watch/restart/probe 并让设置页通过 `mcp-manager` 命名空间编辑 `servers`（Phase 10.4 起 `servers` 经 `settings/applied` 实时 reconcile，无需重启）。`mcp-manager/status` 在 dsh 0.4 `API_REMOTE_FORWARDED_EVENTS` 中不存在，故不加入浏览器转发白名单。

## Decisions

- `fr-mcp-manager` MUST：按 dsh 语义累计清理失败结果（首个 `cleanupError` 保留，任意未确认关闭使 `closeConfirmed=false`），把失败状态发布为 `{state:'failed', reason:'cleanup', result}`；失败记录存在时 `restart`/`probe`/`register` 以 `mcp-manager: cleanup for "<name>" is incomplete; restart the Host` 拒绝，直到进程重启。
- `fr-mcp-manager` MUST：已移除但清理失败的条目继续出现在 `list()` 中，`configured: false`，状态为 cleanup 失败；成功清理移除状态与失败记录；状态监听在连接退役/移除后不复活记录。
- `fr-mcp-manager` MUST：新增 `METHOD_WATCH_OPEN`/`METHOD_WATCH_POLL`（wire `service.mcp_manager` 选择子 9/10），open 返回完整 `McpManagedServerView[]` 帧与版本游标，poll 仅在版本变化时返回完整列表帧（合并未读变更），返回 `{frames, cursor, closed:false}`。
- `fr-web-api` MUST：inject `mcpManager` 并在 descriptor 表注册 `mcpManager/watch`（stream、全局、无参数）、`mcpManager/restart` 与 `mcpManager/probe`（unary、全局、`name` 必填）；`watch` 经 adapter-poll 流（`mcp-watch`）打开与轮询；`restart`/`probe` 转发服务并把服务错误解包为 `gateway/internal`。
- Web 客户端 MUST：`src/api/mcp.ts` 暴露 `watch`（mux 流 + 帧校验）、`restart`、`probe`，接入 `WebClient.mcpManager` 并在 `api/index.ts` 导出；设置页注册 `mcp-manager` 命名空间分区，表单把 object/array 字段渲染为 JSON textarea（`settingsJsonField`），保存仍走 `settings.mutate`（保存提示为中性「已保存」；`servers` 变更经 `settings/applied` 实时 reconcile）。
- 已知偏差（记录）：`mcp-manager/status` 不加入转发白名单（dsh 0.4 白名单无此事件，管理面读取 `watch`/`list`）；设置页编辑 `servers` 经 Phase 10.4 `settings/applied` 实时 reconcile（未变连接保留、清理失败保留并阻塞替换至 Host 重启，见 `task-req-fr-phase10-4-runtime-config.spec.md`）；未移植实验性 Connectors 自定义服务器页与 OAuth/账号面（account 排除）。

## Boundaries

### Allowed Changes
- crates/fr-wire/src/services/mcp.rs
- crates/fr-mcp-manager/**
- crates/fr-web-api/src/mcp_manager.rs
- crates/fr-web-api/src/mcp_manager/tests.rs
- crates/fr-web-api/src/lib.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/src/plugin_shell/streams.rs
- crates/fr-web-api/src/descriptors.rs
- crates/fr-web-api/src/aux_rpc.rs
- crates/fr/tests/web_components_phase10.rs
- crates/*/AGENTS.md
- web/src/api/mcp.ts
- web/src/api/connection.ts
- web/src/api/index.ts
- web/src/components/settings/form-model.ts
- web/src/components/settings/SchemaSection.tsx
- web/src/components/settings/fields.tsx
- web/src/components/settings/SettingsPage.tsx
- web/src/components/settings/SettingsRoot.tsx
- web/src/styles/settings.css
- web/tests/api/mcp.test.ts
- web/tests/components/settings.test.ts
- specs/generated/task-req-fr-phase10-mcp-manager.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 terminal-panel/SDK/ACP/CLI 等其他 2b/后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: 清理失败保留并阻止替换与 probe
  Test:
    Package: fr-mcp-manager
    Filter: cleanup_failures_are_retained_and_block_replacement
  假设 一个已禁用条目与一个已移除条目分别产生未确认关闭/清理错误
  当 读取 list/status 并对条目执行 restart/probe
  那么 失败结果合并保留首个错误且 closeConfirmed 保持 false；已移除条目 configured=false 继续列出；restart/probe 返回 cleanup incomplete；closeConfirmed=true 清理后记录移除

Scenario: watch 打开快照与游标轮询合并变更
  Test:
    Package: fr-mcp-manager
    Filter: watch_open_and_poll_coalesce_list_changes
  假设 管理器持有已禁用 servers 条目且版本初始为零
  当 watch-open、同游标轮询、状态改变后轮询并再次轮询
  那么 开帧携带完整列表与游标；无变化轮询返回空 frames；变化后返回单条完整列表帧并推进游标；缺少 cursor 拒绝

Scenario: mcpManager descriptors 覆盖 watch/restart/probe
  Test:
    Package: fr-web-api
    Filter: mcp_manager::tests::descriptors_cover_watch_restart_and_probe
  假设 读取 descriptors()
  当 查找 mcpManager/watch、restart、probe
  那么 watch 为 global stream 无参数，restart/probe 为 global unary 且 name 必填字符串

Scenario: restart/probe 转发、name 校验与服务错误解包
  Test:
    Package: fr-web-api
    Filter: mcp_manager::tests::restart_and_probe_forward_the_name_and_project_service_refusals
  假设 服务返回成功/主机 service_error 包装/body error，且请求缺少 name
  当 调用 mcpManager restart/probe 适配器
  那么 转发 `{name}` 并原样返回成功；缺 name 为 gateway/bad-request；服务拒绝映射为 gateway/internal 且保留内部消息

Scenario: watch-open 校验 frames 与 cursor
  Test:
    Package: fr-web-api
    Filter: mcp_manager::tests::watch_open_returns_frames_and_cursor_or_internal_failure
  假设 服务返回合法快照、非整数 cursor 或不可达
  当 打开 watch 流
  那么 合法回复透传 frames/cursor；畸形或不可达映射为 gateway/internal

Scenario: Web API 打开并轮询 mcp-watch 流
  Test:
    Package: fr-web-api
    Filter: mcp_manager::tests::web_api_opens_and_polls_the_mcp_manager_watch_stream
  假设 宿主 require 返回 watch 快照帧与游标
  当 派发 stream-open(mcpManager/watch) 与 stream-poll(mcp-watch)
  那么 打开返回 frames 与 adapter tail（streamId=mcp-watch）；轮询转发并返回 frames/cursor/closed=false

Scenario: Web 客户端与设置页挂接 mcpManager 面
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_mcp_manager_surface
  假设 读取 mcp.ts/connection.ts/SettingsPage/SettingsRoot/form-model/SchemaSection/fields/settings.css
  当 检查 watch/restart/probe 接线、mcp-manager 分区与 JSON textarea 字段
  那么 各接线存在且一致
