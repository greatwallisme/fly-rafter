# fr-guard-timeout（crates/fr-guard-timeout/）

协作式工具调用超时守卫：为工具声明的预算武装 deadline，把自身到期映射为 `TOOL_TIMEOUT`，不竞速、不抛弃工具体。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`guard-timeout`。
- inject：`tools`。
- listen：无。
- 以运行时 grant 加入 `tools` 的 execute 阶段（D31 + Q101′A）。

## 关键文件

- `src/lib.rs` — 被动 `fr_timeout::Deadline` + 一次性检查线程；同步委托工具体，仅当自身计时器赢得 first-abort 竞速时才替换结果。
- `src/plugin_shell.rs` — dylib 壳：复制 outbound vtable、grant `tools`、经 `tools` 服务注册监听端点；两腿 arm-deadline 词汇（enter 腿答 delegate-with-deadline，exit 腿按需替换）。

## 数据流与状态机

- enter：工具声明 `timeoutMs` → 守卫武装 deadline → 回 delegate-with-deadline。
- 工具体协作式结算（承诺响应信号）。
- exit：若守卫自己的计时器先到期 → 结果替换为 `TOOL_TIMEOUT`；否则原样放行下游结果。

## 失败路径与不变量

- 守卫绝不抢先中止或放弃工具体：只在自身计时器胜出时替换结果。
- 工具不声明预算则不武装 deadline。
- first-abort 竞速必须确定：同一调用只能产生一个终态。
- 监听端点经 grant 注册；half-wired 状态不得存在。

## 测试与合约

- `cargo test -p fr-guard-timeout`。
- 主合约：`task-req-fr-tools-requirement.spec.md`（REQ-FR-TOOLS）。
