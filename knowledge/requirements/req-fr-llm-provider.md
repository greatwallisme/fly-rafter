---
kind: requirement
id: REQ-FR-LLM
title: "模型接入层与三 provider"
status: proposed
liveness: auto
tags: [llm, provider]
---

## Problem

模型接入是 harness 的动力源。fly-rafter 需要统一的 LlmAdapter seam 与流协议（StreamChunk 七种），第一天交付三个 provider 插件，且不带任何 dsh 私有 wire 扩展。

## Requirements

- [REQ-FR-LLM-1] LlmAdapter trait MUST（Rust 方法名按 PRD 5.1 用 snake_case）：唯一必须实现 `stream(options) -> StreamChunk 流`；另有 provider_info / resolve_model / prepare_call / list_models / provider_retry_policy / image_request_pricing / image_request_target（dsh 源码勘误：PRD 曾漏 imageRequestTarget [llm/src/index.ts:248-250]）；prepare_call 支持代际绑定防竞态。
- [REQ-FR-LLM-2] GenerateOptions MUST 为 Rust 结构体（snake_case 字段）：provider/model/messages/tools/tool_history/temperature/max_tokens/stop/signal/session_id/purpose（`compaction` | `session-title`）。
- [REQ-FR-LLM-3] StreamChunk MUST 为七种：block-start / text-delta / reasoning-delta / tool-call-delta / block-end / usage / finish（finish 携带重放信封）；block 索引关联交错 delta；tool arguments 保持原始 JSON 字符串直到 tool/call 事件 unparsed 存储；usage MUST 在 terminal finish 之前。
- [REQ-FR-LLM-4] 三个 provider 插件 MUST 第一天交付：fr-llm-deepseek（默认，Anthropic Messages 协议，base-url `https://api.deepseek.com/anthropic`，头 `anthropic-version: 2023-06-01`，含 Files API 与图片，SSE 解析，不带任何 dsh 私有 wire 扩展——无 dsh_session_log / dsh_plugin_packages / x-deepseek-harness-*）；fr-llm-openai（OpenAI-compatible，base-url/model/key 全可配）；fr-llm-anthropic（Anthropic 官方端点）。
- [REQ-FR-LLM-5] 鉴权经环境变量/配置；headless 与 SDK 形态 MUST NOT 挂交互式凭证库（对齐 dsh headless 禁用 credentials 的做法）。

- [REQ-FR-LLM-6] 装配结算 MUST：已 close 索引上的 delta 忽略、重复 close 忽略、无 finish 默认 stop、缺 id 或 name 兜底；max-tokens 丢弃全部 tool-call 块且 envelope 同步过滤；中断仅保留非空白 text 与 reasoning；ReplayEnvelope 为 {response, blocks}，丢块同位置过滤、长度不等整体丢弃（dsh assembler.ts:49-189）。
- [REQ-FR-LLM-7] assistant/message 内嵌流持久化打包 MUST 为四 record 类：text / reasoning / tool-call-chunks / chunk；时间为 dt 差分；id/name 不全的 tool-call-delta 落 raw record；block-start/end、usage、finish 恒 raw record（dsh assistant-stream.ts:107-190）。
- [REQ-FR-LLM-8] prepare_call 代际绑定 MUST：PreparedAdapterCall 冻结元数据；stream 一次性，二次派发报 INVALID_PREPARED_CALL；callConfigEquals 防跨代 capability 漂移（dsh llm/src/index.ts:956-1020）。
- [REQ-FR-LLM-9] 重试策略 MUST：mode normal（maxRetries 5、retryableCodes 五类）| always；backoff 500ms 起步、上限 10s、jitter 0.1 对称抖动；执行方为独立 retry 插件挂 agent 失败步扩展点（dsh retry-policy.ts:211-262）。
- [REQ-FR-LLM-10] fr-llm-deepseek 协议细则 MUST：messagesApiRoot 强制补全 /v1 后缀；SSE 经事件解析器，帧 event 名与 body.type 不一致 → 错误码 MALFORMED_RESPONSE；message_stop 三重校验（stop_reason 合法 + 全部块 closed + tool arguments 为合法 JSON）；stop_reason 按映射表转 finish kind；usage 自 message_start 起底、后续 delta 覆盖。
- [REQ-FR-LLM-11] 其余 provider 适配语义 MUST：适配层永不中途 throw，错误以 usage + finish(kind error/aborted) 事件收尾；toolcall_end 将已解析参数 stringify 回原始串（与 deepseek 逐段拼接同契约）；toolUpdate 能力三 provider 均无声明（2026-10-27 A2 裁决勘误）：anthropic in-history 需双 compat 旗标（ANTHROPIC_COMPAT_GATE withhold，手声明路由不可配）+内置 catalog（fr 无，19.2 条 20）结构性不可达；fr-llm-openai 两协议维持 Q74-B 无能力判定（COMPLETIONS/RESPONSES_COMPAT_GATE 双 withhold）；一律基线折叠语义（工具全集每请求重发），延迟装载不可用（真源 llm-pi-ai models.ts:75-92、anthropic-messages.ts:1141-1142；原 Q59-a 引证 stream.ts:202-227 有误系 toStreamChunks error→finish 段）。
- [REQ-FR-LLM-12] 三 provider 形态与命名 MUST（2026-10-25 Q56A/Q57B/Q58 裁决，PRD 决策 37）：三 crate 平切维持（fr-llm-deepseek/fr-llm-openai/fr-llm-anthropic；1:1 口径=行为与协议对齐，不镜像 dsh TS 包结构——dsh 真实形态为 llm-deepseek 直连 + llm-pi-ai 库背书多路由）；fr-llm-openai MUST 实现 openai-completions 与 openai-responses 两协议，fr-llm-anthropic 实现 anthropic-messages；fr-llm-deepseek 保留 dsh 自有 DEFAULT_MODELS 内置目录（2 条目逐字），fr-llm-openai 与 fr-llm-anthropic 第一天 MUST NOT 内置模型 catalog——路由 models 全手声明、请求引用未声明模型即报错（fail-closed，19.2 条 20）；attribution User-Agent MUST 为 `fly-rafter/<version> (+<url>)` 格式（version 取 CARGO_PKG_VERSION；url = 'https://github.com/greatwallisme/fly-rafter'，2026-10-25 用户给定，去 .git 对齐 dsh attribution.ts:43 主页形态）且缺省不可抑制；重放信封 response.kind：deepseek 侧 'deepseek-messages' 逐字保留、openai 族 'fr-openai'、anthropic 族 'fr-anthropic'、不可用重放降级哨兵 'fr-foreign'（adapter 私有 durable 元数据值域=自有命名，非会话 v4 结构字段）；fr-llm-deepseek Files 上传文件名前缀逐字 'dsh-'（同 endpoint+key 命名空间与 dsh 共享上传池，配额回收互通，用户裁决接受），upload-index 路径 <FR_HOME>/llm-deepseek/files-v3.json（formatVersion 3）。
- [REQ-FR-LLM-13] 重试策略解析诊断 MUST（2026-10-25 Q60-A 裁决，PRD 决策 38）：resolveRetryPolicy/resolveBackoff 全部八条拒绝消息与 dsh retry-policy.ts:128-193 逐字同文——形 `{path}.{field} must be ...`，backoff 臂路径带 `.backoff` 中段（调用方传完整 path 前缀，对齐 dsh config.ts:500/327 调用形）；normal 臂校验顺序 maxRetries→retryableCodes→backoff 同 dsh 臂内顺序；dsh mode 臂与 validateKeys unknown-key 臂由 fr 类型层与 provider 反序列化层承载（无运行时文本，非缺口）。
- [REQ-FR-LLM-14] file 块消费投影 MUST（2026-11-22 缺陷修复补遗，dsh llm/src/index.ts:1096-1100 + content.ts:136-208 真源；2026-11-22 用户裁定补条款）：请求派发前（dsh 对位=runtime adapterStream，fr 对位=各 provider adapter 请求准备最前部）对整个请求历史做无条件 file→handle 文本投影——`contentHasFile` 命中即 `projectFilesToText`，每个 `{type:"file"}` 块替换为 text 块 `fileHandleText(ref, readonlyPath)`，块序与其余块不动；投影对三 provider 全路由生效（no provider receives file blocks natively），无 file 块的历史零改动原样返回；句柄文本逐字对齐 dsh content.ts:151-159 两臂——有路径 `[File "<name>" (<bytes> bytes, sha256:<digest 前 8 hex>): verbatim read-only copy saved at "<path>". Read that path with your file tools when its contents are needed; copy it to a writable location before modifying it. When delegating file work, include this saved path in the delegation prompt; only subagents sharing this execution environment can read it.]`、无路径（attachments 解析拒绝或 fs 面不可达，降级不抛错对齐 dsh fileReadPath catch 臂）`[File "<name>" (<bytes> bytes, sha256:<digest 前 8 hex>) was uploaded, but the current execution environment cannot access a readable path. Report that limitation if its contents are needed; do not claim to have read it.]`；digest 取 attachmentId `sha256:` 前缀后 8 hex、名称以 dsh quoted 形包裹；路径解析链 = attachments face `fileHostPath`（fr-wire 方法号 9，dsh attachment fileHostPath 对位）→ fs face `processPathFromHostPath`；任一段缺席/拒绝该次投影降级 no-path 臂，请求不得因此失败；投影后历史中不得残留任何 file 块（Messages 序列化器对 file 的 unsupported 拒绝仅为防御性不变量，正常路径不可达）。
- [REQ-FR-LLM-15] provider 流式增量交付 MUST（2026-11-23 缺陷修复补遗，bug.md 根因闭环）：三 provider 的 chunk 通道 MUST 在 worker 尚未结束时增量交付——sender 每次入队后唤醒消费者（复用 `fr-llm::chunk_channel::chunk_channel`，每 `ChunkSender::send` 唤醒一次），且关闭时先释放内层 `Sender` 再唤醒（否则被唤醒的消费者对着仍存活的 sender 复查得 Empty 再次 park，形成丢失唤醒、终态永不结算；dsh 对位=AsyncIterable 每 yield 即交付）；禁令：senders MUST NOT 只在 worker 结束处唤醒一次（该形态使第 2 个 chunk 起全部滞留至整段响应结束才一次性 drain，四入口（TUI/headless/ACP/SDK）全部失去增量输出，思考与正文在结算帧整段闪现）；回归钉测 MUST 覆盖「worker 仍 park 于未闭合响应时 hub 已能 drain 出前缀 chunk」与「末次 drop 先关闭后唤醒」两点。

## Scenarios

Rule: REQ-FR-LLM-1 — adapter 契约

场景: prepare_call 代际绑定防竞态
  假设 同一 session 连续两次 prepare_call
  当 持过期代际句柄发起调用时
  那么 过期句柄返回错误被拒

Rule: REQ-FR-LLM-2 — GenerateOptions

场景: purpose 标记传递
  假设 压缩引擎与标题生成分别发起请求
  当 构造 GenerateOptions 时
  那么 返回的 purpose 分别为 compaction 与 session-title

Rule: REQ-FR-LLM-3 — StreamChunk 序

场景: usage 先于 terminal finish
  假设 一次流式请求正常结算
  当 消费 StreamChunk 流时
  那么 usage chunk 出现在 terminal finish 之前

场景: tool arguments 原始串保持
  假设 流中 tool-call-delta 交错到达
  当 拼接 arguments 时
  那么 拼接结果输出与 provider 原始 JSON 字符串逐字节一致，tool/call 事件按 unparsed 存储

Rule: REQ-FR-LLM-4 — 三 provider

场景: deepseek 无私有 wire 扩展
  假设 使用 fr-llm-deepseek 发起请求
  当 检查发出的 HTTP 请求时
  那么 请求输出目标为 base-url 加 anthropic-version 头，且无 dsh_session_log、dsh_plugin_packages 与 x-deepseek-harness 头

场景: openai base-url 覆盖
  假设 配置了自定义 base-url
  当 fr-llm-openai 发起请求时
  那么 请求发往配置端点而非硬编码地址并返回响应

场景: anthropic 官方端点
  假设 使用 fr-llm-anthropic
  当 发起请求时
  那么 请求发往 Anthropic 官方端点，输出协议头正确

Rule: REQ-FR-LLM-5 — 鉴权来源

场景: headless 与 SDK 无交互凭证库
  假设 headless 或 SDK 形态启动
  当 检查装配与凭证读取时
  那么 凭证仅从环境变量与配置读取，装配输出中无交互式凭证库插件

Rule: REQ-FR-LLM-4 — SSE fixture 回放

场景: dsh 录制 SSE 回放产出相同 chunk 序
  假设 以 dsh 真实响应录制的 SSE fixture 为输入
  当 三 provider 的 SSE 解析器回放该 fixture 时
  那么 产出的 StreamChunk 序列输出与 dsh 解析结果一致

Rule: REQ-FR-LLM-2 — 参数透传

场景: 采样参数透传 wire
  假设 GenerateOptions 携带 temperature、max_tokens 与 stop
  当 provider 构造协议请求时
  那么 三者按协议字段透传并返回响应

Rule: REQ-FR-LLM-6 — 装配结算

场景: max-tokens 与中断的块处理
  假设 流分别以 max-tokens 结束与中途中断
  当 装配结算时
  那么 max-tokens 丢弃全部 tool-call 块且 envelope 同步过滤（输出无 tool-call 块）；中断仅保留非空白 text 与 reasoning

Rule: REQ-FR-LLM-3 — StreamChunk 枚举与装配（枚举生成）

场景: chunk block-start 字段
  假设 适配器流式输出
  当 产生 block-start chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk text-delta 字段
  假设 适配器流式输出
  当 产生 text-delta chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk reasoning-delta 字段
  假设 适配器流式输出
  当 产生 reasoning-delta chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk tool-call-delta 字段
  假设 适配器流式输出
  当 产生 tool-call-delta chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk block-end 字段
  假设 适配器流式输出
  当 产生 block-end chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk usage 字段
  假设 适配器流式输出
  当 产生 usage chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk finish 字段
  假设 适配器流式输出
  当 产生 finish chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: usage 强制先于 finish
  假设 正常结算流
  当 消费 chunk 序列时
  那么 usage 出现在 terminal finish 之前且其后无任何 chunk

场景: 重复 close 忽略
  假设 同一 block 索引收到两次 block-end
  当 装配时
那么 首次生效后续忽略，日志中仅出现一次

场景: delta 落在已关闭块
  假设 delta 的目标块已 block-end
  当 装配时
那么 该 delta 被忽略且不输出

场景: 缺 finish 默认 stop
  假设 流结束但无 finish chunk
  当 装配时
那么 默认返回 finish kind 为 stop

Rule: REQ-FR-LLM-7 — 持久化打包

场景: 内嵌流四 record 打包
  假设 一次成功 step 的 StreamChunk 全集
  当 打包进 assistant/message 时
  那么 输出 text 与 reasoning 与 tool-call-chunks 与 chunk 四类 record、dt 差分时间、id/name 不全的 tool-call-delta 落 raw、block-start/end 与 usage 与 finish 恒 raw

Rule: REQ-FR-LLM-8 — prepared call 一次性

场景: 二次派发拒绝
  假设 同一 PreparedAdapterCall 的 stream 已被消费
  当 再次派发时
  那么 返回错误 INVALID_PREPARED_CALL；callConfig 跨代 capability 不匹配亦被拒

Rule: REQ-FR-LLM-9 — 重试数值

场景: normal 模式五次退避
  假设 retryable 错误连续发生
  当 重试结算时
  那么 返回最多 5 次、backoff 500ms 起步 10s 封顶、jitter 0.1 对称抖动；always 模式不限次数

Rule: REQ-FR-LLM-10 — deepseek 协议细则

场景: /v1 补全与 SSE 帧校验
  假设 配置根地址缺 /v1 且录制帧 event 名与 body.type 不一致
  当 构造请求与解析 SSE 时
  那么 请求路径强制补全 /v1，不一致帧报 MALFORMED_RESPONSE

场景: message_stop 三重校验
  假设 stop_reason 非法、或存在未闭合块、或 tool arguments 非合法 JSON
  当 message_stop 校验时
  那么 三种情形均返回错误拒绝；其余情形 stop_reason 按映射表转 finish kind、usage 以 message_start 起底被 delta 覆盖

Rule: REQ-FR-LLM-11 — 适配层收尾与 toolUpdate

场景: 错误不中途抛出
  假设 上游连接中途失败
  当 适配层结算时
  那么 发 usage 与 finish(kind error) 收尾而非 panic；toolcall_end 参数串与 provider 原始串逐字节一致

场景: toolUpdate 能力差异
  假设 同一工具更新分别路由到 anthropic 与 fr-llm-openai 两协议模型（2026-10-27 A2 修订）
  当 应用更新时
  那么 请求输出中三 provider 均无 toolUpdate 能力——anthropic in-history 需双 compat 旗标（withhold 不可配）+内置 catalog（fr 无）结构性不可达；openai 两协议维持 Q74-B 判定；一律基线折叠（工具全集每请求重发），延迟装载不可用

Rule: REQ-FR-LLM-12 — 形态与命名

场景: openai 路由未声明模型报错
  假设 fr-llm-openai 路由未声明 models
  当 请求引用任一模型 id 时
  那么 请求被拒且错误指名未声明模型，不回退任何内置目录

场景: attribution 头格式与不可抑制
  假设 任意 provider 发起请求
  当 构造 User-Agent 时
  那么 输出值为 fly-rafter/<version> (+https://github.com/greatwallisme/fly-rafter) 格式、version 取 crate 元数据，且不存在不携带 attribution 的请求路径

场景: 重放信封 kind 命名
  假设 三 provider 各自产出重放信封
  当 读取 response.kind 时
  那么 输出 deepseek 侧为 'deepseek-messages'、openai 族为 'fr-openai'、anthropic 族为 'fr-anthropic'；不可用重放降级走 'fr-foreign' 哨兵

场景: Files 前缀与索引路径逐字
  假设 fr-llm-deepseek 经 Files API 上传一张请求图片
  当 检查 provider 端文件名与本地索引时
  那么 文件名以 'dsh-' 开头、索引位于 <FR_HOME>/llm-deepseek/files-v3.json 且 formatVersion 为 3

Rule: REQ-FR-LLM-13 — 重试策略解析诊断

场景: 诊断文案与校验顺序逐字钉死
  假设 用户在 provider 配置中写非法 retryPolicy
  当 resolveRetryPolicy 拒绝时
  那么 输出八条消息与 dsh retry-policy.ts:128-193 逐字同文（含 .backoff 路径中段）、normal 臂校验顺序 maxRetries 先于 retryableCodes 先于 backoff

Rule: REQ-FR-LLM-14 — file 块消费投影

场景: file 块派发前投影为句柄文本
  假设 请求历史含 {type:"file"} 块且 attachments fileHostPath 与 fs 面均可达
  当 任一 provider adapter 准备请求时
  那么 发往序列化层的历史无任何 file 块，原位为 text 块句柄文本（含文件名、字节数、digest 前 8 hex 与 verbatim read-only copy saved at 路径），块序与其余块逐字不动

场景: 无 file 块零投影
  假设 请求历史不含 file 块
  当 准备请求时
  那么 历史原样返回，无任何块替换或消息拷贝

场景: attachments 解析拒绝降级 no-path 臂
  假设 请求历史含 file 块且 attachments face 拒绝该引用
  当 准备请求时
  那么 请求不失败，句柄文本降级为 cannot access a readable path 臂逐字文案

场景: fs 面不可达降级 no-path 臂
  假设 请求历史含 file 块且 fs face processPathFromHostPath 拒绝
  当 准备请求时
  那么 请求不失败，句柄文本降级为 cannot access a readable path 臂逐字文案

场景: 毒化历史 resume 后可正常回合
  假设 会话日志含 file 块（投影接线前提交的会话）
  当 resume 后 deriveMessages 重建历史并发起新 turn
  那么 请求派发前投影生效，turn 正常完成且不再报 UNSUPPORTED_CONTENT

场景: 无 attachments store 时投影降级
  假设 装配不含 attachment store 且请求历史含 file 块
  当 准备请求时
  那么 请求不失败，句柄文本为 no-path 臂逐字文案

Rule: REQ-FR-LLM-15 — provider 流式增量交付

场景: worker 未结束时 hub 已能取到前缀 chunk
  假设 provider 响应的 SSE 体在首个 delta 后阻塞于未闭合的 gate
  当 hub 的 drain 在 gate 打开前轮询该 generation 时
  那么 在 worker 结束前即取到非空前缀批次且 done 为 false（增量交付，非结算整批）

场景: 末次 sender 关闭先于唤醒
  假设 消费者已 park 在 gate 上且 channel 已注册其 waker
  当 最后一个 sender 句柄 drop 时
  那么 drop 先释放内层 Sender 再唤醒；被唤醒的消费者复查即见关闭（Ready(None)），不得对着存活 sender 得 Empty 再 park（丢失唤醒）

## Dependencies

- REQ-FR-CONFIG

## Source Trace

- doc/prd.md#13.1: LlmAdapter seam、StreamChunk 七种、usage 先于 finish、prepare_call 代际绑定
- doc/prd.md#13.2: 三 provider 表；deepseek 无私有 wire 扩展（19.3）
- doc/prd.md#19.3: 仅标准 Anthropic Messages 协议
- confidence: high
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）
- doc/prd.md#13.2（2026-10-25 Q56A/Q57B/Q58 裁决段）+ PRD 决策 37 + 19.2 条 20：三 crate 平切/catalog 缺位/attribution/重放 kind/Files 前缀与索引路径
- Q58-1a url 已给定回填（2026-10-25，去 .git 对齐 dsh 主页形态）；Q59-a 已勘误落条款；Q60-A 已落 LLM-13 与场景（retry 诊断逐字）——本块无悬置
- LLM-14（2026-11-22 缺陷修复补遗）：dsh packages/llm/llm/src/index.ts:1096-1100（adapterStream 派发前无条件 projectFilesToText）+ content.ts:136-208（contentHasFile/fileHandleText 两臂/projectFilesToText）+ llm-deepseek serialize.ts:65-79（input() 对 file 的 unsupported 仅防御）；fr 侧 project_files_to_text/file_handle_text 已移植未接线（fr-llm projection.rs），本条款补消费接线义务
- LLM-15（2026-11-23 缺陷修复补遗，bug.md）：三 provider 的 ChannelStream + worker 线程 mpsc 自初始即「只在 worker 结束 wake 一次」，第 2 个 chunk 起全部滞留至整段响应结束才一次性 drain——四入口失去增量输出（非近期回归，形如 fr-llm-deepseek 初引入即带缺陷）；dsh 对位=AsyncIterable 每 yield 即交付；修复收敛为 fr-llm chunk_channel 唯一共享实现（每 send 唤醒）并纠正 drive_stream 抢占式唤醒前提；末次 drop 先释放 Sender 后唤醒以杜绝丢失唤醒

## Open Questions

None.
