# fr-exec-host（crates/fr-exec-host/）

执行主机元数据注册表（dsh `@deepseek-ai/dsh-exec-host` 注册表面的 fr 载体）：`execHosts` 的 list/get/register/unregister。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`execHosts`。
- inject：无；listen：无。
- 本切片只承载元数据注册表；远程传输 provider（dsh exec-host-local/ssh 的 daemon 协议 1.0）未实现，记录为偏差。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor、`list`/`get`/`register`/`unregister` 分派与状态。
- `src/export.rs` — 导出表隔离。

## 数据流与状态机

- 注册表按 activation 持有 `(token, handle, displayName)` 列表；`list` 按注册顺序返回；重复 handle 拒绝；`unregister` 幂等返回是否移除。

## 失败路径与不变量

- 空 handle/displayName、重复 handle、缺失 token/handle 均 fail-loud；未知方法报错。

## 测试与合约

- `cargo test -p fr-exec-host`。
