---
kind: requirement
id: REQ-FR-WEB-CONNECTION
title: "Web 连接安全面（M5 W1-b 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, connection]
---

## Problem

Web 入口的连接安全面（附录 v3 §4 与 §12 W1-b）：每个 `/api` 请求先过 trust fence（防 DNS rebinding 与跨站），再以启动令牌/HMAC 签名 cookie 完成浏览器与 API 两种主体的认证，Peer 承载 principal/interactions/abort 生命周期，`/api` 前缀桥把请求体按每路由声明的 buffered/streaming 方式交给下层并用 300 MiB 双帽与响应侧断连保护进程。本需求是 M5 能力需求 `REQ-FR-WEB` 的安全切片——拆出为独立需求，使 W1-b 合同恰好对应一个就绪工作单元（agent-spec 的 `requirement-multiple-specs` 规则），其合同为 `task-req-fr-web-w1b-connection.spec.md`。

## Requirements

- [REQ-FR-WEB-CONNECTION-1] connection 安全面 MUST（附录 §4，fr-web-connection 承载）：trust fence 每请求先过（Host 三选一=loopback 主机名/等于 listener bind IP 字面量任意端口/命中 `trusted-hosts` 精确 `host:port`；条目必须经受 WHATWG 规范形解析不变——path/userinfo/空白/悬挂冒号/零填充端口/非规范拼写（`0x7f.0.0.1`、百分号编码、不 bracket 的 IPv6）一律装载期拒绝 fail-loud；`Origin` 存在必须与 Host 同 authority、按 Origin scheme 解析、WHATWG 默认端口归一、`sec-fetch-site: cross-site` 拒、`Origin: null` 拒；失败 403 与「信任但未认证」401 两通道分离）；auth=进程启动铸造随机 launch token（`?token=` 仅收 `GET /` 与 `/connect` 两处、拒绝 Authorization 头通道、非根路径 index 不收 token）、`GET /` 带 token → 写 HMAC-SHA256（32 字节密钥、base64url、timing-safe 比较）签名 cookie 后 **303** 到干净 `./`、cookie 属性 host-only/`Path=/`/`HttpOnly`/`SameSite=Strict`/HTTPS 时 `Secure`（只看接住请求的 listener 协议）、默认 30 天（`cookie-max-age-days`）、cookie 名与签名 audience 均含 scheme（HTTP cookie 认证不了同 host:port 的 TLS listener）、payload v1（浏览器）/v2（API 加 PeerId）分道、密钥=credentials 存储 `web-connection/browser-session` 记录；Peer=principal+`interactions: 'answer'|'none'`（缺省 answer、非页面 API caller 默认 none、非法/重复声明 400）+abort signal+唯一 UUID、`GET /connect?token=...&interactions=...` **302** 返回 `./api/remote.mux`+签名 API cookie、一个 API socket 持清场权（重复挂接 409、关闭即移除 Peer、此后该 cookie 的 HTTP 拒绝）、处置检查先于载荷读取（`gateway/peer-disposed` 四路同判）；bridge=`/api` 前缀每 exact 路由装载前声明 buffered/streaming（buffered 双帽 300 MiB → 413+`connection: close`；streaming 响应开始时请求未读完 → 响应头加 `connection: close`；断连检测挂响应侧 close+writableEnded；响应写出尊重背压）。

## Scenarios

Rule: REQ-FR-WEB-CONNECTION-1 — trust/auth/peer/bridge

场景: Host fence 三选一与 rebinding 防护
  假设 请求 Host 分别为 `localhost:3080`、`127.0.0.2:3080`、`[::1]:3080`、bind 字面量 `192.168.1.10:9000`、`evil.example:3080`
  当 过 fence 时
  那么 前四者过（loopback 四段判定/任意端口 bind 字面量）、`evil.example` 403；HTTP 下浏览器读请求不带 Origin 时 Host 是唯一信任锚

场景: trusted-hosts 规范形七拒
  假设 trusted-hosts 条目分别含 path、userinfo、空白、悬挂冒号、零填充端口、`0x7f.0.0.1`、不 bracket 的 IPv6
  当 装载时
  那么 全部装载期拒绝 fail-loud；`app.example`（无 port 通配）与 `app.example:8443`（精确）合法

场景: Origin/sec-fetch-site 通道
  假设 请求分别带同 authority Origin、异 authority Origin、`sec-fetch-site: cross-site`、`Origin: null`
  当 过 fence 时
  那么 仅同 authority 过（HTTPS 代理走 HTTP 上游时 Host 按 Origin scheme 解析、默认端口归一）；cross-site 与 null 拒 403；信任但未认证 401（两通道钉测分开）

场景: 启动令牌两处与 303
  假设 `?token=` 分别出现在 `GET /`、`/connect`、`GET /assets/app.js`、非根路径 index、Authorization 头
  当 请求时
  那么 仅前两处收；`GET /` 带 token 写签名 cookie 后 **303** 到干净 `./`（token 从地址栏消失）；其余拒绝通道；cookie 属性 host-only/Path=//HttpOnly/SameSite=Strict/HTTPS 时 Secure

场景: cookie 校验与 scheme 隔离
  假设 cookie 分别过期、缺失、畸形、authority 不符、由 HTTP listener 签发而请求打在同 host:port 的 TLS listener
  当 authorizeIndex 时
  那么 前四者 401；scheme 隔离臂同样 401（cookie 名与签名 audience 均含 scheme）；index 字节读取前完成认证

场景: /connect Peer 生命周期
  假设 API caller 分别以合法 token、无效 token、重复 interactions、同一 cookie 二次挂接、关闭 socket 后再用该 cookie 打 HTTP
  当 走 `/connect` 与后续请求时
  那么 合法=**302** `./api/remote.mux`+v2 API cookie；无效/重复声明 400；重复挂接 409；关闭即移除 Peer、此后该 cookie 拒绝；处置检查先于载荷读取（`gateway/peer-disposed` 在 unary/streams/$events/$events/result 四路同判）

场景: bridge 帽与断连
  假设 buffered 路由收 300 MiB+1 字节（Content-Length 预检与累计计数两臂）、streaming 路由响应开始时请求未读完、客户端在响应中途消失
  当 bridge 处理时
  那么 超帽 413+`connection: close`（双帽都钉）；streaming 响应头加 `connection: close` 并在完成后销毁请求侧；断连即 abort handler signal；响应写出尊重背压（写满等 drain、close 也解除等待）

## Dependencies

- REQ-FR-WEB
- REQ-FR-CREDENTIALS

## Source Trace

- doc/appendix-web-v3.md §4（trust/auth/peer/bridge 全量移植）、§9.1（fr-web-connection 装配行）、§12 W1-b
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/client/connection/src/{api-request-trust,browser-auth,peer,http-bridge,connect-protocol,api-path,rpc-host}.ts
- 拆出于 REQ-FR-WEB（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）
- PRD 19.2 条 2（品牌替换：fr-auth- cookie 前缀、web-connection credentials scope）
- confidence: high（附录 v3 定稿；dsh host 半源码逐函数锚定）

## Open Questions

None.
