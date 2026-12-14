---
kind: requirement
id: REQ-FR-WEB-API
title: "Web RPC 适配层 exact routes（M5 W1-d 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, api]
---

## Problem

Web RPC 适配层的精确 HTTP 路由面（附录 v3 §8.2/§8.3/§12 W1-d）：`/api/file`（内联图片/文件读取，状态族 400/403/404/413/499）、`/api/session.export`（会话 ZIP 导出，400/404/500 + HEAD）、deliverables 五路由（`present.host`/`present.open`/`changes.summary`/`changes.open`/`changes.diff`，fr 无 native 时的真实缺省应答）、以及载体侧每路由 `body-mode` 声明制（buffered 双帽 413、streaming 逐块泵与响应侧断连）。socket 属载体 `fr-web`（W1-a/W1-b/W1-c 判例），路由在 `/api` fence+admit 之后派发；`fr-web-api` 只承载 exact 路由的字节语义，不持有 socket。上传两路（`fileUploads.upload` + `/api/session/uploadFileBinary`）与 receipt 认领属 W2（附录 §12 W2「上传链」整段，2026-11-23 用户裁决），W1-d 只交付载体的 streaming body-mode 机制。RPC 方法注册表（session/commands/goals 等）属 W2；本需求是 `REQ-FR-WEB` 的 API 适配切片——拆出为独立需求，使 W1-d 合同恰好对应一个就绪工作单元，其合同为 `task-req-fr-web-w1d-api.spec.md`。

## Requirements

- [REQ-FR-WEB-API-1] `/api/file` MUST（附录 §8.2，fr-web-api 承载；dsh `media-references.ts` 逐字）：`path` 查询参数缺失或空 → 400 `missing path`；含 NUL 或非绝对路径 → 400 `absolute path required`；`fs.resolve` 后 HEAD 走 `fs.stat`、GET 走 `fs.readBytes`（上限=图片上限 `maxImageBytes`，取自 `attachments#image-limits`）；fs 错误码映射 `FS_NOT_FOUND`→404、`FS_NOT_REGULAR_FILE`/`FS_PERMISSION_DENIED`/`FS_SANDBOX_DENIED`→403、`FS_TOO_LARGE`→413、`FS_ABORTED`→499、其余→500；响应对所有状态恒带 `Cache-Control: private, no-store`、`X-Content-Type-Options: nosniff`、`Content-Security-Policy: sandbox; default-src 'none'`；成功响应带 `Content-Type`（按目标显示路径的扩展名白名单，未知=`application/octet-stream`）与 `Content-Length`；HEAD 与 GET 同状态同头但无 body。
- [REQ-FR-WEB-API-2] `/api/session.export` MUST（附录 §8.2，dsh `session-log-export` 逐字）：`sessionId` 缺失或空、或 `includeDescendants` 存在却不属 `{true,false}` → 400；`session-persistence`/`attachments`/`session-query` 任一依赖缺席 → 500（**响应文本绝不回显宿主路径**）；根日志读取失败（flush/open/read 任一）→ 500（同样不回显错误详情）；会话不存在 → 404；活跃会话先 `flush` 再读；ZIP 条目 = 根日志正文（canonical JSONL，名 `session.v4.jsonl`）+ `includeDescendants=true` 时每个后代 `subagents/<安全段(id)>/session.v4.jsonl` + 每个被日志引用的文件 `files/<digest 前 2>/<digest>/<safe name>` + 每个被引用的图片 `media/<attachmentId>.<ext>`；文件名 `fr-session-<安全段(id)>.zip`（安全段=非 `[A-Za-z0-9_-]` 逐字符替 `_`）；响应头 `content-type: application/zip` + `content-disposition: attachment; filename="..."`；HEAD 与 GET 同状态同头但取消 body；压缩级别取行配置 `export-compression-level`（默认 6）。
- [REQ-FR-WEB-API-3] deliverables 五路由 MUST（附录 §8.2/§8.5；W1-d 交付真实缺省应答，W5 接真服务）：`GET /api/present.host` → `{name: <宿主名>, available: false, fileManager: null}`（fr 无 native 打开器时）；`present.open`（GET/POST）、`changes.open`（GET/POST）、`changes.diff`（GET）、`changes.summary`（GET）在摘要/桌面服务缺席时答结构化不可用——`present.open`/`changes.open` 桌面不可用 409 `Host desktop unavailable.`、`changes.summary`/`changes.diff` 摘要缺席 404 `Change summary unavailable.`；坐标非法（缺 `sessionId`/`seq` 或非安全整数）→ 400；任何路径不得伪造 native 打开或伪造变更摘要。
- [REQ-FR-WEB-API-4] 载体 body-mode 机制 MUST（附录 §4.4，fr-web 承载）：`/api` 下每条 exact 路由装载时声明 `buffered` 或 `streaming`，载体在读取任何请求体**之前**读声明；`buffered` 走「Content-Length 预检 + 累计计数」双帽（上限=`connection#limits.maxRequestBodyBytes`，默认 300 MiB），超帽 `413` 且响应带 `connection: close`；`streaming` 逐块交 handler 端点（帧 `{seq, chunk(base64), end}`，应答 `{ack, response?}`）——响应在请求体读尽前开始则响应头加 `connection: close`。`/api/session.export` 与 `/api/file` 声明 `buffered`；上传路由（W2）声明 `streaming`。本切片以通用探点钉测两模式与 413 双帽，不交付任何具体上传语义。
- [REQ-FR-WEB-API-5] 装配与线程纪律 MUST：`fr-web-api` 经 `fr-web` 在 ADOPT_FACTS 之后 emit 的 `web/api/attach` 事件（`fr-web` 同时以 `grant(webServer→webApi)` 授出注册面）拿到 `webServer` 端点的调用权，随后逐条注册 exact 路由；descriptor 静态 inject 集合保持附录 §9.1 行表（`connection`/`typertGateway` + 领域服务 fs/attachments/session-persistence），不新增 `webServer` 静态边（惰性挂接，沿用 W1-b/W1-c 判例）。`fr-web-api` 无自有线程；`teardown` 前清空体流游标表；未知方法 fail-loud（`STATUS_FAILED` + JSON error 体）。大体积响应用「头先写、体分块拉取」（每块 ≤256 KiB，`body-chunk` 端点游标）绕开单次 dylib 回复 16 MiB 上限，写失败即 `cancel-body` 并断连。

## Scenarios

Rule: REQ-FR-WEB-API-1 — /api/file

场景: path 校验三拒
  假设 请求分别缺 `path`、`path=`、`path` 含 NUL、`path` 为相对路径
  当 GET 时
  那么 缺/空 → 400 `missing path`；NUL 与非绝对 → 400 `absolute path required`

场景: fs 错误码到状态映射
  假设 fs 面分别返回 `FS_NOT_FOUND`、`FS_NOT_REGULAR_FILE`、`FS_PERMISSION_DENIED`、`FS_SANDBOX_DENIED`、`FS_TOO_LARGE`、`FS_ABORTED`、其它
  当 GET 时
  那么 依次 404、403、403、403、413、499、500，文案为错误 `code`

场景: 成功响应头与 HEAD
  假设 存在一个 1 KiB 的 `a.png` 与一个无扩展名文件
  当 GET 与 HEAD 时
  那么 GET 200 带 `content-type: image/png` + `content-length: 1024` + 三条基线安全头；HEAD 同状态同头但 body 空；无扩展名文件 `content-type: application/octet-stream`

场景: 超帽文件 413
  假设 目标文件大小超过图片上限
  当 GET 时
  那么 413 `FS_TOO_LARGE`（fs 面 readBytes 带上限触发，不回显路径）

Rule: REQ-FR-WEB-API-2 — /api/session.export

场景: 参数校验 400
  假设 `sessionId` 缺失或空、`includeDescendants` 为 `yes` 或 `1`
  当 GET 时
  那么 400，文案 `missing or invalid sessionId query parameter`

场景: 依赖缺席与读取失败 500 不回显
  假设 `session-persistence`/`attachments`/`session-query` 任一缺席；另一次根日志读取失败
  当 GET 时
  那么 500，文案不含绝对路径与内部错误文本（依赖缺席 `session log export is unavailable: ...`、读取失败 `session log export failed to read the stored log`）

场景: 会话未找到 404
  假设 `sessionId` 非空但存储无该会话
  当 GET 时
  那么 404 `session not found`

场景: ZIP 条目与文件名
  假设 会话含一个 file 块与一个 image 块，`includeDescendants=true` 且有后代
  当 GET 时
  那么 条目含根 `session.v4.jsonl`、每个后代 `subagents/<安全段>/session.v4.jsonl`、`files/<digest前2>/<digest>/<safe>`、`media/<id>.<ext>`；`content-disposition` 文件名 `fr-session-<安全段>.zip`；HEAD 取消 body

场景: 安全段归一
  假设 sessionId 为 `a/../b:c`
  当 生成文件名
  那么 非 `[A-Za-z0-9_-]` 逐字符替 `_`，得 `fr-session-a_.._b_c.zip`

Rule: REQ-FR-WEB-API-3 — deliverables

场景: present.host 缺省应答
  假设 fr 无 native 打开器
  当 GET `/api/present.host`
  那么 200 JSON `{name:<宿主名>, available:false, fileManager:null}`

场景: 桌面与摘要缺席的结构化不可用
  假设 `present.open`/`changes.open` 在桌面不可用时调用、`changes.summary`/`changes.diff` 在摘要缺席时调用
  当 GET/POST 时
  那么 前者 409 `Host desktop unavailable.`；后两者 404 `Change summary unavailable.`

场景: 坐标非法 400
  假设 `present.open` 缺 `sessionId`、`seq` 非安全整数、`changes.summary` 缺 `seq`
  当 GET 时
  那么 400（不回显内部错误）

Rule: REQ-FR-WEB-API-4 — 载体 body-mode

场景: buffered 双帽都判 413
  假设 buffered 路由上限 8 字节；请求甲声明 `Content-Length: 9`、请求乙无声明但累计到达 9 字节
  当 判定
  那么 两者 413 且响应带 `connection: close`

场景: streaming 未读尽即加 connection close
  假设 streaming 路由在请求体读尽前开始响应、另一例读尽后响应
  当 组装响应头
  那么 前者注入 `connection: close`；后者不注入

场景: 每路由声明先于读体
  假设 同一 `/api` 下 buffered 与 streaming 两条路由
  当 载体受理请求
  那么 受理前已取到该路由的声明（streaming 走逐块泵、buffered 走双帽读体），声明缺席默认 buffered

Rule: REQ-FR-WEB-API-5 — 装配与线程纪律

场景: 惰性挂接后注册路由
  假设 `fr-web` 在 ADOPT_FACTS 后 emit `web/api/attach` 并 grant `webServer`
  当 `fr-web-api` 收到事件
  那么 它逐条注册 exact 路由；descriptor 静态 inject 不含 `webServer`

场景: 大体积响应分块拉取
  假设 一次 `/api/file` 响应体超过单次 dylib 回复上限
  当 载体写响应
  那么 头先写、体按 `body-chunk` 游标多块拉取（每块 ≤256 KiB），每块仍是合法 dylib 回复；写失败即 `cancel-body`

## Dependencies

- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §8.2（精确路由表与状态族）、§8.3（`/api/file` 帽）、§4.4（bridge body-mode）、§9.1（fr-web-api 装配行）、§12 W1-d
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/session-controller/src/media-references.ts、packages/session-query/session-log-export/src/{index,archive,routes}.ts、packages/client/ui-deliverables/src/{presented,present-open,changes}.ts、packages/client/connection/src/rpc-host.ts:207-232
- 拆出于 REQ-FR-WEB（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；上传路由整段归 W2（用户裁决 2026-11-23）
- confidence: high（附录 v3 定稿；dsh 路由面逐函数锚定；16 MiB 单回复上限为 dougong 源码实证）
