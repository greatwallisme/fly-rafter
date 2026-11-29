# fr-net（crates/fr-net/）

网络设施插件：`Fetch` 传输契约与生产 ureq 后端（全仓唯一 ureq 站点）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`net`。
- inject：无。
- listen：无。
- 契约面（`Fetch`/`HttpRequest`/`HttpResponse`/`TransportError`/`HttpMethod`）自持在插件 rlib。

## 关键文件

- `src/http.rs` — `Fetch` 传输契约与 ureq 后端：rustls 默认、拒绝重定向、读窗中止粒度。
- `src/pinned.rs` — 公网地址策略与 pinned resolver：连接前校验一次 DNS 答案集，per-request agent 只服务已验证地址。
- `src/plugin_shell.rs` — dylib 壳；`net` 服务面当前仅 describe 元数据回显（无插件注入消费）。

## 数据流与状态机

- 调用方经 fr-net rlib 的 `Fetch` trait 直接调用 `UreqFetch`（当前无插件注入 `net` 服务；dylib 面仅 describe 元数据回显）。
- web fetch 路径：DNS 解析 → 地址集校验（公网策略）→ 绑定 pinned resolver 的 agent → 连接；`Fetch::fetch` 拒绝 3xx，web fetch 经 `fetch_raw` 手动跟随 same-origin 重定向（跨 origin 阻断，hop 上限）。

## 失败路径与不变量

- `is_public_v6` 必须覆盖 IPv4-compatible `::/96`（`ipaddr.js` 的 SpecialRanges 没有这一格）：`::7f00:1` 之类地址若被判 public，启用该路由的栈可绕开 SSRF 防护直达 loopback。
- `is_non_public_ip_literal` 接收的必须是 `url` 规范化后的主机名（`2130706433`/`0x7f.1`/`0177.0.0.1` 已由解析器折成 `127.0.0.1`），本函数不解 `inet_aton` 拼写。

- 重定向：LLM `Fetch` 面拒绝 3xx；web fetch 只跟随 same-origin 重定向，跨 origin 阻断，凭证不得跨 origin 泄漏。
- web fetch 的每个地址必须在连接前通过公网校验；不得先连接后校验。
- 本 crate 是唯一 ureq 依赖点；其它 crate 不得直接引入 HTTP 客户端。
- 传输错误分类归调用方解释；本库不替调用方做业务重试。

## 测试与合约

- `cargo test -p fr-net`。
- 无独立合约条目：跨插件消费面受 LLM provider 与 builtin-tools（web 工具）合约间接约束。
