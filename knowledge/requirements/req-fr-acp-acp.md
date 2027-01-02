---
kind: requirement
id: REQ-FR-ACP
title: "ACP 服务器入口"
status: proposed
liveness: auto
tags: [acp, entry, protocol]
---

## Problem

ACP 让外部编辑器/客户端接入。fly-rafter 遵循 ACP v1（对齐 dsh @agentclientprotocol/sdk@1.4.0 行为），stdio JSON-RPC，一连接多会话并行。

## Requirements

- [REQ-FR-ACP-1] MUST 遵循 ACP v1：stdio JSON-RPC，stdout 只承载协议流量；一连接多会话并行；`agentInfo` 为 `fly-rafter-acp/0.0.1`。
- [REQ-FR-ACP-2] 方法面 MUST 对齐 dsh packages/acp/acp/README.md Protocol contract：initialize（通告 v1 + session/list/resume/close + Streamable HTTP MCP）、authenticate（直接成功）、session/new（新建持久会话；workspace 与 stdio/HTTP MCP 先校验后发布；返回完整配置选项态）、session/list（持久可恢复根会话 newest-first 分页）、session/resume（恢复非活动持久会话，不重放旧更新）、session/close（静默取消 → 排干更新 → 子孙处置 → 持久化 flush → 处置该会话 scope）、session/set_config_option（model / reasoning_effort，返回完整结果态）、session/prompt（每会话同时仅一个 in-flight prompt；text/resource-link/受支持图片；settlement 等根与子孙全部完成）、session/cancel 与 $/cancel_request（未知 id no-op）。
- [REQ-FR-ACP-3] 下行 MUST：session/update（每会话串行：已提交助手消息/thought、通用工具生命周期、配置变化、context 用量；不含原始 provider delta/重试/专有呈现）；session/request_permission（一次性 allow/reject，客户端可自动应答）。
- [REQ-FR-ACP-4] 映射 MUST：一个 ACP session = 一个持久 agent+session；模型选择以会话记录的 `modelSelection` 投影（`pending ?? lastUsed`，否则部署配置兜底）为唯一状态，prompt 准入只用其做图片路由校验而不整 turn pin；选项变更写 live 选项并追加 `model/selection`，从下一个 model step（含当前 turn 的 tool continuation）生效，已准备 step 与重试保留捕获选择。
- [REQ-FR-ACP-5] MUST NOT 支持（与 dsh 一致）：session/load、删除、fork、额外目录、SSE/ACP-transport MCP、modes、commands、plans、terminals、客户端文件系统操作、elicitation。
- [REQ-FR-ACP-6] 配置 MUST：provider / model / `session-list-page-size`（默认 100）。

- [REQ-FR-ACP-7] 生命周期细则 MUST：image 能力条件通告且 audio 与 embeddedContext 恒 false；resume 要求 cwd realpath 物理等同，接受普通 fork 并排除 `origin: subagent`，恢复会话记录的选择（`pending ?? lastUsed`，否则部署兜底；记录选择无 effort 即 provider default，不回落日志请求头 effort）；list 游标 base64url canonical 防伪并支持 cwd 过滤；prompt 准入期两次 agent 存活校验；config id 仅 model 与 reasoning_effort；更新经 outputTail promise 链每会话串行、交付失败仅记 outputError 不阻断；settlement 循环 race（whenIdle 对 cancelled）（dsh index.ts:180-335,479-506; session.ts:78-94,246-565）。
- [REQ-FR-ACP-8] 协议引擎 MUST：ACP v1 换行分隔 JSON-RPC over stdio；首包必须为 `initialize` 请求（非 initialize 的首包或首包为通知/响应 → 错误后关闭连接）；坏 JSON 回 `-32700`、非对象帧回 `-32600`、未注册方法回 `-32601`、handler 失败回 `-32603`；`$/cancel_request{requestId}` 中止对应在途请求并回 `-32800`，未知 id no-op；v1 不启用 JSON-RPC 批量；`initialize` 的 protocolVersion 协商为「客户端请求 >= 1 选 v1」。
- [REQ-FR-ACP-9] MCP 声明与会话隔离 MUST：session/new 与 session/resume 的 mcpServers 先校验后挂载（stdio 绝对 command、http(s) URL、env/header 合法性与去重、名称归一后重复拒绝、SSE/ACP transport 拒绝）；挂载只属于该会话（跨会话同名服务器互不可见、各自独立）；close 只卸载该会话的服务器且邻居会话不受影响；校验或挂载失败回滚未发布 agent 并以 invalidParams/internal 失败。
- [REQ-FR-ACP-10] 入口 MUST：`fr acp` profile 启动 ACP 服务器；`--help` 打印用法后退出且不启动 transport；stdin EOF 触发静默收尾退出；stdout 全程只承载协议流量。
## Scenarios

Rule: REQ-FR-ACP-1 — 传输与 agentInfo

场景: initialize 通告与 stdout 纯净
  当 ACP 客户端执行 initialize 时
  那么 响应通告 v1 与能力面，agentInfo 为 fly-rafter-acp 斜杠版本，且 stdout 无协议外流量

Rule: REQ-FR-ACP-2 — 方法面

场景: session/new 先校验后发布
  假设 客户端携带 workspace 与 stdio/HTTP MCP 配置
  当 调用 session/new 时
  那么 先校验后发布，返回完整配置选项态

场景: 每会话仅一个 in-flight prompt
  假设 某会话已有进行中的 prompt
  当 第二个 session/prompt 到达该会话时
  那么 第二个返回错误被拒绝

场景: cancel 未知 id no-op
  当 session/cancel 或 $/cancel_request 携带未知 id 时
  那么 no-op 且不返回错误

场景: set_config_option 返回结果态
  当 session/set_config_option 修改 model 或 reasoning_effort 时
  那么 返回修改后的完整结果态

场景: resume 不重放旧更新
  假设 持久会话已有历史更新
  当 session/resume 时
  那么 恢复成功并输出历史，且不重放 resume 前的更新

场景: close 排干并处置
  假设 会话正在运行且有子代理
  当 session/close 时
  那么 静默取消、排干更新、处置子孙、flush 持久化到文件并处置该会话 scope

Rule: REQ-FR-ACP-3 — 下行更新

场景: session/update 每会话串行
  假设 同一会话产生多个更新
  当 下行时
  那么 按序串行输出，且不含原始 provider delta 与重试细节

场景: request_permission 一次性
  假设 工具需要审批
  当 session/request_permission 下行时
  那么 客户端一次性 allow 或 reject 即结算并返回 decided

Rule: REQ-FR-ACP-4 — 记录选择与下一 step 生效

场景: 记录选择在下一个 model step 生效
  假设 prompt 准入时记录选择为模型 A
  当 turn 运行中配置改为模型 B 并进入下一个 model step（含 tool continuation）
  那么 已准备 step 及其重试保留捕获的模型 A，下一个 model step 使用模型 B

Rule: REQ-FR-ACP-5 — 不支持清单

场景: 不支持的方法被拒
  当 调用 session/load、modes、commands 或 elicitation 等不支持面时
  那么 返回不支持，不提供部分实现

Rule: REQ-FR-ACP-6 — 配置

场景: session/list 分页与页大小
  假设 存在多个持久根会话且页大小配置为默认 100
  当 调用 session/list 时
  那么 newest-first 返回且受页大小约束

Rule: REQ-FR-ACP-2 — authenticate 与多会话

场景: authenticate 直接成功
  当 客户端调用 authenticate 时
  那么 直接成功返回

场景: 一连接多会话并行
  假设 同一连接已建立两个会话且会话 A prompt 进行中
  当 会话 B 发起 prompt 时
  那么 B 照常执行并返回结果，不受 A 阻塞

Rule: REQ-FR-ACP-7 — 生命周期细则

场景: resume 的 cwd 与记录选择
  假设 持久会话记录于另一 cwd，或记录过 modelSelection（含仅 pending 无请求头）
  当 resume 时
  那么 cwd 物理不等同即返回错误拒绝；恢复会话记录的模型选择（不回落日志请求头 effort）且不重放旧更新

场景: 游标防伪
  假设 客户端提交被篡改的 list 游标
  当 session/list 分页时
  那么 canonical 校验失败即返回错误拒绝

Rule: REQ-FR-ACP-2 — 方法面枚举（枚举生成）

场景: ACP initialize 契约
  假设 标准 ACP 客户端连接
  当 调用 initialize 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP authenticate 契约
  假设 标准 ACP 客户端连接
  当 调用 authenticate 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/new 契约
  假设 标准 ACP 客户端连接
  当 调用 session/new 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/list 契约
  假设 标准 ACP 客户端连接
  当 调用 session/list 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/resume 契约
  假设 标准 ACP 客户端连接
  当 调用 session/resume 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/close 契约
  假设 标准 ACP 客户端连接
  当 调用 session/close 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/set_config_option 契约
  假设 标准 ACP 客户端连接
  当 调用 session/set_config_option 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/prompt 契约
  假设 标准 ACP 客户端连接
  当 调用 session/prompt 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/cancel 契约
  假设 标准 ACP 客户端连接
  当 调用 session/cancel 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP $/cancel_request 契约
  假设 标准 ACP 客户端连接
  当 调用 $/cancel_request 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Rule: REQ-FR-ACP-7 — 准入与过滤细则

场景: resume 接受普通 fork 并拒绝活跃与子代理
  假设 目标会话分别为活跃或 activating、origin 为 subagent、普通 fork
  当 session/resume 时
  那么 活跃或 activating 与子代理会话以 invalidParams 拒绝；普通 fork 照常恢复

场景: list 过滤与同刻决胜
  假设 会话集合含活跃、子代理、普通 fork、cwd 缺失或非绝对与会话
  当 session/list 时
  那么 活跃、子代理与不可恢复行被过滤，普通 fork 保留；createdAt 降序、同刻按 id 字节序决胜

场景: prompt 图片准入
  假设 prompt 含图片而能力未通告 image、或 base64 非 canonical
  当 准入校验时
  那么 返回 invalidParams 拒绝；单 in-flight 冲突亦为 invalidParams

场景: request_permission 门控与排干
  假设 权限请求非本会话所有或缺 callId
  当 拦截结算时
  那么 不下行客户端、按 unavailable fail-closed；合法请求先 drainUpdates 再下行，选项为 allow-once 与 reject-once；configOptions 请求亦经 outputTail 串行化，未知 config id 报错

Rule: REQ-FR-ACP-8 — 协议引擎

场景: 首包必须为 initialize
  假设 连接建立后首包是 session/new 请求或通知
  当 帧到达时
  那么 返回 invalidRequest 拒绝并关闭连接，不注册任何 handler

场景: 帧与 handler 错误码族
  假设 客户端发送坏 JSON 行、非对象帧、未知方法、handler 抛错
  当 分别处理时
  那么 依次返回 -32700、-32600、-32601、-32603

场景: $/cancel_request 与 session/cancel
  假设 在途请求 id 收到 $/cancel_request，另有未知 id 与无 prompt 的 session/cancel
  当 结算时
  那么 在途请求返回 -32800 中止、未知 id no-op；session/cancel 无 prompt 时取消自主工作且未知会话 no-op

Rule: REQ-FR-ACP-9 — MCP 会话隔离

场景: MCP 声明先校验后发布
  假设 session/new 携带非法 command、非绝对 URL、重复名称或非法 header
  当 调用时
  那么 以 invalidParams 拒绝且不发布 agent，会话不出现在 list 中

场景: 同名服务器跨会话隔离
  假设 两个会话各自挂载同名 MCP 服务器
  当 分别列出模型可见工具时
  那么 列表输出各自只看到本会话挂载的服务器工具，互不可见

场景: close 只卸载本会话
  假设 两个会话各挂载 MCP 服务器且 A 被 close
  当 B 继续 prompt 时
  那么 输出中 A 的服务器已卸载、B 的服务器仍可用

Rule: REQ-FR-ACP-10 — 入口

场景: fr acp 入口与 --help
  当 执行 fr acp --help 时
  那么 打印用法并以 0 退出，不启动 transport，stdout 只有用法文本

场景: stdin EOF 收尾
  假设 客户端关闭 stdin
  当 服务器收尾时
  那么 静默取消在途工作、flush 持久化并以 0 退出，stdout 无协议外字节

Rule: REQ-FR-ACP-4 — 配置目录与并发变更

场景: 配置选项目录与并发变更
  假设 会话配置项由 live provider/model 目录与精确模型 reasoning 项构成
  当 并发提交两次 set_config_option 且首个 prompt 正在运行
  那么 变更按接收顺序串行应用并输出确认，已准备 step 保留捕获选择，下一个 model step（含当前 turn 的 tool continuation）使用最后记录的选择

Rule: REQ-FR-ACP-3 — 更新边界

场景: 更新交付失败不阻断结算
  假设 客户端拒收 session/update 通知
  当 prompt 结算时
  那么 turn 照常收尾（仅记 outputError），后续更新继续按序输出交付

场景: assistant 图片回读
  假设 已提交助手消息含图片附件
  当 下行 session/update 时
  那么 从附件存储回读并校验后以 base64 图片块输出交付

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-SESSION

## Source Trace

- doc/prd.md#18.3: ACP 协议契约级规格
- confidence: high（契约级；方法字段细节以 dsh ACP README 为权威）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）
- `@agentclientprotocol/sdk@1.4.0`（deepseek-harness/pnpm-lock.yaml:16111 版本锚）：ndjson 帧、首包 initialize、错误码、$/cancel_request、schema.json 方法面（REQ-FR-ACP-8）
- dsh `packages/acp/acp/tests/bridge.spec.ts`：同名 MCP 服务器跨会话隔离、close 隔离邻居（REQ-FR-ACP-9）

## Open Questions

None.
