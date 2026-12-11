spec: task
name: "M5 W1-d fr-web-api exact routes（/api/file + session.export + deliverables + 载体 body-mode）"
tags: [requirements, web, api, w1d]
satisfies: [REQ-FR-WEB-API]
---

## Intent

M5 Web 入口的第五片（附录 v3 §8.2/§8.3/§12 W1-d）：把 `/api` 的精确 HTTP 路由落成真实现——`/api/file`（内联图片/文件读取与 400/403/404/413/499 状态族、三条基线安全头、HEAD 同头无体）、`/api/session.export`（会话 ZIP 导出与 400/404/500 状态族、HEAD 取消体）、deliverables 五路由（fr 无 native 打开器时的真实缺省应答），以及载体侧每路由 `body-mode` 声明制（buffered 双帽 413、streaming 逐块泵与 `connection: close`）。socket 属载体 `fr-web`（W1-a/W1-b/W1-c 判例），`/api` 请求在 fence+admit 之后派发；`fr-web-api` 只承载 exact 路由的字节语义。上传两路与 receipt 认领、RPC 方法注册表（session/commands/goals 等）属 W2。
<!-- lint-ack: output-mode-coverage — 本片是 HTTP 字节面（路由状态码/响应头/响应体），lint 把 `/api/file` 的“file”误读为 CLI 的 file-output 模式；可见输出由 file-route/export-route 两组场景逐条钉住，无 stdout/JSON/file-output 模式面 -->


## Decisions

- **两层职责（继承载体判例）**：载体 `fr-web` 持有 socket 与请求体读取；`fr-web-api` 只把一次已准入的请求映射为字节答复。exact 路由的注册走 `webServer`，而附录行表把 api 的静态 inject 钉为 `connection`/`typertGateway` + 领域服务——不新增 `webServer` 静态边。沿用 W1-b 已验证的惰性挂接：`fr-web` 在 ADOPT_FACTS（全部行 committed 之后）emit `web/api/attach`，并以 `grant(webServer → webApi)` 授出注册面；`fr-web-api` descriptor 的 `listen` 绑该事件，收到后逐条注册 exact 路由。`web/api/attach` 的 grant 报文由 `fr-web` 的 RPC 服务（`web/api/attach` 事件 ID）定义。
- **单次回复上限（dougong 事实）**：`DylibInvoke` 单次回复上限 16 MiB（`dougong-dylib` `MAX_OUTPUT_BYTES`；`fr_wire::outbound::MAX_REPLY_CAPACITY` 同值）。`/api/file`（图片上限 20 MiB）与 export ZIP（无界）都超限，因此答复文档可带**体流游标**：handler 答复 `{status, headers, body?: base64, bodyStream?: <chunkId>}`；载体写头后循环 `require(webApi#body-chunk, {chunkId})` 取 `{data, end}` 直写 socket，每块 ≤256 KiB（`BODY_CHUNK_BYTES`）。写失败或提前结束即 `require(webApi#cancel-body, {chunkId})` 释放游标并断连。这是 W1-c「载体持 socket、owner 按块应答」的同一形状，不引入第二通道。
- **`/api/file` 逐字移植 dsh `media-references.ts`**：`path` 缺失/空 → 400 `missing path`；含 NUL 或非绝对 → 400 `absolute path required`；`fs.resolve`（`{path}`）→ HEAD 走 `fs.stat`（`{target}` → `{info:{kind,size?}}`）、GET 走 `fs.readBytes`（`{target, max_bytes}` → `{bytes: base64}`）；上限 = `attachments#image-limits.maxImageBytes`（默认 20 MiB），端点不可达回落 `DEFAULT_MAX_IMAGE_BYTES`。fs 错误体 `{error:{code,message,name}}` 按 `code` 映射：`FS_NOT_FOUND`→404、`FS_NOT_REGULAR_FILE`/`FS_PERMISSION_DENIED`/`FS_SANDBOX_DENIED`→403、`FS_TOO_LARGE`→413、`FS_ABORTED`→499、其余→500，答复体为 `code` 文本。三条基线头恒带（`Cache-Control: private, no-store`、`X-Content-Type-Options: nosniff`、`Content-Security-Policy: sandbox; default-src 'none'`）。`Content-Type` 按目标显示路径的扩展名白名单（复用 `fr-web::static_files::content_type_for` 的判定：已知扩展名取 MIME，未知 `application/octet-stream`）；成功答复带 `Content-Length`（GET 为字节长度、HEAD 为 `stat.size`）。HEAD 与 GET 同状态同头、体空。
- **`/api/session.export` 逐字移植 dsh `session-log-export`**：`sessionId` 缺失/空、或 `includeDescendants` 存在却不属 `{true,false}` → 400 `missing or invalid sessionId query parameter`；依赖（`session-persistence`/`attachments`/`session-query`）任一不可达 → 500 `session log export is unavailable: missing session-query, session-persistence, or attachments service`（**不回显宿主路径**）；根日志读取失败 → 500 `session log export failed to read the stored log`（同样不回显错误详情）；读面回空 → 404 `session not found`。读面 = `session-persistence#persisted-export-text`（`{id}` → `{text}` 或 `{}`，canonical JSONL）；活跃会话先 `flush`（`session-persistence#session-flush`）。ZIP 用 `zip` crate 的流式 writer（`ZipWriter::new_stream` + `start_file`，成熟微依赖，不手写 ZIP 格式）；条目：根日志 `session.v4.jsonl`、`includeDescendants=true` 时每个后代 `subagents/<safe(id)>/session.v4.jsonl`（谱系来自 `session-query#observe` 的 header 与持久列表的 `parentSession` 折叠）、每个被日志引用的 `file` 块 `files/<digest 前 2>/<digest>/<safe name>`（字节来自 `attachments#read-file`）、每个 `image` 块 `media/<attachmentId>.<ext>`（来自 `attachments#read-image`）；文件名 `fr-session-<safe(id)>.zip`；安全段 = 非 `[A-Za-z0-9_-]` 逐字符替 `_`。响应头 `content-type: application/zip` + `content-disposition: attachment; filename="..."`。压缩级别取行配置 `fr-web-api.export-compression-level`（默认 6）。HEAD 与 GET 同状态同头、取消体。
- **deliverables 缺省应答（dsh 真实语义，非占位）**：`GET /api/present.host` → 200 JSON `{name: <hostname()>, available: false, fileManager: null}`（fr 无 native 打开器；宿主名取 `gethostname` 失败时回落 `localhost`）。`present.open`（GET/POST）与 `changes.open`（GET/POST）在桌面服务缺席时 → 409 `Host desktop unavailable.`；`changes.summary`（GET）与 `changes.diff`（GET）在变更摘要服务缺席时 → 404 `Change summary unavailable.`；坐标非法（缺 `sessionId`/`seq`，或 `seq`/`index` 存在但非安全整数）→ 400（逐字：`Invalid Presented file coordinates.` / `Invalid change summary coordinates.` / `Invalid file action.`）。W5 把这几条换成真服务读，W1-d 交付真实缺省应答，绝不伪造 native 打开或变更摘要。
- **载体 body-mode 声明制（`fr-web` 变更面）**：`fr-web` 的路由表把 `body-mode` 记在 `Route` 上（`Buffered`（默认）/`Streaming`）；`/api` 请求在读取任何体字节**之前**取该路由的声明（未命中 exact 路由按 `Buffered`）。`buffered` 走既有「`Content-Length` 预检 + 累计计数」双帽（上限取 `connection#limits.maxRequestBodyBytes`，`early_api_gate` 已实现预检；本片补累计计数臂），超帽 `413` + `connection: close`。`streaming` 逐块读体并 `require(webApi#body-chunk-in, {seq, chunk(base64), end})`，应答 `{ack, response?}`；若 `response` 在请求体读尽前到达，响应头加 `connection: close`。`/api/session.export` 与 `/api/file` 声明 `buffered`——W1-d 为 `streaming` 模式加通用探点钉测（非具体上传语义）。
- **装配与线程纪律**：`fr-web-api` 无自有线程；体流游标表在 `teardown` 前清空（每个未完成游标丢弃）。未知方法 fail-loud（`STATUS_FAILED` + `{"error":...}` 体）。descriptor 静态 inject 保持附录 §9.1 行表（`connection`/`typertGateway` + 领域服务 `fs`/`attachments`/`session-persistence`/`session-query`），不新增 `webServer` 静态边。
- **测试替身**：`fr-web-api` 的字节语义（`/api/file` 状态映射、MIME 选择、安全段归一、export 参数校验、deliverables 缺省态、ZIP 条目命名）为纯函数或纯状态机，直取单测；跨面用「真请求文档 + 假 invoker」（real-setup + fake-vtable 判例）。载体 body-mode 用真监听器 + 假端点钉测。端到端握手（真装 web profile 后 `/api/file` 与 `/api/session.export` 各走一次）在 `crates/fr/tests/web_entry.rs` 补一条真装探点。

## Boundaries

### Allowed Changes
- crates/fr-web-api/**
- crates/fr-web/**
- crates/fr-changes/**（P2 TUI `/changes`：webApi grant 改为可选探针，web bundle 行序仍保证 grant）
- crates/fr-wire/**
- crates/fr-schema/**
- crates/fr/**
- doc/prd.md
- Cargo.toml
- Cargo.lock
- doc/catalog/config-catalog.md
- doc/requirements-intake.md
- doc/coverage-audit.md
- knowledge/requirements/req-fr-web-web-m5-httpd-rpc.md
- knowledge/requirements/req-fr-web-api-web-rpc-exact-routes-m5-w1-d.md
- scripts/gen-config-catalog.py
- specs/generated/task-req-fr-web-w1d-api.spec.md
- .planning/**

### Forbidden
- 不得删除或削弱源需求条款
- 不得实现 RPC 方法注册表（session/commands/goals 等）或上传两路（`fileUploads.upload` / `/api/session/uploadFileBinary`）冒充本片完成
- 不得手写 ZIP 格式（用 `zip` crate 的流式 writer）
- 不得在 `fr-web-api` 内持有 socket 或复制一份载体的连接生命周期
- 不得给 `fr-web` 增加 descriptor 静态 inject，也不得给 `fr-web-api` 增加 `webServer` 静态边
- 不得伪造 native 打开或变更摘要（deliverables 缺席即如实结构化不可用）
- 不得改 `REQ-FR-WEB-API` 条款来让验证通过
- 不得放宽既有断言或 lint 配置
- 任何领域 crate 不得依赖入口 crate

## Completion Criteria

Rule: file-route — `/api/file` 状态族与响应头

Scenario: path 校验三拒
  Test:
    Package: fr-web-api
    Filter: file_route_rejects_missing_null_and_relative_paths
  层级: unit
  替身: 纯查询参数解析
  假设 查询分别为缺 `path`、`path=`、`path=/a%00b`、`path=rel/x`
  当 解析
  那么 缺/空 → 400 `missing path`；含 NUL 与非绝对 → 400 `absolute path required`

Scenario: fs 错误码到状态映射
  Test:
    Package: fr-web-api
    Filter: file_route_maps_fs_error_codes_to_statuses
  层级: unit
  替身: 纯映射函数
  假设 fs 错误码分别为 `FS_NOT_FOUND`、`FS_NOT_REGULAR_FILE`、`FS_PERMISSION_DENIED`、`FS_SANDBOX_DENIED`、`FS_TOO_LARGE`、`FS_ABORTED`、`FS_IO_ERROR`
  当 映射
  那么 依次 404、403、403、403、413、499、500，答复体为 `code` 文本

Scenario: 成功响应头与 HEAD
  Test:
    Package: fr-web-api
    Filter: file_route_success_carries_security_headers_and_head_drops_body
  层级: unit
  替身: 脚本化 fs invoker
  假设 `a.png` 存在（1 KiB）、无扩展名文件存在
  当 GET 与 HEAD 时
  那么 GET 200 带 `content-type: image/png` + `content-length: 1024` + 三条基线安全头；HEAD 同状态同头但体空；无扩展名文件 `content-type: application/octet-stream`

Scenario: fs kind 归一小写
  Test:
    Package: fr-web-api
    Filter: kind_normalizes_the_pascal_case_wire_word
  层级: unit
  替身: 纯函数
  假设 fs 面 stat 回复的 `kind` 分别为 `File`、`Directory`、缺失
  当 归一化
  那么 得 `file`、`directory`、`other`（`handle_file` 以 `file` 判真文件；不归一则真文件 HEAD 会误判 403）

Scenario: 超帽文件 413
  Test:
    Package: fr-web-api
    Filter: file_route_reports_too_large_with_the_cap
  层级: unit
  替身: 脚本化 fs invoker 答 `FS_TOO_LARGE`
  假设 目标超过图片上限
  当 GET 时
  那么 413 `FS_TOO_LARGE`，答复体不回显路径

Rule: export-route — `/api/session.export` 状态族与 ZIP

Scenario: 参数校验 400
  Test:
    Package: fr-web-api
    Filter: export_route_rejects_bad_parameters
  层级: unit
  替身: 纯查询参数解析
  假设 `sessionId` 缺失/空、`includeDescendants` 为 `yes`/`1`
  当 解析
  那么 400 `missing or invalid sessionId query parameter`

Scenario: 依赖缺席与读取失败 500 不回显
  Test:
    Package: fr-web-api
    Filter: export_route_answers_500_without_host_paths
  层级: unit
  替身: 脚本化 invoker（缺席/失败）
  假设 session-persistence/attachments/session-query 任一不可达；另一次根日志读取失败
  当 GET 时
  那么 500，答复体等于 `session log export is unavailable: ...` 或 `session log export failed to read the stored log`，且不含 `/`、含宿主路径片段

Scenario: 会话未找到 404
  Test:
    Package: fr-web-api
    Filter: export_route_answers_404_for_absent_session
  层级: unit
  替身: 脚本化 invoker 答空读面
  假设 `sessionId` 非空但读面回空
  当 GET 时
  那么 404 `session not found`

Scenario: 安全段归一
  Test:
    Package: fr-web-api
    Filter: safe_session_segment_normalizes_unsafe_characters
  层级: unit
  替身: 纯函数
  假设 sessionId 为 `a/../b:c`
  当 生成文件名
  那么 得 `fr-session-a____b_c.zip`（`.` 也被替换）

Scenario: ZIP 条目与文件名
  Test:
    Package: fr-web-api
    Filter: export_zip_carries_log_descendants_files_and_media
  层级: unit
  替身: 脚本化 invoker（日志含 file/image 块 + 一个后代）
  假设 includeDescendants=true 且日志引用一 file 与一 image
  当 生成 ZIP
  那么 条目名集合恰含 `session.v4.jsonl`、`subagents/<safe>/session.v4.jsonl`、`files/<2>/<digest>/<safe>`、`media/<id>.png`；`content-disposition` 文件名 `fr-session-<safe>.zip`

Scenario: HEAD 取消体
  Test:
    Package: fr-web-api
    Filter: export_route_head_keeps_headers_and_drops_body
  层级: unit
  替身: 脚本化 invoker
  假设 有效 sessionId 且会话存在
  当 HEAD 时
  那么 与 GET 同状态同头（含 `content-type: application/zip` 与 `content-disposition`），答复体空

Rule: deliverables — 五路由缺省应答

Scenario: present.host 缺省应答
  Test:
    Package: fr-web-api
    Filter: present_host_reports_unavailable_without_native_opener
  层级: unit
  替身: 纯函数
  假设 fr 无 native 打开器
  当 GET `/api/present.host`
  那么 200 JSON `{name:<宿主名>, available:false, fileManager:null}`

Scenario: 桌面与摘要缺席的结构化不可用
  Test:
    Package: fr-web-api
    Filter: desktop_and_summary_routes_answer_structured_unavailability
  层级: unit
  替身: 纯函数
  假设 present.open/changes.open 在桌面不可用、changes.summary/changes.diff 在摘要缺席
  当 GET/POST 时
  那么 前者 409 `Host desktop unavailable.`；后两者 404 `Change summary unavailable.`

Scenario: 坐标非法 400
  Test:
    Package: fr-web-api
    Filter: deliverables_reject_invalid_coordinates
  层级: unit
  替身: 纯查询参数解析
  假设 present.open 缺 sessionId、seq 非安全整数、changes.summary 缺 seq
  当 解析
  那么 400（`Invalid Presented file coordinates.` / `Invalid change summary coordinates.`）

Rule: body-mode — 载体每路由声明制

Scenario: buffered 双帽都判 413
  Test:
    Package: fr-web
    Filter: buffered_route_dual_cap_answers_413_and_closes
  层级: integration
  替身: 真监听 + 假 connection 端点
  假设 buffered 路由上限 8 字节；请求甲声明 `Content-Length: 9`、请求乙 chunked 累计 9 字节
  当 受理
  那么 两者 413 且响应带 `connection: close`

Scenario: streaming 未读尽即加 connection close
  Test:
    Package: fr-web
    Filter: streaming_route_marks_connection_close_when_response_starts_early
  层级: integration
  替身: 真监听 + 假端点
  假设 streaming 路由在请求体读尽前开始响应、另一例读尽后响应
  当 组装响应头
  那么 前者注入 `connection: close`；后者不注入

Scenario: 每路由声明先于读体
  Test:
    Package: fr-web
    Filter: body_mode_is_read_before_any_body_byte
  层级: integration
  替身: 真监听 + 记录型端点
  假设 同一 `/api` 下 buffered 与 streaming 两条路由
  当 受理请求
  那么 受理前已取到该路由的声明（streaming 逐块泵、buffered 双帽），未命中默认 buffered

Rule: assembly — 装配与分块拉取

Scenario: 惰性挂接后注册路由
  Test:
    Package: fr-web-api
    Filter: attach_event_registers_exact_routes_without_a_webserver_static_edge
  层级: unit
  替身: 记录型 webServer 端点
  假设 descriptor 静态 inject 不含 webServer；收到 `web/api/attach`
  当 挂接
  那么 逐条注册 `/api/file`、`/api/session.export` 与五条 deliverables；descriptor inject 仍不含 `webServer`

Scenario: 大体积响应分块拉取
  Test:
    Package: fr-web
    Filter: large_reply_uses_a_chunked_body_cursor
  层级: integration
  替身: 真监听 + 脚本化 webApi 端点
  假设 handler 答复带 `bodyStream` 游标且体 > 单块
  当 载体写响应
  那么 头先写、体按 `body-chunk` 多块拉取（每块 ≤256 KiB）拼接后与源字节逐字节相等；中途断连触发 `cancel-body`

Scenario: 早拒不断连复用
  Test:
    Package: fr-web
    Filter: an_early_api_refusal_destroys_the_connection
  层级: integration
  替身: 真监听 + 假 connection 端点
  假设 `/api` 请求在 admit 预检即被 413 拒（请求体一个字节未读）
  当 载体答复
  那么 答复后销毁该连接（不 `continue` keep-alive），避免未读体字节使下一请求 framing 失步

## Out of Scope

- RPC 方法注册表（session/commands/goals/userQuestions/skills/fileReferences）与业务派发桥（W2）
- 上传两路（`fileUploads.upload` + `/api/session/uploadFileBinary`）、分块存储面与 receipt 认领（W2）
- deliverables 的真服务读（settings/workspace/changes 真摘要）——W5 接入；W1-d 只交付真实缺省应答
- `session.control`/`session.follow` 等 stream 端点（W2）
- roster 12 namespace（W3–W5）
