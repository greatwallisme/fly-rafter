# fr-system-prompt（crates/fr-system-prompt/）

system-prompt 服务工件：有序 section/context 组装、严格插值、工具排序，以及 AGENTS.md 工作区指令域。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`system-prompt`。
- inject：无。
- listen：无。
- 提示词文本与 order 表全部由 `scripts/source/sync-from-dsh.py prompts` 从 dsh 源抽取生成；本 crate 禁止手抄提示词。

## 关键文件

- `src/registry.rs` — `WireAssembleContext` 携带 `toolStep`（`wire-schemas` 按 step 声明列出）；section/context 有序注册、变量、工具 schema provider 与组装；section 允许重名（最近 scope/最新 live 胜出，disposal 揭示下一个；`replacement`/`retirement` 通知；按 session 保留 `sessionSources` 决定退休通知）；`system-prompt/assemble` waterfall 载荷为 `PromptPresentation`（不含 tools）。
- `src/admission.rs` — `systemSections` 投影 fold（stateVersion 4：`sections`/`complete`/`needsRebuild`；`compaction/summary` 置 `needsRebuild`，无 `sections` 的 `system/message` 重置）与 `assembleSystemAdmission`（append delta / rebuild、supersession/replacement/retirement 通知）。
- `src/service.rs` — 动态通道服务面：组装/刷新/注册族/工作区指令 compose（方法 2-3 服务 loop step 边界，4-8 为注册面）；`src/section_order.rs` 承载方法 11 `get_section_order`（按名解析生成 section order 表，未知名称 fail-closed）。
- `src/interpolate.rs` — 严格 `{{variable}}` 插值与渲染族（逐字语义）；`render_sections` 产出 `RenderedSection`（active/retired）。
- `src/tool_order.rs` — 工具排序：`<unlisted-tools>` 标记必须恰好出现一次；未列出工具插入该位。
- `src/instructions/` — AGENTS.md 工作区指令域。
- `src/prompts.rs` / `src/orders.rs` — 生成的提示词与 order 常量（禁止手改）。
- `src/verify.rs` — 再生成漂移与品牌身份句校验。
- `src/plugin_shell.rs` — dylib 壳（`RowConfig::parse` 把激活行的呈现开关与指令预算交给注册表）；与 `src/service.rs` 一同消费 dougong-abi。

## 数据流与状态机

- 激活：注册内置 section/context 与 order 表。
- 组装（step 边界）：取已注册 textProvider 输出 → 严格插值 → 按 order 排序 → join 为 prompt + context。
- 工作区指令：compose 为带 `<system-reminder>` 框架的用户消息（`Instructions from: AGENTS.md`），不是 system/runtime-context section。
- 刷新与注册变更经服务方法面传播到 loop。
- section 与 context 注册都按入站 `caller_activation` 记录 owner（`OwnedKind` 判别注册族）；`RELEASE_BY_OWNER`（10）是 ABI v8 `watch` 交付目标，按记录的族注销该 owner 的全部 section/context（未知 owner 幂等）；显式 section/context 注销同步 forget 对应 owner 条目（fr-mcp-mount 连接 dispose 路径），防止 stale 记录跨 owner 误删同名注册。

## 失败路径与不变量

- 严格插值：未知变量与不完整组必须报错；无后续 `}}` 的孤立 `{{` 按字面 prose 保留。
- `<unlisted-tools>` 缺失或重复出现即配置错误。
- 除身份句 `You are an AI agent powered by Fly Rafter.` 外，提示词逐字取自 dsh；漂移由 `--check` 钉测捕获。
- 服务为同步有界本地 I/O；teardown 只回收状态。

## 测试与合约

- `cargo test -p fr-system-prompt`（registry/interpolate/tool_order/verify）。
- e2e：`cargo test -p fr --test headless_run`（提示词到达首请求）。
- 主合约：`task-req-fr-prompt-requirement.spec.md`（REQ-FR-PROMPT）。
