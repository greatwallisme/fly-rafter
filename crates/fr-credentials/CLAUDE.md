# fr-credentials（crates/fr-credentials/）

凭证 seam 的共享词汇：`CredentialRef`/`CredentialKey` 语法与 wire DTO；纯类型面，不含服务实现。

## 形态与契约

- 形态：纯 rlib 支撑件（非插件）。
- 服务实现：`credentials` 服务由 `fr-credentials-local` provide；方法号在 `fr_wire::services::credentials`，事件名在 `fr_wire::services::events`。

## 关键文件

- `src/lib.rs` — 引用/键语法、DTO、语法拒绝文案（dsh verbatim）。

## 数据流与状态机

- 提供方与消费方共享同一套类型：消费方解析引用 → 经动态通道把 DTO 发给 `credentials` 服务。
- 本 crate 不持有状态、不发请求；只定义跨边界形状。

## 失败路径与不变量

- 语法校验失败文案对 dsh 逐字；不得在消费方各自实现一套语法。
- 方法号/事件名只在 `fr-wire` 声明，owner 侧以等值钉测防漂移。
- 凭证值永不进入日志/诊断（由提供方与调用方共同保证）。

## 测试与合约

- `cargo test -p fr-credentials`。
- 主合约：`task-req-fr-credentials-requirement.spec.md`（REQ-FR-CREDENTIALS）。
