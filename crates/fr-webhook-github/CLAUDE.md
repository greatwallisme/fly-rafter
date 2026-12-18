# fr-webhook-github（crates/fr-webhook-github/）

GitHub webhook 适配器插件（dsh `packages/experimental/webhook-github` 1:1；PRD 19.2 条 134/139）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；插件名 `fr-webhook-github`；provide `webhook-github`（describe=0 / handle=1）。
- inject：`webServer`、`webhookRuntime`、`credentials`。
- listen：`web/api/attach`（事件 id 1）。fr-web 监听器在 web 入口 adopt 后才绑定，因此路由注册延迟到该事件（幂等一次）；setup 先做配置校验与 grant，teardown 对已注册路由调 `webServer#unregister-route`。
- 配置（kebab-case，全部必填）：`source`、`path`、`secret-env`、`max-body-bytes`；schema 行与运行期 `src/config.rs` 双侧校验。
- HTTP：仅 POST `application/json`（单 charset=utf-8）；精确必需头三项各一；每请求 resolve secret；HMAC-SHA256 精确 `sha256=<hex>` 常量时间校验先于 JSON 解析；202/400/401/405/413/415/503 文案逐字；告警常量绝不带 secret/签名/payload。

## 关键文件

- `src/config.rs` — 配置解析与 credential ref/路径/body 上限校验。
- `src/handler.rs` — 纯 HTTP 契约（Host trait 注入 credentials/dispatch/warn）。
- `src/plugin_shell.rs` — dylib 壳、route 注册/注销与事件回调。
- `src/export.rs` — 导出表隔离。

## 测试与合约

- `cargo test -p fr-webhook-github`。
- 真实装配：`cargo test -p fr --test webhook_e2e`（web profile + patch，真实 credentials/route）。
- 合约：`REQ-FR-WEBHOOK`。
