# fr-web-connection（crates/fr-web-connection/）

Web 连接：trust / auth / peer / bridge（附录 v3 §4/§9.1 B 案第 2 行）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：connection。
- inject：credentials、builtin-tools（两条静态边；后者用于注册 `FR_WEB_URL` shell-env contributor）。
- listen：`web/connection/attach`（fr-web 在全部行 committed 后 emit；本插件收到后 grant `connection` 给 `webServer`）。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor（provide connection、inject credentials+builtin-tools）、attach 监听与六方法分派（describe/admit/authorize-index/authorize-connect/admit-socket/release-socket/limits）；`surfaceContext` 为真时经 `builtin-tools#METHOD_REGISTER_ENV_CONTRIBUTOR` 注册 `web-runtime`/`FR_WEB_URL`（广告根，不含 token），拒绝则 attach fail-closed。
- `src/authority.rs` — Host/Origin trust fence 与 authority 规范化。
- `src/auth.rs` — 启动令牌兑换与 HMAC-SHA256 签名 cookie（v1 浏览器 / v2 API，scheme 隔离）。
- `src/peer.rs` — Peer 表（owner/answer 声明、单 socket 清理权、释放即失效）。
- `src/service.rs` / `src/bridge.rs` — 决策面（admit/index/connect/socket/limits）与 /api body-mode 双帽/streaming close/断连/写背压纯谓词。

## 数据流与状态机

- 激活：加载 credentials 记录 `web-connection/browser-session`（缺失时创建，坏记录 fail-closed 拒绝激活；无临时密钥回退）→ 校验 fence → 铸造启动令牌与 Peer 表。
- `web/connection/attach` → grant `connection` 给 committed 的 `webServer`；此后 fr-web 单向 require connection 端点（禁止在同一调用内回调 fr-web，避免重入）。
- admit 回答 403/401/Peer；index 授权回答 Serve 或 303/401；`/connect` 换取 API cookie（302/400/401/403）；Peer 生命周期与 300 MiB 默认请求体帽（Content-Length 预检 + 累计计数双帽）。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名/方法常量取自 `fr-wire::services::connection`；descriptor 静态 inject 为 `credentials` 与 `builtin-tools` 两条边（附录 §9.1 行表 + REQ-FR-WEB-W6E-13）。
- 签名密钥/凭证记录畸形、fence 非法、熵失败等均在激活期 fail-closed；cookie 比较常量时间、认证失败不泄漏诊断。
- 错误应答（401/403/400/409/413）由载体按 Decision 原样写出；无临时密钥回退。

## 测试与合约

- `cargo test -p fr-web-connection`（authority/auth/peer/bridge/service/壳单测）。
- 合约：REQ-FR-WEB（`specs/generated/task-req-fr-web-w1b-connection.spec.md`；装配常量见 `task-req-fr-web-w0-assembly.spec.md`）。
