spec: task
name: "M5 W1-b connection（trust/auth/peer/bridge + 载体接线）"
tags: [requirements, web, connection, w1b]
satisfies: [REQ-FR-WEB-CONNECTION]
---

## Intent

M5 Web 入口的第三片（附录 v3 §4/§12 W1-b）：把 `/api` 与 `/connect` 的安全面落成真实现——Host/Origin trust fence、启动令牌与 HMAC 签名 cookie（v1 浏览器/v2 API、scheme 隔离）、Peer 生命周期（清场权/409/释放即失效）、以及按每路由声明分流请求体的桥（buffered 300 MiB 双帽、streaming 的 `connection: close` 与响应侧断连、写背压）。本片同时补齐载体接线：`fr-web` 自持 HTTP 面，经单向端点调用 `fr-web-connection`，绝不在同一请求内反向回调（dougong 同实例重入即 `reentrancy_cycle`）。mux 帧协议与 `$events` 属 W1-c，RPC 方法面属 W1-d。

## Decisions

- **装载形状（B 案 + dougong 事实）**：`fr-web` 是入口（最后装载、required），`fr-web-connection` 是其前一行。descriptor 静态边保持 W0 判定：`fr-web` 零静态 inject、`fr-web-connection` 恰 `[credentials, builtin-tools]`（`builtin-tools` 为 2026-12-19 决策 143 的 `FR_WEB_URL` shell-env contributor 注册边）。dylib 无 `ctx.inject`，故「惰性挂接」落成两段：① `fr-web` 在 `ADOPT_FACTS`（join + rearm 之后、全部行已 committed）emit `web/connection/attach`；② `fr-web-connection` 的 descriptor `listen` 绑该事件，收到后调 `grant("webServer", "connection")`（目标=fr-web 激活，此刻已 committed），此后 `fr-web` 方可 `require` `connection` 的端点。
- **单向请求面**：`/api`（prefix）、`/connect`（exact）、index 认证三处全部由 `fr-web` 注册与持有 socket；每次请求 `fr-web` 以 `require` 调 `connection` 端点（`admit`/`authorize-index`/`api-dispatch`），`connection` 在一次调用内**不得**回调 `fr-web`（会撞同线程重入）。端点常量进 `fr-wire::services::connection`。
- **`fr-web` 的变更面（本片）**：新增 `admit` 钩子（`/api` 与 `/connect` 在派发前过 fence+认证，401/403 分离）、index 认证从「bool 钩子」升级为「响应文档钩子」（303+`Set-Cookie`、401 文案可带 body，仍保证**字节读取前**完成认证）、`/api` 派发的 buffered/streaming 声明制与 bridge、`/connect` 路由。
- **`body-mode` 声明制**：`/api` 下每 exact 路由在注册时声明 `buffered` 或 `streaming`（`fr-web` 侧表，默认 `buffered`）；`fr-web` 在读取任何请求体**之前**查声明。buffered 走「Content-Length 预检 + 累计计数」双帽（上限取 `fr-web-connection` 配置 `max-request-body-bytes`，默认 `314572800`），超帽 `413` 且响应带 `connection: close` 并销毁请求侧。streaming 逐块交给 handler 端点（帧 `{seq, chunk, end}`，应答 `{ack, response?}`），响应在请求体未读完时开始则响应头加 `connection: close` 并在完成后销毁请求侧。
- **断连与背压（阻塞载体）**：断连判据挂**响应侧**——写失败（`BrokenPipe`/`ConnectionReset`）即视为客户端消失并 abort handler；请求体读尽不算断连（与 dsh 的 Node 16+ 判据同语义，注释写明）。写背压：一次 `write` 返回短写即以 `write_all` 继续（阻塞 socket 的等价物），写错误即终止该响应。
<!-- lint-ack: platform-decision-tag — `BrokenPipe` 是 std::io::ErrorKind 变体名，被 linter 当作 pip 的平台相关引用；本片是 Rust 阻塞载体，无可执行 pip 语义 -->
- **authority 规范化（无新依赖）**：Rust 侧自实现 WHATWG 对齐的最小子集——小写化、IPv6 加方括号、缺省端口剥离（按 scheme）、拒绝零填充端口/悬挂冒号/百分号编码/`0x` 前缀 IPv4/不 bracket 的 IPv6；`trusted-hosts` 条目装载期按同一函数校验「解析后与原文（大小写除外）逐字相等」，任何会被静默改写的形状即装载期 fail-loud。
- **launch token**：每次激活铸造一枚 `getrandom` 32 字节随机值（base64url）；`?token=` 仅 `GET /` 与 `GET /connect` 两处消费（根路径 index 与 `/connect`），其它路径与 `Authorization` 头一律不认；比较为 timing-safe（`subtle`）。
- **cookie 形状（逐字移植）**：名称 `fr-auth-<base64url(sha256(authority))>`；值 `v{1|2}.{base64url(body)}.{base64url(hmac-sha256(secret, body))}`；body=`{version, authority, issuedAt, expiresAt}`，v2 追加 `id`（PeerId）；属性 `Max-Age`/`Path=/`/`Expires`/`HttpOnly`/`SameSite=Strict`，HTTPS listener 加 `Secure`；audience：HTTP=`host`（含端口），HTTPS=origin（scheme+host+端口，默认端口归一）。校验含签名 timing-safe、`issuedAt<=now<expiresAt`、`expiresAt-issuedAt<=maxAge`、`payload.authority==当前 audience`。
- **密钥来源**：`credentials` 存储的 `web-connection/browser-session` 授予记录（payload `{version:1, secret:<base64url 32 字节>}`）；激活期 `modifyRecord` 比较并创建；记录格式非法或密钥长度不符即激活拒绝（fail-closed）。品牌映射：dsh `client-connection` scope → fr `web-connection`，id `browser-session` 不变。
- **Peer 表**：`browserPeer` 一枚（principal `{kind:'owner'}`、interactions `answer`）；API Peer 由 `/connect` 即时创建（`interactions` 缺省 `none`、重复或非法声明 `400`）；`admitConnection` 首次挂接置 `ownsSocket`，二次 `409`，`release` 幂等（删除 Peer + 处置，之后该 cookie 的 HTTP `admit` 得 401）；处置检查先于载荷读取。
- **每请求兜底延续**：fence/认证/bridge 的任何内部失败一律 fail-closed（401/403/413/400），绝不静默放行；诊断走 stderr。
<!-- lint-ack: decision-coverage — 该决策由「每请求兜底 fail-closed 不放行」「attach 前与畸形载荷一律 fail-closed」两个场景证明（关键字匹配未命中，行为已覆盖） -->
<!-- lint-ack: observable-decision-coverage — fail-closed 的可见行为即 401/403 响应本身，由 api_and_connect_routes_admit_before_dispatch 钉测 -->
<!-- lint-ack: output-mode-coverage — stderr 仅承载 connection 的 attach 拒绝诊断（dylib ABI 无拒绝文本通道），其行为由 malformed_attach_payloads_fail_closed 钉测；本片无面向用户的人类输出面 -->
- **配置面（fr-schema，kebab-case）**：`trusted-hosts`（[]）/`cookie-max-age-days`（30）/`max-request-body-bytes`（314572800）/`recovery{backoff-base-ms:500,backoff-factor:2,backoff-max-ms:10000,generation-ready-warn-ms:3000,generation-ready-timeout-ms:15000}`；`fr-web` 行新增 `dist-index` 之外无新键（bridge 上限经 `connection` 端点读取，不复制到 `fr-web` 行）。
- **测试替身**：`fr-web-connection` 的主体是纯函数（authority/auth/peer/bridge 状态机），单测直取；`fr-web` 侧接线用「真监听 + 假 connection 端点」钉测（real-setup + fake-vtable 判例），装配闭环用 W0 式真装探点补一条 `require(connection)` 成功场景。

## Boundaries

### Allowed Changes
- crates/fr-web/**
- crates/fr-web-connection/**
- crates/fr-wire/**
- crates/fr-schema/**
- crates/fr/**
- Cargo.toml
- Cargo.lock
- doc/catalog/config-catalog.md
- specs/generated/task-req-fr-web-w1b-connection.spec.md

### Forbidden
- 不得删除或削弱源需求条款
- 不得实现 mux 帧协议、`$events`、RPC 方法面（W1-c/W1-d）冒充本片完成
- 不得让 `fr-web-connection` 在一次请求处理内回调 `fr-web`（同实例重入）
- 不得给 `fr-web` 增加任何 descriptor 静态 inject
- 不得引入新的 URL/加密 crate（authority 自实现；HMAC 用 workspace `hmac`/`sha2`/`subtle`）
- 不得改 `REQ-FR-WEB-CONNECTION` 条款来让验证通过
- 不得放宽既有断言或 lint 配置
- 任何领域 crate 不得依赖入口 crate

## Completion Criteria

Rule: trust — Host/Origin fence 与 trusted-hosts 校验

Scenario: Host fence 三选一
  Test:
    Package: fr-web-connection
    Filter: host_fence_accepts_loopback_bind_literal_and_trusted_only
  假设 请求 Host 分别为 `localhost:3080`、`127.0.0.2:3080`、`[::1]:3080`、bind 字面量 `192.168.1.10:9000`、`evil.example:3080`
  当 以 bind `127.0.0.1`/trusted `[]` 过 fence
  那么 前四者判 trusted、`evil.example:3080` 判拒绝；缺 Host 头同样拒绝

Scenario: trusted-hosts 规范形装载期七拒
  Test:
    Package: fr-web-connection
    Filter: trusted_hosts_reject_non_canonical_entries_at_load
  层级: unit
  替身: 纯 authority 规范化函数
  假设 条目分别为 `harness.internal/path`、`user@h.internal`、` h.internal`、`h.internal:`、`h.internal:080`、`0x7f.0.0.1`、`::1`（不 bracket）以及合法 `app.example`、`app.example:8443`
  当 校验条目
  那么 七个非法条目逐条报错（错误文本含该条目），两个合法条目通过；`app.example` 通配任意端口、`app.example:8443` 只匹配该端口

Scenario: Origin 与 sec-fetch-site 通道
  Test:
    Package: fr-web-connection
    Filter: origin_and_fetch_site_fence_is_same_authority_only
  层级: unit
  替身: 纯 fence 判定函数
  假设 Host `app.example:8443`（trusted）配 Origin 分别为 `https://app.example:8443`、`https://evil.example`、`null`、`file://x`，以及 `sec-fetch-site: cross-site`
  当 过 fence
  那么 同 authority 通过（HTTPS 代理下按 Origin scheme 归一默认端口）；异 authority/null/file scheme/cross-site 全拒绝

Scenario: 403 与 401 两通道分离
  Test:
    Package: fr-web-connection
    Filter: trust_failure_is_403_and_unauthenticated_is_401
  假设 请求 A 的 Host 不受信、请求 B 的 Host 受信但无有效 cookie
  当 admit 判定
  那么 A=`403`、B=`401`（两值不同且各自稳定）

Scenario: loopback 判定覆盖 127/8 与本机名
  Test:
    Package: fr-web-connection
    Filter: loopback_hostname_covers_localhost_and_127_slash_8
  假设 hostname 取值 `localhost`、`LOCALHOST`、`[::1]`、`127.0.0.1`、`127.255.255.255`、`128.0.0.1`、`127.0.0.256`、`127.0.0`
  当 判定 loopback
  那么 前五者为真、后三者为假（四段且各段 ≤255、首段恰为 127）

Rule: auth — 启动令牌与签名 cookie

Scenario: 根路径令牌换 303 与 cookie 属性
  Test:
    Package: fr-web-connection
    Filter: index_token_mints_cookie_and_303_with_attributes
  层级: unit
  替身: 记录型响应汇
  假设 `GET /?token=<有效>` 的 Host 为 `127.0.0.1:3080`，listener 分别为 HTTP 与 HTTPS
  当 authorize-index 判定
  那么 两者都答 `303` + `location: ./` + `set-cookie`；HTTP 无 `Secure`、HTTPS 带 `Secure`；cookie 名以 `fr-auth-` 开头，属性含 `HttpOnly`/`SameSite=Strict`/`Path=/`/`Max-Age`

Scenario: 令牌只在两处认、Authorization 头不认
  Test:
    Package: fr-web-connection
    Filter: token_is_consumed_only_at_root_and_connect
  层级: unit
  替身: 纯请求文档
  假设 请求分别为 `GET /?token=x`、`GET /connect?token=x`、`GET /assets/app.js?token=x`、`GET /deep/index.html?token=x`、以 `Authorization` 头携带 token 且无 query
  当 判定何事收令牌
  那么 仅前两处参与令牌比较；其余三处不参与令牌比较（`/assets` 与深路径按未认证处理，Authorization 头被忽略）

Scenario: cookie 往返与 scheme 隔离
  Test:
    Package: fr-web-connection
    Filter: cookie_round_trips_and_scheme_isolation
  层级: unit
  替身: 纯认证函数
  假设 同一密钥签发的 HTTP cookie 分别打在 HTTP listener 与同 host:port 的 HTTPS listener；另有过期、篡改签名、authority 不符三例
  当 校验
  那么 HTTP listener 接受本体；HTTPS listener 拒绝（cookie 名与 audience 都含 scheme）；过期/篡改/authority 不符一律拒绝

Scenario: v2 API cookie 携带 PeerId 且浏览器 cookie 不冒充 API
  Test:
    Package: fr-web-connection
    Filter: api_cookie_is_v2_and_browser_cookie_is_v1_only
  假设 v1 浏览器 cookie 与 v2 API cookie（含 id）各一枚
  当 `authenticate`/`authenticate-api` 分别判定
  那么 v1 只通过浏览器认证、v2 只通过 API 认证（v2 回 id、v1 回无 id）；互相不能冒充

Scenario: 密钥来自 credentials 记录且非法格式即激活拒绝
  Test:
    Package: fr-web-connection
    Filter: secret_loads_from_credentials_and_rejects_bad_format
  层级: unit
  替身: 脚本化 credentials 端点
  假设 credentials 的 `web-connection/browser-session` 记录分别为不存在（应创建 32 字节密钥）、已是合法 grant 记录、记录 kind 非 grant、secret 长度非 32 字节
  当 激活期装载密钥
  那么 不存在时写入并读回同一密钥；合法记录直接采用；两类非法记录都使激活失败（fail-closed，不回退临时密钥）

Scenario: attach 前与畸形载荷一律 fail-closed
  Test:
    Package: fr-web-connection
    Filter: faces_before_attach_fail_closed
  层级: unit
  替身: inert vtable（require 不被触达）
  假设 尚未 attach，分别调用 admit/index/connect/socket/limits 五个端点；另投递非 JSON 与 ftp: scheme 两种畸形 attach 载荷
  当 处理时
  那么 五端点都拒绝并报 `no attach has arrived`；两种畸形载荷都拒绝且不建出半成品 connection

Scenario: 畸形 attach 载荷不留下半成品
  Test:
    Package: fr-web-connection
    Filter: malformed_attach_payloads_fail_closed
  层级: unit
  替身: inert vtable
  假设 非 JSON 载荷与 `{"scheme":"ftp:"}` 载荷
  当 attach
  那么 两者都拒绝，connection 槽保持空（fail-closed，不回退）

Scenario: 令牌与 cookie 比较是 timing-safe 且长度不等即拒
  Test:
    Package: fr-web-connection
    Filter: token_and_signature_comparisons_are_constant_time
  假设 等长错误令牌与不等长令牌、以及被翻转一位的 cookie 签名
  当 比较
  那么 全部拒绝（长度不等直接拒；等长走常数时间比较函数）

Rule: connect — Peer 生命周期与清场权

Scenario: /connect 建 Peer 并 302 到 mux
  Test:
    Package: fr-web-connection
    Filter: connect_mints_api_peer_and_redirects_to_mux
  假设 信任且合法的 `GET /connect?token=<有效>&interactions=none`
  当 判定
  那么 答 `302` + `location: ./api/remote.mux` + v2 cookie；创建的 Peer 以 `interactions=none`、principal owner 入表

Scenario: 非法或重复 interactions 声明 400
  Test:
    Package: fr-web-connection
    Filter: connect_rejects_invalid_or_repeated_interactions
  假设 `interactions=bogus`、`interactions=answer&interactions=none`
  当 判定
  那么 两者都答 `400`（错误文案含 `answer or none`），不建 Peer

Scenario: 重复挂接 409 与释放后 cookie 失效
  Test:
    Package: fr-web-connection
    Filter: connection_admission_owns_one_socket_and_release_disposes
  假设 同一 API cookie 首次 `admitConnection`、二次 `admitConnection`、随后 `release` 再以该 cookie `admit`
  当 走状态机
  那么 首次得 Peer+release、二次得 `409`；`release` 后再 `admit` 得 `401`（Peer 已移除）；重复 `release` 幂等

Scenario: 浏览器 Peer 共享且不可被清场
  Test:
    Package: fr-web-connection
    Filter: browser_peer_is_shared_and_never_socket_owned
  假设 两个携带浏览器 cookie 的请求，各请求一次 `admitConnection`
  当 走状态机
  那么 两次都回同一 browserPeer 且不置 `ownsSocket`（浏览器 socket 不占清场权）

Rule: bridge — buffered 双帽与 streaming 断连

Scenario: buffered 双帽都判 413
  Test:
    Package: fr-web-connection
    Filter: buffered_cap_precheck_and_accumulation_both_answer_413
  假设 上限 8 字节；请求甲声明 `Content-Length: 9`、请求乙无声明但累计到达 9 字节
  当 判定 buffered
  那么 两者都得 `413` 且需带 `connection: close`（预检与累计两臂都钉）

Scenario: streaming 未读尽即加 connection close
  Test:
    Package: fr-web-connection
    Filter: streaming_response_marks_connection_close_when_request_unread
  假设 streaming 路由在请求体读尽前开始响应、另一例请求体已读尽再响应
  当 组装响应头
  那么 前者注入 `connection: close` 并标记完成后销毁请求侧；后者不注入

Scenario: 断连只挂响应侧
  Test:
    Package: fr-web-connection
    Filter: disconnect_is_response_side_only
  假设 请求体已完整读尽（模拟 Node 16+ 的 request close）后响应仍在写
  当 判据评估
  那么 不算断连；只有响应侧写失败（`writableEnded=false` 等价）才算断连并 abort

Scenario: 背压以阻塞写表达
  Test:
    Package: fr-web-connection
    Filter: backpressure_is_a_blocking_write_all
  假设 一次短写（`write` 返回值小于块长）
  当 写出
  那么 逐段补齐到整块（等价 drain 后继续），写错误即终止该响应而不视为成功

Rule: wiring — 载体接线与单向调用

Scenario: /api 与 /connect 在派发前过 admit
  Test:
    Package: fr-web
    Filter: api_and_connect_routes_admit_before_dispatch
  层级: integration
  替身: 真监听 + 假 connection 端点（记录调用序）
  假设 `/api` prefix 与 `/connect` exact 已由载体注册，假 admit 端点先回 `401` 再回允许
  当 请求 `/api/x` 与 `/connect`
  那么 首个请求得 `401` 且 api-dispatch 端点未被调用；放行后再次请求才到达 dispatch（admit 先于载荷）

Scenario: 启动令牌由载体转交 index 认证端点
  Test:
    Package: fr-web
    Filter: index_authorizer_owns_the_redirect_response
  层级: integration
  替身: 真监听 + 假 authorize-index 端点
  假设 `GET /?token=launch-abc` 到达根路径 index
  当 载体调 authorize-index
  那么 请求文档的 `token` 字段等于 `launch-abc`（载体从 query 提取并转交），端点据此 mint cookie

Scenario: index 认证端点独占 303 响应
  Test:
    Package: fr-web
    Filter: index_authorizer_owns_the_redirect_response
  层级: integration
  替身: 真监听 + 假 authorize-index 端点
  假设 index 认证端点答 `{status:303, headers:{location:./, set-cookie:...}}`
  当 请求根路径
  那么 响应为 `303` 且带给定头，且 index 文件字节从未被读取（渲染端点未被调用）

Scenario: 每请求兜底 fail-closed 不放行
  Test:
    Package: fr-web
    Filter: api_and_connect_routes_admit_before_dispatch
  层级: integration
  替身: 真监听 + 假 connection 端点
  假设 admit 端点首答 401、再答 allow；`/api` exact 路由 handler 已登记
  当 请求 `/api/probe` 两次
  那么 首次 401 且 handler 端点从未被调用（401/403 兜底绝不静默放行）；放行后 handler 才执行

Scenario: 装配后 connection 可被 require
  Test:
    Package: fr
    Filter: web_assembly_boots_real_dylibs
  层级: integration
  假设 web profile 真装（`cargo build --workspace` 已产出工件）
  当 boot 完成并触发 attach
  那么 `require(connection)` 在 attach 后成功（grant 已回授），shutdown 返回 0

## Questions

- [x] RESOLVED: `fr-web` 与 `fr-web-connection` 的「惰性挂接」在 dylib 边界的落法——event `web/connection/attach`（fr-web 在 ADOPT_FACTS emit）+ connection 收到后 `grant("webServer","connection")`；不加任何 descriptor 静态边（W0 判例保持）。
- [x] RESOLVED: index 认证从 W1-a 的 bool 钩子升级为响应文档钩子，保证 303/Set-Cookie 可表达，且认证仍在 index 字节读取前完成。
- [x] RESOLVED: 300 MiB 帽的测试通过 `max-request-body-bytes` 调小上限验证，不构造真实 300 MiB 载荷。
