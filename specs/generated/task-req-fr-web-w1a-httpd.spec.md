spec: task
name: "M5 W1-a httpd（fr-web 载体栈：路由/注入/TLS/gzip/静态/协议硬化）"
tags: [requirements, web, httpd, w1a]
satisfies: [REQ-FR-WEB]
---

## Intent

M5 Web 入口的第二片（附录 v3 §3/§5/§12 W1-a）：把 `fr-web` 从 W0 的装配骨架落成真实的 HTTP/1.1 + RFC6455 载体——阻塞 accept/线程池、路由双表与 fallback/upgrade 席位、index 注入表、bind 校验与 URL 形、TLS 一次性装载、gzip 协商、静态 dist 面，以及 Node 免费给出而手写必须补的协议硬化族。本片交付载体本身与静态面；`/api` 的 buffered/streaming 声明与 300 MiB 双帽属 W1-b bridge，mux 帧协议与 `$events` 属 W1-c，RPC 方法面属 W1-d，均不在本片。

## Decisions

- **载体依赖（附录 §3 原判）**：`httparse`（请求行/头解析）、`chunked_transfer`（chunked 双向）、`tungstenite`（`default-features = false` + `handshake`，同步内核：握手/掩码/分片/control 帧/close code）、`rustls`（`StreamOwned` 同步用法，与工作区既有 rustls 0.23 + aws-lc-rs 装配同一版本线）、`flate2`（gzip）。手写只留 accept 循环、线程池、keep-alive/派发、路由双表、响应头拼装、`Expect: 100-continue` 应答。**不引入 tokio/axum/tiny_http**：网络/文件面阻塞、worker 线程承载，不新增 runtime；tiny_http 的 rustls feature 钉在 rustls 0.20 + rustls-pemfile 0.2（工作区为 0.23），故第 W1-a 复核结论=不采用。
- **线程模型**：激活期绑定监听后起一根 accept 线程 + 固定大小 worker 池（`std::thread`，每连接一线程、keep-alive 复用该线程处理顺序请求）；`teardown` 先停 accept、再销毁全部在册连接（含 upgrade 与 TLS 握手中的连接），join 后返回——ABI v3 线程纪律（插件自有线程必须在 `teardown` 返回前终止并 join）。
- **路由双表**：`exact`（逐字路径）与 `prefix`（`p` 与 `p/<anything>`）；`exact` 优先、随后最长前缀胜出；重复 `(kind, path)` 注册即错误；`fallback` 单席位（static 认领），第二家注册即错误；upgrade 注册表精确路径，重复路径即错误，未注册路径的 upgrade 直接销毁 socket。
- **handler 面（跨 FFI，无闭包）**：路由与 upgrade 的宿主方以 `{service, method}` 端点登记（fr-approval `register-answerer` 的既有先例）；fr-web 在 worker 线程上 `require` 该端点。路由请求文档 `{method, path, query, headers, body}`（`body` 为 base64，W1-a 缓冲上限 1 MiB，超出即 413），应答文档 `{status, headers, body}`；handler 失败（require 失败或文档畸形）走每请求兜底 400。
- **index 注入表（`webserver/index-inject` 等价面）**：以端点登记替代 dsh 的 emit-收集——每个贡献方登记一个 rows 提供端点与（可选）raw tap 端点；**每次渲染**按登记（activation）序 `require` rows 端点取当前行（fresh 语义），渲染结构化行后再按登记序跑 taps。行种类逐字：`global`/`script`/`script-src`/`script-preload`/`style`/`html`，placement `head`/`body`；`global` 恒落 head 且 JSON 内 `<` 转 `\u003c`；`script-src`/`script-preload` 的 URL 做 HTML 属性转义；尾部恒有 `__FR_BOOT_READY__` settle 脚本；无 `<head>`/`<body>` 的片段按 dsh 语义前置/后置。
- **bind 校验（逐字文案）**：host 必须是具体 IPv4/IPv6 字面量，否则 `webserver: host "<value>" is not a concrete IPv4 or IPv6 address literal`；通配地址（0.0.0.0/::/IPv4-mapped any）拒绝且文案逐字 `webserver: host "<value>" is an unspecified (wildcard) address, which is not supported: binding every interface would expose remote code execution to the network; bind one concrete IPv4 or IPv6 address of a local interface instead`；IPv4-mapped IPv6 归一为 IPv4；`::0.0.0.1` 等 dotted-quad 尾先改写为两段十六进制再解析（等价 `::1`），`%zone` 只属接口选择、不进地址文本；非 loopback 带 zone 无 URL 形。URL 形：loopback 用规范文本、IPv6 加方括号；origin = 协议 + url-host + 监听端口（未绑定即报错）。
- **TLS fail-closed 四败**：`tls` 配置即 HTTPS；材料在激活期一次性读取——不可读（`webserver: cannot read tls.cert-file <path>: ...` / `... key-file ...`）、空文件（`webserver: tls.cert-file <path> is empty`）、PEM 非法或密钥不配对（`webserver: tls.cert-file <path> and tls.key-file <path> are not a usable certificate and key pair: ...`）一律初始化拒绝，绝不回落明文；材料永不重读；TLS 握手完成前同样入关闭清场表（dsh `tlsConnections` 对位）。
- **gzip 协商**：`compression: gzip` 时启用；level 0–9（默认 1）、threshold（默认 1024，web 行固定 `gzip/1/1024`）；`content-range` 响应不压、`text/event-stream` 不压、`multipart/form-data` 强制可压、无 socket 的伪响应跳过；`Accept-Encoding` 在 `gzip|identity` 内按 q 值选优（缺省 `identity`），协商后恒写 `vary: Accept-Encoding`。
- **协议硬化（Node 免费、手写必补）**：`Content-Length` 与 `Transfer-Encoding` 同时出现即 400；重复 `Content-Length` 或值非法即 400；请求行与 header 块有上限（默认请求行 8 KiB、header 块 64 KiB、header 数 100）；HTTP/1.0 默认不 keep-alive、显式 `connection: keep-alive` 才复用；header 读取与 body 读取各有超时（默认 10 s / 30 s），超时销毁连接；管线化顺序应答；`Expect: 100-continue` 先回 `100 Continue` 再读 body；WS 单帧/单消息上限（默认 16 MiB / 64 MiB）。
- **每请求兜底**：handler/解析失败不杀进程——单请求 400 + stderr 警告；headers 已发则 destroy。
- **静态面（附录 §5）**：dist 锚点=装配事实（`FR_WEB_DIST` 构建前置），fallback 席位认领；非 GET/HEAD 且无命名路由命中即 405；路径解码后解析，目标必须等于 dist 根或其下（`sep` 判据），否则 403；index（dist 根或配置 index 路径）=先 `authorizeIndex`（W1-a 以注入端点表达，缺省放行）后 `renderIndex` 并追加 `<base href="./">`；其余资产公开；MIME 白名单逐字 `.html/.js/.css/.svg/.json/.map/.webmanifest/.gz`（`.gz` = `application/gzip` 自身字节），未知扩展 `application/octet-stream`；ENOENT/EISDIR/ENOTDIR → 404，其余文件系统错误上抛 400 兜底；dist 文件缺失不阻启动。
- **fr-schema 行声明**：`fr-web` 行 kebab-case 键 `host`（必填）/`port`（0–65535，必填）/`tls{cert-file,key-file}`（两字段 required）/`compression`（`none`|`gzip`，默认 `none`）/`compression-level`（0–9，默认 1）/`compression-threshold-bytes`（≥0，默认 1024）；runtime 键 `open-browser`/`print-url`/`public-url`/`surface-context` 同表声明（本片只承载解析，行为归 runtime 子片）。
- **config-catalog 生成面**：`scripts/gen-config-catalog.py` 的 `PROFILES` 增 `web`（否则新 schema 不进文档），`doc/catalog/config-catalog.md` 随 `--check` 重生成。

## Boundaries

### Allowed Changes
- crates/fr-web/**
- crates/fr-wire/**
- crates/fr-schema/**
- crates/fr-config/src/bundles/web/**
- Cargo.toml
- Cargo.lock
- scripts/gen-config-catalog.py
- doc/catalog/config-catalog.md
- specs/generated/task-req-fr-web-w1a-httpd.spec.md

### Forbidden
- 不得删除或削弱源需求条款
- 不得实现 W1-b/c/d 的面（`/api` 声明制/300 MiB、mux 帧、RPC 方法面）冒充本片完成
- 不得引入 tokio/axum/tiny_http（线程模型=阻塞 worker，不新增 runtime）
- 不得改 `REQ-FR-WEB` 条款来让验证通过
- 不得把 node/pnpm 引入 Rust check.sh 硬依赖
- 不得放宽本片之外的既有断言或 lint 配置
- 任何领域 crate 不得依赖入口 crate

## Completion Criteria

Rule: bind-and-url — bind 字面量校验与 URL 形

Scenario: 域名与通配地址拒绝且文案逐字
  Test:
    Package: fr-web
    Filter: rejects_domains_and_wildcards_with_verbatim_text
  层级: unit
  替身: 纯解析函数（不绑端口）
  假设 host 取值 `example.com`、`0.0.0.0`、`::`、`::ffff:0.0.0.0`、`*`
  当 解析 bind 配置时
  那么 域名与 `*` 报 `is not a concrete IPv4 or IPv6 address literal`，三种通配形报 `is an unspecified (wildcard) address`（文案逐字含 `expose remote code execution to the network`）

Scenario: IPv4-mapped 归一与 dotted-quad 尾改写
  Test:
    Package: fr-web
    Filter: normalizes_mapped_and_dotted_quad_tail
  假设 host 取值 `::ffff:127.0.0.1`、`::0.0.0.1`、`::127.0.0.1`、`::1`
  当 解析并取规范文本时
  那么 `::ffff:127.0.0.1` 归为 `127.0.0.1`、`::0.0.0.1` 归为 `::1`、`::127.0.0.1` 保留为 `::7f00:1`（dotted 尾是该地址自身的低 32 位）

Scenario: URL host 形的 zone 与方括号
  Test:
    Package: fr-web
    Filter: url_host_drops_redundant_zone_and_brackets_ipv6
  假设 host 取值 `::1%eth0`、`10.1.2.3`、`fe80::1%eth0`
  当 取 URL host 与 origin 时
  那么 `::1%eth0` 得 `[::1]`、`10.1.2.3` 得 `10.1.2.3`、`fe80::1%eth0` 无 URL 形（%zone 只标注接口，不进地址文本）；未绑定端口时 origin 读取报错

Rule: routing — 路由双表、站点席位与 upgrade

Scenario: exact 优先与最长前缀胜出
  Test:
    Package: fr-web
    Filter: exact_beats_prefix_and_longest_prefix_wins
  假设 注册 `exact /api/file`、`prefix /api`、`prefix /api/deep`
  当 请求 `/api/file`、`/api/other`、`/api/deep/leaf`、`/api`
  那么 分别命中 exact、`/api`、`/api/deep`、`/api`（`/api/deep` 的 `/api/deep/leaf` 落最长前缀）

Scenario: 重复注册与第二家 fallback 即错误
  Test:
    Package: fr-web
    Filter: duplicate_route_and_second_fallback_are_errors
  假设 已注册 `(exact,/probe)` 与一家 fallback
  当 再次注册同名路由或第二家 fallback 时
  那么 两者均返回错误（`duplicate exact route` / `fallback already registered`）；释放后重新可注册

Scenario: 未注册路径的 upgrade 销毁 socket
  Test:
    Package: fr-web
    Filter: unregistered_upgrade_destroys_socket
  层级: integration
  替身: 真监听 + 原始 TCP 客户端
  假设 upgrade 表只登记 `/ws/known`
  当 对 `/ws/unknown` 发出 upgrade 请求
  那么 连接被销毁（无 `101 Switching Protocols`），监听器继续服务后续普通请求

Rule: index-inject — index 注入表

Scenario: 行按登记序渲染且尾部有 boot-ready
  Test:
    Package: fr-web
    Filter: renders_rows_in_registration_order_with_boot_ready_tail
  假设 两个 rows 端点分别给出 head 行与 body 行
  当 `renderIndex` 渲染 `<html><head></head><body>x</body></html>`
  那么 head 行紧跟 `<head>`、body 行紧跟 `<body>`、尾部为 `__FR_BOOT_READY__` settle 脚本，`global` 行落 head

Scenario: 行每次渲染重取且 tap 后置
  Test:
    Package: fr-web
    Filter: rows_are_fresh_per_render_and_taps_run_after
  假设 rows 端点每次调用返回变化的值，且登记了一个 raw tap 端点
  当 连续两次 `renderIndex`
  那么 两次取到各自当前值（fresh），tap 作用于结构化行之后的文本

Scenario: 会提前闭合元素的字节被转义
  Test:
    Package: fr-web
    Filter: escapes_script_and_attribute_breaking_content
  假设 `global` 行的值为一段含 `</script>` 的标记、`script-src` 的 src 含引号与尖括号
  当 渲染 index 时
  那么 值中的尖括号转成 `\u003c` 转义、属性中的引号/尖括号/和号做 HTML 属性转义（文档不被提前闭合）

Rule: tls — TLS 材料与监听

Scenario: 材料四败在绑定前拒绝
  Test:
    Package: fr-web
    Filter: tls_material_failures_reject_before_bind
  层级: integration
  替身: 仓内自签 PEM 夹具 + 被占端口
  假设 cert/key 分别为不可读路径、空文件、非法 PEM、互不配对
  当 激活期装载 TLS 材料时
  那么 四种情形都返回初始化错误且文案族为 `webserver: cannot read tls.` / `is empty` / `are not a usable certificate and key pair`；端口被占用时先报材料错误（顺序可观测）

Scenario: TLS 监听服务可验证客户端
  Test:
    Package: fr-web
    Filter: tls_listener_serves_verifying_client
  层级: integration
  替身: 仓内自签 PEM 夹具 + 真 TLS 客户端
  假设 使用仓内 TLS 夹具（自签 localhost cert/key）启动 HTTPS 监听
  当 以该证书为信任锚的 TLS 客户端请求已注册路由、明文客户端请求同一端口
  那么 前者得 200 与响应体，后者握手失败（监听器只讲 TLS）

Rule: gzip — 协商与豁免

Scenario: 达标响应压缩且不达标豁免
  Test:
    Package: fr-web
    Filter: gzip_compresses_eligible_and_skips_exempt
  假设 `compression=gzip`、level 1、threshold 16；路由分别返回普通 80 字节 JSON、5 字节短文、`content-range`、`text/event-stream`、`multipart/form-data`
  当 带 `Accept-Encoding: gzip` 请求
  那么 普通 JSON 得 `content-encoding: gzip` 且可 inflate 回原文、5 字节与 content-range 与 event-stream 不压、multipart 被压、所有响应的 `vary` 含 `Accept-Encoding`

Scenario: identity 优先时按 q 值不压
  Test:
    Package: fr-web
    Filter: gzip_respects_qvalue_preference
  假设 请求头 `Accept-Encoding: gzip;q=0.5, identity;q=1`
  当 请求普通 JSON 路由
  那么 响应无 `content-encoding`，`vary` 仍含 `Accept-Encoding`

Rule: hardening — 协议硬化族

Scenario: CL 与 TE 冲突及重复 CL 被拒
  Test:
    Package: fr-web
    Filter: rejects_conflicting_length_framing
  假设 原始连接分别发送 `Content-Length` 与 `Transfer-Encoding: chunked` 并存、两条不同 `Content-Length`、非法 `Content-Length`
  当 请求送达时
  那么 三种情形均以 400 拒绝且连接不进入路由（监听器继续服务）

Scenario: 超长请求行与 header 块被拒
  Test:
    Package: fr-web
    Filter: rejects_oversized_request_line_and_headers
  假设 请求行超过 8 KiB、header 块超过 64 KiB
  当 请求送达时
  那么 以 414/431（行/头分别）拒绝并关闭连接

Scenario: HTTP/1.0 默认不 keep-alive
  Test:
    Package: fr-web
    Filter: http10_closes_unless_keep_alive_requested
  层级: integration
  替身: 真监听 + 原始 TCP 客户端
  假设 HTTP/1.0 请求分别不带与带 `Connection: keep-alive`
  当 响应写完时
  那么 前者连接关闭（无 keep-alive 复用）、后者复用同一连接发第二条请求

Scenario: 慢速 header 与 body 超时
  Test:
    Package: fr-web
    Filter: slow_header_and_body_time_out
  层级: integration
  替身: 真监听 + 慢速 TCP 客户端
  假设 客户端只发半个 header 块、或声明 body 后只发一半且停滞
  当 超过 header/body 超时
  那么 连接被销毁（不无限等待），监听器继续服务

Scenario: 管线化顺序应答与 100-continue
  Test:
    Package: fr-web
    Filter: pipelines_in_order_and_answers_expect_continue
  假设 单连接一次写入两个完整请求；另一连接先发 `Expect: 100-continue` 的 header 等待
  当 请求送达时
  那么 两个响应按请求序返回；`Expect: 100-continue` 先收到 `100 Continue` 再收 body 并给最终响应

Scenario: WS 帧与消息上限
  Test:
    Package: fr-web
    Filter: enforces_websocket_frame_limits
  假设 握手完成后的客户端声明超过单帧/单消息上限的帧
  当 帧到达时
  那么 以 1009（message too big）关闭，监听器继续服务

Rule: containment — 每请求兜底

Scenario: 失败诊断写到 stderr
  Test:
    Package: fr-web
    Filter: handler_failure_warns_on_stderr
  层级: unit
  替身: 记录型诊断汇
  假设 一个路由 handler 端点返回失败
  当 派发该请求
  那么 诊断汇收到一行警告、且没有写到 stdout

Scenario: handler 失败单请求 400 且进程存活
  Test:
    Package: fr-web
    Filter: handler_failure_answers_400_and_server_survives
  假设 一个路由 handler 端点返回失败，另一路由正常
  当 分别请求两者
  那么 失败路由得 400、原路由得 200（监听器不退出）

Rule: static — 静态 dist 面

Scenario: 越界 403 与缺失 404
  Test:
    Package: fr-web
    Filter: static_traversal_is_403_and_missing_is_404
  层级: integration
  替身: 临时 dist 目录
  假设 dist 根下存在 `index.html`，不存在 `missing.js`，请求路径 `../escape`
  当 经 fallback 请求时
  那么 `../escape` 得 403、`missing.js` 得 404、`index.html` 得 200

Scenario: MIME 白名单与 index 渲染
  Test:
    Package: fr-web
    Filter: static_serves_whitelisted_mime_and_renders_index
  层级: integration
  替身: 临时 dist 目录 + 登记 rows 端点
  假设 dist 下有 `.js`、`.webmanifest`、`.gz`、`.bin`
  当 逐个请求
  那么 依次得 `text/javascript; charset=utf-8`、`application/manifest+json`、`application/gzip`、`application/octet-stream`（`.gz` 不设 Content-Encoding）；根路径 index 响应带指向当前目录的 base 标签与注入行

Scenario: 非 GET/HEAD 405 与 index 认证门
  Test:
    Package: fr-web
    Filter: static_405_and_index_authorization_gate
  层级: integration
  替身: 临时 dist 目录 + 拒绝型认证端点
  假设 fallback 已认领、index 认证端点为拒绝
  当 发 POST 请求、再发 GET 根路径
  那么 POST 得 405；根路径 index 因认证拒绝不返回 200 字节

## Questions

- [x] RESOLVED: TLS 夹具来源——本片用仓内自签 `localhost` 测试夹具（cert/key 落地 `crates/fr-web/tests/fixtures/`，客户端以同一证书作信任锚），不依赖宿主 openssl 命令或联网生成。
- [x] RESOLVED: `--public-url`/`--trusted-host`/URL 行/开放浏览器的行为面归 runtime 子片（附录 §9.3），本片只声明 runtime 配置键的 schema。
