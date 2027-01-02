# fr-latest-reminder（crates/fr-latest-reminder/）

每轮用户元数据提醒插件（dsh `@deepseek-ai/dsh-latest-reminder` 1:1）：在接纳用户消息的每一步追加一行 `<system-reminder>`（日期、星期、空位置、平台 `Web`、语言）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：无；inject：无（仅 descriptor listen `agent/pre-step`）。
- listen：`agent/pre-step`（id 1，prepended 延迟续体）。

## 关键文件

- `src/domain.rs` — 语言表（zh/en/ja/es/fr/de/ru/pt 逐字）、locale → 语言子标签选择（缺省 en）、`render_reminder(now_ms, zone, language)` → `<date>,<weekday>,,Web,<language>`（jiff 时区日历）。
- `src/plugin_shell.rs` — dylib 壳：配置解析（`language` 枚举；`time-zone` IANA 缺省进程时区，非法值 `latest-reminder: invalid IANA timeZone "<zone>"` 拒绝激活；缺省语言取进程 locale `LC_ALL`/`LC_MESSAGES`/`LANG`）；`on_event` 记录 session 并答 `STATUS_DEFERRED`；`on_next` 在已结算的 `enter` 决策消息里找最后一条 `source.kind == "user"` 消息，读其 `source.clientTimeZone`（不可解析则回落配置时区），追加 `{role:"user", content:"<system-reminder>…</system-reminder>", source:{kind:"latest-reminder", form:"snapshot", sections:[{name:"latest-reminder", text}]}}`。
- `src/export.rs` — 导出表隔离（CGU 共置判例）。

## 数据流与状态机

- 无跨步状态（dsh 同形）；pending 槽只保存当前 chain 的 session id（跨 session 失配时丢弃并告警）。
- 拒绝/失败/非 enter 决策、无用户消息的 step（如纯工具结果 step）不追加提醒。

## 失败路径与不变量

- 非法语言/时区在 setup 拒绝（fail-closed）；配置行 `fr-schema` 同名声明双校验。
- 消息 source 形状与 dsh 事件词表一致（Phase 4 已纳入 vocabulary）。
- fr 结构差异：fr 无 `chat` preset，shipped bundle 不挂载本插件（dsh 的 shipped Web 组合亦无 Host 行，仅 chat preset 声明）；经部署 patch 加 `- id: latest-reminder; name: fr-latest-reminder` 启用。

## 测试与合约

- `cargo test -p fr-latest-reminder`（10 项：语言选择/五行渲染/时区覆盖/拒绝与工具 step 不追加/浏览器时区/失败链透传）。
- 合约：`specs/generated/task-req-fr-session-v4.spec.md`（REQ-FR-SESSION-24）与 dsh 0.4 对齐记录。
