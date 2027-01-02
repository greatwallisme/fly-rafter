# fr-time-context（crates/fr-time-context/）

请求时钟上下文插件：每合格 step 追加一条持久、带来源归属的三行读数（当前时间 + 浏览器区政策 + 经过时间），让模型能解释未限定的日期与时间。dsh `@deepseek-ai/dsh-time-context` 全量 1:1。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`time-context`（describe + fold + `canonicalize-zone` 1801 / `process-zone` 1802）。
- inject：`session-persistence`（冷种读）、`session-projections`（投影注册）。
- listen：仅 `agent/pre-step`(1)（dsh 也只注册这一个 listener；投影由 registry 管理，插件读取时折叠已提交日志）。
- 激活期向 `session-projections` 发放 D31 授权（relay 要回调本插件的 fold 端点，而 relay 无法声明对本插件的 inject）。
- 服务面常量单点在 `fr_wire::services::time_context`。

## 关键文件

- `src/timestamp.rs` — `Intl.DateTimeFormat` 组装的 1:1 对位（ISO 形时间戳 + `±HH:MM` 偏移 + 方括号区名）；显示区在装载期解析一次。
- `src/request_zone.rs` — 浏览器区派生（只认 user 源的双字段）、三段政策文本、三段校验顺序。
- `src/client_zone.rs` — 客户端时区规范化（dsh `canonicalClientTimeZone`：形状 → CLDR 别名 → tzdb 可服务）与进程时区采样。
- `src/domain.rs` — 时长格式、三行读数合成、基线选择、`refresh-interval-ms` 校验与注入调度。
- `src/projection.rs` — `timeContext` 折叠（`stateVersion: 2`，host-only 无 view）。
- `src/zone_aliases.rs` — **生成物**（`scripts/source/sync-from-dsh.py time-context-zones`），ICU/CLDR 别名表；禁止手改。
- `src/outbound.rs` — copied-vtable require/grant/watch seam + 投影注册 + 冷种读。
- `src/plugin_shell.rs` — dylib 壳：descriptor、setup、服务分派、pre-step CPS。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 激活：解析 `time-zone` 与 `refresh-interval-ms`（非法即 fail-closed，诊断写 stderr）、发放 D31 授权、注册 `timeContext` 投影单元、`watch` release-by-owner 以配对拆除。
- pre-step：`on_event` 读本会话 cell（缺席则从持久日志冷种）→ 判定是否到期 → 派生浏览器区 → 合成三行 → 记入 pending 槽 → 答 `STATUS_DEFERRED`。
- 续链：`on_next` 取 pending，对链值做两形处理——`{"kind":"enter"}` 直接追加读数；loop 原始 payload（未短路，kernel waterfall 的 fallback 是恒等）自造 `enter` 并保留其 batch。`reject` / 链失败 / pending 缺席一律逐字透传。
- 落地：读数以 `source.kind = "time-context"` 的 user 消息、`append` 面进日志；该 kind 使 title 首提示词、`agent/user-admitted` 重置、runtime-context 快照三条消费链天然跳过它。
- 投影：`timeContext` 的 fold 端点由 relay 调用（冷读）；插件侧的会话状态按需从持久日志增量折叠（游标记录已折到哪条），因此读数只随真实提交的事件前进——中止、拒绝、下游失败都不会留下幽灵读数。

## 失败路径与不变量

- 非法 `time-zone` / `refresh-interval-ms` → 拒绝激活并写 stderr（dougong 的 setup-null 没有拒绝文本通道）。
- 读数不干扰三条既有消费链（靠 source kind 隔离，不改消费方）。
- 跨插件调用（日志折叠读）绝不在持锁期间执行（3A 判例）：先读日志，再取锁写游标。
- 浏览器区校验顺序以 dsh 的可观察文案为准：形态 → 规范拼写（CLDR 表）→ 可服务（tzdb）。
- 调度以持久日志还原的最近注入时间为准，恢复会话的节流不漂移。

## 测试与合约

- `cargo test -p fr-time-context`（50 个单元测试：三行逐字、时间戳形状、浏览器区三态、校验三段、客户端时区规范化、时长拆分、区间校验文案、投影折叠、描述符、别名表、链值两形）。
- 真装配：`cargo test -p fr --test time_context_run`（6 个 e2e：三行读数落盘、零区间、缺省区间、非法配置拒激活、两步 turn 的步内基线、读数落在快照之后）。前置 `cargo build --workspace`。
- 主合约：`task-req-fr-time-context-step-dsh-time-context-1-1.spec.md`（REQ-FR-TIME-CONTEXT）。
- 结构差异：PRD 19.2 条 82（preset 不决定插件在场；CLDR 表由脚本生成）。
