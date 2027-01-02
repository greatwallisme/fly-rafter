# fr-commands（crates/fr-commands/）

斜杠命令框架与内置命令：解析、注册、执行、`commands` 服务面（dsh commands 家族 1:1）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`commands`。
- inject：`agent`, `session-persistence`, `attachments`, `compaction`, `plan-mode`, `goals`（无 workflow 依赖）。
- optional（ABI v11 D38）：`permission-presets`（仅 `/permission` 命令使用；缺席时命令执行返回服务拒绝，插件仍激活）。
- listen：无。
- 命令永不进入模型；生命周期只落 `command/run` / `command/done` 日志对。

## 关键文件

- `src/parse.rs` — 解析：斜杠必须在 byte 0；名字 `[a-z][a-z0-9_-]*`；后接 EOI 或 tab/newline/CR/space（lookahead 不消费）。
- `src/registry.rs` — 全局层 + 每 agent 作用域层；同作用域遮蔽同名全局命令。
- `src/execute.rs` — 执行生命周期：parse → resolve → append `command/run` → 附件准入（encoded image 块经 `attachments#save-images` 持久化为 `{type:'image', attachment}` 块；声明/store 缺失先 settle 错误结果，`AttachmentError` settle 错误结果，其他失败 settleThrown 并传播）→ handler → append `command/done` → 确认提交者。
- `src/service.rs` — `commands` 服务面：describe/list/execute + 通用 endpoint-backed 动态命令 REGISTER/UNREGISTER（`RegisterRequest` 载荷 `{name, description, hint?, agent?, endpoint:{service,method}, recordInput?, attachments?}`；返回 `{token}`，成功/移除发 `commands/change`）；LIST 合并静态与动态 descriptor；EXECUTE 未命中静态定义时查找动态 endpoint（先 scoped 后 global），以 `{agent, name, rawInput}` 同步 require 端点，以 `CommandResult` JSON 结算并落 `command/run`/`command/done` + `command/executed`；调用方 activation 经 `caller_activation` 记录，list/execute 时经 `activation_alive` 惰性剪除死 owner。
- `src/types.rs` — 命令词汇与 handler 调用服务的 host seam；`Descriptor` 携带可选 `definitionId`（dsh `CommandDescriptor.definitionId`，动态命令缺省不输出），供 SDK `session/query` 识别内置能力。
- `src/builtins/` — 五个内置命令（`/goal`, `/compact`, `/feedback`, `/permission`, `/plan`）。
- `src/plugin_shell.rs` — dylib 壳：服务面、激活期事件声明、注册变更通知。

## 数据流与状态机

- 输入文本 → parse → registry 静态解析（scoped 静态优先于 global 静态）→ 动态 scoped → 动态 global；静态定义优先级高于同名动态命令（scoped 动态不得遮蔽静态 global）→ 静态 handler 或动态 endpoint `require({agent,name,rawInput})` → 服务调用产生领域效果 → 落 `command/done` → 回执；LIST 与 EXECUTE 共用同一优先级（静态描述符覆盖动态描述符）。
- 注册变更：registry 更新 → 通知 `commands/change`，TUI 据此刷新补全与菜单。

## 失败路径与不变量

- 解析失败 = 本地回执，不落 `command/run`；执行失败先落 `command/done(error)`，该结算 append 失败被包含（handler 错误优先）。
- 作用域命令不得泄漏到其它 agent；名称/描述/帮助非空校验在注册期完成。
- 处理器只经服务面改领域状态；`/feedback` 例外：直接 append log-only `feedback/record`。
- 动态命令不携带 workflow 领域逻辑；endpoint 传输/解码失败结算为 `kind:"error"` 结果（不击穿服务通道），附件准入先于端点调用，死 owner 懒剪除。

## 测试与合约

- `cargo test -p fr-commands`（parse/registry/execute/builtins + `tests/dynamic_commands.rs`：注册/列表/执行/卸载、死 owner 剪除、端点错误终态、重复注册/附件拒绝）。
- e2e：`cargo test -p fr --test tui_entry` 仅覆盖 fr-commands 行装配与工件（无 slash 执行）。
- 主合约：`task-req-fr-commands-requirement.spec.md`（REQ-FR-COMMANDS）。
