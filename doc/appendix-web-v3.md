# 详案附录 A：M5 Web 入口（v3）

> 状态：**v3 定稿（2026-11-22）——用户当日评审通过并下令按本附录动工（七步合约流逐片实现）；按用户当日两项补充裁决回填：⑦样本页 roster 覆盖面 = 全 roster 面进样本（12 namespace 全量可视化）；⑧文档基线先单独 docs 提交。**v2 已归档于 `.planning/2026-11-21-m5-web-detailed-appendix/archive/appendix-web-v2.md`（仅作 diff，不再作为真源）。六项裁决：①装配 **B 案**（分层插件，不做单 crate 全合并）；②dsh web roster **全量移植**；③前端组件真源 = **静态样本页**；④**新建 settings 服务**；⑤**附件上传必做**；⑥命令形态 **`fr --profile web`**。
>
> v2 被修订的硬原因：§11 方法面、§6.1 下行帧型、§9 CLI 与 dsh 源码不符；“单 crate 两行”实际吸收 9–10 个装配行；事件白名单约 17/28 条在 fr 无提供方；18.5 的 plan/goal/附件/斜杠命令只有名字没有设计。
>
> 地位：PRD 18.5 / 20 M5 的验收前置物（PRD 18.5“动工前另出详案附录并评审”）。**2026-11-22 用户评审通过，本附录定稿为 M5 实现真源**；REQ-FR-WEB 自本文档化当日移回 intake 走导入管线（随 W0 执行）。

---

## 0. 范围与不变式

- **入口形态**：Web 是第五入口，命令为 `fr --profile web`（根调用 + profile 选择）。**不提供 `fr web` 子命令**；宿主入口分发需支持 profile 入口（W0 前置，见 §12）。profile `web` 的 bundle 在层 1 恒在，用户 patch 照常叠加。
- **能力范围**：PRD 18.5 九项 + dsh web profile 的 roster 全量（2026-11-22 裁决②）：terminal、job、workspace、workspace-files、schedule、subagents、directory-picker、message-feedback、session-feedback、session-reference、office-to-pdf、plugin-manager；另加 settings 服务（裁决④）、附件上传（裁决⑤）、`/api/file` 内联读取、deliverables 路由。
- **1:1 口径**：传输路径与帧型逐字、安全面语义逐条、配置面逐键、Typert 端点名与 wire 字段逐字；内部结构按 dougong 插件模型以 **B 案**重造，不镜像 dsh 的 TypeScript 模块划分。真源锚点：dsh 检出 `687f282e8625c6b8d11ff58211a90524be2e4317`（v0.2.1-rc.2）。
- **品牌替换**（19.2 条 2 既有面）：`DSH_*` → `FR_*`、`dsh-auth-` cookie 前缀 → `fr-auth-`、`dsh-session-<id>.zip` → `fr-session-<id>.zip`、`DSH_WEB_URL` → `FR_WEB_URL`、`__DSH_REMOTE_ACCESS__` → `__FR_REMOTE_ACCESS__`、`__DSH_CONNECTION_RECOVERY__` → `__FR_CONNECTION_RECOVERY__`、`__DSH_BOOT_READY__` → `__FR_BOOT_READY__`、credentials scope `client-connection` → `web-connection`（id `browser-session` 不变）。协议 wire 字段（帧型名、`$events`、`ready`/`emit`/`waterfall`/`cancel`、`open`/`item`/`error`/`end`/`cancel`、`gateway/*` 错误码）逐字保留。
- **依赖方向**（PRD 4.5）：`fr-web` 是入口插件；`fr-web-connection` / `fr-web-gateway` / `fr-web-api` 是 Web 专项基础设施/适配器，不是入口；`fr-remote-access` / `fr-settings` / `fr-workspace` / `fr-schedule` / `fr-agent-preset` / `fr-feedback` / `fr-office-to-pdf` / `fr-plugin-inventory` 是领域服务，任何领域 crate 不得依赖入口 crate。跨插件契约常量进 `fr-wire`。
- **质量基线**：零警告零错误四关 + 七步合约流 + 每片 code-review 门禁 + commit 回执，与既有入口完全相同。前端构建与 Playwright 走独立 `scripts/check-web.sh`，不折进 Rust `check.sh`（避免把 node/pnpm 变成全仓硬依赖）。
- **B 案装配不变式**：`fr-web` 保留已裁的 `webserver + web-runtime` 合并（+ `frontend-static` child）；其余 dsh 行各自成插件。`fr-web` 提供 `webServer`，`fr-web-connection` 提供 `connection`，两者互相消费时用激活期 `ctx.inject` 惰性挂接，descriptor 不声明静态 inject 环；W0 用装配探点钉死。

## 1. 分工矩阵（dsh 真源 → fr 对应物）

> 规模口径：`src/` 下 `.ts/.tsx/.css` 全量（含 client 半、不含 tests）。v2 的 589/1788/2982 是“单文件/host 半”混用，本表统一改回全量；括号内注 host 半。

| dsh 真源 | 规模 | fr 对应物 | 形式 | 深度 |
|---|---|---|---|---|
| `host/webserver` | 708（index 589） | `fr-web::httpd` | 入口模块 | 全量（§3） |
| `bundle/web-app` | 424 + web patch 90 行 | `fr-web::runtime` | 入口模块 | 全量（§9） |
| `host/frontend-static` | 140 | `fr-web::static` | 入口模块 | 全量（§5） |
| `client/connection` | 2745（host 1788） | `fr-web-connection` | cdylib | 全量（§4） |
| `api/gateway` | 5629（host 2982） | `fr-web-gateway` | cdylib | 全量（SRC 死臂除外，§6） |
| `api/remotes` | 452（host 225） | `fr-web-gateway::events` | 模块 | 全量（§6.4） |
| `api/session-controller` | 8551 | `fr-web-api::session` | 模块 | 全量（§8.1） |
| `api/settings-controller` | 460 | `fr-settings` + `fr-web-api::settings` | cdylib + 模块 | 新建（§8.4） |
| `api/remote-access` | 947（host 574） | `fr-remote-access` | cdylib | 全量（§7） |
| `session-query/session-log-export` | 1165（host 约 800） | `fr-web-api::export` | 模块 | 全量（§8.2） |
| `client/file-upload` | 约 300 | `fr-web-api::upload` | 模块 | 全量（§8.3） |
| `api/job-controller` | 994 | `fr-jobs` + `fr-web-api::roster` | 既有 + 模块 | roster（§8.5） |
| `api/terminal-controller` | 1976 | `fr-terminals` + `fr-web-api::roster` | 既有 + 模块 | roster（§8.5） |
| `api/workspace-controller` + `api/workspace-files` | 1960 + 1386 | `fr-workspace` | cdylib | 新建（§8.5） |
| `schedule/schedule` + `schedule/tool-schedule` | 3921 | `fr-schedule` | cdylib | 新建（§8.5） |
| `preset/agent-preset-registry` | 1070 | `fr-agent-preset` | cdylib | 新建（§8.4） |
| `feedback/message-feedback` + `feedback/command-feedback` | 490 + 196 | `fr-feedback` | cdylib | 新建（§8.5） |
| `context/session-reference` | 997 | `fr-web-api::roster`（over `fr-session-query`） | 模块 | roster（§8.5） |
| `document/office-to-pdf` | 656 | `fr-office-to-pdf` | cdylib | 新建（§8.5） |
| `host/plugin-inventory` + `boot/plugin-manager` | 189 + 约 900 | `fr-plugin-inventory` + `fr-web-api::roster` | cdylib + 模块 | roster（无 npm，§8.5） |
| `apps/web` + 71 个 client 包 | 约 14.7 万行 TS/TSX + 3 万行 CSS | `web/`（React 18 + Vite 6） | app | 组件真源 = 静态样本页 v3（§10） |

## 2. 总体架构（B 案）

```
浏览器 SPA（React 18 + Vite 6；DOM/CSS 真源 = doc/appendix-web-sample v3）
  │  GET /?token=…                 GET /connect?token=…
  │  HTTP POST /api/<endpoint>…    GET /api/file
  │  POST /api/session/uploadFileBinary（streaming）
  │  GET /api/session.export       WS /api/remote.mux
  ▼
┌─ fr-web（入口 cdylib：webserver + web-runtime + frontend-static）
│   ├─ httpd      HTTP/1.1 + RFC6455 载体、TLS、gzip、exact/prefix 路由、
│   │             fallback、upgrade、index 注入、Expect: 100-continue
│   ├─ static     dist、index 过认证、traversal 403、MIME、405
│   └─ runtime    URL 行、open-browser、FR_WEB_URL、暴露警告、dist 锚点
│   provide: webServer, webApp
├─ fr-web-connection（cdylib）
│   ├─ trust      Host fence / Origin / sec-fetch-site
│   ├─ auth       launch token、HMAC cookie v1/v2、authorizeIndex、/connect
│   ├─ peer       principal/interactions/abort/scope
│   └─ bridge     buffered/streaming、300 MiB、响应侧断连、背压
│   provide: connection；lazy inject webServer
├─ fr-web-gateway（cdylib）
│   ├─ mux        /api/remote.mux、open/item/end/cancel、error 帧、心跳、appReady 死臂
│   ├─ schema     fr-schema exact named args、gateway/input-invalid、codec 挂点
│   └─ events     $events、$events/result、remote-events 白名单、hasLiveClient
│   provide: typertGateway；inject webServer/connection/remoteAccess
├─ fr-web-api（cdylib，RPC 适配器聚合）
│   ├─ session    session.* 19 方法、fileReferences、skills、/api/file
│   ├─ upload     fileUploads.upload + /api/session/uploadFileBinary
│   ├─ export     /api/session.export
│   ├─ settings   settings/credentials/llm/agentPresets
│   └─ roster     terminal/job/workspace/files/schedule/subagents/directoryPicker/
│                 messageFeedback/sessionFeedback/sessionReference/officeToPdf/pluginManager
│   inject: connection/typertGateway + 各领域服务
└─ 领域服务（非入口）
    fr-remote-access | fr-settings | fr-workspace | fr-schedule | fr-agent-preset |
    fr-feedback | fr-office-to-pdf | fr-plugin-inventory |
    fr-session/fr-agent-loop/fr-commands/fr-tools-builtin(goals/skills/user-questions/plan-mode)/
    fr-jobs/fr-terminals/fr-subagents/fr-permission-presets/fr-credentials/fr-llm/
    fr-attachment/fr-fs/fr-session-projections/fr-storage
```

- 事件投影形态复用 fr-sdk 判例：组合事件 → 单 worker 严格有序 → 下行帧；`on_event` 只入队，外来回调内禁止 require。
- 审批：`approval/request` 是 **waterfall-only**；fr-approval 当前是 service answerer，`fr-web-api::interaction` 需新增事件桥（把 answerer 请求经 `$events` 下发，等待 `$events/result`）。
- 提问：`user-questions/request` waterfall 负责阻塞路径；`userQuestions.answer`（unary）+ `attachWait`（stream）负责 continued 路径；两条都是 fail-closed。
- 会话日志语义零改动：Web 只是又一个会话消费者，`deriveMessages` 冻结重建路径不感知 Web。
- `fr-web` 与 `fr-web-connection` 的 webServer/connection 互消费用惰性 `ctx.inject`；descriptor 静态 inject 只写 `fr-web-connection` → `credentials` 这一条单向边，W0 探点钉死无环。

## 3. httpd（`fr-web`，host-webserver 全量移植）

- **载体栈**：协议面用成熟阻塞微依赖，手写只留胶水——HTTP 请求行/头解析 = `httparse`；chunked 双向 = `chunked_transfer`；WebSocket 握手/masking/分片/control 帧/close code = `tungstenite`（同步内核）；TLS = `rustls`（`StreamOwned` 同步用法）；gzip = `flate2`。手写：accept 循环、线程池、keep-alive/派发、路由双表、响应头拼装、`Expect: 100-continue` 应答（curl 大附件路径，钉测覆盖）。
- **拒因修正**：不用 axum/tokio 的理由不是“零 tokio 进插件”（`fr-tui` 已用 tokio），而是 Q69-B/Q77-A 的“网络/文件面阻塞、worker 线程承载，不新增 runtime”；不用 tiny_http 的理由是其请求/响应模型给不了 buffered/streaming 每路由声明制与响应侧断连判据，TLS 特性与工作区 rustls 约定不合（需在 W1-a 复核其 rustls feature）。
- **路由双表**：`exact`（逐字路径）与 `prefix`（`p` 与 `p/<anything>`）；最长前缀胜出；重复 `(kind, path)` 注册即错误；`fallback` 单席位（static_files 认领），第二家注册即错误；upgrade 注册表精确路径 WS 升级，重复路径即错误，未注册路径的 upgrade 直接销毁 socket；升级 socket 集合由载体持有，关闭时逐个销毁。
- **index 注入表**：`webserver/index-inject` 等价面——每次渲染 index 时按 activation 序收集结构化行（`global`/`script`/`script-src`/`script-preload`/`style`/`html`，placement `head`/`body`），再套 raw html→html tap 序；`renderIndex` = 结构化行先行、taps 后行；`<base href="./">` 由 static 追加；尾部必须有 `__FR_BOOT_READY__` settle 脚本。
- **gzip**：`compression: gzip` 时启用；level 0–9（默认 1）、threshold（默认 1024）；`content-range` 响应不压；`text/event-stream` 不压；`multipart/form-data` 强制可压；无 socket 的伪响应跳过；`Accept-Encoding` 协商 `gzip|identity`。**web profile 行固定 `gzip / 1 / 1024`**；schema 缺省仍是 `none`。
- **bind 校验**：host 必须是具体 IPv4/IPv6 字面量（域名拒绝，文案 `webserver: host "<value>" is not a concrete IPv4 or IPv6 address literal`）；**通配地址拒绝**（0.0.0.0/::/IPv4-mapped any，文案 `... is an unspecified (wildcard) address, which is not supported: binding every interface would expose remote code execution to the network; bind one concrete IPv4 or IPv6 address of a local interface instead`）；IPv4-mapped IPv6 归一；`::0.0.0.1` 十六进制尾改写为 `::1` 后再解析；`%zone` 只属接口选择、不进地址文本，非 loopback 带 zone 无 URL 形。
- **URL 形**：loopback 用规范文本（`::ffff:127.0.0.1`→`127.0.0.1`、`::0.0.0.1`→`[::1]`）；origin = 协议 + url-host + 监听端口。
- **TLS**：`tls: {cert-file, key-file}` 配置即 HTTPS；材料激活前一次性读取——不可读/空文件/PEM 非法/密钥不配对 → 初始化拒绝（fail-closed，文案族 `webserver: cannot read tls.cert-file <path>: ...` / `... is empty` / `... are not a usable certificate and key pair: ...`）；材料永不重读，换证书 = 重载；`rustls` 同步；TLS 握手完成前不入关闭清场表。
- **配置面**（fr-schema，kebab-case）：`host`（必填；web profile 缺省 `127.0.0.1`）/`port`（0 = OS 分配；web profile 缺省 3080）/`tls`/`compression`/`compression-level`/`compression-threshold-bytes`；`protocol`/`getOrigin()` 读取面同型。
- **每请求兜底**：handler 内失败不杀进程——单请求 400 + 警告；headers 已发则 destroy。
- **不打印 URL、不知 harness 概念、不服务文件**：dist 归 static，URL 行归 runtime。
- **协议硬化**（W1-a 必测，Node 免费提供而手写必须补）：CL+TE 冲突拒绝、重复 Content-Length、超长 header/请求行上限、HTTP/1.0 keep-alive、慢速 header/body 超时、pipelining、TLS 握手超时、WS 最大帧/消息上限。

## 4. connection（`fr-web-connection`，auth/trust/bridge/peer 全量移植）

### 4.1 trust（Host fence）

- 每个请求（浏览器形与否）过 fence：HTTP 下浏览器读请求不带 Origin/Sec-Fetch-Site，Host 是 rebinding 不可伪造的唯一头。
- `Host` 三选一：loopback 主机名（`localhost`/`[::1]`/`127.0.0.0`–`127.255.255.255` 四段判定）/等于 listener bind IP 字面量（任意端口）/命中 `trusted-hosts`（精确 `host:port`，无 port 条目通配任意端口）。
- trusted-hosts 条目必须经受 WHATWG 规范形解析不变（大小写除外）——path/userinfo/空白/悬挂冒号/零填充端口/非规范拼写（`0x7f.0.0.1`、百分号编码、不 bracket 的 IPv6）一律装载期拒绝（fail-loud）；IDN 以 punycode 声明。
- `Origin` 存在时必须与 Host 同 authority；Host 按 Origin 的 scheme 解析（HTTPS 代理走 HTTP 上游）；WHATWG 默认端口归一；`sec-fetch-site: cross-site` 拒绝；`Origin: null` 拒绝。
- 失败 403；“信任但未认证”401——两通道分离，钉测分开。

### 4.2 auth（启动令牌与浏览器会话）

- 进程启动铸造一枚随机 launch token；`?token=` 仅收 `GET /` 与 `/connect` 两处；拒绝 Authorization 头通道。
- `GET /` 带 token → 写 authority 绑定签名 cookie → **303** 到干净 `./`（token 从地址栏消失）；非根路径的 index 请求不收 token。
- cookie：HMAC-SHA256（32 字节密钥）、base64url、timing-safe 比较；payload v1（浏览器：authority/issuedAt/expiresAt）与 v2（API：加 PeerId）；密钥 = credentials 存储 `web-connection/browser-session` 记录（scope/id 两段 `credentialKey`；fr 品牌映射 `client-connection` → `web-connection`，id `browser-session` 不变；fr-credentials-local 持久化 `<FR_HOME>/.credentials.yaml` 同构），激活期加载或创建，请求期同步内存判定；删除/替换记录下次激活生效。
- cookie 属性：host-only、`Path=/`、`HttpOnly`、`SameSite=Strict`；`Secure` 当该 listener 为 HTTPS 时携带——只看接住 index 请求的 listener 协议，不看 publicUrl、不信转发头；默认 30 天（`cookie-max-age-days`）。
- **HTTPS 隔离**：cookie 名与签名 audience 均含 scheme——HTTP cookie 认证不了同 host:port 的 TLS listener；默认端口在 listener scheme 下归一。
- 过期/缺失/畸形/authority 不符 → 401；`authorizeIndex` 在 index 字节读取前认证。

### 4.3 Peer

- `Peer` = principal（`{kind:'owner'}` 或 API caller 类）+ `interactions: 'answer'|'none'`（缺省 answer；非页面 API caller 默认 none，非法/重复声明 400）+ abort signal（Peer 释放即 abort）+ 唯一 id（UUID）。
- `browserPeer`：认证浏览器共享；owner principal、answer。
- **API Peer**（`/connect`）：`GET /connect?token=...&interactions=answer|none` 即时建 Peer，**302** 返回 `./api/remote.mux` + 签名 API cookie；HTTP 可先于 WS 建立；无效/重复声明 400；一个 API socket 持有清场权——重复挂接 409、关闭即移除 Peer、此后用该 cookie 的 HTTP 拒绝；API cookie 与浏览器 cookie 同 authority 同名，但按 payload version 分道（v2 vs v1），同一 cookie jar 内会互相覆盖（文档如实写，不称“存储隔离”）；已在案的 unary 调用保留请求级取消，Peer 处置后 `invocation.peer.ctx` 不可再注册 effect。
- `admit(request)`：trust → 浏览器或 API 认证 → 返回活 Peer 或拒绝；`/api` 路由与 mux upgrade 都走 admit。
- 处置检查先于载荷读取（`gateway/peer-disposed`，unary/streams/$events/$events/result 四路同判）。

### 4.4 bridge（`/api` 前缀）

- 每条 exact 路由**装载前声明** `buffered` 或 `streaming` 请求体处理，桥先读声明再读字节。
- buffered：Content-Length 预检 + 累计计数双帽 300 MiB（200 MiB 聚合图片 base64 膨胀 + 余量取整）→ 413 + `connection: close`；内存即驻留上界。
- streaming：请求体按流转发（duplex half）；响应开始时请求未读完 → 响应头加 `connection: close` 并在完成后销毁请求侧。
- **断连检测挂响应侧**：request `close` 在 body 消费完即触发（Node 16+ 判据），以响应 `close` + `writableEnded` 区分正常结束与客户端消失，断连即 abort handler signal。
- 响应写出尊重背压：写满等 drain，close 也解除等待；客户端取消传请求级 signal。

## 5. static_files（`fr-web`，frontend-static 全量移植）

- dist 锚点 = 装配事实（bundle 工作区知识，`FR_WEB_DIST` 构建前置；非用户配置）；存在性是请求期关切——不触 fallback 的组合可无 dist 启动。
- fallback 席位语义：非 GET/HEAD（无命名路由命中时）405；路径解码后解析；**traversal 拒绝**：目标必须是 dist 根自身或其下（`sep` 判据，Windows 同构）；403。
- index（dist 根或配置 index 路径）：先 `authorizeIndex`，后 `renderIndex`（注入表 + taps + `<base href="./">`）；其余资产**公开**（不过认证）。
- MIME 白名单逐字：`.html/.js/.css/.svg/.json/.map/.webmanifest/.gz`（gz = `application/gzip`，自身字节，绝不当 Content-Encoding）；未知扩展 `application/octet-stream`。
- 文件错误分类：ENOENT/EISDIR/ENOTDIR → 404；其余文件系统错误上抛给 httpd 每请求兜底（400 面）。
- **dist 缺席分两种**：frontend 包不可解析（`resolveDistIndex` 失败）→ 激活失败并提示构建；dist 文件缺失 → 每个 index/资产请求 404，启动不受阻。`FR_WEB_DIST` 缺席时 web e2e 钉测按设计 fail（构建前置），与运行期 404 不矛盾。

## 6. gateway（`fr-web-gateway`，gateway 2982 行 host 半移植）

### 6.1 逻辑流（stream-protocol.ts 逐字）

- WS 路由 `/api/remote.mux`（exact，upgrade 注册）；浏览器上行四型：`{type:'open',streamId,endpoint,payload}` / `{type:'item',streamId,value?}` / `{type:'end',streamId}` / `{type:'cancel',streamId}`；Host 下行三型：`{type:'item',streamId,value?}` / `{type:'error',streamId,error:{code,message,details}}` / `{type:'end',streamId}`；全部 JSON 文本帧。binary 帧 `close(1003,'text messages required')`；非 JSON/非法帧 `close(1008,'invalid Remote stream request')`；重复 `open` 同样 1008。
- 每逻辑流独立可取消；downlink 完成即归还 uplink 迭代器，未读 item 丢弃；已结束流的 item/end/cancel 静默丢弃，唯一重复 open 是协议违规关 socket。
- uplink 预算：每流 `stream-inbox-bytes` 262144，按整条 WS 文本帧 UTF-8 字节计（含 frame overhead）；溢出以 `gateway/uplink-overflow` 失败，`end` 后 item 以 `gateway/protocol` 失败；两者都以 `error` 帧下发，socket 不断。
- `$events` 内部端点：注册的远端事件源；`open` 的 `payload` 必须恰好是 `{args:{}}`（否则 `gateway/arguments-invalid`）；开流即归还 uplink（item 丢弃）；首帧 `{type:'ready',clientId,host:{home}}` 先于一切事件；下行帧 `{type:'emit',event,args}` / `{type:'waterfall',event,eventId,agentId,request}` / `{type:'cancel',eventId}`；`$events` 与 `$events/result` 都要求 `peer.interactions==='answer'`（否则 `gateway/interactions-forbidden`），只有 owner Peer 接收 waterfall，回执必须来自持有该事件流的同一 Peer；waterfall 应答走 `$events/result` HTTP RPC：`{clientId,eventId,outcome:{kind:'next'}|{kind:'result',value?}|{kind:'rejected',error:{name,message,code?,details?}}}`，校验函数逐字移植（`parseRemoteEventResult`）。
- 心跳：Host 每 `websocket-heartbeat-interval-ms`（默认 2000）发 Ping；Pong/任一收帧/一次“先进本地发送缓冲再完成”的下行写算活动，立即完成的下行写不算；`MAX_MISSED_HEARTBEATS=2`，第 2 次未响应后的下一 tick `terminate()`（约 2–3 个间隔）。
- `app-ready` 闸：dsh 在应用启动成功后才注册 upgrade 路由；fr 为启动期一次装配，无 live reload/重启窗口——该闸为**死臂**，保留判据注释，不列入验收。

### 6.2 schema gate（typert 等价校验层）

- 校验引擎 = `fr-schema`（CONFIG-3 单一真源）；每 RPC 端点声明 fr-schema 描述符；**exact named args**——收到的对象按描述符白名单剔除未声明字段，再逐字段 codec 校验；失败 `gateway/input-invalid`（带 field 路径）；校验产物即派发入参。
- codec 挂点：encode/decode 双向可选；无 codec 端点要求严格 JSON 值；binary 结果经 multipart 投影（§8.6）。
- `lookup`/Context 身份：`agent`/`session` 参数按 wire 的 `agentId`/`sessionId` 解析，浏览器不传对象；SRC dev-fallback 臂**不移植**（dsh 自标 development fallback，strict 全覆盖后不可达，死臂注释）。
- 取消：取消感知方法的 `signal` 是描述符元数据，由 mux 注入（最后参数），非 wire 字段。

### 6.3 access 决策点（gateway 侧）

- 非 owner 调用：`assertPeerLive` → `resolveDescriptor` → `assertExactArguments` → `validateArguments`（codec decode）→ **access decide** → lookup 解析/派发。access 在 **lookup 解析前**、但**在 codec 解码后**；拒绝的调用不激活任何 lookup。
- `action = "<namespace>/<method>"`；资源解析与 `remote-access/denied` details 见 §7；事件转发同样在帧级做 access 决策。

### 6.4 remote-events 白名单

- dsh 唯一真源 `packages/api/remotes/src/remote-events.ts`，28 条（2 waterfall + 26 emit）。fr 侧必须逐条标注 live / 需新增桥 / 死源 / 排除；完整表见 §11.6。
- `api-remotes` 的 client 半是 `ctx.remote.$on` 的 key face；fr 的 React 客户端只消费 live 条目，死源不写类型。
- `hasLiveClient()` 属 gateway：只计未取消的 owner answering 流；非 owner 广播流、裸 WS、已取消但 iterator 未清理的流都不计。

## 7. remote-access（`fr-remote-access`，api/remote-access 全量移植）

- 单策略 per principal kind：二次注册即错误；`bindings()` 每次决策/过滤/快照重算，**不跨决策缓存**（时间态语义）；bindings/condition/explain 抛错 → `policy-failed`，同策略后续失败静默直至 `invalidate()` 或注册变更（首失败日志）。
- `decide({principal,action,resources,args?})`：Gateway 在 lookup 解析前调用（decode 后）；返回 allow / `{deny,reason}`；拒绝 → `remote-access/denied` details `{action,reason}`；owner 恒 allow；`remoteAccess/follow` 恒 allow（动作名是 camelCase，不是 `remote-access/follow`）。
- 资源解析三优先级：方法 `resources` reader > lookup 参数 provider 声明 > `typert.resources` 默认字段（fr 对应：fr-wire 资源注册表）；无资源 → `global`；资源独立——`global` 授权不外推；无效资源（空列表/非串 id/事件 reader 返回 undefined）→ `resource-invalid`，不经 decide 直接拒。
- 事件帧：动作名 `event:<name>`，按转发条目 reader 命名的资源整帧决策，拒则对该流丢弃（payload 永不修剪）；每事件至多一资源，集合变更走 follow 流逐项 `allows()`。
- 快照与 follow：`snapshotFor(principal)` = baseline（资源→无参可 allow 的动作序集；`event:` 动作不入快照；空集无行）；`remoteAccess/follow` 流 = baseline + upsert/remove，signal 中止或服务卸载即终；仅在 `invalidate()` 与策略注册/移除后重算；owner baseline = `{type:'baseline',owner:true}`。
- index 注入：恒发 `__FR_REMOTE_ACCESS__` 全局行 = owner baseline；非 owner 页由业务行后置覆写（注入表顺序语义，§3）。
- 非 owner 策略提供方：M5 只有机制，没有业务策略；W2 用测试策略钉 decide/快照/follow，真实策略随 liveshare 类业务另裁。
## 8. Web RPC 适配层（`fr-web-api`）

> 端点名、mode、wire args、源码锚点的完整清单见 §11.3–§11.5；本节只写行为与边界。

### 8.1 session namespace（19 方法）

- 读：`session.list`（`cursor` 保留未用，返回全部可见行）/`search`/`page`（历史分页）/`projections`/`follow`（stream：事件帧 + 无游标 assistant-stream 帧）/`control`（stream：baseline + projection 替换帧）。
- 写：`create`/`rename`/`fork`/`prompt`/`cancel`/`updateQueue`。
- 模型：`selectModel`/`modelCatalog`/`initializeDefaultModel`。
- 附件/文件：`attachment`（读已入日志的图片，base64/multipart）/`canOpenWorkspacePath`/`openWorkspacePath`/`workspacePathApplications`（native 打开；fr 无 native 时返回 false / 结构化不可用）。
- `session.fork` 迁移未完成 → `session/migration-required`；`prompt` 显式 resume 后采纳；`cancel` 不丢 pending inbox；`updateQueue` 只改仍 pending 的 occurrence。
- `fileReferences.list`、`skills.list` 是独立 namespace，归本模块；前者按 agent cwd 列 `@` 候选，后者列 user-invocable skills（不加载 body）。

### 8.2 精确 HTTP 路由

| route | methods | body | 用途 |
|---|---|---|---|
| `/api/session.export` | GET/HEAD | buffered | 会话 ZIP 导出 |
| `/api/session/uploadFileBinary` | POST | streaming | 附件 raw 上传 |
| `/api/file` | GET/HEAD | buffered | 内联图片/文件读取（绝对路径 + fs 解析；`nosniff` + CSP `sandbox`） |
| `/api/present.host` | GET | buffered | deliverables desktop 元数据 |
| `/api/changes.summary` | GET | buffered | 变更摘要 |
| `/api/present.open` | GET/POST | buffered | 打开交付物 |
| `/api/changes.open` | GET/POST | buffered | 打开变更文件 |
| `/api/changes.diff` | GET | buffered | 变更 diff |

- `/api/file`：`path` 必须是非空绝对路径且不含 NUL；`fs.resolve` 后按 `fs.readBytes` 带上限读取；`FS_NOT_FOUND`→404、`FS_NOT_REGULAR_FILE`/`FS_PERMISSION_DENIED`/`FS_SANDBOX_DENIED`→403、`FS_TOO_LARGE`→413、`FS_ABORTED`→499；HEAD 只回 `Content-Length` 与类型。
- `/api/session.export`：`sessionId` 必带非空、`includeDescendants ∈ {true,false}` 可选，违规 400；依赖缺席 500 且**不回显宿主路径**；session 未找到 404；活跃会话先 flush；ZIP 流式；条目 = 日志正文 + `files/<prefix>/<digest>/<name>` + `media/<attachmentId>.<ext>`；文件名 `fr-session-<安全段(id)>.zip`；HEAD 取消 body；`/export` 命令无参、有参报 error 文案族。
- deliverables 路由为 roster 项，W5 落地；`/api/present.host` 返回 `{name,available,fileManager}`，fr 无 native 时 `available:false`、`fileManager:null`。

### 8.3 附件上传与 `/api/file`

- 两条上传路径：`fileUploads.upload`（unary，`EncodedFileUploadRequest`：base64 + 可选 name）与 `POST /api/session/uploadFileBinary`（raw streaming，`multipart/form-data` 或原始字节，按 `file-upload` 的协议解析）。两者都写 fr-attachment 的 content-addressed 存储并返回 staged receipt；receipt 由后续 `session.prompt`/`commands.execute` 认领。
- 上限：聚合图片上限跟随 fr-attachment（dsh 200 MiB 同值）；`/api` buffered body 帽 300 MiB；`/api/file` 单文件帽 = 图片上限；超限 413。
- `session.attachment` 只读**已入会话日志**的图片（authorization 按 session/attachment identity），不是上传端点；上传返回的 receipt 不能直接当 `session.attachment` 的入参。
- 图片草稿预览、拖拽/粘贴由前端本地 object URL 完成，上传成功后才进入 prompt/queue。

### 8.4 settings / credentials / llm / agentPresets

- **settings**（新建 `fr-settings`）：`describe` 返回命名空间/字段/版本；`update`/`replace`/`mutate` 带 `expectedRevision` 做乐观并发；`openSettingsDocument` 打开底层文档（fr 对应 `fr.patch.yml`/settings 文档）；`settings/document-updated` 在写入后发射。命名空间至少覆盖 `general`/`models`/`agent-loop`/`shell`/`subagent`/`web-search`/`session-log`/`plugins`（与 dsh `ui-settings-*` 对位；具体清单 W3 合同定）。
- **credentials**：`describe(refs)` 返回掩码状态，`set(ref,value)`、`unset(ref)`；底层 `fr-credentials`；事件 `credentials/record-updated`/`reference-updated` 已有。
- **llm**：`listProviders`/`listConfigurableProviders`/`remoteDiscoverModels`；底层 `fr-llm`；`llm/adapters-updated` 在 fr-llm 目前**未发射**，设置页要热刷新就必须新增 emit（W3 钉测）。
- **agentPresets**（新建 `fr-agent-preset`）：`remoteExportList`/`readDocument`/`select`；`agent-preset/selected` 事件随注册表落地；fr 无 preset 注册表时该 namespace 为死源，不写进 M5 验收。

### 8.5 roster（2026-11-22 裁决全量移植）

| namespace | fr 承载 | 行为要点 |
|---|---|---|
| `workspace` | `fr-workspace` | 工作区 CRUD/排序/归档/pin + `follow` 重连快照；dsh `workspace-controller` 1:1。 |
| `workspaceFiles` | `fr-workspace` | `read`/`readBytes`/`stat`/`list`/`changes`；按 `WorkspaceFileScope` 限定 root，fs 策略拒绝越界；`changes` 是 agent 写变更流。 |
| `terminal` | `fr-terminals` + `fr-web-api` | `environment`/`shells`/`list`/`create`/`retain`/`attach`/`rename`/`close`；`attach`/`retain` 是 stream；终端字节走 stream 帧，不混 RPC 信封。 |
| `job` | `fr-jobs` + `fr-web-api` | `list`/`follow` 双 stream + `kill`；`job.follow` 是单 job 观察记录。 |
| `schedule` | `fr-schedule` | `list`/`catalog`/`history`/`delete`/`update`；到期 occurrence 作为原 session 的 follow-up 投递；`schedule/changed` 随服务发射。 |
| `subagents` | `fr-subagents` + `fr-web-api` | `prompt`/`interruptByParent`；子会话按 `parentSessionId` 归属，UI 只读子会话时间线。 |
| `directoryPicker` | `fr-web-api::native` | `pick`/`list`/`createDirectory`；web 走 browse 后端，desktop 原生对话框为死臂/可选。 |
| `messageFeedback` | `fr-feedback` | `list`/`put`/`delete`，按 message id + principal 存储。 |
| `sessionFeedback` | `fr-feedback` | `record`；`feedback/record` 事件已有（PRD 19.2 条 46 文案），RPC 面新增。 |
| `sessionReferenceResolver` | `fr-web-api::roster`（over `fr-session-query`） | `remoteExportCandidates`：按 query 列可引用的会话候选；不新建服务，读 session-query。 |
| `officeToPdf` | `fr-office-to-pdf` | `render`/`getGeneration`；外部转换器（LibreOffice 类）按子进程执行，超时/大小帽 fail-closed；转换器缺席 → 结构化不可用。 |
| `pluginManager` | `fr-plugin-inventory` + `fr-web-api` | `listPlugins`/`listBundles`/`registries`/`inspect`/`setPluginEnabled`/`setBundleEnabled` 走 fr 的 patch/profile 行；`installBundle`/`removeBundle`/`setVersionExemption`/`listVersionExemptions`/`waitForInstall`/`cancelInstall` 按 PRD 19.2 条 26 返回 fr 结构化拒绝（无 npm/HMR/registry），不伪造安装能力。 |
| `pluginInventory` | `fr-plugin-inventory` | `list`：当前装配行只读快照（id/name/enabled/phase=null）。 |
| `pluginRegistryProbe` | `fr-plugin-inventory` | `fastest`：无 registry 时返回不可用；死臂注记。 |

### 8.6 RPC 契约纪律

- **exact named args**：wire 只收对象；未声明字段剔除；缺失必填/类型错 → `gateway/input-invalid`（带 field）；`lookup:agent`/`lookup:session` 由 Host 解析，浏览器不传对象。
- **binary/multipart**：含字节的结果按 dsh 的 multipart 投影（元数据 + 字节附件），客户端按 `Uint8Array`/`ArrayBuffer` 解码；纯 JSON 结果不包 multipart。
- **取消**：`signal` 由 mux 注入最后参数；stream 的 cancel 帧触发 `abort`，不进入 wire args。
- **错误码**：`gateway/*`（protocol/input-invalid/uplink-overflow/peer-disposed/interactions-forbidden/…）、`session/*`（migration-required/projections-unavailable/…）、`remote-access/denied`；错误 details 逐字。
- **HEAD**：同路由同状态，取消 body；`/api/session.export` 与 `/api/file` 明确支持。
- **不做**：`session/new`、`session/resume`、`session/close`、`log/read` 不是 dsh 端点；`session.control` 是真实 stream 端点（v2 误删）。日志浏览面直接消费 `session.page`/`session.follow`，若样本页要原始 JSONL 行，另开 fr 自有 `log/read` 并在 19.2 登记（当前不列入 M5）。

## 9. 装配与 CLI（B 案）

### 9.1 web profile 装配行

| crate | 形式 | provide | inject（静态） | 职责 |
|---|---|---|---|---|
| `fr-web` | 入口 cdylib | `webServer`、`webApp` | —（惰性 `connection`） | httpd + static + runtime glue；保留已裁的 webserver+web-runtime 合并 |
| `fr-web-connection` | cdylib | `connection` | `credentials`（惰性 `webServer`） | trust/auth/peer/bridge；`/api` + `/connect` |
| `fr-web-gateway` | cdylib | `typertGateway` | `webServer`、`connection`、`remoteAccess` | mux/schema/events |
| `fr-web-api` | cdylib | `webApi`（marker） | `connection`、`typertGateway` + 各领域服务 | RPC 适配器 + exact routes |
| `fr-remote-access` | cdylib | `remoteAccess` | — | access 策略 |
| `fr-settings` | cdylib | `settings` | `storage`（fr-config 宿主库直链） | settings 文档/命名空间 |
| `fr-workspace` | cdylib | `workspace`、`workspaceFiles` | `fs`、`session-query` | 工作区/文件 |
| `fr-schedule` | cdylib | `schedule` | `storage`、`agent` | 排程 |
| `fr-agent-preset` | cdylib | `agentPresets` | `storage` | preset 注册表 |
| `fr-feedback` | cdylib | `messageFeedback`、`sessionFeedback` | `storage` | 反馈 |
| `fr-office-to-pdf` | cdylib | `officeToPdf` | `fs`、`subprocess` | Office 转换 |
| `fr-plugin-inventory` | cdylib | `pluginInventory`、`pluginManager` | —（fr-config/loader 宿主面） | patch/loader 行只读/写 |

- 既有域行照常挂：`fr-session`、`fr-agent-loop`、`fr-commands`、`fr-tools-builtin`（goals/skills/user-questions/plan-mode）、`fr-jobs`、`fr-terminals`、`fr-subagents`、`fr-permission-presets`、`fr-credentials`、`fr-llm`、`fr-attachment`、`fr-fs`、`fr-session-projections`、`fr-storage`、`fr-working-directory`。
- `fr-web` 与 `fr-web-connection` 的互相消费用惰性 `ctx.inject`；W0 用真实装载探点钉“无 descriptor 静态 inject 环、两端服务都可用”。
- profile patch `web` = 入口默认 bundle 恒在层 1；用户 patch 只叠加/覆盖行。

### 9.2 配置面（按 crate 分开，kebab-case）

- **`fr-web`（listener + runtime）**：`host`（默认 `127.0.0.1`）/`port`（默认 3080，0=OS 分配）/`tls:{cert-file,key-file}`（两字段 required；只给一个=用法错误；明文默认）/`compression`（web 行固定 `gzip`）/`compression-level`（1）/`compression-threshold-bytes`（1024）/`open-browser`（true）/`print-url`（true）/`public-url`（null）/`surface-context`（true）。
- **`fr-web-connection`**：`trusted-hosts`（[]）/`cookie-max-age-days`（30）/`max-request-body-bytes`（314572800）/`recovery:{backoff-base-ms:500,backoff-factor:2,backoff-max-ms:10000,generation-ready-warn-ms:3000,generation-ready-timeout-ms:15000}`。
- **`fr-web-gateway`**：`websocket-heartbeat-interval-ms`（2000）/`stream-inbox-bytes`（262144）。
- **`fr-web-api`**：`export-compression-level`（6）/`upload-max-bytes`（300 MiB，与 bridge 帽一致；图片上限读 fr-attachment）。
- **领域服务**：`fr-settings` 的 settings 文档根、`fr-workspace` 的 root/read 帽、`fr-schedule` 的 storage 表、`fr-agent-preset` 的 preset 根、`fr-feedback` 的 storage 表、`fr-office-to-pdf` 的 converter 命令/超时/大小帽、`fr-plugin-inventory` 的 profile/patch 路径——W3–W5 合同逐项定，不在这张总表里抢跑。
- 若某 crate 不合并，以上分组就是各自 schema；不允许再写成一个平面键表。

### 9.3 CLI 旗标（`fr --profile web`）

- `--host <host>`：一个具体本地 IPv4/IPv6，永不通配；`--port <port>`：数字，0 让 OS 分配。
- `--tls-cert <file>` + `--tls-key <file>`：成对；只给一个=用法错误；都不给=明文 HTTP。
- `--public-url <url>`：广告根；`--trusted-host <authority...>`：变参、可重复，每个值一个 authority。
- `--no-open`；`--help`。
- **没有 `--no-print-url`**；`print-url` 只走配置。
- `fr --profile web --help` 不提供 `webStartup`，不绑端口。

### 9.4 非容器部署形态（dsh public deployments 全量）

```bash
fr --profile web --no-open \
  --host "$(hostname -i | awk '{print $1}')" \
  --public-url https://app.example/ \
  --trusted-host app.example
```

- `hostname -i`（小写 i），不是 `-I`；`--host` 只取一个地址。
- `--public-url` 只管广告（打印/打开/`FR_WEB_URL`/runtime context），**不给任何信任**；浏览器可见 authority 必须同时 `--trusted-host`。
- `--tls-cert/--tls-key` 不跟随 `--public-url`（listener 证书覆盖浏览器拨号 authority）；无 ACME/无自签回退/无重定向 listener。
- 广告 URL 与 trust fence 都不保护端口本身，端口收敛属部署方。
- `public-url` 解析：ASCII 空白/控制字符拒、绝对 http(s)、query/fragment 拒、userinfo 拒（含空 user）、空 authority 拒、pathname 尾斜杠归一。
- 非 loopback 暴露警告只按 **listener 协议**判（明文 HTTP 非 loopback 即警告，HTTPS 广告不豁免）；`--host 0.0.0.0` 在 CLI 与 httpd schema 两层拒绝；SSH 启动仍打印 URL 但抑制开浏览器。
- URL 行：Loader settle + required-id 审计后打印 `fr web: <authenticatedUrl>`（品牌日志行，不是子命令；命令仍是 `fr --profile web`；广告 root + `?token=...`）；`open-browser` 且非 SSH 时开默认浏览器；打开器失败 → stderr 手动 URL 警告。
- `FR_WEB_URL` bash 运行时变量（surface-context；品牌映射）。

## 10. 前端（`web/`）

- **工程**：`web/`（workspace 顶层），React 18 + Vite 6 + TypeScript；产物 `web/dist`；生产入口 `FR_WEB_DIST` 指向 dist。构建走独立 `scripts/check-web.sh`（node/pnpm 是 web 门禁的显式前置，不进 Rust `check.sh`）。
- **组件真源 = 静态样本页 v3**（2026-11-22 裁决③）：`doc/appendix-web-sample/` 的 DOM 结构、令牌表、组件几何、CSS 类名映射为 `web/src/` 的组件与样式；令牌表五件（`tokens.css`/`dsh-base.css`/`dsh-elevation-font.css`/`dsh-scrollbar.css`/`dsh-corner-shape.css`/`dsh-focus.css`）逐字复制。
- **样本 v3 完成门（W0 前置）**：v2 样本只覆盖 chat/trajectory/approval/设置页形状；`index.html` 中 plan/goal/fork/attach/slash 出现 0 次。W1-e 前必须补：plan 面板、goal 面板（goals.* 的 get/edit/pause/resume/complete/clear）、fork 入口、附件上传/拖拽/粘贴/草稿预览、斜杠命令菜单、以及 roster 面（terminal/jobs/workspace/files/schedule/subagents/settings/pluginManager/deliverables）。样本未补齐前不启动对应切片。
- **传输客户端**：fetch POST（RPC）+ WebSocket（mux）+ 恢复梯（500ms→1s→2s→4s→8s→10s 封顶持续，50–100% jitter；ready warn 3s 不取消、timeout 15s abort；`$events` 为唯一 generation 源；ended/错误/非 ready 开场/畸形帧任一 → generation 失效重连）。
- **e2e**：Playwright 覆盖 18.5 九项 + roster 面 + TLS 一次 https 会话 + 反代部署面；组件快照与样本页对照。
- **样本与实现的关系**：样本是 DOM/CSS 真源，行为/协议真源仍是 dsh 源码；样本不得引入 dsh 没有的交互语义，实现不得偏离样本的几何与令牌。

## 11. RPC 方法面与转发事件面（源码锚定）

> 端点名、mode、wire args、源码行号来自 dsh 检出 `687f282e…` 的 `TypertRemoteService` + `@Remote` 扫描；事件表来自 `packages/api/remotes/src/remote-events.ts`。口径：`signal` 由 carrier 注入，不是 wire 字段；`lookup:agent`/`lookup:session` 由 Host 按 `agentId`/`sessionId` 解析；`mode=stream` 走 `/api/remote.mux`，`unary` 走 `/api` HTTP RPC。

### 11.1 18.5 九项 → 端点映射

| 18.5 能力 | dsh 端点/路由 | 说明 |
|---|---|---|
| 1 本地 HTTP 服务器 | `fr-web::httpd` | 无 RPC；默认 `127.0.0.1:3080`。 |
| 2 会话列表与续用 | `session.list` / `search` / `create` / `rename` / `page` / `follow` / `prompt`；`workspace.follow` | `session.list` 的 `cursor` 保留未用；历史分页在 `session.page`。 |
| 3 对话时间线 | `session.follow` / `page` / `projections` / `control`；`$events` 的 `api-session/*`；`/api/file`；`session.attachment` | `follow` = live 事件 + 无游标 assistant-stream 帧；`/api/file` 负责内联图片/文件。 |
| 4 附件上传/拖拽/粘贴 | `fileUploads.upload` + `POST /api/session/uploadFileBinary`；`session.attachment`（读） | 上传是 raw streaming route；`session.attachment` 只读已入日志图片。 |
| 5 审批与 ask_user_question | `approval/request` waterfall；`user-questions/request` waterfall；`userQuestions.answer` / `attachWait` | approval 只有 waterfall；questions 阻塞路径走 waterfall，continued 路径走 RPC + `attachWait`。 |
| 6 斜杠命令 | `commands.list` / `execute`；`skills.list`；`fileReferences.list`；`permissionPresets.catalog` | 是 `commands.execute`，不是 `commands.run`。 |
| 7 plan mode 与 goal 面板 | `session.projections`（`plan` projection）+ `goals.*` + `goal/activation-changed` | dsh 有 `goals` 七个方法；fr 已有 goals 服务。 |
| 8 会话 fork | `session.fork` | 迁移未完成 → `session/migration-required`。 |
| 9 设置 | `settings.describe` / `update` / `replace` / `mutate` / `openSettingsDocument`；`credentials.describe` / `set` / `unset`；`llm.listProviders` / `listConfigurableProviders` / `remoteDiscoverModels`；`agentPresets.*` | `fr-settings` 新建；`settings/document-updated` 随服务发射。 |

### 11.2 精确 HTTP 路由

| route | methods | body | 用途 | fr |
|---|---|---|---|---|
| `/api/session.export` | GET/HEAD | buffered | 会话 ZIP 导出 | `fr-web-api::export` |
| `/api/session/uploadFileBinary` | POST | streaming | 附件 raw 上传 | `fr-web-api::upload` |
| `/api/file` | GET/HEAD | buffered | 内联图片/文件读取 | `fr-web-api::session` |
| `/api/present.host` | GET | buffered | deliverables desktop 元数据 | `fr-web-api::roster` |
| `/api/changes.summary` | GET | buffered | 变更摘要 | `fr-web-api::roster` |
| `/api/present.open` | GET/POST | buffered | 打开交付物 | `fr-web-api::roster` |
| `/api/changes.open` | GET/POST | buffered | 打开变更文件 | `fr-web-api::roster` |
| `/api/changes.diff` | GET | buffered | 变更 diff | `fr-web-api::roster` |
| `/connect` | GET | — | API token exchange → 302 `./api/remote.mux` | `fr-web-connection` |
| `/api/remote.mux` | WS upgrade | — | 逻辑流 mux | `fr-web-gateway` |

### 11.3 核心面（18.5 直接消费）



| endpoint | mode | wire args | 源码 | fr 承载 |
|---|---|---|---|---|
| `session.list` | unary | SessionListRequest（`cursor` 保留未用） | `api/session-controller/src/index.ts:275` | fr-web-api::session |
| `session.search` | unary | request: SessionSearchRequest | `api/session-controller/src/index.ts:289` | fr-web-api::session |
| `session.create` | unary | request: SessionCreateRequest | `api/session-controller/src/index.ts:300` | fr-web-api::session |
| `session.selectModel` | unary | request: SessionSelectModelRequest | `api/session-controller/src/index.ts:310` | fr-web-api::session |
| `session.initializeDefaultModel` | unary | — | `api/session-controller/src/index.ts:319` | fr-web-api::session |
| `session.modelCatalog` | unary | — | `api/session-controller/src/index.ts:337` | fr-web-api::session |
| `session.canOpenWorkspacePath` | unary | — | `api/session-controller/src/index.ts:346` | fr-web-api::session |
| `session.openWorkspacePath` | unary | request: SessionOpenWorkspacePathRequest | `api/session-controller/src/index.ts:367` | fr-web-api::session |
| `session.workspacePathApplications` | unary | request: { readonly path: string } | `api/session-controller/src/index.ts:397` | fr-web-api::session |
| `session.rename` | unary | request: SessionRenameRequest | `api/session-controller/src/index.ts:430` | fr-web-api::session |
| `session.fork` | unary | request: SessionForkRequest | `api/session-controller/src/index.ts:442` | fr-web-api::session |
| `session.prompt` | unary | request: SessionPromptRequest | `api/session-controller/src/index.ts:461` | fr-web-api::session |
| `session.attachment` | unary | request: SessionAttachmentRequest | `api/session-controller/src/index.ts:493` | fr-web-api::session |
| `session.updateQueue` | unary | request: SessionUpdateQueueRequest | `api/session-controller/src/index.ts:503` | fr-web-api::session |
| `session.cancel` | unary | request: SessionCancelRequest | `api/session-controller/src/index.ts:513` | fr-web-api::session |
| `session.page` | unary | request: SessionPageRequest | `api/session-controller/src/index.ts:524` | fr-web-api::session |
| `session.follow` | stream | request: SessionFollowRequest | `api/session-controller/src/index.ts:536` | fr-web-api::session |
| `session.projections` | unary | request: SessionProjectionsRequest | `api/session-controller/src/index.ts:547` | fr-web-api::session |
| `session.control` | stream | — | `api/session-controller/src/index.ts:598` | fr-web-api::session |
| `commands.list` | unary | lookup:agent | `interaction/commands/src/index.ts:314` | fr-commands + fr-web-api |
| `commands.execute` | unary | lookup:agent; line: string; submittedAttachments: readonly CommandSubmitAttachment[] | `interaction/commands/src/index.ts:360` | fr-commands + fr-web-api |
| `fileUploads.upload` | unary | lookup:agent; request: EncodedFileUploadRequest | `client/file-upload/src/index.ts:104` | fr-web-api::upload + fr-attachment |
| `fileReferences.list` | unary | lookup:agent; query: string | `api/session-controller/src/file-references.ts:32` | fr-web-api::session |
| `skills.list` | unary | request: SkillListRequest | `api/session-controller/src/skill-catalog.ts:35` | fr-tools-builtin.skills + fr-web-api |
| `userQuestions.answer` | unary | lookup:agent; callId: ToolCallId; answer: AskUserQuestionAnswer | `interaction/user-questions/src/index.ts:164` | fr-tools-builtin.user-questions + fr-web-api |
| `userQuestions.attachWait` | stream | lookup:agent; callId: ToolCallId | `interaction/user-questions/src/index.ts:215` | fr-tools-builtin.user-questions + fr-web-api |
| `goals.get` | unary | lookup:agent | `goal/goal/src/index.ts:276` | fr-tools-builtin.goals + fr-web-api |
| `goals.edit` | unary | lookup:agent; ref: GoalRef; request: EditGoalRequest | `goal/goal/src/index.ts:328` | fr-tools-builtin.goals + fr-web-api |
| `goals.pause` | unary | lookup:agent; ref: GoalRef | `goal/goal/src/index.ts:351` | fr-tools-builtin.goals + fr-web-api |
| `goals.resume` | unary | lookup:agent; ref: GoalRef | `goal/goal/src/index.ts:363` | fr-tools-builtin.goals + fr-web-api |
| `goals.complete` | unary | lookup:agent; ref: GoalRef | `goal/goal/src/index.ts:390` | fr-tools-builtin.goals + fr-web-api |
| `goals.clear` | unary | lookup:agent; ref: GoalRef | `goal/goal/src/index.ts:432` | fr-tools-builtin.goals + fr-web-api |
| `goals.remoteExportCreate` | unary | lookup:agent; request: CreateGoalRequest | `goal/goal/src/index.ts:646` | fr-tools-builtin.goals + fr-web-api |
| `permissionPresets.catalog` | unary | — | `interaction/permission-presets/src/index.ts:292` | fr-permission-presets + fr-web-api |
| `settings.describe` | unary | — | `api/settings-controller/src/index.ts:97` | fr-settings + fr-web-api |
| `settings.update` | unary | ns: string; patch: Record<string, JsonValue>; expectedRevision: number \| undefined | `api/settings-controller/src/index.ts:115` | fr-settings + fr-web-api |
| `settings.replace` | unary | ns: string; section: Record<string, JsonValue>; expectedRevision: number \| undefined | `api/settings-controller/src/index.ts:132` | fr-settings + fr-web-api |
| `settings.mutate` | unary | ns: string; ops: SettingsPathOpView[]; expectedRevision: number \| undefined | `api/settings-controller/src/index.ts:151` | fr-settings + fr-web-api |
| `settings.openSettingsDocument` | unary | — | `api/settings-controller/src/index.ts:166` | fr-settings + fr-web-api |
| `credentials.describe` | unary | refs: string[] | `api/settings-controller/src/credentials.ts:82` | fr-credentials + fr-web-api |
| `credentials.set` | unary | ref: string; value: string | `api/settings-controller/src/credentials.ts:99` | fr-credentials + fr-web-api |
| `credentials.unset` | unary | ref: string | `api/settings-controller/src/credentials.ts:112` | fr-credentials + fr-web-api |
| `llm.listProviders` | unary | — | `llm/llm/src/index.ts:482` | fr-llm + fr-web-api |
| `llm.listConfigurableProviders` | unary | — | `llm/llm/src/index.ts:554` | fr-llm + fr-web-api |
| `llm.remoteDiscoverModels` | unary | settingsNs: string; request: LlmModelDiscoveryRequest | `llm/llm/src/index.ts:642` | fr-llm + fr-web-api |
| `agentPresets.remoteExportList` | unary | — | `preset/agent-preset-registry/src/index.ts:194` | fr-agent-preset + fr-web-api |
| `agentPresets.readDocument` | unary | agentPreset: string | `preset/agent-preset-registry/src/index.ts:217` | fr-agent-preset + fr-web-api |
| `agentPresets.select` | unary | lookup:agent; agentPreset: string | `preset/agent-preset-registry/src/index.ts:348` | fr-agent-preset + fr-web-api |
| `remoteAccess.follow` | stream | — | `api/remote-access/src/index.ts:270` | fr-remote-access |

### 11.4 roster（2026-11-22 裁决全量移植）



| endpoint | mode | wire args | 源码 | fr 承载 |
|---|---|---|---|---|
| `workspace.create` | unary | request: WorkspaceCreateRequest | `api/workspace-controller/src/index.ts:90` | fr-workspace |
| `workspace.initializeDefault` | unary | — | `api/workspace-controller/src/index.ts:103` | fr-workspace |
| `workspace.rename` | unary | request: WorkspaceRenameRequest | `api/workspace-controller/src/index.ts:119` | fr-workspace |
| `workspace.delete` | unary | request: WorkspaceDeleteRequest | `api/workspace-controller/src/index.ts:129` | fr-workspace |
| `workspace.insertBefore` | unary | request: WorkspaceInsertBeforeRequest | `api/workspace-controller/src/index.ts:139` | fr-workspace |
| `workspace.insertSessionBefore` | unary | request: WorkspaceInsertSessionBeforeRequest | `api/workspace-controller/src/index.ts:149` | fr-workspace |
| `workspace.archiveSession` | unary | request: WorkspaceArchiveSessionRequest | `api/workspace-controller/src/index.ts:159` | fr-workspace |
| `workspace.unarchiveSession` | unary | request: WorkspaceUnarchiveSessionRequest | `api/workspace-controller/src/index.ts:169` | fr-workspace |
| `workspace.pinSession` | unary | request: WorkspacePinSessionRequest | `api/workspace-controller/src/index.ts:179` | fr-workspace |
| `workspace.unpinSession` | unary | request: WorkspaceUnpinSessionRequest | `api/workspace-controller/src/index.ts:189` | fr-workspace |
| `workspace.follow` | stream | — | `api/workspace-controller/src/index.ts:205` | fr-workspace |
| `workspaceFiles.read` | unary | workspaceFileScope: WorkspaceFileScope; path: string; range: WorkspaceFileRange | `api/workspace-files/src/index.ts:233` | fr-workspace |
| `workspaceFiles.readBytes` | unary | workspaceFileScope: WorkspaceFileScope; path: string; options: WorkspaceByteReadOptions | `api/workspace-files/src/index.ts:257` | fr-workspace |
| `workspaceFiles.stat` | unary | workspaceFileScope: WorkspaceFileScope; path: string | `api/workspace-files/src/index.ts:290` | fr-workspace |
| `workspaceFiles.list` | unary | workspaceFileScope: WorkspaceFileScope; path: string | `api/workspace-files/src/index.ts:303` | fr-workspace |
| `workspaceFiles.changes` | stream | workspaceFileScope: WorkspaceFileScope; path: string | `api/workspace-files/src/index.ts:340` | fr-workspace |
| `terminal.environment` | unary | lookup:agent | `api/terminal-controller/src/index.ts:118` | fr-terminals + fr-web-api |
| `terminal.shells` | unary | lookup:agent | `api/terminal-controller/src/index.ts:133` | fr-terminals + fr-web-api |
| `terminal.list` | unary | sessionId: SessionId | `api/terminal-controller/src/index.ts:144` | fr-terminals + fr-web-api |
| `terminal.create` | unary | lookup:agent; request: TerminalCreateRequest | `api/terminal-controller/src/index.ts:158` | fr-terminals + fr-web-api |
| `terminal.retain` | stream | sessionId: SessionId; id: WebTerminalId | `api/terminal-controller/src/index.ts:198` | fr-terminals + fr-web-api |
| `terminal.attach` | stream | lookup:agent; id: WebTerminalId | `api/terminal-controller/src/index.ts:215` | fr-terminals + fr-web-api |
| `terminal.rename` | unary | lookup:agent; id: WebTerminalId; title: string | `api/terminal-controller/src/index.ts:228` | fr-terminals + fr-web-api |
| `terminal.close` | unary | lookup:agent; id: WebTerminalId | `api/terminal-controller/src/index.ts:240` | fr-terminals + fr-web-api |
| `job.list` | stream | request: JobListRequest | `api/job-controller/src/index.ts:75` | fr-jobs + fr-web-api |
| `job.follow` | stream | request: JobFollowRequest | `api/job-controller/src/index.ts:90` | fr-jobs + fr-web-api |
| `job.kill` | unary | request: JobKillRequest | `api/job-controller/src/index.ts:109` | fr-jobs + fr-web-api |
| `directoryPicker.pick` | unary | — | `api/workspace-controller/src/directory-picker.ts:54` | fr-web-api::native |
| `directoryPicker.list` | unary | path: string \| undefined | `api/workspace-controller/src/directory-picker.ts:71` | fr-web-api::native |
| `directoryPicker.createDirectory` | unary | path: string; name: string | `api/workspace-controller/src/directory-picker.ts:87` | fr-web-api::native |
| `schedule.list` | unary | request: ScheduleListRequest | `schedule/schedule/src/index.ts:270` | fr-schedule + fr-web-api |
| `schedule.catalog` | unary | — | `schedule/schedule/src/index.ts:284` | fr-schedule + fr-web-api |
| `schedule.history` | unary | request: ScheduleDeliveryHistoryRequest | `schedule/schedule/src/index.ts:302` | fr-schedule + fr-web-api |
| `schedule.delete` | unary | request: ScheduleDeleteRequest | `schedule/schedule/src/index.ts:325` | fr-schedule + fr-web-api |
| `schedule.update` | unary | request: ScheduleUpdateRequest | `schedule/schedule/src/index.ts:355` | fr-schedule + fr-web-api |
| `subagents.prompt` | unary | request: SubagentPromptRequest | `subagent/subagent/src/index.ts:447` | fr-subagents + fr-web-api |
| `subagents.interruptByParent` | unary | childSessionId: SessionId; parentSessionId: SessionId; mode: 'continuable' | `subagent/subagent/src/index.ts:516` | fr-subagents + fr-web-api |
| `sessionReferenceResolver.remoteExportCandidates` | unary | lookup:agent; query: string | `context/session-reference/src/index.ts:289` | fr-web-api::roster（over fr-session-query） |
| `messageFeedback.list` | unary | request: MessageFeedbackListRequest | `feedback/message-feedback/src/index.ts:154` | fr-feedback + fr-web-api |
| `messageFeedback.put` | unary | request: MessageFeedbackPutRequest | `feedback/message-feedback/src/index.ts:166` | fr-feedback + fr-web-api |
| `messageFeedback.delete` | unary | request: MessageFeedbackDeleteRequest | `feedback/message-feedback/src/index.ts:206` | fr-feedback + fr-web-api |
| `sessionFeedback.record` | unary | request: SessionFeedbackRecordRequest | `feedback/command-feedback/src/index.ts:101` | fr-feedback + fr-web-api |
| `officeToPdf.render` | unary | workspaceFileScope: WorkspaceFileScope; path: string; priority: OfficeToPdfPriority | `document/office-to-pdf/src/index.ts:159` | fr-office-to-pdf + fr-web-api |
| `officeToPdf.getGeneration` | unary | — | `document/office-to-pdf/src/index.ts:174` | fr-office-to-pdf + fr-web-api |

### 11.5 plugin 面（roster；无 npm/HMR 载体）

| endpoint | mode | wire args | 源码 | fr 承载 |
|---|---|---|---|---|
| `pluginManager.listVersionExemptions` | unary | — | `boot/plugin-manager/src/index.ts:267` | fr-plugin-inventory + fr-web-api |
| `pluginManager.setVersionExemption` | unary | packageVersion: string; runtimeVersion: string; enabled: boolean; acceptRisk?: boolean | `boot/plugin-manager/src/index.ts:280` | fr-plugin-inventory + fr-web-api |
| `pluginManager.listPlugins` | unary | — | `boot/plugin-manager/src/index.ts:291` | fr-plugin-inventory + fr-web-api |
| `pluginManager.listBundles` | unary | — | `boot/plugin-manager/src/index.ts:315` | fr-plugin-inventory + fr-web-api |
| `pluginManager.registries` | unary | — | `boot/plugin-manager/src/index.ts:391` | fr-plugin-inventory + fr-web-api |
| `pluginManager.inspect` | unary | spec: string; options?: InspectOptions | `boot/plugin-manager/src/index.ts:407` | fr-plugin-inventory + fr-web-api |
| `pluginManager.setPluginEnabled` | unary | id: PluginEntryId; enabled: boolean | `boot/plugin-manager/src/index.ts:491` | fr-plugin-inventory + fr-web-api |
| `pluginManager.setBundleEnabled` | unary | name: string; enabled: boolean | `boot/plugin-manager/src/index.ts:509` | fr-plugin-inventory + fr-web-api |
| `pluginManager.installBundle` | unary | spec: string; options?: InstallBundleOptions | `boot/plugin-manager/src/index.ts:528` | fr-plugin-inventory + fr-web-api |
| `pluginManager.waitForInstall` | unary | requestId: PluginInstallRequestId | `boot/plugin-manager/src/index.ts:658` | fr-plugin-inventory + fr-web-api |
| `pluginManager.cancelInstall` | unary | requestId: PluginInstallRequestId | `boot/plugin-manager/src/index.ts:668` | fr-plugin-inventory + fr-web-api |
| `pluginManager.removeBundle` | unary | name: string | `boot/plugin-manager/src/index.ts:685` | fr-plugin-inventory + fr-web-api |
| `pluginInventory.list` | unary | — | `host/plugin-inventory/src/index.ts:70` | fr-plugin-inventory + fr-web-api |
| `pluginRegistryProbe.fastest` | unary | — | `client/ui-plugin-manager/src/index.ts:50` | fr-plugin-inventory + fr-web-api |

> `installBundle`/`removeBundle`/`setVersionExemption`/`listVersionExemptions`/`waitForInstall`/`cancelInstall` 按 PRD 19.2 条 26 返回 fr 结构化拒绝；`listPlugins`/`listBundles`/`registries`/`inspect`/`setPluginEnabled`/`setBundleEnabled` 走 fr 的 patch/profile 行。`pluginRegistryProbe.fastest` 无 registry 时为不可用死臂。

### 11.6 active 但无 fr 提供方

| endpoint | mode | wire args | 源码 | fr 承载 |
|---|---|---|---|---|
| `dynamicCordisRunner.undefineFromPanel` | unary | lookup:agent; pluginId: CordisDynamicPluginId | `extensions/cordis-host-runner/src/index.ts:244` | 无（19.2 条 27） |
| `dynamicCordisRunner.runHostHalf` | unary | lookup:agent; pluginId: CordisDynamicPluginId; packageId: CordisDynamicPackageId; mode: CordisDynamicRunMode; requestId: ApprovalRequestId \| null; approveFutureVersions: boolean | `extensions/cordis-host-runner/src/index.ts:342` | 无（19.2 条 27） |
| `dynamicCordisRunner.getClientCode` | unary | lookup:agent; pluginId: CordisDynamicPluginId; pluginRunId: CordisDynamicPluginRunId | `extensions/cordis-host-runner/src/index.ts:401` | 无（19.2 条 27） |
| `dynamicCordisRunner.resolveRequestRun` | unary | requestId: ApprovalRequestId; resolution: DynamicCordisRunResolution | `extensions/cordis-host-runner/src/index.ts:430` | 无（19.2 条 27） |
| `dynamicCordisRunner.settleUserRun` | unary | lookup:agent; pluginId: CordisDynamicPluginId; resolution: DynamicCordisRunResolution | `extensions/cordis-host-runner/src/index.ts:455` | 无（19.2 条 27） |
| `dynamicCordisRunner.stopFromPanel` | unary | lookup:agent; pluginId: CordisDynamicPluginId | `extensions/cordis-host-runner/src/index.ts:497` | 无（19.2 条 27） |
| `dynamicCordisRunner.syncInspectManifest` | unary | providers: readonly CordisInspectProviderManifest[] | `extensions/cordis-host-runner/src/index.ts:515` | 无（19.2 条 27） |
| `dynamicCordisRunner.resolveInspectQuery` | unary | lookup:agent; requestId: CordisInspectRequestId; resolution: CordisInspectQueryResolution | `extensions/cordis-host-runner/src/index.ts:529` | 无（19.2 条 27） |
| `dynamicCordisRunner.inventory` | unary | — | `extensions/cordis-host-runner/src/index.ts:543` | 无（19.2 条 27） |
| `dynamicCordisRunner.reportRenderFailure` | unary | lookup:agent; pluginId: CordisDynamicPluginId; pluginRunId: CordisDynamicPluginRunId; failure: DynamicCordisRenderFailure | `extensions/cordis-host-runner/src/index.ts:702` | 无（19.2 条 27） |
| `dynamicCordisRunner.reportClientGuardFailure` | unary | lookup:agent; pluginId: CordisDynamicPluginId; pluginRunId: CordisDynamicPluginRunId; failure: CordisErrorDetails | `extensions/cordis-host-runner/src/index.ts:736` | 无（19.2 条 27） |
| `dynamicCordisRunner.invoke` | unary | pluginId: CordisDynamicPluginId; pluginRunId: CordisDynamicPluginRunId; method: string; args: JsonValue | `extensions/cordis-host-runner/src/index.ts:759` | 无（19.2 条 27） |
| `account.getState` | unary | — | `api/account-controller/src/index.ts:18` | 无（19.2 条 45） |
| `account.getProfile` | unary | client: AccountClientMetadata | `api/account-controller/src/index.ts:25` | 无（19.2 条 45） |
| `account.getBalance` | unary | client: AccountClientMetadata | `api/account-controller/src/index.ts:34` | 无（19.2 条 45） |
| `account.getUnnotifiedBonuses` | unary | client: AccountClientMetadata | `api/account-controller/src/index.ts:43` | 无（19.2 条 45） |
| `account.ackBonusNotified` | unary | accountId: AccountUserId; orderId: AccountBonusOrderId; client: AccountClientMetadata | `api/account-controller/src/index.ts:54` | 无（19.2 条 45） |
| `account.startSignIn` | unary | client: AccountClientMetadata; callbackOrigin: string; loginSource: 'web' \| 'desktop' | `api/account-controller/src/index.ts:65` | 无（19.2 条 45） |
| `account.cancelSignIn` | unary | attemptId: SignInAttemptId | `api/account-controller/src/index.ts:74` | 无（19.2 条 45） |
| `account.hasRunningAccountTasks` | unary | — | `api/account-controller/src/index.ts:80` | 无（19.2 条 45） |
| `account.signOut` | unary | client: AccountClientMetadata | `api/account-controller/src/index.ts:89` | 无（19.2 条 45） |
| `account.watchExpiry` | stream | — | `api/account-controller/src/index.ts:96` | 无（19.2 条 45） |
| `account.watch` | stream | — | `api/account-controller/src/index.ts:118` | 无（19.2 条 45） |

### 11.7 未装配 / 排除

| namespace.method | 源码 | 状态 |
|---|---|---|
| `productAnalytics.enabled` / `watchPolicy` / `report` | `client/product-analytics/src/index.ts:66,74,99` | `desktop-only`；遥测 19.1 排除 |
| `pluginMarket.listIndexes` / `setIndexes` / `search` | `boot/plugin-market/src/index.ts:114,135,163` | `absent`；19.1 插件市场排除 |
| `speech.catalog` / `follow` / `configure` / `prepare` / `cancelPreparation` / `transcribe` | `experimental/api-speech-to-text/src/index.ts:43-88` | `absent`；19.1 语音排除 |
| `claudeCodeMods.watchBand` / `pressBand` | `experimental/claude-code-mods/src/index.ts:492,504` | `absent`；19.1 subagent claude-code 族排除 |
| `cotTranslation.limits` / `translate` | `experimental/client-ui-cot-translation/src/index.ts:46,63` | `absent`；实验包，登记为排除 |

### 11.8 转发事件白名单（28 条，fr 提供方审计）

> 唯一真源 `packages/api/remotes/src/remote-events.ts:27-54`；`resources` 空 = `global`，`session` = 按 session identity 做 access 决策。

| event | mode | resources | 源码 | fr 提供方 / 状态 |
|---|---|---|---|---|
| `agent-preset/selected` | emit | — | `:27` | 死源（fr 无 agent-preset registry；`fr-agent-preset` 落地后转 live） |
| `approval/request` | waterfall | — | `:28` | 需新增 fr-approval 事件桥（当前是 service answerer） |
| `api-session/activity` | emit | session | `:29` | `fr-web-api` 新发射 |
| `api-session/added` | emit | session | `:30` | `fr-web-api` 新发射 |
| `api-session/error` | emit | session | `:31` | `fr-web-api` 新发射 |
| `api-session/removed` | emit | session | `:32` | `fr-web-api` 新发射 |
| `api-session/status` | emit | session | `:33` | `fr-web-api` 新发射 |
| `commands/change` | emit | — | `:34` | live（fr-commands） |
| `deepseek-account/session-expired` | emit | — | `:35` | 死源（19.2 条 45 M2+ backlog） |
| `deepseek-account/model-sign-in-required` | emit | — | `:36` | 死源（同上） |
| `credentials/record-updated` | emit | — | `:37` | live（fr-credentials-local） |
| `credentials/reference-updated` | emit | — | `:38` | live（fr-credentials-local） |
| `goal/activation-changed` | emit | — | `:39` | live（fr-tools-builtin goals） |
| `cordis/request-run` | emit | — | `:40` | 死源（19.2 条 27） |
| `cordis/request-run-resolved` | emit | — | `:41` | 死源（同上） |
| `cordis/dynamic-package` | emit | — | `:42` | 死源（同上） |
| `cordis/dynamic-retract` | emit | — | `:43` | 死源（同上） |
| `cordis/inspect-query` | emit | — | `:44` | 死源（同上） |
| `cordis/inspect-query-resolved` | emit | — | `:45` | 死源（同上） |
| `llm/adapters-updated` | emit | — | `:46` | fr-llm 未发射；W3 新增 emit 或登记死源 |
| `permission-presets/catalog-changed` | emit | — | `:47` | 死源（Q98-B 结构性不发射） |
| `plugin-manager/changed` | emit | — | `:48` | 死源（19.2 条 26；无 npm 载体） |
| `plugin-manager/install-log` | emit | — | `:49` | 死源（同上） |
| `plugin-manager/install-state` | emit | — | `:50` | 死源（同上） |
| `plugin-market/changed` | emit | — | `:51` | 排除（19.1 插件市场） |
| `settings/document-updated` | emit | — | `:52` | `fr-settings` 新发射 |
| `schedule/changed` | emit | — | `:53` | `fr-schedule` 新发射 |
| `user-questions/request` | waterfall | — | `:54` | 需新增 fr-tools-builtin 事件桥（continued 路径另走 `userQuestions.answer`） |

### 11.9 与 v2 §11 的差异

| v2 | v3 |
|---|---|
| “dsh 无 `session/control`” | 存在，`session-controller/src/index.ts:598`，stream。 |
| 缺 `canOpenWorkspacePath`/`openWorkspacePath`/`workspacePathApplications` | 补。 |
| `commands.run` | `commands.execute`。 |
| `settings.get` + `settings.set` | `settings.describe/update/replace/mutate/openSettingsDocument`。 |
| `session.attachment` 当上传 | 读；上传 = `fileUploads.upload` + `/api/session/uploadFileBinary`。 |
| `session.list` 分页 | `cursor` 保留未用；分页在 `session.page`。 |
| goal 只读投影/backlog | `goals.*` 七方法 + `goal/activation-changed`；fr 已有 goals 服务。 |
| 缺 `fileReferences`/`skills`/`userQuestions` | 补。 |
| 缺 `/api/file` | 补。 |
| 事件白名单“逐条照抄” | 28 条全表 + 提供方审计；死源/排除不写进客户端类型。 |
| 缺 roster | 12 个 namespace 全量移植（§11.4）。 |

### 11.10 复核方式

```bash
cd ~/project/reference/cordis/deepseek-harness
git rev-parse HEAD                      # 687f282e8625c6b8d11ff58211a90524be2e4317
grep -rn "extends TypertRemoteService" packages --include=*.ts
grep -n "@Remote" <file>
grep -n "super(ctx" <file>
grep -n "{ event:" packages/api/remotes/src/remote-events.ts
grep -n "name: '@deepseek-ai" packages/bundle/base/cordis.patch.yml packages/bundle/web-app/cordis.patch.yml
```

## 12. 分期与门禁

| 片 | 内容 | 关键钉测 |
|---|---|---|
| **W0** | 前置：样本 v3 五面 + roster 面；宿主 `--profile web` 分发；fr-wire seams + crate 骨架；装配探点（无 static inject 环） | 样本五面可见；`fr --profile web --help` 不绑端口；真实装载探点两端服务可用 |
| **W1-a** | `fr-web` httpd：路由双表/fallback/upgrade/index 注入/TLS/gzip/static/协议硬化 | 通配拒绝、`::0.0.0.1` 归一、路由冲突、最长前缀、TLS 四败、每请求 400、`Expect: 100-continue`、chunked 双向、CL+TE、超长 header、慢速 header、HTTP/1.0、WS 帧上限 |
| **W1-b** | `fr-web-connection`：trust/auth/peer/bridge | rebinding 三路、trusted-hosts 规范形七拒、Origin/Sec-Fetch-Site、401 vs 403、cookie v1/v2 与 scheme 隔离、303、`?token=` 两处、409、300 MiB 双帽、响应侧断连、背压 |
| **W1-c** | `fr-web-gateway`：mux/schema/events | 四上行/三下行帧、`error` 帧、`$events` ready/emit/waterfall/cancel、`$events/result` outcome、interactions gate、262144、心跳、重复 open 1008、binary 1003、schema exact args、`gateway/input-invalid` |
| **W1-d** | `fr-web-api` 骨架 + exact routes | `/api/file` 200/403/404/413/499、`/api/session.export` 400/404/500、upload route 413、deliverables 路由占位 |
| **W1-e** | 前端核心：列表/新建/续用/时间线/prompt/cancel/审批/问题 + `$events` 注册 | 与 headless 同任务逐事件同型；恢复梯全数值；ready/emit 帧序 |
| **W2** | session RPC 全量 + commands/goals/userQuestions/permissionPresets/skills/fileReferences + 上传 + 审批/提问桥 | session 19 方法逐个 contract；`session.control` baseline/projection；`session.fork` migration-required；upload receipt→prompt；approval/ask fail-closed；continued `attachWait` |
| **W3** | `fr-settings` + settings/credentials/llm/agentPresets + plan/goal 面板 + export | `settings.describe/update/replace/mutate` + revision 冲突；`document-updated`；`llm/adapters-updated`；plan projection；goals.* 七法；export ZIP/HEAD |
| **W4** | `fr-workspace` + `fr-schedule` + terminal/job RPC + UI | workspace CRUD/follow、workspaceFiles read/list/stat/changes 越界拒；terminal attach/retain；job list/follow/kill；schedule CRUD/history/到期投递 |
| **W5** | subagents/directoryPicker/feedback/sessionReference/office/pdf/pluginManager/deliverables | subagent prompt/interrupt；directory browse；message/session feedback；session reference 候选；office 转换缺席 fail-closed；plugin list/set + install 结构化拒绝；present/changes 路由 |
| **W6** | e2e + TLS/反代 + 四关 + code-review 收口 | Playwright 九项 + roster + https 会话 + `--public-url`/`--trusted-host` + 非 loopback 警告；四关全绿 |

每片：七步合约流（lifecycle fail → 修码不改合同）+ 四关 + code-review high 门禁 + commit 回执；W6 = M5 全量验收。

## 13. M5 验收标准

1. `fr --profile web` 启动，浏览器访问默认地址带 token 走通完整 turn（含流式渲染）。
2. 审批与问题界面 fail-closed 实测：应答链断裂 → `'unavailable'`；continued 路径超时 → `ASK_TIMED_OUT` 同语义。
3. 同一任务会话日志与 headless 逐事件同型（既有判例复用）。
4. 安全面钉测全绿：令牌/CSRF/路径穿越/通配拒绝/心跳断死/413 双帽/303/CL+TE/超长 header。
5. settings 面：`describe/update/replace/mutate/openSettingsDocument` + `settings/document-updated` + credentials/llm 全绿。
6. 附件面：`/api/session/uploadFileBinary` streaming + `fileUploads.upload` + `/api/file` + `session.attachment` 读；200 MiB 聚合图片/300 MiB body 帽。
7. roster 面：terminal/job/workspace/files/schedule/subagents/directoryPicker/feedback/sessionReference/office/pdf/pluginManager/deliverables 逐个 e2e；plugin install/remove 按 19.2 条 26 结构化拒绝。
8. Playwright 覆盖 18.5 九项 + roster + TLS 一次 https 会话 + 反代部署面（`--public-url` + `--trusted-host` + 非 loopback 警告）。
9. 四关全绿 + code-review high 收口。

## 14. 明确不做

- 19.1 既判：语音输入、Agent Teams、浏览器/计算机工具、HMR、插件市场、遥测、Electron 桌面端、PTC Python、Python SDK、会话格式迁移链、subagent claude-code/codex 桥、auto review 动态钩子——Web 端不出现入口。
- `account`（deepseek-account 平台）、`dynamicCordisRunner`（cordis inspect/client runner）、`productAnalytics`：无 fr 提供方；`account` 归 19.2 条 45 M2+ backlog，`dynamicCordisRunner` 归 19.2 条 27，`productAnalytics` 归 19.1 遥测。
- `pluginMarket`、`speech`、`claudeCodeMods`、`cotTranslation`：未装配/实验/排除，不写进 M5 合约。
- `pluginManager` 的 npm 生态面：install/remove/version-exemption 只保留 RPC 协议与结构化拒绝，不实现 pnpm/registry/HMR（19.2 条 26）。
- SRC dev-fallback 臂、`app-ready` live-reload 闸、`ui-sidebar-browser` desktop-only 行：死臂/不移植。
- **A 案（单 crate 全合并）否决**；`fr web` 子命令不存在；`--no-print-url` 不存在。

## 15. 决策记录与剩余问题

**已裁（2026-11-22）**：①B 案分层；②roster 全量；③静态样本页为组件真源；④新建 settings 服务；⑤附件上传必做；⑥`fr --profile web`。

**剩余待定（W0/W3 合同前）**：

1. 12 个新 crate 的最终命名/边界（本附录用 `fr-web`/`fr-web-connection`/`fr-web-gateway`/`fr-web-api`/`fr-remote-access`/`fr-settings`/`fr-workspace`/`fr-schedule`/`fr-agent-preset`/`fr-feedback`/`fr-office-to-pdf`/`fr-plugin-inventory`）。
2. 样本 v3 的 roster 覆盖面——**已裁（2026-11-22 用户裁决⑦）：全 roster 面进样本**，12 namespace 全量可视化；W0 样本补齐按此边界执行。
3. `fr-office-to-pdf` 的转换器后端（LibreOffice/其他）与打包/缺席语义。
4. `account` 是否在 M6 另起；M5 不提供。
5. 宿主 `--profile web` 的入口分发细节（与现有 `fr headless` 子命令共存方式）。
6. 非 owner 策略提供方：M5 只有机制，真实业务策略另裁。
