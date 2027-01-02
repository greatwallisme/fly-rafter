# fr-wire（crates/fr-wire/）

跨插件 wire 形状库：服务面常量、事件词汇、标识与跨边界 DTO；纯 serde，无状态、无指针。

## 形态与契约

- 形态：纯 rlib 支撑件（非插件）；每个插件工件链接自己的一份副本。
- 边界：dylib 动态通道只传 JSON 字节；跨边界的只有值，不携带指针或运行时状态。`fr-wire` 只承载形状/常量/纯编解码 helper，不得引入领域 crate 或业务逻辑；`scripts/checks/check-deps.py` 强制其依赖表白名单仅为 `dougong-abi`/`serde`/`serde_json`。
- 服务面真源：`src/services.rs` 声明插件间服务名与方法选择子；宿主→入口 startup 服务与 `session-projection-cache` 选择子由各自 crate 持有。`tools` 监听注册 DTO（`WireStage`/`WireEndpoint`/`RegisterListenerRequest` 等）在 fr-wire 的 `tools` 模块中；owner 侧本地选择子必须以等值钉测绑定 fr-wire 表。
- 运行时契约边界：跨 cdylib 的 service/method 选择子与 JSON payload 在编译期无法校验双方；由本表常量 + 各 owner 等值钉测 + 调用方类型化 DTO 共同收口，新增跨插件方法必须同时更新契约表与钉测。

## 关键文件

- `src/services.rs` — 跨插件服务契约入口（跨领域常量、`McpRouteKind` 与按服务族 `pub use`）；服务族实现在 `src/services/{agent,session,mcp,web,misc}.rs`，测试在 `src/services/tests.rs`；`builtin::METHOD_REGISTER_ENV_CONTRIBUTOR=206` 为固定值 shell-env contributor 注册面；`tools` 模块承载监听注册 DTO。
- `src/session_search.rs` — `session-search` wire 形状（6 语义字段、查询/过滤、流式帧、能力、封闭 `SESSION_SEARCH_*` 错误码与 `parse_wire_error`）；服务面常量在 `services::session_search`（2100+ band）。
- `src/event.rs` — 会话事件 envelope 与数据变体（手写序列化保证 type/data 同源）。已知事件的 12 个 `*Data` 各带 `#[serde(flatten)] extra: RawObject`，未知写入者字段在解码/再编码往返中原样保留（`user/message` 的 data 即消息本体，`:extra` 在 `Message` 上）。核心类型化事件含 `environment/change`（`EnvironmentChangeData {id}`，dsh 0.4）。
- `src/header.rs` — 规范会话头 `SessionHeader` 与 `Origin`（`subagent`/`side`/`rewind`，`as_str`/`from_wire`/`is_subagent`）；`event.rs` 再导出两者以保持既有路径（Phase 4 自 event.rs 拆出以满足尺寸阈值）。
- `src/message.rs` / `src/content.rs` — 消息、内容块与附件引用。
- `src/stream.rs` / `src/call_config.rs` — 模型流 chunk 与调用配置/工具 schema。`finish` chunk 携带可选 `requestId`/`traceId`；`Failure`（dsh `LlmFailure`）携带可选 `traceId`；`FinishReasonKind::MaxTokens { maxTokens }` 仅在 `LlmRuntime` 降低输出上限时带值（结构体变体需逐变体 `rename_all`，枚举级 `rename_all` 不作用于变体字段）。
- `src/message.rs` — `system-prompt` 来源的类型化 section admissions（`complete`/`reset` 只能为 `true`、`sections: SystemPromptSectionState[]`），流式解码器对畸形值回落 `Other`。
- `src/acp.rs` — ACP v1 JSON-RPC 帧形状；`src/ids.rs` — 透明字符串新类型。
- `src/outbound.rs` — 动态通道可增长 out buffer 的常量。
- `src/vtable.rs` — 测试用 `HostExports` 手工装配脚手架：`inert_host_exports()`（全部 `STATUS_FAILED`）与 `realm_stubs`（五个 realm 入口接受成功：`spawn`/`retire`/`require` 三个 D33 静默臂 + 两个投射/委托臂 `audit`(v9) / `delegate`(v10)，供不驱动 realm 的测试共享，替代各 crate 的 `#[cfg(test)]` 副本）。

## 数据流与状态机

- 消费方 encode JSON 字节 → `require` 动态通道 → 提供方 decode → 领域处理 → 回包字节。
- 事件面：插件 descriptor 的 listen 表只登记事件名与本地 id；事件名在 `services::events`，载荷形状由生产方 crate 定义，消费方以镜像结构与测试钉住。`services::settings::EVENT_APPLIED`（`settings/applied`，`{ns,name,value}`）为 fr 内部运行期配置事件（不转发 Web）；`services::ASSEMBLY_RECONCILE_EVENT`（`fr/assembly/reconcile`，waterfall）为插件请求宿主重编译 reconcile 的控制事件。

## 失败路径与不变量

- `ContentBlock`/`Message`/`TurnEndReason` 的已知/未知合并用手写 `Deserialize`，不用 `#[serde(untagged)]`：untagged 会让「已知 tag + 畸形载荷」落进 `Other`，与「未知 tag」不可区分并掩盖真实缺陷（Phase 16 据此逮出 plan-mode 注入消息缺 `id`）。判据是先看 `type`/`role`/`kind` 标签，已知标签必严格解码，仅未知标签走 `Other` 原样保留。


- wire 字段名与取值以 dsh/ACP 逐字为准（联合 tag 含 kebab-case 与 snake_case），是命名规则的豁免面；内部 DTO 仍 snake_case。
- 可合并的 dsh 联合类型必须带 `Other` 兜底，未知变体原样回传，保证新写入者的日志可回放。
- 消费方不得手写服务名/方法号；owner 侧本地选择子必须以等值钉测绑定 fr-wire 表。跨 crate 链接两个插件 rlib 会撞 `DOUGONG_PLUGIN_EXPORTS`，共享面只能经 fr-wire 承载。
- 未知必需事件在读取路径必须拒绝（由 fr-session 的 vocabulary 执法）。

## 测试与合约

- `cargo test -p fr-wire`（stream/event/message 等模块单测；`services`/`vtable` 无 crate 内测试）。
- 主约束：PRD 4.4/4.5；被 acp / agent-loop / commands / credentials / llm / lsp / mcp / session / subagent / tools / tui 等合约共同引用。

## 事件（Phase 10 auxiliary）

- forwarded_events 白名单对齐 dsh 0.4 `API_REMOTE_FORWARDED_EVENTS` 32 行（2 waterfall + 30 emit）：`llm/models-updated`（Live，fr-llm-deepseek listing change）、`web/providers-changed`（Live，fr-tools-builtin 激活期）、`plugin-manager/update-state`（Dead，无 fr 生产者）；`mcp-manager/status` 不在白名单。

## 服务面（Phase 10.8）

- `system_prompt` 新增 `METHOD_GET_SECTION_ORDER = 11`（`{name}` → `{order}`）：dsh `getSectionOrder` 的服务缝，供 `fr-terminal-panel` 读取生成表中的 `TOOL_PTY_PANEL`。

## 服务面（Phase 10.5）

- `subprocess`/`subprocess-ssh` 新增 `METHOD_READ_STREAM = 11`（raw pipe 有界读取，`{handle, stream, timeout_ms}` → `{data: base64, eof}`）。
- `web_server` 新增 `METHOD_CALL_CANCELLED = 24`（`{rpcId}` → `{cancelled}`）与 `RPC_CANCEL_PATH = "/api/rpc-cancel"`；`web_rpc` 新增 `CODE_CANCELLED = "gateway/cancelled"`。

## 服务面（Phase 10.6）

- `terminals_browser` 新增 `METHOD_WATCH_OPEN = 4013`（`{sessionId}` → `{stream:{streamId, open: WebTerminalInfo[]}}`）与 `METHOD_WATCH_POLL = 4014`（`{streamId, cursor}` → `{frames, cursor, closed}`）：整名单 list 活体流（dsh `TerminalController.watch`）。
- `storage_domain` 新增 `METHOD_DELETE_RECORDS = 12`（`{domain, table, keys}` → `{deleted}`）：单 domain 写的批删（dsh `KvTable.deleteMany`）。
- `workspace` 新增 `METHOD_ARCHIVED_SESSION_IDS = 21`（`{}` → `{archivedSessionIds}`）：subagent 归档祖先门专用读。

## 服务面与事件（Phase 10.7）

- `agent` 新增 `METHOD_INBOX_PREPEND = 28`（`{sessionId, message, wakeup?}` → `{queued:true}`）：dsh `agent.inbox.prepend('next-step', …)` 入队面，默认不唤醒；`wakeup:true` 在空闲时启动 turn（fr 异步恢复扩展），重复 pending id 跳过。
- `events` 新增 `EVENT_SESSION_AUTO_RESUME = "session/event-auto-resume"`（`turn/start`/`turn/end`/`session/title` 的完整事件行定向面）；`EVENT_SESSION_PROJECTION` 的 `turn/end` data 保留 `reason`。
- `outbound::coded_error_detail(detail, code)`：从一层或多层 `{"error":"…"}` 信封提取 `"<code>: <detail>"` 的 detail；code 必须位于解包后消息头（内嵌 token 不匹配），缺失返回 `None`（`session/writer-held` 等稳定码的消费侧统一解析）。
