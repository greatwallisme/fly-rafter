# W6-f 缺陷报告（已修复）：`fr --profile web` 下 `session/prompt` 被接受但 turn 从不驱动

| 项 | 内容 |
| --- | --- |
| 报告时间 | 2026-11-28 |
| 报告人 | W6-e 切片真机 e2e 取证 |
| 状态 | **已修复（W6-f）**：根因 = host facts 烘 model 多源缺位 + `$events` 事件源未注册；修复与结构登记见 `doc/prd.md` §19.2 决策 79/80 |
| 严重度 | P0（已关闭）：Web 入口的核心能力（对话）在真机不可用；UI 可打开、可建会话、可提交，但模型永不响应 |
| 归属 | `fr-agent-loop` / `fr-web-api` 装配交互（W6-f 合约 `REQ-FR-WEB-W6F`） |

> 本文保留为 W6-f 的原始缺陷取证记录；下文「根因方向/建议」为报告当时状态，实际根修与落地细节以 PRD 19.2 决策 79/80 与 `REQ-FR-WEB-W6F` 为准。真机回归由 `web/tests/e2e/chat-turn.spec.ts` 覆盖。

---

## 1. 现象（真机 + 可复现）

以真实 `fr --profile web --port 0` 宿主 + 脚本化 mock provider（`DEEPSEEK_BASE_URL` 指向本地）驱动：

```
GET  /?token=<launch>            -> 303 + set-cookie fr-auth-…=v1.…   (正常)
GET  / (cookie)                  -> 200, dist index + <base href> + __FR_BOOT_READY__   (正常)
POST /api/session/create         -> {"ok":true,"value":{"sessionId":"session-…"}}       (正常)
POST /api/session/prompt         -> {"ok":true,"value":{"accepted":true}}                (正常)
```

随后：

- **mock provider 收到的真实 turn 请求数 = 0**（只有 title 请求被拒，符合设计）。
- `session/list` 该会话 → `{agentAvailable:true, running:false, blank:false}`：
  - `agentAvailable:true` = `agent#METHOD_CREATE` 成功（agent 已注册）；
  - `running:false` = 从未进入 Running；
  - `blank:false` = 摘要认为会话非空白（但见下）。
- `session/page` 该会话 → `{"records":[],"hasMore":false}`：**连用户消息都没落日志**。
- 宿主 stderr：**完全空白**（无任何错误、无诊断）。

## 2. 对照实验（排除环境与配置）

同一份 provider 脚本、同一组环境变量（`DEEPSEEK_API_KEY` / `DEEPSEEK_BASE_URL` / 临时 `FR_HOME`）：

| 入口 | 结果 |
| --- | --- |
| `fr headless --json 'say hi'` | **provider 收到 2 条 `/v1/messages` 请求**（真实 turn + 标题），turn_start → step_start → step_end → turn_end 全序列输出 |
| `fr --profile web` + 浏览器提交 | **provider 0 请求**，turn 不启动 |

bundle 层面对照（`crates/fr-config/src/bundles/{headless,web}/fr.patch.yml`）：

- `llm-primary`（`fr-llm-deepseek`，`model: deepseek-flash`）两 bundle 逐字相同。
- `agent-loop`（`fr-agent-loop`，无 config）两 bundle 逐字相同。
- `tools`（`fr-tools`，`mode: native`）与 `tools-builtin` 两 bundle 逐字相同。
- web bundle 相对 headless 只**多**行（web/connection/gateway/api/… 十二行），无缺行（已 diff）。

故差异不在配置，在**运行期装配/接线**。

## 3. 已排除

| 假设 | 排除依据 |
| --- | --- |
| provider 端点未生效 | `DEEPSEEK_BASE_URL` 是 `std::env` 直读（`crates/fr-llm-deepseek/src/plugin_shell.rs:432`），e2e 已注入；headless 用同一机制成功 |
| bundle 配置漂移 | 三行（llm/agent-loop/tools）逐字 diff 一致 |
| `fr-agent-loop` 未装配 | `agentAvailable:true` 证明 `agent#METHOD_CREATE` 在 web 下成功 |
| `agent` descriptor 缺 `llm` inject | `crates/fr-agent-loop/src/plugin_shell.rs:83-88` 的 `inject` 含 `llm`/`tools`/`system-prompt`/`session-persistence`/`session-projections`/`skills` |
| 前端未发 prompt | Playwright 抓到 `POST /api/session/prompt` 200 |
| 前端未发 create | Playwright 抓到 `POST /api/session/create` 200 |
| 前端轮询风暴压制驱动（曾疑） | 已修 `Sidebar.tsx` 的 rpc `useMemo`；修复后 `workspace/baseline` 洪流消失，但 turn 仍不启动（故此缺陷独立存在） |

## 4. 根因方向（未确证，供立项勘察起点）

`session/prompt`（`crates/fr-web-api/src/session.rs::prompt`）在 `ensure_live` 后调 `agent::METHOD_FOLLOWUP`，`followup` 分支（`crates/fr-agent-loop/src/plugin_shell.rs:1095` →`enqueue_followup`）只做 `mailbox.enqueue(InboundCommand::Input{ target: NextTurn, wakeup: true })`，返回 `accepted:true`。**turn 的实际驱动者是该会话的 driver 线程**（`spawn_driver`，`driver_factory.rs:98`，由 `create_session_driver` 在 `METHOD_CREATE` 时启动）。

`agentAvailable:true` 证明 create 走到了注册；但 `running` 从未翻真、日志零记录，指向：

1. **driver 线程未真正进入 run loop**（例如 create 在 web 装配下的 outbound 依赖某条 require 失败后静默返回，而 create 的应答仍被当作成功）；或
2. **wakeup 丢失**：mailbox 入队后 driver 的唤醒源（`wakeup: true` 对应的 condvar/channel）在该装配下无人等待——即 driver 线程已 spawn 但 park 在一个永不触发的等待点；或
3. **driver 的 LLM client（`LlmClient` over `outbound`）在 web 装配下 require `llm` 被 dougong 门拒**，而该失败被 `driver.run()` 的容错吞掉（本仓已有先例：`fr-web` 启动期 require `connection` 被 `undeclared_dependency` 拒时，错误被有界等待吞为「裸 origin」）。

判据建议：以 `FR_KERNEL_DEBUG=1`（dougong 的 require 台账，`~/project/dougong/crates/dougong-dylib/src/lib.rs:361`）重跑 web 宿主，抓 `require-start caller=… svc=llm` 行与其配对 `-end`；缺失 `-end` 即钉住 park 点（该工具的既定用途）。

## 5. 建议

- 立项 **W6-f**：`fr-agent-loop` × web 装配下的 driver 启动/wakeup/outbound 三选一根因 + 根修 + 钉测。Allowed Changes 预计含 `crates/fr-agent-loop/**`、`crates/fr-web-api/src/session.rs`、`crates/fr/tests/web_entry.rs`（真装配 turn 探点）。
- 在 W6-f 修复前，附录 §13 第 1 条（浏览器走通完整 turn）保留为**未取证**，不得标记通过。
- W6-e 的 `chat-turn.spec.ts` 中依赖真实 turn 的用例，改为**显式 `test.fixme` 并在注释中指回本报告**，避免 e2e 门假绿或长期红。

## 6. 证据索引

| 结论 | 锚点 |
| --- | --- |
| prompt 只入队并答 accepted | `crates/fr-web-api/src/session.rs::prompt` → `agent::METHOD_FOLLOWUP`；`crates/fr-agent-loop/src/plugin_shell.rs:1095,1002` |
| driver 由 create 启动 | `crates/fr-agent-loop/src/plugin_shell.rs:1825`；`driver_factory.rs:98` |
| agent 注入 llm | `crates/fr-agent-loop/src/plugin_shell.rs:83-88` |
| base-url 走进程环境 | `crates/fr-llm-deepseek/src/plugin_shell.rs:432` |
| headless 对照成功 | 本报告 §2 的 `/tmp/cmp.sh` + `/tmp/mock_provider.py` 复现脚本 |
| 同族 inject 门先例 | PRD 19.2 条 77/78；`fr-web` 启动期 require `connection` 的 `undeclared_dependency` 实测 |
