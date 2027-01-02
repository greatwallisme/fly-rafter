# fr-agent-preset（crates/fr-agent-preset/）

agent preset 注册表（附录 v3 §8.4/§9.1；条目归属 PRD 19.2 条 52）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：agentPresets。
- inject：`session-persistence`, `session-projections`, `tools`, `builtin-tools`, `plan-mode`（选择写链两个静态边 + preset 工具面写入 + pre-step 的 plan-mode 边界桥）。
- listen：`session/disposed`（清除会话 scoped persistent-shell 注册）、`agent/pre-step`（deferred waterfall 桥接 `plan-mode#METHOD_PRE_STEP_BOUNDARY` 追加 narration，并调用 `builtin-tools#METHOD_TODO_REMINDER_PRE_STEP` 追加 todo advisory reminder；接受 waterfall 的裸载荷 identity continuation）、`agent/status`（dsh `unrecorded-session-preset`：组合了 preset 的 Agent 进入 `running` 时，为无记录 preset 的会话在首个 turn 前追加一条 `agent-preset/selected`；`mount` 记录每会话的组合 preset，`record_composition` 以 `agentPreset` 投影判定已记录）。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor、七个方法号（`describe`/`roster`/`read-document`/`select`/`mount`/`compositions`/`resolve`）、选择写链的 seam（投影读 + 事件追加 + bus emit）与 `agent/pre-step` deferred 桥（plan-mode 边界冲刷 + todo reminder 追加，reject 原样透传，无附加时原样回传 chain bytes）；`mount` 支持可选 `agentPreset` 显式 id（dsh `presets.mount(agentCtx, id)`，未知/损坏按 `agent-preset/not-found`/`invalid` 拒绝）。
- `src/registry.rs` — 注册表本体：从装配文档枚举 preset 声明行 + `config.default` 解析默认 id + `plugins` 子清单结构审计（`entryListProblem` 对位，失败行以 `broken` 如实上报）。
- `src/executor.rs` + `src/executor/tests.rs` — preset 行到工具面的投影（含 `tool-registry-native.config.allow` 交集过滤）与一致性钉测。

## 数据流与状态机

- 激活期读装配文档：`FR_HOME` 存在则经 `fr-config` 的 boot-same-source 求值装载 preset 行（web 五个 dsh preset（standard/chat/ptc/minimal/cordis）+ TUI `tui-presets` 层的 `full`，PRD 19.2 条 146）；缺席时为 `Registry::empty()`（roster 为空、无默认 id）。
- `select` 守卫序与 dsh 逐字：串行 / 空会话判据（`turnBoundary` 的 `openTurnStartSeq` 或 `lastTurn > 0` → `agent-preset/locked`）/ 幂等（同值重选不重写）/ durable `agent-preset/selected` 追加 → bus emit。错误词表 `agent-preset/not-found` / `invalid` / `locked` / `conflict`。
- `read-document` 把 `plugins` 子清单按 Loader 方言渲染为 YAML 返回，**只读**：该子清单不在运行期挂载（PRD 19.2 条 52(e)，复核结论见 `src/registry.rs` 模块文档）。
- 工具可见面：`apply_plan` 发送 `restrict {allow:<preset 行映射>, managed:<PRESET_MANAGED_TOOLS 48 个 fr 全局工具名（含 workflow 与 create_worktree）>}`；`managed` 限定 allow 轴只作用于 fr 内置全局项，`mcp__*`、MCP 资源三工具及用户插入插件工具等外部/动态全局项自动放行，保持 dsh 根全局继承语义（含后续 MCP 重连/`tools/list_changed` 新增工具）。
- `resolve`（`METHOD_RESOLVE`=6，dsh `resolve(id?)`）：空/缺省载荷解析默认 id（`selected-default ?? default`），具名 id 解析或逐字 `agent-preset/not-found` 拒绝；回 `{agentPreset, broken?}`。各入口建会话用它取默认 identity（TUI 写 `meta.agentPreset`），与 web `create` 读 roster 的默认逐一致，不会两条臂解析出不同 id。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 装配文档解析失败使激活拒绝（`ShellState::new` 返回 `Err`）：注册表是比 settings 更小的面，坏文档必须让操作者看见，不降级。
- 无 host vtable 的测试臂可读 roster/文档，但写链（追加/emit）不可达。
- 服务名常量 owner 侧以测试钉住（值即附录 v3 §9.1 行表）；descriptor 静态 inject 与服务表逐字一致，装配探点钉无环。

## 测试与合约

- `cargo test -p fr-agent-preset`（registry/executor/壳单测；`full_mode_rows_cover_every_managed_tool` 与 `built_in_tui_full_preset_covers_every_managed_tool` 钉住全功能行映射；`the_tui_profile_roster_carries_the_built_in_full_preset` 与 `the_web_roster_orders_the_five_shipped_presets` 钉住 TUI/web 名册差异；`chat_allow_is_web_tools_only` 钉住 chat 只暴露 web 工具）。
- 合约：REQ-FR-WEB-AGENT-PRESETS（`specs/generated/task-req-fr-web-w3b-config-batch.spec.md`；装配常量见 `task-req-fr-web-w0-assembly.spec.md`）。
- 落地面：`select` 写链、`resolve` 默认 identity、`agent/pre-step` plan-mode 边界桥与 scoped persistent-shell 挂载（PRD 19.2 条 52/86）；无注册表时该 namespace 为死源、不进 M5 验收。
