# fr-lsp（crates/fr-lsp/）

`lsp` 服务：provider 注册表与按文件最终扩展名的查询路由。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`lsp`。
- inject：无。
- listen：无。
- 注册归属：注册属于发起调用的 activation（ABI v8 `caller_activation`）；kernel teardown 的 `watch` 记录释放 owner 预约。

## 关键文件

- `src/registry.rs` — provider 注册表：id 与扩展名预约同发布同释放；变更前先校验。
- `src/plugin_shell.rs` — dylib 壳：`REGISTER_PROVIDER` / `QUERY`（选路并转发）/ `RELEASE_BY_OWNER`（watch 投递目标）。

## 数据流与状态机

- 注册：provider → validate → 一次性预约 id + 扩展名集合。
- 查询：按路径最终扩展名选 provider → 转发到 provider 自有面；死 owner 经 `activation_alive` 惰性剪除（只有确定 `STATUS_INACTIVE` 才算死，host error 保守保留）。
- 入参：QUERY 的必填字段由 `fr_wire::services::lsp::validate_query` 校验（与 provider 面同一份），缺失即 `LSP_BAD_REQUEST`。
- 释放：teardown watch → 释放该 owner 全部预约。

## 失败路径与不变量

- 预约 all-or-nothing：任一 id/扩展名冲突则整次注册拒绝，不得部分生效。
- 注册与释放必须成对；owner 死亡后不得继续路由。
- 同一激活不得重复注册同一 provider。

## 测试与合约

- `cargo test -p fr-lsp`。
- 主合约：`task-req-fr-lsp-lsp-stdio.spec.md`（REQ-FR-LSP）。
