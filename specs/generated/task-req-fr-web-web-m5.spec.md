spec: task
name: "Web 入口（M5）"
tags: [requirements, generated-draft, web, entry]
satisfies: [REQ-FR-WEB]
---

## Intent

Web 是第五入口（M5，能力清单级）。PRD 18.5 明确：动工前另出详案附录并评审；详案附录 v3（doc/appendix-web-v3.md，2026-11-22）已经用户评审通过并定稿为 M5 实现真源——用户六项裁决（①B 案分层装配；②dsh web roster 全量移植；③前端组件真源=静态样本页；④新建 settings 服务；⑤附件上传必做；⑥命令形态 `fr --profile web`）与两项补充裁决（⑦样本页全 roster 面覆盖；⑧docs 基线先单独提交）。本需求锁定能力清单与安全/装配/协议面的不可减项；实现细节以附录 v3 §0–§10 为准，其 §11 端点/事件表（dsh 源码行号锚定）与 §12 W0–W6 分期是各切片合约的直接输入。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- HTTP 载体 MUST：`fr-web::httpd`（附录 §3）阻塞式 HTTP/1.1 + RFC6455 载体栈（httparse/chunked_transfer/tungstenite 同步内核/rustls/flate2，手写只留 accept 循环、线程池、keep-alive/派发、路由双表、响应头拼装、`Expect: 100-continue` 应答）；路由双表 exact/prefix（最长前缀胜出、重复 `(kind,path)` 注册即错误）、fallback 单席位、upgrade 注册表精确路径（未注册路径 upgrade 直接销毁 socket）；index 注入表（activation 序收集 global/script/script-src/script-preload/style/html + placement head/body、raw html→html tap 序、`<base href="./">` 由 static 追加、尾部 `__FR_BOOT_READY__` settle 脚本）；gzip（web profile 行固定 `gzip/1/1024`；content-range 与 text/event-stream 不压、multipart/form-data 强制可压、`Accept-Encoding` 协商 `gzip|identity`）；bind 校验拒绝域名与通配地址（0.0.0.0/::/IPv4-mapped any，文案 `webserver: host "<value>" is an unspecified (wildcard) address, which is not supported: binding every interface would expose remote code execution to the network; bind one concrete IPv4 or IPv6 address of a local interface instead`）、`::0.0.0.1` 十六进制尾改写为 `::1` 后再解析、`%zone` 只属接口选择；TLS 材料激活前一次性读取（不可读/空文件/PEM 非法/密钥不配对 → 初始化拒绝 fail-closed，文案族 `webserver: cannot read tls.cert-file <path>: ...`；材料永不重读）；每请求兜底 handler 内失败单请求 400 不杀进程（headers 已发则 destroy）；默认监听 `127.0.0.1:3080`（port 0=OS 分配）。
- connection 安全面 MUST（附录 §4，fr-web-connection 承载）：trust fence 每请求先过（Host 三选一=loopback 主机名/等于 listener bind IP 字面量任意端口/命中 `trusted-hosts` 精确 `host:port`；条目必须经受 WHATWG 规范形解析不变——path/userinfo/空白/悬挂冒号/零填充端口/非规范拼写（`0x7f.0.0.1`、百分号编码、不 bracket 的 IPv6）一律装载期拒绝 fail-loud；`Origin` 存在必须与 Host 同 authority、按 Origin scheme 解析、WHATWG 默认端口归一、`sec-fetch-site: cross-site` 拒、`Origin: null` 拒；失败 403 与「信任但未认证」401 两通道分离）；auth=进程启动铸造随机 launch token（`?token=` 仅收 `GET /` 与 `/connect` 两处、拒绝 Authorization 头通道、非根路径 index 不收 token）、`GET /` 带 token → 写 HMAC-SHA256（32 字节密钥、base64url、timing-safe 比较）签名 cookie 后 **303** 到干净 `./`、cookie 属性 host-only/`Path=/`/`HttpOnly`/`SameSite=Strict`/HTTPS 时 `Secure`（只看接住请求的 listener 协议）、默认 30 天（`cookie-max-age-days`）、cookie 名与签名 audience 均含 scheme（HTTP cookie 认证不了同 host:port 的 TLS listener）、payload v1（浏览器）/v2（API 加 PeerId）分道、密钥=credentials 存储 `web-connection/browser-session` 记录；Peer=principal+`interactions: 'answer'|'none'`（缺省 answer、非页面 API caller 默认 none、非法/重复声明 400）+abort signal+唯一 UUID、`GET /connect?token=...&interactions=...` **302** 返回 `./api/remote.mux`+签名 API cookie、一个 API socket 持清场权（重复挂接 409、关闭即移除 Peer、此后该 cookie 的 HTTP 拒绝）、处置检查先于载荷读取（`gateway/peer-disposed` 四路同判）；bridge=`/api` 前缀每 exact 路由装载前声明 buffered/streaming（buffered 双帽 300 MiB → 413+`connection: close`；streaming 响应开始时请求未读完 → 响应头加 `connection: close`；断连检测挂响应侧 close+writableEnded；响应写出尊重背压）。
- gateway mux MUST（附录 §6.1，fr-web-gateway 承载）：WS `/api/remote.mux`；浏览器上行四型 `{type:'open',streamId,endpoint,payload}`/`{type:'item',streamId,value?}`/`{type:'end',streamId}`/`{type:'cancel',streamId}`、Host 下行三型 `{type:'item',streamId,value?}`/`{type:'error',streamId,error:{code,message,details}}`/`{type:'end',streamId}`，全部 JSON 文本帧（binary 帧 `close(1003,'text messages required')`；非 JSON/非法帧/重复 open `close(1008,'invalid Remote stream request')`）；每逻辑流独立可取消、downlink 完成即归还 uplink、已结束流的 item/end/cancel 静默丢弃；uplink 预算每流 `stream-inbox-bytes` 262144（整条 WS 文本帧 UTF-8 字节计），溢出 `gateway/uplink-overflow`、`end` 后 item `gateway/protocol`（均以 error 帧下发、socket 不断）；`$events` 内部端点 payload 必须恰为 `{args:{}}`（否则 `gateway/arguments-invalid`）、首帧 `{type:'ready',clientId,host:{home}}` 先于一切事件、下行 `{type:'emit',event,args}`/`{type:'waterfall',event,eventId,agentId,request}`/`{type:'cancel',eventId}`、`$events` 与 `$events/result` 都要求 `peer.interactions==='answer'`（否则 `gateway/interactions-forbidden`）、waterfall 应答 `{clientId,eventId,outcome:{kind:'next'}|{kind:'result',value?}|{kind:'rejected',error:{name,message,code?,details?}}}` 且校验函数逐字（parseRemoteEventResult）、回执必须来自持有该事件流的同一 Peer；心跳 Host 每 `websocket-heartbeat-interval-ms`（默认 2000）发 Ping、Pong/任一收帧/一次「先进本地发送缓冲再完成」的下行写算活动、`MAX_MISSED_HEARTBEATS=2`、第 2 次未响应后的下一 tick `terminate()`。
- schema gate 与 access MUST（附录 §6.2–§6.3、§7）：每 RPC 端点以 fr-schema 声明描述符、exact named args（收到对象按描述符白名单剔除未声明字段再逐字段 codec 校验；失败 `gateway/input-invalid` 带 field 路径）；`lookup:agent`/`lookup:session` 按 wire 的 `agentId`/`sessionId` 由 Host 解析（浏览器不传对象；SRC dev-fallback 臂不移植）；取消感知方法的 `signal` 由 mux 注入最后参数（非 wire 字段）；access decide 在 codec 解码后、lookup 解析前（拒绝的调用不激活任何 lookup；`action = "<namespace>/<method>"`；拒绝 → `remote-access/denied` details `{action,reason}`；owner 恒 allow、`remoteAccess/follow` 恒 allow）；fr-remote-access 单策略 per principal kind（二次注册即错误）、`bindings()` 每次决策重算不缓存、bindings/condition/explain 抛错 → `policy-failed`（同策略后续失败静默直至 invalidate）、资源解析三优先级（方法 resources reader > lookup 参数 provider 声明 > `typert.resources` 默认字段；无资源 → `global`；`global` 授权不外推；无效资源 → `resource-invalid` 不经 decide 直接拒）；事件帧动作名 `event:<name>` 按转发条目整帧决策（拒则对该流丢弃、payload 永不修剪）；`snapshotFor` baseline + `remoteAccess/follow` 流（仅 invalidate 与策略注册/移除后重算；owner baseline=`{type:'baseline',owner:true}`）；index 注入恒发 `__FR_REMOTE_ACCESS__` 全局行。
- RPC 方法面与精确路由 MUST（附录 §8、§11.2–§11.5，fr-web-api 承载）：session namespace 19 方法（list/search/page/projections/follow stream/control stream/create/rename/fork/prompt/cancel/updateQueue/selectModel/modelCatalog/initializeDefaultModel/attachment/canOpenWorkspacePath/openWorkspacePath/workspacePathApplications；`session.fork` 迁移未完成 → `session/migration-required`、`cancel` 不丢 pending inbox、`session.list` 的 `cursor` 保留未用）；`commands.execute`（不是 `commands.run`）、`goals.*` 七方法、`userQuestions.answer`+`attachWait`、`fileReferences.list`、`skills.list`、`permissionPresets.catalog`；上传两路 `fileUploads.upload`（unary base64）+`POST /api/session/uploadFileBinary`（raw streaming，multipart/form-data 或原始字节）写 fr-attachment content-addressed 存储返回 staged receipt（由后续 prompt/execute 认领）；`/api/file`（path 必须非空绝对且无 NUL；`FS_NOT_FOUND`→404、`FS_NOT_REGULAR_FILE`/`FS_PERMISSION_DENIED`/`FS_SANDBOX_DENIED`→403、`FS_TOO_LARGE`→413、`FS_ABORTED`→499；HEAD 只回 Content-Length 与类型；`nosniff`+CSP `sandbox`）；`/api/session.export`（sessionId 必带非空、includeDescendants 可选、违规 400、依赖缺席 500 不回显宿主路径、未找到 404、活跃会话先 flush、ZIP 流式、条目=日志正文+`files/<prefix>/<digest>/<name>`+`media/<attachmentId>.<ext>`、文件名 `fr-session-<安全段(id)>.zip`、HEAD 取消 body）；deliverables 五路由 `/api/present.host|present.open|changes.summary|changes.open|changes.diff`；roster 12 namespace 按附录 §11.4 全量端点面（terminal/job/workspace/workspaceFiles/schedule/subagents/directoryPicker/messageFeedback/sessionFeedback/sessionReferenceResolver/officeToPdf/pluginManager/pluginInventory/pluginRegistryProbe）；`pluginManager` 的 install/remove/version-exemption 族按 PRD 19.2 条 26 返回 fr 结构化拒绝（不伪造 npm 安装能力）；binary 结果按 multipart 投影；HEAD 同路由同状态取消 body。
- 事件白名单与桥 MUST（附录 §11.8 全 28 条审计为准）：`approval/request` 与 `user-questions/request` 是 waterfall-only（fr-approval 当前 service answerer、fr-tools-builtin user-questions 需新增事件桥：answerer 请求经 `$events` 下发、等 `$events/result` 应答，fail-closed——应答链断裂 → `'unavailable'`）；`userQuestions.answer`（unary）+`attachWait`（stream）负责 continued 路径（超时 `ASK_TIMED_OUT` 同语义）；api-session/* 五事件、settings/document-updated、schedule/changed 由 fr 侧新发射；`llm/adapters-updated` 在 fr-llm 新增 emit（W3 钉测）或经用户裁决登记死源；死源/排除条目（agent-preset/selected 落地前、deepseek-account/*、cordis/*、permission-presets/catalog-changed、plugin-manager/*、plugin-market/changed）不写进客户端类型、不伪造发射。
- settings/credentials/llm/agentPresets 面 MUST（附录 §8.4）：`fr-settings` 新建（describe 返回命名空间/字段/版本；update/replace/mutate 带 `expectedRevision` 乐观并发；openSettingsDocument；`settings/document-updated` 写入后发射；命名空间覆盖 general/models/agent-loop/shell/subagent/web-search/session-log/plugins——具体清单 W3 合同定）；credentials describe(掩码)/set/unset；llm listProviders/listConfigurableProviders/remoteDiscoverModels；agentPresets（fr 无 preset 注册表时该 namespace 为死源如实、不写进 M5 验收）。
- 装配与 CLI MUST（附录 §9，B 案）：12 crate 分层（`fr-web` 入口 cdylib provide webServer/webApp；`fr-web-connection` provide connection、descriptor 静态 inject 仅 credentials；`fr-web-gateway` provide typertGateway inject webServer/connection/remoteAccess；`fr-web-api` provide webApi marker inject connection/typertGateway+领域服务；`fr-remote-access`/`fr-settings`/`fr-workspace`/`fr-schedule`/`fr-agent-preset`/`fr-feedback`/`fr-office-to-pdf`/`fr-plugin-inventory` 为领域服务 cdylib）；`fr-web` 与 `fr-web-connection` 互消费用激活期 `ctx.inject` 惰性挂接（descriptor 无静态 inject 环，W0 装配探点钉死）；配置面按 crate 分开 kebab-case（fr-web：host/port/tls/compression/compression-level/compression-threshold-bytes/open-browser/print-url/public-url/surface-context；fr-web-connection：trusted-hosts/cookie-max-age-days/max-request-body-bytes/recovery 四键；fr-web-gateway：websocket-heartbeat-interval-ms/stream-inbox-bytes；fr-web-api：export-compression-level/upload-max-bytes）；web profile bundle 层 1 恒在、用户 patch 照常叠加；CLI 旗标 `--host <具体 IPv4/IPv6>`/`--port <0=OS 分配>`/`--tls-cert <file>`+`--tls-key <file>`（成对、只给一个=用法错误）/`--public-url <url>`/`--trusted-host <authority...>`（变参可重复）/`--no-open`；**没有 `fr web` 子命令、没有 `--no-print-url`**；`--public-url` 只管广告不给信任（ASCII 空白/控制字符拒、绝对 http(s)、query/fragment 拒、userinfo 拒、空 authority 拒、pathname 尾斜杠归一）；非 loopback 暴露警告只按 listener 协议判（明文 HTTP 非 loopback 即警告）；URL 行=Loader settle 后打印 `fr web: <authenticatedUrl>`；`FR_WEB_URL` bash 运行时变量；SSH 启动打印 URL 但抑制开浏览器。
- 前端与验收 MUST（附录 §10、§13）：`web/` 工程 React 18 + Vite 6 + TypeScript（产物 `web/dist`、生产入口 `FR_WEB_DIST`）；组件真源=静态样本页（doc/appendix-web-sample/，DOM/令牌/几何逐值、样本不得引入 dsh 没有的交互语义、实现不得偏离样本几何与令牌）；传输客户端=fetch POST RPC+WS mux+恢复梯（500ms→1s→2s→4s→8s→10s 封顶持续、50–100% jitter、ready warn 3s 不取消、timeout 15s abort、`$events` 唯一 generation 源、ended/错误/非 ready 开场/畸形帧任一 → generation 失效重连）；前端构建走独立 `scripts/check-web.sh`（不折进 Rust check.sh）；Playwright e2e 覆盖 PRD 18.5 九项+roster 面+TLS 一次 https 会话+反代部署面；M5 验收=附录 §13 九条（完整 turn 流式、审批/提问 fail-closed 实测、与 headless 会话日志逐事件同型、安全面钉测全绿、settings 面、附件面、roster 面逐个、Playwright、四关全绿+code-review high 收口）。

## Boundaries

### Allowed Changes
- src/**
- tests/**

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 通配地址拒绝
  Test: pending_req_fr_web_requirement
  假设 host 配置分别为 `0.0.0.0`、`::`、`::ffff:0.0.0.0`
  当 listener 初始化时
  那么 全部拒绝且文案逐字（`webserver: host "0.0.0.0" is an unspecified (wildcard) address, ...`）；域名 `example.com` 同样拒绝（not a concrete IPv4 or IPv6 address literal）

Scenario: IPv4-mapped 归一与 URL 形
  Test: pending_req_fr_web_ipv4_mapped_url
  假设 host 分别为 `::ffff:127.0.0.1`、`::0.0.0.1`、`::1%eth0`
  当 解析并渲染 URL 行时
  那么 输出 `127.0.0.1`、`[::1]`、`[::1]`（zone 只属接口选择不进地址文本）；origin=协议+url-host+监听端口

Scenario: 路由双表与冲突
  Test: pending_req_fr_web_requirement
  假设 注册 exact `/api/file`、prefix `/api/`、再次注册 `(exact,/api/file)`、两家抢 fallback
  当 派发请求与装载时
  那么 `/api/file` 精确命中、`/api/other` 落 prefix、最长前缀胜出；重复注册与第二家 fallback 装载即错误；未注册路径的 WS upgrade 销毁 socket

Scenario: 协议硬化钉测族
  Test: pending_req_fr_web_requirement
  假设 客户端分别发送 CL+TE 冲突、重复 Content-Length、超长 header/请求行、HTTP/1.0 连接、慢速 header/body、pipelining 请求、`Expect: 100-continue` 大附件
  当 逐个送达时
  那么 冲突与超限拒绝/超时按钉测值；HTTP/1.0 按无 keep-alive 语义；pipelining 顺序应答；100-continue 先行 `100 Continue` 再收 body

Scenario: TLS 四败 fail-closed
  Test: pending_req_fr_web_tls_fail_closed
  假设 tls.cert-file 分别为不可读路径、空文件、非法 PEM、与 key 不配对
  当 激活时
  那么 初始化拒绝且文案族 `webserver: cannot read tls.* <path>: ...`；合法材料永不重读（换证书=重载）；TLS 握手完成前不入关闭清场表

Scenario: gzip 协商与豁免
  Test: pending_req_fr_web_gzip
  假设 web profile 行（gzip/1/1024）下请求带 `Accept-Encoding: gzip` 与 `identity`，响应分别为普通 JSON、content-range、text/event-stream、multipart/form-data
  当 写响应时
  那么 普通且 ≥1024 字节压、content-range 与 event-stream 不压、multipart 强制可压；伪响应（无 socket）跳过

Scenario: 每请求兜底与静态分类
  Test: pending_req_fr_web_requirement
  假设 handler 内 panic/错误、请求 `/missing.png`（dist 内不存在）、`/../etc/passwd` 解码后越界、`.gz` 资产
  当 派发时
  那么 handler 失败单请求 400（headers 已发则 destroy）；ENOENT/EISDIR/ENOTDIR→404；traversal→403；`.gz`=application/gzip 自身字节绝不当 Content-Encoding；index 请求过 authorizeIndex 后才读字节，其余资产公开

Scenario: Host fence 三选一与 rebinding 防护
  Test: pending_req_fr_web_host_fence_rebinding
  假设 请求 Host 分别为 `localhost:3080`、`127.0.0.2:3080`、`[::1]:3080`、bind 字面量 `192.168.1.10:9000`、`evil.example:3080`
  当 过 fence 时
  那么 前四者过（loopback 四段判定/任意端口 bind 字面量）、`evil.example` 403；HTTP 下浏览器读请求不带 Origin 时 Host 是唯一信任锚

Scenario: trusted-hosts 规范形七拒
  Test: pending_req_fr_web_trusted_hosts
  假设 trusted-hosts 条目分别含 path、userinfo、空白、悬挂冒号、零填充端口、`0x7f.0.0.1`、不 bracket 的 IPv6
  当 装载时
  那么 全部装载期拒绝 fail-loud；`app.example`（无 port 通配）与 `app.example:8443`（精确）合法

Scenario: Origin/sec-fetch-site 通道
  Test: pending_req_fr_web_origin_sec_fetch_site
  假设 请求分别带同 authority Origin、异 authority Origin、`sec-fetch-site: cross-site`、`Origin: null`
  当 过 fence 时
  那么 仅同 authority 过（HTTPS 代理走 HTTP 上游时 Host 按 Origin scheme 解析、默认端口归一）；cross-site 与 null 拒 403；信任但未认证 401（两通道钉测分开）

Scenario: 启动令牌两处与 303
  Test: pending_req_fr_web_303
  假设 `?token=` 分别出现在 `GET /`、`/connect`、`GET /assets/app.js`、非根路径 index、Authorization 头
  当 请求时
  那么 仅前两处收；`GET /` 带 token 写签名 cookie 后 **303** 到干净 `./`（token 从地址栏消失）；其余拒绝通道；cookie 属性 host-only/Path=//HttpOnly/SameSite=Strict/HTTPS 时 Secure

Scenario: cookie 校验与 scheme 隔离
  Test: pending_req_fr_web_cookie_scheme
  假设 cookie 分别过期、缺失、畸形、authority 不符、由 HTTP listener 签发而请求打在同 host:port 的 TLS listener
  当 authorizeIndex 时
  那么 前四者 401；scheme 隔离臂同样 401（cookie 名与签名 audience 均含 scheme）；index 字节读取前完成认证

Scenario: /connect Peer 生命周期
  Test: pending_req_fr_web_connect_peer
  假设 API caller 分别以合法 token、无效 token、重复 interactions、同一 cookie 二次挂接、关闭 socket 后再用该 cookie 打 HTTP
  当 走 `/connect` 与后续请求时
  那么 合法=**302** `./api/remote.mux`+v2 API cookie；无效/重复声明 400；重复挂接 409；关闭即移除 Peer、此后该 cookie 拒绝；处置检查先于载荷读取（`gateway/peer-disposed` 在 unary/streams/$events/$events/result 四路同判）

Scenario: bridge 帽与断连
  Test: pending_req_fr_web_bridge
  假设 buffered 路由收 300 MiB+1 字节（Content-Length 预检与累计计数两臂）、streaming 路由响应开始时请求未读完、客户端在响应中途消失
  当 bridge 处理时
  那么 超帽 413+`connection: close`（双帽都钉）；streaming 响应头加 `connection: close` 并在完成后销毁请求侧；断连即 abort handler signal；响应写出尊重背压（写满等 drain、close 也解除等待）

Scenario: 上行四型与下行三型
  Test: pending_req_fr_web_requirement
  假设 浏览器依次发 open/item/end/cancel 四型与对 streamId 的重复 open
  当 mux 处理时
  那么 前四型按逻辑流转发（Host 侧只见 item/error/end 三型下行）；重复 open `close(1008,'invalid Remote stream request')`；binary 帧 `close(1003,'text messages required')`

Scenario: uplink 预算与静默丢弃
  Test: pending_req_fr_web_uplink
  假设 某流单帧 262145 UTF-8 字节（含 frame overhead）、`end` 后再发 item、已取消流后再发 cancel
  当 mux 计费时
  那么 溢出以 `gateway/uplink-overflow` error 帧失败（socket 不断）；`end` 后 item 以 `gateway/protocol` 失败；已结束/已取消流的后续帧静默丢弃

Scenario: $events 生命周期
  Test: pending_req_fr_web_events
  假设 客户端 open `$events`（payload 分别为 `{args:{}}`、`{args:{x:1}}`）、interactions=none 的 Peer open `$events`、waterfall 应答来自另一 Peer
  当 处理时
  那么 合法=首帧 `{type:'ready',clientId,host:{home}}` 先于一切事件、下行 emit/waterfall/cancel 帧；payload 非法 `gateway/arguments-invalid`；interactions 不足 `gateway/interactions-forbidden`；应答 Peer 不符拒绝；`$events/result` outcome 三形校验逐字（parseRemoteEventResult）

Scenario: 心跳断死
  Test: pending_req_fr_web_requirement
  假设 客户端对 Ping 分别回应 Pong、以数据帧代答、连续两间隔无任何活动
  当 心跳计时
  那么 Pong/收帧/一次「先进本地发送缓冲再完成」的下行写都重置活动计数；`MAX_MISSED_HEARTBEATS=2` 第 2 次未响应后的下一 tick `terminate()`；`websocket-heartbeat-interval-ms` 默认 2000 可配

Scenario: exact named args 与错误码
  Test: pending_req_fr_web_exact_named_args
  假设 调用分别携带未声明字段、缺必填、类型错、codec 可解码载荷
  当 schema gate 校验时
  那么 未声明字段剔除后派发；缺必填/类型错 `gateway/input-invalid` 带 field 路径；校验产物即派发入参；SRC dev-fallback 臂不存在

Scenario: access 时序与拒绝细节
  Test: pending_req_fr_web_access
  假设 非 owner 调用分别命中 allow 策略、deny 策略、无效资源、未解析 lookup
  当 gateway 派发时
  那么 decide 在 decode 后 lookup 前（deny 的调用不激活任何 lookup）；deny → `remote-access/denied` details `{action,reason}`；无效资源 → `resource-invalid` 不经 decide；owner 恒 allow、`remoteAccess/follow` 恒 allow（动作名 camelCase 逐字）

Scenario: bindings 时态与策略失败
  Test: pending_req_fr_web_bindings
  假设 策略 bindings() 首调抛错、随后再次决策、invalidate 后再决策；同一决策内两次 bindings()
  当 决策时
  那么 首错 → `policy-failed`（首失败日志）、同策略后续失败静默直至 invalidate；每次决策重算 bindings 不跨决策缓存（两次结果可不同）

Scenario: 快照与 follow 流
  Test: pending_req_fr_web_follow
  假设 owner 与非 owner 分别请求快照；策略 invalidate 时非 owner 有活 follow 流
  当 产生快照/事件时
  那么 owner baseline=`{type:'baseline',owner:true}`；非 owner=资源→可 allow 动作序集（`event:` 动作不入快照、空集无行）；follow 流=baseline+upsert/remove（仅 invalidate 与策略注册/移除后重算；signal 中止或服务卸载即终）

Scenario: 事件帧级决策与注入
  Test: pending_req_fr_web_requirement
  假设 转发条目 `event:approval/request`（waterfall）、`event:api-session/activity`（emit，resources=session）
  当 事件到达时
  那么 每事件按转发条目 reader 命名的资源整帧决策（拒则对该流丢弃、payload 永不修剪）；index 注入恒发 `__FR_REMOTE_ACCESS__` 全局行=owner baseline

Scenario: session 写面异常语义
  Test: pending_req_fr_web_session
  假设 `session.fork` 在迁移未完成的会话上、`session.cancel` 时有 pending inbox、`session.updateQueue` 打已开跑 occurrence、`session.prompt` 显式 resume
  当 调用时
  那么 fork → `session/migration-required`；cancel 不丢 pending inbox；updateQueue 只改仍 pending 的 occurrence；prompt resume 后采纳

Scenario: /api/file 状态码映射
  Test: pending_req_fr_web_api_file
  假设 path 分别为相对路径、含 NUL、不存在、目录、无权限、超帽、handler 中止
  当 GET/HEAD 时
  那么 非法 path 400；映射 404/403/403/413/499 逐字；HEAD 只回 Content-Length 与类型；响应带 `nosniff`+CSP `sandbox`

Scenario: /api/session.export 形状
  Test: pending_req_fr_web_api_session_export
  假设 GET 分别缺 sessionId、sessionId 非空但会话不存在、依赖缺席、活跃会话、includeDescendants=true
  当 请求时
  那么 缺参 400；未找到 404；依赖缺席 500 且不回显宿主路径；活跃会话先 flush 再导出；ZIP 条目=日志正文+`files/<prefix>/<digest>/<name>`+`media/<attachmentId>.<ext>`、文件名 `fr-session-<安全段(id)>.zip`；HEAD 同状态取消 body

Scenario: 上传两路与 receipt 认领
  Test: pending_req_fr_web_receipt
  假设 `fileUploads.upload` 收 base64 载荷、`POST /api/session/uploadFileBinary` 收 multipart 与原始字节两形、随后 `session.prompt` 认领 staged receipt
  当 上传与认领时
  那么 两路都写 fr-attachment content-addressed 存储返回 receipt；receipt 不能直接当 `session.attachment` 入参（attachment 只读已入日志图片）；超帽 413（`/api` buffered 300 MiB、`/api/file` 单文件=图片上限）

Scenario: roster 端点面与结构化拒绝
  Test: pending_req_fr_web_roster
  假设 `pluginManager.installBundle`、`removeBundle`、`setVersionExemption` 被调用；`terminal.attach`/`retain` 建立 stream；`workspaceFiles.read` 越界路径
  当 调用时
  那么 install 族返回 fr 结构化拒绝（PRD 19.2 条 26，不伪造安装能力）；terminal 字节走 stream 帧不混 RPC 信封；越界读被 fs 策略拒绝

Scenario: approval waterfall 桥与 fail-closed
  Test: pending_req_fr_web_approval_waterfall_fail_closed
  假设 审批请求经 `$events` 下发后分别收到 `$events/result`（next/result/rejected 三形）、连接断开、应答超时
  当 桥结算时
  那么 三形 outcome 按校验函数结算；断链 → `'unavailable'`（唯一授予值 `'allowed-once'`，无持久 allow-list）；continued 提问超时 `ASK_TIMED_OUT` 同语义；`userQuestions.answer`（unary）+`attachWait`（stream）走 continued 路径

Scenario: 白名单死源不伪造
  Test: pending_req_fr_web_requirement
  假设 客户端订阅 `deepseek-account/*`、`cordis/*`、`plugin-manager/*`、`permission-presets/catalog-changed`、`plugin-market/changed`
  当 事件转发时
  那么 死源/排除条目不在 remote-events 类型面、不发射；`llm/adapters-updated` 按 W3 裁定（新增 emit 或登记死源）后如实；api-session/* 五条、settings/document-updated、schedule/changed 由 fr 侧真实发射

Scenario: settings 乐观并发
  Test: pending_req_fr_web_settings
  假设 `settings.update` 分别带正确 expectedRevision、过期 revision、缺 revision；`settings.mutate` 带 ops 数组
  当 调用时
  那么 正确=写入并 bump revision、写入后发射 `settings/document-updated`；过期=结构化冲突拒绝；`describe` 返回命名空间/字段/版本；`openSettingsDocument` 打开底层文档

Scenario: W0 装配探点（无静态环）
  Test: pending_req_fr_web_w0
  假设 web profile 真实装载（12 crate 工件 + 既有域行）
  当 装配完成时
  那么 webServer 与 connection 两端服务经惰性 ctx.inject 均可用；descriptor 无静态 inject 环（fr-web-connection 静态 inject 仅 credentials）；依赖方向合规（领域 crate 不依赖入口 crate）

Scenario: CLI 形状
  Test: pending_req_fr_web_cli
  假设 `fr --profile web --help`、`fr web --help`、`--tls-cert` 单给、`--host 0.0.0.0`、`--public-url` 带 query、无 `--no-print-url`
  当 解析时
  那么 `--help` 打印旗标面不绑端口；`fr web` 不存在（profile 简写同样不展开 web 入口语义）；单给 tls 一件=用法错误；通配 host 两层拒；public-url query 拒；`--no-print-url` 不存在（print-url 只走配置）

Scenario: URL 行与广告面
  Test: pending_req_fr_web_url
  假设 默认启动、`--public-url https://app.example/ --trusted-host app.example`、明文 HTTP 绑非 loopback、SSH 会话启动
  当 Loader settle 后
  那么 打印 `fr web: <authenticatedUrl>`（广告 root+`?token=...`）；public-url 只管广告不给信任；非 loopback 明文警告；SSH 打印 URL 抑制开浏览器；`FR_WEB_URL` 注入 bash 运行时

Scenario: 恢复梯全数值
  Test: pending_req_fr_web_requirement
  假设 mux 连接分别在第 1/3/7 次失败后恢复、ready warn 3s 到、连接 15s 未 ready、收到 ended/畸形帧/非 ready 开场
  当 重连计时
  那么 退避 500ms→1s→2s→4s→8s→10s 封顶持续+50–100% jitter；warn 3s 只告警不取消；15s abort；四类失效任一 → generation 失效重连；`$events` 是唯一 generation 源

Scenario: 样本页契约
  Test: pending_req_fr_web_requirement
  假设 样本页新增面（plan/goal/fork/attach/slash/roster 全量）
  当 与 dsh 对位组件对照时
  那么 DOM 结构/令牌/几何逐值转写、不引入 dsh 没有的交互语义；`web/` 实现不得偏离样本几何与令牌；构建走独立 `scripts/check-web.sh`

## Questions

- Source trace: doc/prd.md#18.5: Web 能力清单级规格；详案附录先行评审后再动工, doc/appendix-web-v3.md: 详案附录 v3 定稿（2026-11-22 用户评审通过；§0 范围不变式、§1 分工矩阵、§2 B 案架构、§3–§8 六域设计、§9 装配与 CLI、§10 前端、§11 端点/事件源码锚定表、§12 W0–W6 分期、§13 九条验收）, doc/appendix-web-sample/: 静态样本页（组件真源，裁决③⑦）, dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/host/webserver、client/connection、api/gateway、api/remote-access、api/session-controller、api/settings-controller、packages/api/remotes/src/remote-events.ts:27-54（28 条白名单）等，附录 §1 分工矩阵逐行映射, PRD 19.2 条 26（plugin install 结构化拒绝）、条 2（品牌替换面）, confidence: high（附录 v3 定稿；端点/事件/装配/验收全部源码锚定）
- Replace pending test selectors with real test names before lifecycle verification.
