# fr-headless（crates/fr-headless/）

headless 入口插件：启动解析、一次性 runner、`--json` 事件投影。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`headless-startup`（方法：1 describe / 2 adopt-facts / 3 facts）。
- inject：`agent`, `session-persistence`, `session-query`, `subagents`, `agent-default-model`, `goals`（Phase 10 goal-round driver 的 armed-goal 收尾探测）。
- optional（ABI v11 D38）：`permission-presets`, `approval`, `sandbox-policy`；缺席时对应 flag 在预检报 dsh 运行期错误（`headless --permission-mode requires the permissionPresets service` / `headless --approval-policy requires the approval service` / `headless --add-dir requires the sandbox-policy row ...`），无 flag 运行不受影响。
- listen：`agent/status`, `agent/error`, `agent/assistant-stream`, `session/event`。`agent/assistant-stream` 批载荷携带 `sessionId`，runner 只把本次运行会话的批喂给推理输出。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 面与 descriptor；本 crate 唯一的 `dougong-abi` 消费者。
- `src/startup.rs` — CLI 解析（dsh 0.4 `startup.ts` 语义：variadic task、`--session-id`、`--json`、`--permission-mode`、`--approval-policy`、`--add-dir`、`--help`）。
- `src/adopt.rs` — `--session-id` 采纳检查（四拒：preset 不匹配、子代理/fork、无 cwd、cwd 不一致，另加 live Agent 拒绝与 resume 双重复查）。
- `src/runner.rs` — 一次性 runner 入口/公共 re-export：读任务 → 解析/采纳 Agent → whenIdle（followup 前栅栏）→ followup → whenIdle/子代理收尾抑制 → summarize → exit 映射（只调 `followup`，无 `send`）。子模块：`runner/observer.rs`（Observer/whenIdle 探针）、`runner/sinks.rs`（JsonSink 输出面）、`runner/run_flow.rs`（run/run_values 主流程）、`runner/startup_flow.rs`（argv/行解析/任务解析与总线）、`runner/tests.rs`。
- `src/json_stream.rs` — `--json` 有序事件投影：text/thinking 取自已提交 assistant message，按 step 提交点切分。
- `src/reasoning.rs` — provider reasoning 实时写 stderr（`fr: reasoning:` 标题，burst 边界收行）。
- `src/help_text.rs` — 生成的 0.2.1 `--help` 文本（禁止手改；由 `scripts/source/sync-from-dsh.py headless-help` 从 dsh 抽取）。
- `src/help_text_v4.rs` — 0.4.0-rc.1 的 branded `--help` 文本（临时；Phase 12 anchor 迁移后并入 `help_text.rs` 并删除）。

## 数据流与状态机

- boot facts（argv 快照）经 `headless-startup` 服务中继进入插件；启动窗内只读同一快照。
- 任务来源：TASK 参数或裸 `-` 读 stdin；无 TASK 且 stdin 为 TTY → usage error。
- Agent 生命周期：新建 `session-<uuid>`，或采纳持久会话（四拒 + live 拒绝 + resume 复查）。
- 收尾：等待托管子孙结束（子代理收尾提前唤醒时以 seq 未变且无存活子抑制）→ 若 `goals#get` 报 active+armed goal（goal-round driver 将在 idle 边续轮；fr kernel 监听器在 worker 线程异步投递，dsh 同步 emit 无此间隙），按 25ms 退避等待事件并重探（上限 `GOAL_SETTLE_BUDGET` 2s，防无 driver 组合挂死；上限耗尽以 stderr 明示 goal 未完成即结束）→ 取 durable log 最后一段非空 assistant text → 经 `headless/exit {code}` 请求进程退出。
- 权限 flags：`--permission-mode` 在任务读取前经 `permission-presets#resolve` 预检；`--add-dir` 同样在任务读取前经 `sandbox-policy#resolve {}` 校验请求目录都在配置级 `additional_writable_roots` 中（缺失报 `headless --add-dir requires the sandbox-policy row to include headlessStartup.additionalWritableRoots; check the profile overlays`），目录本身由 headless bundle 的 `sandbox` 行 `additional-writable-roots: !!js ctx.headlessStartup.additionalWritableRoots` 在编译期注入（配置级根对子代理继承）；不再做会话级 `register-writable-root`；Agent 创建/采纳并 idle（含 resume 复查）后、运行区间起始 seq 之前经 `permission-presets#set` 写入；`--approval-policy` 经 `approval#override-of` 比较后按需追加 `approval/policy`（无通知）。

## 失败路径与不变量

- 审批：无 answerer，一切 ask fail-closed `'unavailable'`；`FR_PERMISSION_MODE=danger-full-access` 时策略 never。
- `agent/error` 记录 `{error, atOffset}`；同会话且 seq ≥ atOffset 的 `turn/end` 才清零；收敛时仍持未愈失败 → 以该失败结束（exit 1）。
- `--json`：成功运行首事件 `session`（含 cwd）、末事件 `final`；语法/运行错误发 `error` 且无 `final`。除 `final` 外字符串/键封顶 8 KiB、行 32 KiB、嵌套 64 层。
- usage 跨 attempt 累加；任一 attempt 无样本则整 step 省略；`tool_result` 仅 surfaceOp=append 时投影。
- 连字符任务参数必须唯一；任务参数非空但 trim 后为空报错；`--session-id` trim 判空但原串交付。

## 测试与合约

- `cargo test -p fr-headless`（runner/startup/adopt/json_stream 单测，fake host）。
- e2e：`cargo test -p fr --test headless_run`（本地 SSE mock + 真实装配）。
- 主合约：`task-req-fr-headless-headless.spec.md`（REQ-FR-HEADLESS）。
