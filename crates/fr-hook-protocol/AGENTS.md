# fr-hook-protocol（crates/fr-hook-protocol/）

Hooks 桥共享库：dsh `packages/experimental/hook-protocol` 的匹配/解码/合并/事件载荷，以及两个桥插件共用的桥运行时（`bridge`）与 shell-service 执行客户端（`host`）。

## 形态与契约

- 形态：纯 rlib（无 C-ABI 导出表）；cdylib 插件壳在 `fr-hooks-claude-code` / `fr-hooks-codex`。
- 两桥共享：`BridgeState` / `BridgeInner` 实现 `agent/created`、`agent/pre-step`（CPS waterfall）、`agent/turn-stopping`、`subagent/start`、`subagent/end`、`session/disposed` 监听与 tools `pre-execute` / `post-execute` 回调。
- 方言隔离：payload 构造、matcher 模式（Claude literal/pipe vs Codex regex）、stdin 换行（CC true / Codex false）、plain stdout 作 context（Codex SessionStart/UserPromptSubmit）、ask 决策（仅 CC）在 `Dialect` 分支/`payload`/`decision` 处收口。

## 关键文件

- `src/types.rs` / `src/matcher.rs` / `src/codec.rs` / `src/merge.rs` / `src/events.rs` / `src/runner.rs` — dsh hook-protocol 逐项移植（fancy-regex 承载 JS-like 回溯/lookaround）。
- `src/config.rs` — 两方言 `hooks.json` 解析、`${CLAUDE_*}` 替换、跳过告警、matcher 诊断；settings 的 kebab-case 默认值。
- `src/host.rs` — 复制 `HostExports`；shell resolve→start(unowned job)→jobs wait(poll cancel)→shell result→remove 的钩子执行链；self_activation/activation_alive 存活探针。
- `src/bridge.rs` — 监听器/回调状态机、pending SessionStart context 注入、pending post context、detached worker lane（teardown join）。

## 数据流与不变量

- Hook 命令经 `shell` 服务以 unowned transient job 运行；不写 owner session 的 job 事件；取消时 `jobs kill` 后等待收口，5s grace 超时返回非阻塞错误。
- hook/invoked → hook/result 成对：仅当 session id 与 turn 均存在（Pre/PostToolUse 用 `turnBoundary.lastTurn`；UserPromptSubmit/Stop 用事件 turn）才落盘；SessionStart/Subagent* 无 turn 不落盘。
- SessionStart 上下文在桥内暂存，首个 `agent/pre-step` 前置到 claimed 批次；SubagentStart 通过 `agent inject` 注入 live child。
- teardown 先置 cancelled 并 join detached workers；阻塞中的 hook 通过 `activation_alive(self)` 翻转/取消探针自行收口（dougong 激活锁纪律）。
- `agent/created` 的监听器回调不得同步 require `agent` 服务（创建入口持有实例锁）；本桥 SessionStart 只暂存 context。

## 失败路径

- config 读取/解析/matcher 失败：stderr 一条告警、`active=false`、不注册 tools 回调、事件回调一律透传 waterfall。
- 单 hook 启动/超时/非 2 退出码：解码为非阻塞 output（无 decision），消耗 `hook/result` 后继续；exit 2 成为 block/deny，reason 取 trimmed stderr。
- endpoint/projection/append require 失败：Pre/Post 回调返回错误（tools fail-closed deny/block）；SessionStart/Subagent* worker 捕获并 stderr 告警。

## 测试与合约

- `cargo test -p fr-hook-protocol`（matcher/codec/merge/events/runner/config/bridge）。
- 真实装配 e2e：`cargo test -p fr --test hooks_e2e`（先 `cargo build --workspace`）。
- 需求：`REQ-FR-HOOKS`（`specs/generated/task-req-fr-hooks-hooks-claude-code-codex.spec.md`）。
