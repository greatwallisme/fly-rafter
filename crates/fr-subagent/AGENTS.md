# fr-subagent（crates/fr-subagent/）

subagent 插件：进程内 spawn/fork 子代理、continuation manager 与 0.4 模型可见工具适配器（`subagent`/`subagent_fork`/`send_message`/`interrupt_agent`/`list_agents`/`wait_agent`/`list_subagent_models`）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`subagents`。
- inject：`session-persistence`, `agent`, `working-directory`, `system-prompt`, `tools`, `session-projections`, `session-folds`, `llm`（observe 直接读 persistence 的分页面，不经 `session-query`，切断 tools-builtin → projections → subagent → tools-builtin 锁环）。四个投影 fold/view 端点注册到零出站激活 `fr-session-folds`（`src/projection_endpoint.rs` 保留纯实现；relay 不回调本有状态激活的锁；inject 声明保证该激活在场）。
- listen：`agent/status`, `agent/error`, `subagents/external-settled`, `tools/result`, `agent/pre-step`（归档祖先拒绝）, `workspace/session-activity`/`workspace/session-stop`（subagent family archive admission）。

## 关键文件

- `src/manager.rs` — 入口/公共 re-export：激活驻留、输入准入、冷恢复与结算投递；跨插件依赖集中为可测 trait。子模块：`manager/types.rs`（seam/配置/Provider/Delivery/请求与配额类型）、`manager/manager_impl.rs`（Manager 状态机、名字路径/capacity 与 catalog 缓存）、`manager/provider.rs`（外部 provider 运行/终态与激活回收）、`manager/start.rs`（start_local/start_external 的 admission、名字预留与回滚）、`manager/archive.rs`（archive activity/stop 与归档祖先 pre-step 判定；`workspace#archivedSessionIds`（METHOD_ARCHIVED_SESSION_IDS=21）经 `fr-workspace` 对 `subagents` 的 grant 懒读取，缺依赖/非激活时静默空集合）。
- `src/runtime.rs` — `subagents` 服务面（start/interrupt/send/join probe/两个 listing 面/`rootOf`；workflow 载体扩展：caller delivery、provider-exists、activation-result、activation-dispose，见 PRD 19.2 条 140）；`Manager::root_of` 解析活树根（resident 子代→激活根、delegated 无 owner→`UNAUTHORIZED`、根不活→no active runtime owner）；子代理 route 继承父 `modelSelection`（pending 优先否则 lastUsed）与 `maxTokens`。
- `src/tools.rs` — 工具定义/渲染/身份文本与 0.4 描述构造；`src/tool_texts_v4.rs` — dsh 0.4.0-rc.1 源码逐字文案（provider 措辞、运行期后缀、guidance 模板与身份文本）；`catalog_gen.rs` 为 0.4.0-rc.1 抽取面；`src/names.rs` — 名字路径 helper；`src/model_selection.rs` — 主子代理不同模型：Host 设置行（`subagent-model-selection-settings`，`enabled`/`allowed-models`/`default-model`）读取与校验、`requested_agent_options` 路由合并/授权、`require_initial_model`、`agent-options` 解析。`src/manager/selection.rs` — `select_model`/`record_selection`/`validate_model_selection`（`model/selection` durable 确认，`PERSISTENCE_UNCONFIRMED`）。
- `src/structured.rs` — 每子代理作用域的 structured-output 运行时（D1-B）。
- `src/descriptor.rs` / `src/projection.rs` — durable 子代理描述符与纯投影。
- `src/catalog.rs` — 父持有的 durable catalog（chunked list）：v3 行（`CATALOG_VERSION=3`）为每个子代带 `name`（`is_agent_name` 语法、同一创建者子代间唯一），v0/1/2 继续可读为无名子代；默认名 `agent-N` 由 Manager 的 `catalog_names` 登记表（已提交目录名 + 在飞预留）经 `reserve_child_name` 分配。
- `src/depth.rs` — 委托深度记账（持久 header 是单调下限）。
- `src/assistant_output.rs` — 子代理最终输出的规范选择。
- `src/schema.rs` — 强制 JSON Schema 子集（与 tools 同源语义）。
- `src/wire.rs` / `src/outbound.rs` / `export.rs` / `plugin_shell.rs` — wire 词汇、outbound seam、导出表与 dylib 壳；`plugin_shell/config.rs`（行配置解析）、`plugin_shell/tools_face.rs`（工具 execute/render 与 identity/section 上下文）。`wait_agent` 的阻塞等待由 `fr-tools-builtin` 的 `builtin-tools#931` 承载（其实例锁不在 inbox 唤醒路径上）；`plugin_shell/providers.rs`（fork point + 内置 provider）、`plugin_shell/events.rs`（结算/错误/结构化结果监听）、`plugin_shell/archive_events.rs`（archive waterfall/parallel 与 pre-step 入口）、`plugin_shell/config.rs`（行配置 + mount 检查）；原内联测试移至 `plugin_shell/{tests,view_tests}.rs`。

## 数据流与状态机

- 父调用 `subagent`/`subagent_fork` → manager 创建子会话（fork 复制精确前缀）→ 子 loop 运行 → 结算监听器（`agent/status` 翻转 + `agent/error` 边界）投递结果。
- 结算文本：最后一个非空 assistant message 优先；否则流式累计文本；再否则无。`subagent-settled` 来源始终记录捕获的 `stopReason`（dsh `2026-10-27-subagent-settlement-attribution`）。`delivery:"caller"` 的 workflow 子代理结算时不给父会话发 `subagent-settled` 通知/返回指引，结果单元格保留到 dispose。
- 冷恢复：从 descriptor 重建子代理身份与组合字段；深度取持久 header 的下限。

## 失败路径与不变量

- 激活原子：任何注册拒绝即整个激活 fail-closed，禁止半接线 subagent owner。
- 深度必须单调不减；恢复不得降低深度。
- catalog 的 chunked list 是复制边界：不得整表复制。
- 工具描述与 schema 逐字对齐 dsh 0.4；工具名不得漂移。首工具名（`subagent`）与深度上下文名取自激活行 `tool-name`（缺席即 `subagent`），存活子代理上限取自 `max-active-subagents`（缺席即 8）；`interrupt`（默认 true）、`model-discovery`（默认 false）、`model-selection`、`agent-options`、`agent-preset`/`allowed-agent-presets` 取自激活行配置；Host 设置行在 web/tui/sdk bundle（`enabled: false, allowed-models: []` 默认关）。
- 子 realm 隔离：spawn 子会话由 agent 服务创建；本 crate 的 grant 覆盖 tools/system-prompt/session-projections（skills 授权在 fr-agent-loop）。

## 测试与合约

- `cargo test -p fr-subagent`（manager_tests 26 个测试，覆盖 21 个契约场景）。
- e2e：`cargo test -p fr --test acp_delegate`（ACP 委托）/ 子 realm 隔离链。
- 主合约：`task-req-fr-subagent-requirement.spec.md`（REQ-FR-SUBAGENT）。

- `src/manager` 的 `send_message_with_delivery(..., Delivery::{Steer,Queue})` 与 `runtime::METHOD_SEND` 可选 `delivery: "steer"|"followUp"` 承载 TUI 子代理 steer/follow-up 发送；默认 steer 保持既有调用语义；向父投递 follow-up 走 `agent_followup`，失败信息保留 seam detail 并继续以 `PARENT_UNAVAILABLE` 上报。

- `Manager::descendants_progressing`（`METHOD_WAIT_FOR_CHILDREN` 探针）按 dsh `waitForTreeWork` 口径：非根普通成员返回 false；树内 resident 未 settled 的本地/外部激活（运行中、等待结算、失败待结算、外部未终态）与根的在途结算投递返回 true；已 settled 的 caller-delivery resident 若状态读为 idle/不可读不算工作。ACP/SDK wait 循环据此避免在失败/清理结算前提前返回。
