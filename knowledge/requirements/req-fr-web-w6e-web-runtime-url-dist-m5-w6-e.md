---
kind: requirement
id: REQ-FR-WEB-W6E
title: "Web runtime 旗标面 + URL 行 + 静态 dist 面真装配认领（M5 W6-e 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, runtime, static, m5]
---

## Problem

`fr --profile web` 从 W0 起就能装配并服务 `/api`，但三条用户可见面从未存在：

1. **命令行旗标面**：附录 §9.3 的 `--host/--port/--tls-cert/--tls-key/--public-url/--trusted-host/--no-open/--help` 在代码里零解析（`rg '"--host"' crates/` 零命中）。真机 `--port 7788 --host 127.0.0.1` 被当作 app argv 静默丢弃，仍绑 3080；`--help` 挂起到超时（exit 124）且无输出。
2. **URL 行与运行时面**：启动后 stderr 完全为空——没有 `fr web: <url>?token=` 行，没有非 loopback 暴露警告，没有浏览器交接，没有 SSH 抑制，`FR_WEB_URL` 零写入。
3. **静态 dist 面**：`FR_WEB_DIST` 设置后 `GET /` 恒 404。`listener.rs:682` 只在 fallback 席位被认领时提供静态面，而全仓 `claim_fallback` 的唯一调用方是单元测试。

这三个缺口叠加，使附录 §13 第 1 条（浏览器带 token 走通完整 turn）在真机上**结构性不可达**：拿不到 index 就没有 token 交换，没有 token 就没有 cookie，没有 cookie 就没有 `/api`。

dsh 的真源是两处：`packages/bundle/web-app/src/startup.ts`（旗标 → `webStartup` 服务）+ `public-url.ts`（广告根解析）、`packages/bundle/web-app/src/index.ts` 的 `apply()`（dist 挂载、URL 行、浏览器交接、暴露警告）+ `packages/host/frontend-static/src/index.ts`（fallback 认领与 index 渲染）。

## Requirements

- [REQ-FR-WEB-W6E-1] 旗标解析 MUST（dsh `startup.ts` 逐源）：`--host <host>`（一个具体 IPv4/IPv6 字面量；通配地址拒绝且文案逐字含 `unspecified (wildcard) address` 与 `binding every interface would expose remote code execution`）、`--port <port>`（纯数字；非数字答 `--port must be a number, got "..."`）、`--tls-cert <file>` + `--tls-key <file>`（成对；单给答 `--tls-cert and --tls-key must be supplied together`）、`--public-url <url>`、`--trusted-host <authority...>`（变参，可重复，等价）、`--no-open`、`-h/--help`。内联 `=value` 形等价于分离形。未知旗标拒绝。

- [REQ-FR-WEB-W6E-2] 广告根解析 MUST（dsh `public-url.ts` 逐源）：ASCII 空白/控制字符拒、非 `http(s)://` 前缀拒、query/fragment 拒、空 authority 拒、authority 含 `@`（含空 user）拒；pathname 尾斜杠归一。拒绝文案逐字。

- [REQ-FR-WEB-W6E-3] 旗标覆盖行配置 MUST（PRD 19.2 条 77 登记的结构差异）：解析值在 listener 绑定前覆盖到声明行配置之上（旗标胜配置）；未命名的旗标保留声明值。`--help` 是独立结果：打印旗标面并请求进程 exit 0，**不绑端口**。

- [REQ-FR-WEB-W6E-4] URL 行与浏览器交接 MUST（dsh `web-app` `apply()` 逐源）：URL 行 `fr web: <authenticatedUrl>`（广告根 + `?token=`），由 connection 行在 attach 完成后经 `web/runtime/ready` 事件交出的 URL 打印；`open-browser` 且非 SSH 启动时打印 `fr web: opening the default browser; pass --no-open to disable` 并交给平台打开器；打开器失败打印 `web-app: could not open the default browser because <原因>; use the fr web URL printed at startup` 且**不**让进程失败。

- [REQ-FR-WEB-W6E-5] 暴露警告 MUST：只按 listener 协议判——明文 HTTP 且非 loopback 时打印 `fr web: listening on <host> over plain HTTP; restrict this port to a trusted proxy or network`；HTTPS 监听不警告，广告根不豁免。

- [REQ-FR-WEB-W6E-6] SSH 抑制 MUST（dsh `launchedThroughSsh` 逐源）：继承进程层携带非空 `SSH_CONNECTION` 或 `SSH_TTY` 时抑制浏览器交接；URL 行与暴露警告照常打印。

- [REQ-FR-WEB-W6E-7] 静态 dist 面真装配认领 MUST（dsh `frontend-static` `apply()` 对位）：`FR_WEB_DIST`（指向 dist **目录**）存在时认领 fallback 席位；dist 根下的 index 经 index 认证后渲染（追加 `<base href="./">` 与 `__FR_BOOT_READY__` tail，tail **无条件**存在），其余资产公开；`FR_WEB_DIST` 缺席时不认领、不阻启动（该组合下根路径 404）。

- [REQ-FR-WEB-W6E-8] 装配方向不变量 MUST：URL 行由 connection 行宣告，fr-web **不** require connection（descriptor 保持零静态 inject）。在 entry 自身 call 帧内 require 一个正在 attach 的行会闭成 `reentrancy_cycle`（实测 `44 -> 21 -> 44`）；`web/runtime/ready` 是 sanctioned 方向。

- [REQ-FR-WEB-W6E-9] `web/exit` 退出通道 MUST：web 入口经 `web/exit` 事件以 `{"code": N}` 请求进程退出（`headless/exit` 判例的第五入口）；host 的 exit watcher 监听该事件名并把 code 交给 serve loop。
- [REQ-FR-WEB-W6E-10] 浏览器 e2e 门 MUST（附录 §13 第 8 条）：独立门 `scripts/check-web-e2e.sh`（Playwright + 真 Chromium + 真 `fr --profile web` 宿主，不进 Rust 四关）；每个用例的宿主一律 `--port 0`；覆盖 token→cookie→shell 挂载、设置页 describe 渲染、附件座位、roster 四席（terminal、jobs+schedule、settings、session list）、一次 HTTPS 会话（自签证书按未信任被拒 + 显式信任后挂载）、反代部署形态（`--public-url` 广告与监听端口独立 + `--trusted-host` 准入），以及 loopback 绑定不产暴露警告。
- [REQ-FR-WEB-W6E-11] 依赖真实 turn 的 e2e 用例 MUST 显式 `test.fixme` 并指回缺陷报告 `doc/w6f-web-turn-not-driven.md`：`fr --profile web` 下 `session/prompt` 答 `accepted:true` 但 turn 不驱动（W6-f 未修前），既不得以跳过冒充通过，也不得长期红。
- [REQ-FR-WEB-W6E-12] 启动诊断两处可达性提示 MUST（PRD 19.2 条 85 登记，fr 新增于 dsh 之外）：a）listener bind 失败且底层错误为 `AddrInUse` 时，错误文案在原始 `webserver: cannot bind <addr>: <err>` 之后追加一句点名「可能有 fr web 已在服务该地址」并给出停止残留实例（`pkill -f 'fr (--profile )?web'`，该模式同时命中 `--profile web` 与文档化的 `fr web` 简写）或换 `--port` 的处置；非 `AddrInUse` 的失败保持原始文案不加句。b）SSH 启动、`print-url` 打开、绑定地址为 loopback、且**未配置 `public-url`**（广告根即打印根，loopback 绑定不再描述该 URL，提示会自相矛盾）时，URL 行之后打印一行可达性提示，含 `ssh -L <port>:<host>:<port>` 转发与 `--host <可达地址>` 换绑两条出路；其中转发主机名取 `bind_url_host` 的 URL 形（IPv6 loopback 记作 `[::1]`、loopback `%zone` 丢弃），使示例命令可直接粘贴、且绝不把原始 host 文本（可能含 `%` 后缀元字符）插入 shell 命令；无 URL 形时静默不打印。非 SSH 或非 loopback 绑定不打印该提示。两处均不改变既有可观察行为（URL 行、暴露警告、SSH 抑制、退出码全不变）。
- [REQ-FR-WEB-W6E-13] FR_WEB_URL 模型 shell 注册 MUST（PRD 19.2 条 78/143，2026-12-19）：`fr-web` attach payload 携 `surfaceContext=surface-context`；`fr-web-connection` 静态 inject 增 `builtin-tools`，并在 `surfaceContext` 为真且广告根非空时以 `{name:'web-runtime', variables:{FR_WEB_URL:{description:'Advertised URL of the Fly Rafter Web GUI serving this session.'}}, values:{FR_WEB_URL:<advertisedRoot>}}` 调 `builtin-tools#METHOD_REGISTER_ENV_CONTRIBUTOR`(206) 注册；注册拒绝使 attach fail-closed；`fr-web` 仍零静态 inject；模型 shell `fr_env` 含 `FR_WEB_URL`（值=广告根，不含 token），`surface-context:false` 时不注册。

## Scenarios

Rule: REQ-FR-WEB-W6E-1 — 旗标解析

场景: 全部旗标解析到各自的值
  假设 argv 含 --host 10.0.0.7 --port 8080 --no-open --public-url https://app.example/ui --trusted-host app.example --tls-cert chain.pem --tls-key key.pem
  当 解析
  那么 host/port/open_browser/public_url.normalized/trusted_hosts/tls 逐项命中；public_url 尾斜杠归一为 https://app.example/ui/

场景: 通配 host 以逐字文案拒绝
  假设 --host 取值 0.0.0.0 / :: / ::0.0.0.0
  当 解析
  那么 每例拒绝且文案含 unspecified (wildcard) address 与 binding every interface would expose remote code execution

场景: 非数字端口拒绝
  假设 --port 取值 eighty / -1 / 70000
  当 解析
  那么 每例拒绝且文案以 --port 开头

场景: 单给 TLS 一件拒绝
  假设 只给 --tls-cert 或只给 --tls-key
  当 解析
  那么 拒绝且文案为 --tls-cert and --tls-key must be supplied together

场景: 变参 trusted-host 等价于重复形
  假设 --trusted-host a b 与 --trusted-host a --trusted-host b
  当 解析
  那么 两形得到同一 trusted_hosts 顺序

Rule: REQ-FR-WEB-W6E-2 — 广告根解析

场景: 合法根归一尾斜杠
  假设 https://app.example / https://app.example/ / https://app.example/ui / http://127.0.0.1:3080
  当 解析
  那么 依次得带尾斜杠的规范化文本，scheme 为对应值

场景: 六类危险形逐条拒绝
  假设 含 ASCII 空白、非 http(s)、带 query、带 fragment、空 authority、含 userinfo 的取值
  当 解析
  那么 每条按 dsh 对应文案拒绝

Rule: REQ-FR-WEB-W6E-3 — 覆盖与 help

场景: 旗标覆盖声明值且未命名旗标保留声明值
  假设 声明行 port=3080/open-browser=true，argv 给 --port 0 --no-open
  当 应用覆盖
  那么 覆盖后 port=0、open-browser=false，host 保持声明值

场景: 用法拒绝是致命的
  假设 argv 含 --host 0.0.0.0
  当 应用覆盖
  那么 返回含 unspecified (wildcard) address 的错误

场景: help 打印旗标面并请求 exit 0 不绑端口
  假设 argv 为 --help
  当 adopt 且带 host vtable
  那么 发出 web/exit 且 code=0、不发 web/connection/attach、listener 未绑定

Rule: REQ-FR-WEB-W6E-4/5/6 — 运行时宣告

场景: 暴露警告只按监听协议判
  假设 协议 http 且非 loopback / 协议 https 且非 loopback / 协议 http 且 loopback
  当 计算计划
  那么 仅第一例产警告，文案含 restrict this port to a trusted proxy or network

场景: SSH 抑制浏览器交接但保留 URL 行与警告
  假设 open-browser=true、非 loopback 明文、SSH 启动
  当 计算计划
  那么 open_browser=false、print_url=true、暴露警告存在

场景: URL 行在浏览器交接之前
  假设 print-url 与 open-browser 均真
  当 宣告
  那么 记录序中 fr web: <url> 行先于 opening the default browser 提示，提示先于打开器调用

场景: 打开器失败只警告不失败
  假设 打开器返回失败原因
  当 宣告
  那么 返回的警告含 could not open the default browser because 与 use the fr web URL printed at startup

场景: no-open 只打印不启动
  假设 open-browser=false、print-url=true
  当 宣告
  那么 只打印 URL 行，无打开器调用

场景: 暴露谓词与真实 listener 协议值一致
  假设 绑定一个明文 listener
  当 读 Listener::protocol() 并喂入暴露谓词
  那么 协议值为 http:；非 loopback 判为暴露、loopback 判为安静（防 :// 形让警告在生产静默失效）

Rule: REQ-FR-WEB-W6E-7 — 静态 dist 面

场景: dist 目录解析出 index
  假设 FR_WEB_DIST 为某目录
  当 构造 DistConfig
  那么 index 为该目录下的 index.html，root 为该目录

场景: index 无条件带 boot-ready tail
  假设 dist 存在 index.html 且无任何注入行注册
  当 请求根路径
  那么 响应 200 且正文含 __FR_BOOT_READY__ 与 base href

Rule: REQ-FR-WEB-W6E-8/9 — 装配方向与退出通道

场景: descriptor 零静态 inject 且声明 ready 监听
  假设 读 fr-web descriptor
  当 解析
  那么 inject 为空数组，listen 含 web/runtime/ready

场景: ready 宣告不跨行调用
  假设 收到带 authenticatedUrl 与 advertisedRoot 的 ready 载荷
  当 宣告
  那么 接受并打印；缺 authenticatedUrl 的载荷被拒

场景: web/exit 事件名被 host 监听
  假设 读 host exit watcher 的事件名表
  当 对比
  那么 web/exit 在表内且 serve_event 把 code 交给通道

Rule: REQ-FR-WEB-W6E-12 — 启动诊断提示

场景: bind 失败点名残留实例与换端口处置
  假设 listener bind 底层错误为 AddrInUse
  当 生成错误文案
  那么 文案以 webserver: cannot bind <addr> 开头并含「已在服务该地址」与 pkill -f 模式与 --port 处置

场景: 非 AddrInUse 失败保持原始文案
  假设 listener bind 底层错误不是 AddrInUse
  当 生成错误文案
  那么 文案等于原始 webserver: cannot bind <addr>: <err>，不含处置句

场景: SSH 下 loopback 绑定打印可达性提示
  假设 SSH 启动、print-url 打开、绑定地址为 loopback、未设 public-url
  当 计算计划并宣告
  那么 计划带 reachability_hint（含 ssh -L <port>:<host>:<port> 与 --host），提示在 URL 行之后打印

场景: IPv6 loopback 提示用方括号 URL 形
  假设 绑定地址为 ::1（或带 loopback %zone）
  当 生成提示
  那么 ssh -L 示例主机为 [::1]，原始 %zone 文本不出现在提示

场景: 设置了 public-url 时不打印提示
  假设 SSH 启动、loopback 绑定、但 public-url 已设
  当 计算计划
  那么 reachability_hint 缺省（打印根已是可广告的可达地址）

场景: 非 SSH 或非 loopback 绑定不打印提示
  假设 非 SSH 启动但 loopback 绑定，或 SSH 启动但非 loopback 绑定
  当 计算计划
  那么 reachability_hint 缺省

Rule: REQ-FR-WEB-W6E-13 — FR_WEB_URL 模型 shell 注册

场景: attach payload 携带 surfaceContext
  假设 fr-web 默认 surface-context（true）与显式 false
  当 构造 attach_payload
  那么 默认 payload.surfaceContext=true；设为 false 时为 false

场景: web-connection 以广告根注册 FR_WEB_URL
  假设 scripted host 捕获 require 并答 {registered:true}
  当 fr-web-connection 注册 http://127.0.0.1:3080
  那么 调 builtin-tools#METHOD_REGISTER_ENV_CONTRIBUTOR，载荷 name=web-runtime、variables.FR_WEB_URL.description 非空、values.FR_WEB_URL=该广告根；非确认应答失败

场景: builtin-tools contributor 信封注册与去重
  假设 ShellEnvRegistry 空
  当 StaticContributor::from_wire 注册 web-runtime 后 collect
  那么 fr_env 含 FR_WEB_URL=value；重复 name 拒绝；未声明 value 解码拒绝

## Dependencies

- REQ-FR-WEB-ASSEMBLY
- REQ-FR-WEB-FRONTEND

## Source Trace

- doc/appendix-web-v3.md §9.3（CLI 旗标）、§9.4（非容器部署形态）、§10（前端工程/FR_WEB_DIST）、§12 W6、§13 第 1/8 条
- doc/prd.md#18.5（Web 能力清单）、PRD 19.2 条 77/78/143（本切片登记的结构差异与 FR_WEB_URL 接线）
- 参考实现：`packages/bundle/web-app/src/{startup,public-url,index}.ts`、`packages/host/frontend-static/src/index.ts`、`packages/util/launch-environment/src/index.ts`
