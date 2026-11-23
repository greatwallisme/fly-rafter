---
kind: requirement
id: REQ-FR-WEB
title: "Web 入口（M5：httpd 载体 + 静态面 + RPC/事件/前端）"
status: accepted
liveness: auto
tags: [web, entry]
---

## Problem

Web 是第五入口（M5，能力清单级）。PRD 18.5 明确：动工前另出详案附录并评审；详案附录 v3（doc/appendix-web-v3.md，2026-11-22）已经用户评审通过并定稿为 M5 实现真源——用户六项裁决（①B 案分层装配；②dsh web roster 全量移植；③前端组件真源=静态样本页；④新建 settings 服务；⑤附件上传必做；⑥命令形态 `fr --profile web`）与两项补充裁决（⑦样本页全 roster 面覆盖；⑧docs 基线先单独提交）。本需求锁定能力清单与安全/装配/协议面的不可减项；实现细节以附录 v3 §0–§10 为准，其 §11 端点/事件表（dsh 源码行号锚定）与 §12 W0–W6 分期是各切片合约的直接输入。

## Requirements

- [REQ-FR-WEB-1] HTTP 载体 MUST：`fr-web::httpd`（附录 §3）阻塞式 HTTP/1.1 + RFC6455 载体栈（httparse/chunked_transfer/tungstenite 同步内核/rustls/flate2，手写只留 accept 循环、线程池、keep-alive/派发、路由双表、响应头拼装、`Expect: 100-continue` 应答）；路由双表 exact/prefix（最长前缀胜出、重复 `(kind,path)` 注册即错误）、fallback 单席位、upgrade 注册表精确路径（未注册路径 upgrade 直接销毁 socket）；index 注入表（activation 序收集 global/script/script-src/script-preload/style/html + placement head/body、raw html→html tap 序、`<base href="./">` 由 static 追加、尾部 `__FR_BOOT_READY__` settle 脚本）；gzip（web profile 行固定 `gzip/1/1024`；content-range 与 text/event-stream 不压、multipart/form-data 强制可压、`Accept-Encoding` 协商 `gzip|identity`）；bind 校验拒绝域名与通配地址（0.0.0.0/::/IPv4-mapped any，文案 `webserver: host "<value>" is an unspecified (wildcard) address, which is not supported: binding every interface would expose remote code execution to the network; bind one concrete IPv4 or IPv6 address of a local interface instead`）、`::0.0.0.1` 十六进制尾改写为 `::1` 后再解析、`%zone` 只属接口选择；TLS 材料激活前一次性读取（不可读/空文件/PEM 非法/密钥不配对 → 初始化拒绝 fail-closed，文案族 `webserver: cannot read tls.cert-file <path>: ...`；材料永不重读）；每请求兜底 handler 内失败单请求 400 不杀进程（headers 已发则 destroy）；默认监听 `127.0.0.1:3080`（port 0=OS 分配）。
- [REQ-FR-WEB-5] RPC 方法面与精确路由 MUST（附录 §8、§11.2–§11.5，fr-web-api 承载）：session namespace 19 方法（list/search/page/projections/follow stream/control stream/create/rename/fork/prompt/cancel/updateQueue/selectModel/modelCatalog/initializeDefaultModel/attachment/canOpenWorkspacePath/openWorkspacePath/workspacePathApplications；`session.fork` 迁移未完成 → `session/migration-required`、`cancel` 不丢 pending inbox、`session.list` 的 `cursor` 保留未用）；`commands.execute`（不是 `commands.run`）、`goals.*` 七方法、`userQuestions.answer`+`attachWait`、`fileReferences.list`、`skills.list`、`permissionPresets.catalog`；上传两路 `fileUploads.upload`（unary base64）+`POST /api/session/uploadFileBinary`（raw streaming，multipart/form-data 或原始字节）写 fr-attachment content-addressed 存储返回 staged receipt（由后续 prompt/execute 认领）；`/api/file`（path 必须非空绝对且无 NUL；`FS_NOT_FOUND`→404、`FS_NOT_REGULAR_FILE`/`FS_PERMISSION_DENIED`/`FS_SANDBOX_DENIED`→403、`FS_TOO_LARGE`→413、`FS_ABORTED`→499；HEAD 只回 Content-Length 与类型；`nosniff`+CSP `sandbox`）；`/api/session.export`（sessionId 必带非空、includeDescendants 可选、违规 400、依赖缺席 500 不回显宿主路径、未找到 404、活跃会话先 flush、ZIP 流式、条目=日志正文+`files/<prefix>/<digest>/<name>`+`media/<attachmentId>.<ext>`、文件名 `fr-session-<安全段(id)>.zip`、HEAD 取消 body）；deliverables 五路由 `/api/present.host|present.open|changes.summary|changes.open|changes.diff`；roster 12 namespace 按附录 §11.4 全量端点面（terminal/job/workspace/workspaceFiles/schedule/subagents/directoryPicker/messageFeedback/sessionFeedback/sessionReferenceResolver/officeToPdf/pluginManager/pluginInventory/pluginRegistryProbe）；`pluginManager` 的 install/remove/version-exemption 族按 PRD 19.2 条 26 返回 fr 结构化拒绝（不伪造 npm 安装能力）；binary 结果按 multipart 投影；HEAD 同路由同状态取消 body。
- [REQ-FR-WEB-6] 事件白名单与桥 MUST（附录 §11.8 全 28 条审计为准）：`approval/request` 与 `user-questions/request` 是 waterfall-only（fr-approval 当前 service answerer、fr-tools-builtin user-questions 需新增事件桥：answerer 请求经 `$events` 下发、等 `$events/result` 应答，fail-closed——应答链断裂 → `'unavailable'`）；`userQuestions.answer`（unary）+`attachWait`（stream）负责 continued 路径（超时 `ASK_TIMED_OUT` 同语义）；api-session/* 五事件、settings/document-updated、schedule/changed 由 fr 侧新发射；`llm/adapters-updated` 在 fr-llm 新增 emit（W3 钉测）或经用户裁决登记死源；死源/排除条目（agent-preset/selected 落地前、deepseek-account/*、cordis/*、permission-presets/catalog-changed、plugin-manager/*、plugin-market/changed）不写进客户端类型、不伪造发射。
- [REQ-FR-WEB-7] settings/credentials/llm/agentPresets 面 MUST（附录 §8.4）：`fr-settings` 新建（describe 返回命名空间/字段/版本；update/replace/mutate 带 `expectedRevision` 乐观并发；openSettingsDocument；`settings/document-updated` 写入后发射；命名空间覆盖 general/models/agent-loop/shell/subagent/web-search/session-log/plugins——具体清单 W3 合同定）；credentials describe(掩码)/set/unset；llm listProviders/listConfigurableProviders/remoteDiscoverModels；agentPresets（fr 无 preset 注册表时该 namespace 为死源如实、不写进 M5 验收）。
- [REQ-FR-WEB-9] 前端与验收 MUST（附录 §10、§13）：`web/` 工程 React 18 + Vite 6 + TypeScript（产物 `web/dist`、生产入口 `FR_WEB_DIST`）；组件真源=静态样本页（doc/appendix-web-sample/，DOM/令牌/几何逐值、样本不得引入 dsh 没有的交互语义、实现不得偏离样本几何与令牌）；传输客户端=fetch POST RPC+WS mux+恢复梯（500ms→1s→2s→4s→8s→10s 封顶持续、50–100% jitter、ready warn 3s 不取消、timeout 15s abort、`$events` 唯一 generation 源、ended/错误/非 ready 开场/畸形帧任一 → generation 失效重连）；前端构建走独立 `scripts/check-web.sh`（不折进 Rust check.sh）；Playwright e2e 覆盖 PRD 18.5 九项+roster 面+TLS 一次 https 会话+反代部署面；M5 验收=附录 §13 九条（完整 turn 流式、审批/提问 fail-closed 实测、与 headless 会话日志逐事件同型、安全面钉测全绿、settings 面、附件面、roster 面逐个、Playwright、四关全绿+code-review high 收口）。

## Scenarios

Rule: REQ-FR-WEB-1 — httpd 载体与硬化

场景: 通配地址拒绝
  假设 host 配置分别为 `0.0.0.0`、`::`、`::ffff:0.0.0.0`
  当 listener 初始化时
  那么 全部拒绝且文案逐字（`webserver: host "0.0.0.0" is an unspecified (wildcard) address, ...`）；域名 `example.com` 同样拒绝（not a concrete IPv4 or IPv6 address literal）

场景: IPv4-mapped 归一与 URL 形
  假设 host 分别为 `::ffff:127.0.0.1`、`::0.0.0.1`、`::1%eth0`
  当 解析并渲染 URL 行时
  那么 输出 `127.0.0.1`、`[::1]`、`[::1]`（zone 只属接口选择不进地址文本）；origin=协议+url-host+监听端口

场景: 路由双表与冲突
  假设 注册 exact `/api/file`、prefix `/api/`、再次注册 `(exact,/api/file)`、两家抢 fallback
  当 派发请求与装载时
  那么 `/api/file` 精确命中、`/api/other` 落 prefix、最长前缀胜出；重复注册与第二家 fallback 装载即错误；未注册路径的 WS upgrade 销毁 socket

场景: 协议硬化钉测族
  假设 客户端分别发送 CL+TE 冲突、重复 Content-Length、超长 header/请求行、HTTP/1.0 连接、慢速 header/body、pipelining 请求、`Expect: 100-continue` 大附件
  当 逐个送达时
  那么 冲突与超限拒绝/超时按钉测值；HTTP/1.0 按无 keep-alive 语义；pipelining 顺序应答；100-continue 先行 `100 Continue` 再收 body

场景: TLS 四败 fail-closed
  假设 tls.cert-file 分别为不可读路径、空文件、非法 PEM、与 key 不配对
  当 激活时
  那么 初始化拒绝且文案族 `webserver: cannot read tls.* <path>: ...`；合法材料永不重读（换证书=重载）；TLS 握手完成前不入关闭清场表

场景: gzip 协商与豁免
  假设 web profile 行（gzip/1/1024）下请求带 `Accept-Encoding: gzip` 与 `identity`，响应分别为普通 JSON、content-range、text/event-stream、multipart/form-data
  当 写响应时
  那么 普通且 ≥1024 字节压、content-range 与 event-stream 不压、multipart 强制可压；伪响应（无 socket）跳过

场景: 每请求兜底与静态分类
  假设 handler 内 panic/错误、请求 `/missing.png`（dist 内不存在）、`/../etc/passwd` 解码后越界、`.gz` 资产
  当 派发时
  那么 handler 失败单请求 400（headers 已发则 destroy）；ENOENT/EISDIR/ENOTDIR→404；traversal→403；`.gz`=application/gzip 自身字节绝不当 Content-Encoding；index 请求过 authorizeIndex 后才读字节，其余资产公开

Rule: REQ-FR-WEB-5 — 方法面与精确路由

场景: session 写面异常语义
  假设 `session.fork` 在迁移未完成的会话上、`session.cancel` 时有 pending inbox、`session.updateQueue` 打已开跑 occurrence、`session.prompt` 显式 resume
  当 调用时
  那么 fork → `session/migration-required`；cancel 不丢 pending inbox；updateQueue 只改仍 pending 的 occurrence；prompt resume 后采纳

场景: /api/file 状态码映射
  假设 path 分别为相对路径、含 NUL、不存在、目录、无权限、超帽、handler 中止
  当 GET/HEAD 时
  那么 非法 path 400；映射 404/403/403/413/499 逐字；HEAD 只回 Content-Length 与类型；响应带 `nosniff`+CSP `sandbox`

场景: /api/session.export 形状
  假设 GET 分别缺 sessionId、sessionId 非空但会话不存在、依赖缺席、活跃会话、includeDescendants=true
  当 请求时
  那么 缺参 400；未找到 404；依赖缺席 500 且不回显宿主路径；活跃会话先 flush 再导出；ZIP 条目=日志正文+`files/<prefix>/<digest>/<name>`+`media/<attachmentId>.<ext>`、文件名 `fr-session-<安全段(id)>.zip`；HEAD 同状态取消 body

场景: 上传两路与 receipt 认领
  假设 `fileUploads.upload` 收 base64 载荷、`POST /api/session/uploadFileBinary` 收 multipart 与原始字节两形、随后 `session.prompt` 认领 staged receipt
  当 上传与认领时
  那么 两路都写 fr-attachment content-addressed 存储返回 receipt；receipt 不能直接当 `session.attachment` 入参（attachment 只读已入日志图片）；超帽 413（`/api` buffered 300 MiB、`/api/file` 单文件=图片上限）

场景: roster 端点面与结构化拒绝
  假设 `pluginManager.installBundle`、`removeBundle`、`setVersionExemption` 被调用；`terminal.attach`/`retain` 建立 stream；`workspaceFiles.read` 越界路径
  当 调用时
  那么 install 族返回 fr 结构化拒绝（PRD 19.2 条 26，不伪造安装能力）；terminal 字节走 stream 帧不混 RPC 信封；越界读被 fs 策略拒绝

Rule: REQ-FR-WEB-6 — 事件白名单与 fail-closed 桥

场景: approval waterfall 桥与 fail-closed
  假设 审批请求经 `$events` 下发后分别收到 `$events/result`（next/result/rejected 三形）、连接断开、应答超时
  当 桥结算时
  那么 三形 outcome 按校验函数结算；断链 → `'unavailable'`（唯一授予值 `'allowed-once'`，无持久 allow-list）；continued 提问超时 `ASK_TIMED_OUT` 同语义；`userQuestions.answer`（unary）+`attachWait`（stream）走 continued 路径

场景: 白名单死源不伪造
  假设 客户端订阅 `deepseek-account/*`、`cordis/*`、`plugin-manager/*`、`permission-presets/catalog-changed`、`plugin-market/changed`
  当 事件转发时
  那么 死源/排除条目不在 remote-events 类型面、不发射；`llm/adapters-updated` 按 W3 裁定（新增 emit 或登记死源）后如实；api-session/* 五条、settings/document-updated、schedule/changed 由 fr 侧真实发射

Rule: REQ-FR-WEB-7 — settings 面

场景: settings 乐观并发
  假设 `settings.update` 分别带正确 expectedRevision、过期 revision、缺 revision；`settings.mutate` 带 ops 数组
  当 调用时
  那么 正确=写入并 bump revision、写入后发射 `settings/document-updated`；过期=结构化冲突拒绝；`describe` 返回命名空间/字段/版本；`openSettingsDocument` 打开底层文档

Rule: REQ-FR-WEB-9 — 前端与恢复梯

场景: 恢复梯全数值
  假设 mux 连接分别在第 1/3/7 次失败后恢复、ready warn 3s 到、连接 15s 未 ready、收到 ended/畸形帧/非 ready 开场
  当 重连计时
  那么 退避 500ms→1s→2s→4s→8s→10s 封顶持续+50–100% jitter；warn 3s 只告警不取消；15s abort；四类失效任一 → generation 失效重连；`$events` 是唯一 generation 源

场景: 样本页契约
  假设 样本页新增面（plan/goal/fork/attach/slash/roster 全量）
  当 与 dsh 对位组件对照时
  那么 DOM 结构/令牌/几何逐值转写、不引入 dsh 没有的交互语义；`web/` 实现不得偏离样本几何与令牌；构建走独立 `scripts/check-web.sh`

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-SESSION
- REQ-FR-APPROVAL
- REQ-FR-CONFIG
- REQ-FR-SESSION-PROJECTIONS
- REQ-FR-CREDENTIALS

## Source Trace

- doc/prd.md#18.5: Web 能力清单级规格；详案附录先行评审后再动工
- doc/appendix-web-v3.md: 详案附录 v3 定稿（2026-11-22 用户评审通过；§0 范围不变式、§1 分工矩阵、§2 B 案架构、§3–§8 六域设计、§9 装配与 CLI、§10 前端、§11 端点/事件源码锚定表、§12 W0–W6 分期、§13 九条验收）
- doc/appendix-web-sample/: 静态样本页（组件真源，裁决③⑦）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/host/webserver、client/connection、api/gateway、api/remote-access、api/session-controller、api/settings-controller、packages/api/remotes/src/remote-events.ts:27-54（28 条白名单）等，附录 §1 分工矩阵逐行映射
- PRD 19.2 条 26（plugin install 结构化拒绝）、条 2（品牌替换面）
- confidence: high（附录 v3 定稿；端点/事件/装配/验收全部源码锚定）

## Open Questions

None.
