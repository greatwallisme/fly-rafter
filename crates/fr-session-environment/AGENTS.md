# fr-session-environment（crates/fr-session-environment/）

会话环境插件（dsh `@deepseek-ai/dsh-session-environment` 1:1）：记录 Session 跟随的已保存环境，将其可用的其他目录注册为运行时沙箱可写根，并在模型上下文中列出。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`session-environment`（system-prompt 上下文文本端点）。
- inject：`fs`、`sandbox-policy`、`system-prompt`、`session-persistence`、`workspace`。
- listen：`agent/created`、`agent/pre-step`、`session/disposed`。
- 挂载：web/tui bundle（两处有 `workspace` 注册表；headless/sdk/acp 无 workspace 且静态 inject 无可选依赖，故不挂载——记录为偏差）。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor、setup（grant system-prompt 回调、watch 上下文释放、注册 `session-environment:other-directories` 上下文 order 105）、事件刷新（turn start 记录 `environment/change`，列出环境目录，过滤/注册可写根）、`session/disposed` 清理、`call`（describe/context-text）。
- `src/export.rs` — 导出表隔离。

## 数据流与状态机

- `agent/created` 重置该 Session 状态并刷新；`agent/pre-step` 在 step==1 视为 turn start：日志无 `environment/change` 时经 `workspace#resolveBySession` 取默认环境（子代理回退读父会话记录）并追加 `environment/change`；随后读取环境资源，过滤掉 header cwd，经 `fs` 校验存在目录并按包含关系去重，再经 `sandbox-policy#registerWritableRoot` 注册（变化时先注销旧 token）。
- 上下文文本读取当前 Session 已注册目录；无目录时返回空串。

## 失败路径与不变量

- 刷新/注册失败只记录告警或 debug，不阻塞 turn；不可读目录按缺失处理且每 Session/路径只告警一次。
- 目录注册是运行时-only；`session/disposed` 与 teardown 释放全部 token。
- 不直接读文件或环境变量；`on_event` 回显输入负载。

## 测试与合约

- `cargo test -p fr-session-environment`（描述符/目录过滤/usable 规则/路径包含/上下文文本）。
