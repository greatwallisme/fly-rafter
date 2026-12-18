# fr-remote-access（crates/fr-remote-access/）

Web 非 owner 的方法级访问控制机制（附录 v3 §7/§9.1）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：remoteAccess。
- inject：无。
- listen：无。

## 关键文件

- `src/policy.rs` — 注册表：`decide`/`allows`/`snapshot_for`/`grants_for`/`follow_delta`/`follow_open`/`follow_close`/`invalidate`；`Principal`/`Role`/`Binding`/`Grant`/`SnapshotFrame` 词汇；`RemotePolicy` 业务策略 trait。
- `src/resource.rs` — re-export `fr_wire::access` 的 `Resource`/`ResourceResolution`/`ResourceSource`/`resolve_call_resources`/`resolve_event_resources`/`default_field_source`（纯 wire 词汇下沉到 fr-wire，网关与机制共享一份）。
- `src/snapshot.rs` — `SNAPSHOT_KEY`（`__FR_REMOTE_ACCESS__`）+ `owner_baseline_row`。
- `src/plugin_shell.rs` — dylib 壳：descriptor + `decide`/`snapshot-for`/`allows` 三端点。

## 数据流与状态机

- `decide`：owner 与 `remoteAccess/follow` 恒 allow → 无策略 `deny no-allow` → 一次 `bindings()` → 逐资源求值（首个拒绝结算）→ `explain()` 兜底。
- `evaluate`：资源匹配 + 角色列出动作 + 无 condition 或 condition 允许。condition 抛错 → `policy-failed`。
- 策略失败：首失败记一条诊断（`Diagnostics` 汇），同 kind 后续静默直至 `invalidate()`。
- `snapshot_for`：owner = `{type:baseline,owner:true}`；非 owner = baseline + grants（每资源一条，`event:` 动作不入，空集无行，排序）。
- `follow`：`follow_open` 返回 baseline 并登记 wake/alive 句柄；`invalidate()` 清已报告集合并唤醒匹配生成；`follow_delta` 产 upsert/remove。

## 失败路径与不变量

- 每 principal kind 至多一条策略；二次注册即错误且原策略保持。
- `bindings()` 每次决策/过滤/快照各调一次，不跨决策缓存，同一决策内不二次调用。
- `global` 授权不外推；资源独立判定。
- 无效资源（抛错/空列表/数组默认字段/空 id）→ `resource-invalid`（解析层），不经 decide。

## 测试与合约

- `cargo test -p fr-remote-access`（policy/resource/snapshot/plugin_shell 单测）。
- 合约：`specs/generated/task-req-fr-web-w1c-gateway.spec.md`（W1-c；satisfies `REQ-FR-WEB-GATEWAY` + `REQ-FR-WEB-REMOTE-ACCESS`）。
- wire 词汇（Principal/Resource/PolicyDecision/Grant/SnapshotFrame + 资源解析）在 `fr-wire::access`：网关消费方只依赖 fr-wire 的无壳词汇，绝不 rlib 依赖本 crate（否则内核复制一份空注册表，业务策略永不生效）。
- 单元测试：`policy`（owner/follow 恒 allow、无策略、全资源、二次注册、bindings 时态、condition 原因、抛错静默、global 不外推、快照形状、follow delta）、`resource`（优先级、global 兜底、无效、首见序、默认字段）、`snapshot`、`plugin_shell`（三端点 + 无业务策略语义）。
- 落地面：M5 只有机制；业务策略（liveshare 类）另裁。
