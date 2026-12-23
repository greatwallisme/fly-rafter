# Fly Rafter（飞椽）产品需求文档

| 项 | 值 |
|---|---|
| 版本 | v1.3（2026-12-17 范围扩展：SSH 远程、Hooks 桥、workflow、create-worktree、webhook 与 terminal/persistent-shell/LSP 工具族纳入；决策记录持续追加，头部为基线版本） |
| 日期 | 2026-12-17（初版 2026-10-21） |
| 状态 | 定稿（需求访谈完成，全部决策经用户逐项确认） |
| 交付口径 | 本文档为唯一需求真源；实现阶段除本文档显式标注“实现时核对”的条目外，不得引入未记录的行为 |
| 上游参照 | deepseek-harness v0.2.1-rc.2（下称 dsh），本地 `~/project/reference/cordis/deepseek-harness` |
| 基座 | dougong 0.12.1（现行，ABI v10；初版决策基线 0.3.0，内核随里程碑发版，下称“内核”），本地 `~/project/dougong`，crates.io 已发布 |

---

## 1. 产品概述

### 1.1 定位

Fly Rafter（飞椽，`fr`）是一个以 dougong 组合内核为基座的 AI agent harness 系统，行为与协议 1:1 对标 deepseek-harness。它以**全部组件均为插件**的形态交付：agent 主循环、工具、权限、会话存储、模型接入、各入口界面，无一例外都是插件；宿主二进制 `fr` 只承担两件事——声明式装配（dougong loader + reconcile）与事件泵。

### 1.2 名称

- 产品名：Fly Rafter（中文：飞椽）
- 二进制/命令名：`fr`
- 家目录：`~/.fly-rafter/`（结构与 dsh 的 `~/.dsh/` 同构：`sessions/`、`storages/`、`profiles/`）

### 1.3 目标用户

使用终端的开发者（交互 TUI 与一次性 headless 为主），以及通过 ACP / JSON-RPC 协议接入的自动化调用方。

### 1.4 设计原则

1. **协议即会话日志**（承袭 dsh）：模型可见即已记录；每次 LLM 请求必须能从会话日志确定性重建（`deriveMessages()`）。请求消息从日志投影并冻结，不经内存数组直传。
2. **一切皆插件**（dougong 语义承袭 cordis）：服务贡献、事件监听、可逆 effect、响应式依赖收敛。dougong 是 cordis 的 Rust 复现，dsh 本身构建在 vendored cordis 上——因此 fly-rafter 的结构映射是天然的：**dougong 替代 cordis，fly-rafter 插件集替代 dsh 的 packages**。插件装载形态仅 dylib 与 wasm 两种（4.3，2026-10-22 用户裁决）：第一方插件全部为 C-ABI dylib，wasm 仅承载第三方沙箱扩展；fr 装配不含任何 builtin 形态。
3. **1:1 口径 = 行为与协议对齐**：功能集合、工具名称与语义、提示词文本、配置格式、会话格式逐项对齐原版；内部结构按 dougong 插件模型重造，不镜像原版 TypeScript 模块划分。
4. **fail-closed**：审批链无应答者、沙箱不可用、依赖未声明——一律拒绝，绝不静默放行。
5. **质量门零容忍**：fmt / clippy（-D warnings）/ test / doc 四关全绿，不接收任何警告与错误。

### 1.5 非目标

- Electron 桌面端
- 语音输入、Agent Teams、浏览器/计算机使用、ralph、遥测（OTel、匿名 ID、会话日志回传）、HMR 热重载、插件市场（详见第 19 节）
- dsh 私有 wire 扩展（`dsh_session_log` 回传等，见 19.3）
- 会话格式 v0–v3 迁移链（只实现 v4）
- 与 dsh 产生的会话文件互操作（格式结构 1:1，但 harness 标识不同，不承诺互读）

---

## 2. 参照物与权威规格

本 PRD 在“协议契约级”条目上直接引用 dsh 仓库文件作为行为权威规格，不重复抄录。实现时遇到本文档未展开的细节，以这些文件为准：

| 领域 | 权威文件（dsh 仓库内路径） |
|---|---|
| 总体架构与 turn 伪代码 | `docs/architecture.md` |
| 全部工具 schema | `docs/tool-catalog.md`（由脚本从真实上下文生成并验证） |
| 全部插件配置 | `docs/config-catalog.md`（同上） |
| 默认装配与默认值 | `packages/bundle/base/cordis.patch.yml`（529 行） |
| 会话事件全集 | `packages/core/session/src/types.ts` |
| 工具执行管线 | `docs/tool-execution-pipeline.md`、`packages/core/tools/src/index.ts` |
| 权限审批 | `packages/interaction/user-approval/src/index.ts`（fail-closed 契约 ：55/:62/:283-291，已一手核实） |
| 子系统规格 | `docs/subsystems/*.md`、`docs/agent-lifecycle.md`、`docs/event-producer-consumer.md` |
| headless 形态 | `packages/bundle/headless/`（cordis.patch.yml、src/runner-internals.ts、src/startup-internals.ts） |
| SDK 协议 | `packages/sdk/protocol/src/types.ts`、`packages/sdk/protocol/src/transport.ts`、`packages/sdk/server/src/server.ts` |
| ACP 面 | `packages/acp/acp/README.md`（Protocol contract 表） |
| PTC | `docs/subsystems/ptc-runtime.md`、`packages/core/tools/src/ptc.ts` |
| 内核语义 | dougong `doc/research/dougong-design.md`（D4–D15、R1–R4）、`skills/dougong-plugin-dev/SKILL.md` |
| 源码精读笔记 | 本仓库 `doc/dsh-source-notes.md`（四模块 file:line 证据；正文各节标注 dsh 文件行号的细节均出于此） |

---

## 3. 术语表

| 术语 | 含义 |
|---|---|
| turn / step | 一次完整回合 / 回合内的一个请求-工具执行周期（与 dsh 语义一致） |
| SessionEvent | 会话日志中的追加式事实记录，判别联合 |
| surface / replace-op | 会话“表面”（模型与 UI 看到的视图）；压缩以 replace-op 重写表面并引用源事件 |
| waterfall | dougong 五种事件分发之一：continuation 链，监听器不拉 `Next` 即否决整条链 |
| realm | dougong 隔离域：域内 provide 不外泄，注入先域内后回退全局默认——承载“每会话能力集” |
| Invoker | dougong 动态通道：`call(method: u32, payload: Vec<u8>)`，跨 dylib/wasm 边界的服务形态 |
| seam | 可替换的服务缝（如 `llm`、`shell`、`sandbox`），插件向其提供实现 |
| PTC | Programmatic Tool Calling，`run_code` 工具的程序化调用形态 |
| strip-only | Node 原生 TypeScript 类型擦除执行模式，仅接受可擦除语法 |

---

## 4. 总体架构

### 4.1 内核映射

| dsh（TypeScript） | fly-rafter（Rust） |
|---|---|
| vendored cordis 内核 | dougong 0.3.0（crates.io 依赖；本机开发期可叠 `[patch]` path 覆盖；内核改动在 dougong 仓库进行并随里程碑发版 crates.io） |
| cordis.patch.yml 分层补丁（cordis **原生**能力） | dougong **不提供**分层补丁——其 loader 只接受整份 JSON 文档、整文档替换 + 幂等收敛（dougong 设计裁决 D9，`dougong-loader/src/lib.rs`）。分层 patch 语义（有序栈、按 id 整行覆盖）由 **fr-config 在 fr 层重建**（6.2），编译为 dougong loader JSON 文档后经 `Reconciler::replace + apply` 收敛 |
| 插件向共享 Context 贡献服务 | `ctx.provide` / `ctx.require` / `Injection` 声明 |
| 五种事件分发（emit/parallel/serial/waterfall/bail） | `ctx.emit/parallel/serial/bail/waterfall`（同名同语义） |
| 可逆 effect / HMR unwind | dougong effect/LIFO（HMR 裁剪，但可逆性仍是卸载正确性的基础） |
| profile = bundle 有序栈 | 装配文档（第 6 节）经编译器展开为 dougong `Reconciler` 期望态 |

直接复用的内核能力：waterfall 否决实现策略 guard（审批）；realm 实现每会话能力集；Invoker 动态通道实现跨 dylib/wasm 边界服务；`internal/update` waterfall 作为未来热更新的预留扩展点（本期不暴露）。

### 4.2 宿主形态

`fr` 宿主二进制仅含：

1. **装配器**：解析 `fr.patch.yml` 有序分层 → 按 id 整行覆盖展开为单份装配 → 编译为 dougong loader `Config`（source 仅 dylib/wasm 两类；loader 的 builtin 表在 fr 装配中从不使用；dougong 本体无 YAML/分层/行覆盖概念，见 4.1、6.2）→ `Reconciler::replace + apply` 幂等收敛；
2. **事件泵**：驱动 tokio runtime、转发入口信号（headless 任务 / TUI 按键 / ACP·SDK 协议帧）到对应入口插件的监听器；
3. **入口分发**：按子命令装配对应入口 profile（headless / tui / acp / sdk / web）。

**agent 主循环本身是插件**（决策 3）：`agent-loop` 插件 inject `llm`、`tools`、`session-persistence`、`system-prompt` 等服务，监听输入事件驱动 turn/step；宿主对循环零感知。任一入口插件只做“把外部输入变成 inbox 消息、把会话事件投影成外部输出”。

### 4.3 插件形态与信任边界（2026-10-22 用户裁决：废除 builtin 形态）

插件仅两种装载形态，共用一份语义契约（dougong 五步契约：声明 → 激活 → 服务 → 监听 → 释放，跨边界经 descriptor + C-ABI 导出表表达）：

| 形态 | 用途 |
|---|---|
| C-ABI dylib（cdylib，内核家族仅依赖 dougong-abi） | **fly-rafter 全部第一方插件 + 第三方可信扩展**。第一方组件（agent 主循环、工具、审批、沙箱、会话、三 provider、各入口等）无一例外为 dylib 工件，经 loader 文档 `{"kind":"dylib","path"}` 按名解析装载；代码镜像进程内永不卸载（dougong D5/R1，teardown-only），换版本即重启进程。形态铁律（dougong dylib 参考）：插件 crate 从内核家族只依赖 `dougong-abi`，框架语义全部宿主侧（inverted API）；inject/provide 来自插件 descriptor，不在装载文档声明 |
| wasm 组件（wasm32-wasip2） | 第三方沙箱扩展（第一方不使用）；零能力 WASI，fuel/epoch/内存帽；经 WIT world `dougong:kernel/host` 与宿主交互。“零能力”的精确含义（dougong `dougong-wasm/src/engine.rs:84-88`，已一手核实）：wasip2 guest 必然声明 `wasi:io` 导入，宿主 linker 为其挂载**零能力 WasiCtx 的惰性定义**——能力面为零，导入声明不为零；WIT world 本身不导入任何 WASI 能力。零能力 WASI 无网络与文件系统，llm provider、mcp、web、session 落盘等组件在 wasm 内无法工作（除非宿主逐调用代理，成本不可接受）——这是第一方全 dylib 的硬约束 |

第一方全 dylib 的裁决依据（2026-10-22）：同一信任域内 wasm 只增加序列化与宿主代理成本；零能力 WASI 使需要网络/落盘的第一方组件在 wasm 内无法工作。loader 的 `builtin` 表在 fr 装配中**从不使用**（该内核能力保留只是 dougong 平台事实，不构成 fr 需求）。

全部插件（第一方与第三方、dylib 与 wasm）经 Invoker 通道接入服务：harness 定义跨边界契约 = 事件名 + JSON 载荷 schema + 方法号常量表（模式承袭 dougong `greeter` 示例：descriptor 声明 + 能力自检）。

### 4.4 服务与事件契约总则

- 服务缝名与事件名**与 dsh 逐字一致**（`llm`、`tools`、`fs`、`shell`、`terminals`、`subprocess`、`sandbox`、`sandbox-policy`、`web`、`lsp`、`jobs`、`subagents`、`goals`、`commands`、`session-title`、`session-persistence`、`spill-store`、`mcp-resources`、`agent`、`system-prompt`、`approval`、`permission-presets`、`guard-timeout`、`guard-repeat-reminder`（后七项=实装已用面 2026-10-29 Q111-A 全量对齐补齐+批 2b fr-sandbox 落地；`credentials` 缝 2026-11-14 36f fr-credentials-local 落地，dsh `credentials` 服务逐字，REQ-FR-CREDENTIALS；`sandbox` 与 `sandbox-policy` 双缝同由 fr-sandbox 单 crate provide——dsh `sandbox`/`sandbox-local`/`sandbox-policy` 三包对 PRD 4.5 单 crate 基线，`sandbox` 缝方法占 1000+ 号段=同工件双服务全工件唯一判例）；事件 `agent/pre-step`、`agent/request`、`agent/request-error`、`agent/assistant-stream`、`agent/turn-stopping`、`tools/pre-execute`、`tools/execute`、`tools/post-execute`、`tools/pre-execute` 的 ask 语义等；另 dsh 服务缝 `session-projections` 由 fr-session-projections 独立激活 provide（2026-11-12 决策 51 拆激活：fr-session 退化为纯日志插件，环族清剿）。`lsp` 缝 2026-11-14 36g 起由 fr-lsp 服务面 provide（provider 注册表+按扩展名选路；提供者插件 fr-lsp-stdio、工具插件 fr-tool-lsp——此前的「lsp=tool-carried 烘焙行」判定随 F3 全量裁决作废，REQ-FR-LSP）。M5 Web 入口新增六条服务缝，全部逐字取自 dsh web 面的 ctx key（附录 v3 §9.1 B 案行表）：`webServer`/`webApp`（fr-web 单工件双服务，=dsh host-webserver + bundle web-app 对位）、`connection`（fr-web-connection，=dsh client/connection）、`typertGateway`（fr-web-gateway，=dsh api/gateway）、`webApi`（fr-web-api marker，Web RPC 适配器聚合，dsh 无对应单缝——无状态面聚合的 fr 自有 marker）、`remoteAccess`（fr-remote-access，=dsh api/remote-access；动作名 `remoteAccess/follow` 为 wire 逐字豁免）；三领域新增缝 `settings`/`workspace`/`workspaceFiles`/`schedule`/`agentPresets`/`messageFeedback`/`sessionFeedback`/`officeToPdf`/`pluginInventory`/`pluginManager` 同随 REQ-FR-WEB 落地（fr-settings/fr-workspace/fr-schedule/fr-agent-preset/fr-feedback/fr-office-to-pdf/fr-plugin-inventory 七工件）。）fr 增设服务缝 `mcp`（fr-mcp-mount 单例 provide：会话运行时 MCP 挂载 `mount/unmount`，2026-11-10 Q11A 用户裁决；dsh 无对应缝——其挂载走 per-agent scope 插件）。fr 增设通知事件 `agent/user-admitted`（用户消息获准进入 step 批时 agent-loop 以 fire-and-forget 镜像发出，guard 插件经 descriptor listen 订阅——dsh agent/pre-step 用户消息观测语义的 fr 载体，2026-10-28 Q102′A）。服务名与方法选择子等跨插件契约常量集中声明于 `fr-wire` `services` 模块（2026-10-29 批 2a 判例：插件壳各导出一个 `DOUGONG_PLUGIN_EXPORTS` 符号，测试二进制链接两个插件 rlib 即撞符号；跨插件共享面经纯 rlib 的 fr-wire 承载，owner crate 以等值钉测防漂移——PRD 4.4「共享 wire 形状由 fr-wire 定义」既定原则的延伸适用）。
- 会话事件类型名与字段**与 dsh 逐字一致**（第 7 节）。
- 仅品牌级标识按第 5 节适配表替换。
- **Invoker 消费统一经 `ctx.require::<Invoker>`，禁止 `ctx.get`**（实现约束）：require 带声明检查，与内核“未声明依赖即拒绝”的能力基线一致；跨 dylib/wasm 边界的服务调用一律走此通道（dougong `invoke.rs`，已一手核实）。
- **跨边界载荷形状（2026-10-22 裁决随附）**：跨 dylib/wasm 边界的一切服务与事件载荷为 JSON 字节（Invoker 通道，method u32 选择子）；共享 wire 形状由纯 serde 库 `fr-wire` 定义，各插件工件各链一份副本（仅共享形状定义，不跨边界传指针/状态）；会话内热路径（assistant-stream chunk）按第 22 节对策批量分发。

### 4.5 Workspace 布局（实现基线）

```
fly-rafter/
  Cargo.toml            # workspace, resolver 3, edition 2024
  rust-toolchain.toml   # 与 dougong 对齐钉死（1.99.1 补丁级）
  crates/
    fr                  # 宿主：装配器 + 事件泵 + 入口分发（bin）
    fr-config           # [宿主库] fr.patch.yml 分层解析/校验/编译为 loader JSON；配置 schema 声明框架；.env 分层
    fr-wire             # [宿主无关库] 共享 wire 形状（纯 serde 类型，各插件工件链接副本，指针不跨界）
    fr-timeout          # [宿主无关库] 共享超时原语（TimeoutReason/clamp_timeout/deadline/idle_watchdog/timeout_of，dsh util/timeout 同构；各插件工件链接副本）
    fr-schema           # [宿主无关库] 配置 schema 声明框架（6.3 单一真源；宿主直链+插件工件激活期再校验链接副本；19.2 条 20；布局补行 2026-11-10 决策 50）
    fr-net              # [设施插件] HTTP 传输服务（Fetch 契约 + ureq 3.5 生产后端全仓唯一站点，provide "net"；2026-10-27 Q77-A）
    fr-attachment       # [设施插件] 附件域（AttachmentRead 契约 + RequestImageAttachment + request-image 归一化管线，provide "attachments"；2026-10-27 Q78-A）
    fr-session          # SessionEvent 全集、JSONL+zstd 持久化（v4）、surface/replace-op、deriveMessages、fork
    fr-session-projections # 投影注册表独立激活（provide "session-projections"：register/state-of/update/checkpoint/hydrate/view 六方法；冷读经 session-persistence 读面；2026-11-12 决策 51 拆激活）
    fr-session-title    # 会话标题服务插件（dsh session-title 1:1：fallback/归一化/rename/refresh/单槽 provider 注册+title/titleInput 投影注册；2026-11-10 决策 50）
    fr-session-title-llm # [宿主无关库] 辅助标题 LLM 执行策略纯库（dsh session-title-llm 1:1：路由解析/字节帽/超时/精确日志/流装配；标题措辞与输出解释归各 provider）
    fr-session-title-first-prompt-llm # first-prompt 标题 provider 插件（dsh 同名包 1:1：五行系统提示逐字+解析+只收 stop）
    fr-agent-loop       # agent 主循环插件
    fr-tools            # 工具注册表、schema、执行管线、guards
    fr-tools-builtin    # 内置工具集（第 17 节全部；"builtin" 指工具集归属，非插件形态）
    fr-ptc              # run_code：node 子进程 wire 协议与桥接
    fr-system-prompt    # 有序 section 组装、{{var}}、AGENTS.md
    fr-working-directory # 工作目录上下文插件（dsh session/working-directory 1:1：注入文本+变更通知，fs 服务依赖；2026-11-04 决策 47 3A）
    fr-approval         # ApprovalService（policy fold、asked/decided 审计对、answerer 链；2026-10-28 Q104′A 权限预设移出独立 crate）
    fr-sandbox          # 沙箱策略（read-only/workspace-write/danger-full-access）与执行体
    fr-token-meter      # 重放折算度量插件（dsh token-meter 1:1：usage 锚+表面增量重定价的TokenMeasurement；压缩触发/选区/收缩门度量权威；2026-11-02 裁决独立插件）
    fr-compaction       # 压缩、剪枝、图片卸载、spill
    fr-llm              # LlmAdapter seam、StreamChunk、请求派生
    fr-llm-deepseek     # DeepSeek 官方（Anthropic Messages 协议）
    fr-llm-openai       # OpenAI-compatible（可配 base-url）
    fr-llm-anthropic    # Anthropic 官方
    fr-llm-retry        # provider 重试插件（dsh llm-retry 1:1：挂 agent/request-error，持久 llm/retry+llm/retry-started 事件+投影状态，超限回落向循环抛错；策略所有权在 fr-llm；2026-11-04 决策 47 2A）
    fr-mcp              # MCP 客户端 connection 插件（stdio + Streamable HTTP；每服务器一 loader slot，dsh mcp-client 1:1）
    fr-mcp-core         # MCP 连接核心共享 rlib（协议/传输/配置/连接驱动/wire seams；fr-mcp 与 fr-mcp-mount 复用；2026-11-10 Q11A 用户裁决）
    fr-mcp-mount        # 单实例 MCP 运行时挂载管理器（provide "mcp"：mount/unmount {sessionId, servers}；ACP session/new 的动态服务器；2026-11-10 Q11A）
    fr-mcp-resources    # MCP 资源 hub（单例：provide "mcp-resources" 服务+三资源工具+mcp-resource-servers section+realm-keyed 服务器注册表，dsh mcp-resources 1:1；2026-11-07 Phase 20 裁决 D1 1A 双 crate）
    fr-subagent         # 同进程 spawn/fork（子 realm）
    fr-subagent-acp     # ACP 委派桥（与 fr-acp 共享 ACP 客户端代码）
    fr-commands         # 斜杠命令框架 + 内置命令
    fr-shell            # bash 执行 seam + 子进程/作业管理（dougong 缺口）
    fr-guard-repeat-reminder  # 重复调用防风暴提醒插件（dsh repeat-tool-reminder 1:1；经 tools 监听注册面接入）
    fr-guard-timeout          # 工具调用协作超时插件（dsh timeout-policy 1:1；tools/execute 段接入）
    fr-permission-presets     # 权限预设服务插件（dsh permission-presets 1:1；双 knob 捆绑表+播种+/permission 命令行为面）
    fr-storage          # 存储域 seam 插件（dsh storage/storage-domain/storage-json 三包等价：声明式 domain/table+JSON single-unit 原子文档持久化；schedule 首消费者；2026-10-30 Q16c-3B）
    fr-headless         # headless 入口插件
    fr-tui              # TUI 入口插件（ratatui 纯投影层）
    fr-acp              # ACP 服务器入口插件
    fr-sdk              # JSON-RPC 服务器入口插件
    fr-web              # [入口插件] Web 入口（webserver + web-runtime + frontend-static；2026-11-22 M5 B 案）
    fr-web-connection   # [Web 专项插件] connection（auth/trust/bridge/peer；/api + /connect）
    fr-web-gateway      # [Web 专项插件] Typert Gateway（mux/schema gate/$events/api-remotes）
    fr-web-api          # [Web 专项插件] Typert RPC 适配器（session/commands/goals/settings/... + /api/file/upload/export/deliverables）
    fr-remote-access    # [领域插件] 远程访问策略（dsh api/remote-access 1:1）
    fr-settings         # [领域插件] 设置服务（dsh api/settings-controller 服务面 1:1；M5 新建）
    fr-workspace        # [领域插件] 工作区/工作区文件（dsh workspace-controller + workspace-files 1:1）
    fr-schedule         # [领域插件] 排程（dsh schedule 1:1）
    fr-ide              # [领域插件] IDE 选区感知（VSCode 扩展 loopback WebSocket；provide ide；2026-12-21）
    fr-agent-preset     # [领域插件] Agent preset 注册表（dsh agent-preset-registry 1:1）
    fr-feedback         # [领域插件] 消息/会话反馈（dsh message-feedback + command-feedback 1:1）
    fr-office-to-pdf    # [领域插件] Office→PDF（dsh office-to-pdf 1:1）
    fr-plugin-inventory # [领域插件] patch/profile 行只读/写 + pluginManager RPC 后端（无 npm）
```

依赖方向补充（2026-11-22 M5 B 案）：`fr-web` 是入口；`fr-web-connection`/`fr-web-gateway`/`fr-web-api` 为 Web 专项插件（非入口，领域 crate 不依赖它们）；`fr-remote-access`/`fr-settings`/`fr-workspace`/`fr-schedule`/`fr-agent-preset`/`fr-feedback`/`fr-office-to-pdf`/`fr-plugin-inventory` 为领域插件。

依赖方向：`crates/` 下除 `fr`、`fr-config`、`fr-wire`、`fr-timeout`、`fr-schema`、`fr-mcp-core`、`fr-session-title-llm` 外**全部为 cdylib 插件工件**（`fr-timeout`/`fr-schema` 为既有宿主无关库补记，`fr-session-title-llm` 为标题族纯库，2026-11-10 决策 50）（内核家族仅依赖 `dougong-abi`，五步契约经 descriptor 表达）；`fr` 只依赖 `fr-config` 与入口插件（经 dylib 工件装载）；任何领域 crate 不得依赖入口 crate；fr-config/fr-wire 为普通 rlib；`fr-mcp-core` 为 2026-11-10 Q11A 用户裁决增设的唯一插件共用 rlib（仅承载 MCP 连接核心，fr-mcp 与 fr-mcp-mount 复用，不依赖 dougong 内核服务）；插件之间只经服务缝与事件解耦。

---

## 5. 命名与环境适配总表

| dsh 原值 | fly-rafter 值 | 性质 |
|---|---|---|
| `dsh` 命令 | `fr` | 品牌 |
| `~/.dsh/` | `~/.fly-rafter/` | 品牌 |
| `DSH_PERMISSION_MODE` | `FR_PERMISSION_MODE` | 品牌 |
| `dshHomePath()` | `FR_HOME`（默认 `~/.fly-rafter`） | 品牌 |
| 身份句 `You are an AI agent powered by DeepSeek Harness.` | `You are an AI agent powered by Fly Rafter.` | 品牌唯一文本改动；语义与默认值不变：`include-harness-identity` 默认 true、`persona-prefix` 默认 `''`（键名适配见配置键行） |
| SDK `serverInfo.name = 'deepseek-harness-sdk-runtime'` | `'fly-rafter-sdk-runtime'` | 品牌（wire 稳定，一经发布不改） |
| ACP `agentInfo = 'deepseek-harness-acp/0.0.1'` | `'fly-rafter-acp/0.0.1'` | 品牌 |
| stderr 前缀 `dsh: reasoning:` / `dsh: <code>: <message>` | `fr: reasoning:` / `fr: <code>: <message>` | 品牌 |
| `cordis.patch.yml` | `fr.patch.yml`（行格式逐字同构） | 品牌 + 一处语义适配（见下） |
| patch 行内 `!!js` 表达式 | 受限声明式条件子集（2026-10-22 勘误 Q3A）：`env.NAME ?? 默认值` 链、相等比较（`==`/`===`）、`platform === 'linux'|'macos'|'windows'` 与平台三元、裸 env 值读取、字面量、`profile-context` 布尔（dsh `ctx.get('profileContext')` 的 fr 等价物：入口/profile 上下文存在性，支持 `!` 取反）；**不支持任意 JS** | 有意适配（Rust 无 JS 求值器）；dsh 实际用法盘点 22 处（base 12、web-app 3、headless 1；子集外：sdk-app `getBuiltinModule` 路径解析类 6 处不做——其对象 office/node 捆绑路径属桌面打包面，19.1 已裁；出处 bundle patches 全量盘点 + `vendor/include/src/index.ts:57-127`） |
| 插件配置键 camelCase（dsh schemastery 键，如 `includeHarnessIdentity`、`timeoutMs`） | 一律转 kebab-case（`include-harness-identity`、`timeout-ms`），Rust 侧经 serde rename 对接；不承诺与 dsh 配置文件互换 | 有意适配（用户裁决 2026-10-21，见 19.2） |

除上表外，一切事件名、服务名、工具名、配置键、提示词文本逐字 1:1。

### 5.1 命名规范（Rust 风格，硬约束）

- **Rust 代码标识符**：变量/函数/字段一律 snake_case，类型与 trait 一律 UpperCamelCase，常量一律 SCREAMING_SNAKE_CASE；**禁止 TS 风格 camelCase 标识符**（如 `allowList`、`sessionId` 不得作为 Rust 字段名——与 dsh 的 JSON 键同名时，Rust 侧字段用 snake_case 并以 serde rename 对接）
- **fly-rafter 自有的用户可见命名**：CLI flag、配置键、crate 名用 kebab-case（如 `allow-list`、`permission-mode`、`fr-session`）；环境变量用 SCREAMING_SNAKE（`FR_` 前缀）
- **dsh 原有键名的处理**：服务名、事件名、会话事件字段、工具 schema（含工具参数名）、SDK/ACP wire 参数属于逐字对齐的协议内容，保持 dsh 原拼写，不适用本条；**插件配置键不豁免**——dsh 的 camelCase 配置键一律转 kebab-case（见第 5 节适配表），Rust 侧以 serde rename 对接协议/存储原值；引用 dsh 原键名的对照文字保持原样

---

## 6. 装配与配置系统

### 6.1 分层模型（与 dsh 一致）

装配 = 有序 bundle 栈；bundle = `fr.patch.yml` 补丁行序列。层次自底向上：

1. 入口默认 bundle（headless/tui/acp/sdk/web 各自的内置清单，角色同 dsh `packages/bundle/*`）
2. profile bundle 栈（`fr --profile <name>`，`fr <name>` 为缩写）
3. profile patch
4. 家目录 patch（`<FR_HOME>/fr.patch.yml`，2026-10-22 Q1 勘误：原括号 `~/.fly-rafter/profiles/` 与 dsh 真源 home 根不符）
5. `--patch <file>` 命令行补丁

**装载文件语义（2026-10-22 Q1-Q5 裁决，对齐 dsh app-boot `profile.ts` / `profile-context.ts` / `index.ts`）**：profile = `<FR_HOME>/profiles/<name>/` 目录，清单 `profile.yml`（`bundles:` 列表仅引用宿主内置命名 bundle，未知名 → skipped 警告非致命）；profile patch = `<profile>/fr.patch.yml`（可选，缺文件 = 空层）；家目录 patch = `<FR_HOME>/fr.patch.yml`（可选，缺文件 = 空层）；`--patch` 为必需文件，缺文件即启动失败；任何 patch 解析错误 fail-closed 终止启动；装载诊断文案逐字对齐 dsh parsePatchList 族（2026-10-24 Q52A 裁决，app-boot index.ts:520-590）：读失败 `fr: failed to read patches|overlay <path>: <原因>`、解析失败 `fr: failed to parse <label> <path>: <原因>`、非序列 `fr: <label> <path> must be a top-level YAML array of loader patch entries`、非映射行 `fr: <label> entry <N> in <path> must be a mapping (a loader patch entry)`（label：可选/家目录层与内嵌 bundle 资产 patches、--patch 层 overlay；错误变体裸输出无 fr 包装前缀）；`--from-default-profile` 未伴随 profile 拒绝装载（2026-10-24 Q51A 裁决：`--from-default-profile requires --profile`，dsh resolveBoot 在 CLI 层先行拒绝，文案为 fr 自有面）；清单与 profile 名诊断逐字对齐 dsh（2026-10-24 Q53A 裁决，profile.ts:617/622/173/798）：读失败 `fr: failed to read profile manifest <path>: <原因>`、非对象 `fr: profile manifest <path> must hold a JSON object`、非法名 `fr: invalid profile name "<name>"`、未知 `fr: profile "<name>" does not exist`（:798 补救命令后缀不移植与清单解析错误引擎文案差异，见 19.2 条 19）；profile 名校验拒绝空名、含 `/` 或 `\`、`.`、`..`、`node_modules`；已知入口名的 profile 首次使用自动初始化（清单 + 空白 patch 模板，绝不覆盖既有文件；fr 模板 bundles 为空列表——入口默认 bundle 恒在层 1，不重复挂载，dsh 模板 bundles 的职责由层 1 等价承担），未知名报错；profile 根文件 = `<profile>/fr.yml`（2026-10-22 Q23A 裁决，dsh `cordis.yml` 品牌映射）：注释头 + 空 entry list，每次装载（boot 与 dump 共用同一 prepare 路径）**无条件重写**——装配树全为补丁层组合、根文件恒为空基线，用户编辑对象是 `fr.patch.yml` 而非本文件（dsh 同构语义：根文件只为给 dump 与 boot 提供同一个可读 base 锚点）。入口默认 bundle 以嵌入 YAML 文本常量进 fr-config，与用户 patch 走同一解析路径；M1 为最小 headless 集（仅装 M1 存在的 crate、config 值逐条对齐 6.4 表），完整 dsh 品牌映射抽取随后续里程碑。

**合并语义（2026-10-22 勘误对齐 dsh 源码 `vendor/include/src/index.ts:57-127`，Q1/Q2 裁决）**：行内 `id`/`name` 是**匹配器**；其余键**逐键覆盖**（`config` 作为单键整体替换、不深合并；只写 `disabled` 的覆盖行仅翻转 disabled、其余键不动）；覆盖行未命中 id → 警告并跳过（不报错、不致命）；`name` 不匹配 → 警告并跳过；行序 = 首次插入序（覆盖不改变行位置）；`insert` 行向装配根插入新行（Q2：fr 不做 `group` 嵌套，仅根级插入）；后续层可覆盖先前层插入的行。

### 6.2 补丁行格式

```yaml
- insert:                    # 插入组：向装配根插入新行（fr 无 group 嵌套）；定义行一律经 insert 落地
    - id: llm-primary
      name: fr-llm-deepseek  # 插件名（经解析规则映射为 dylib/wasm 产物，见下）
      config:
        model: deepseek-flash
    - id: headless-startup
      name: fr-headless
      config:
        tools-mode: !!js "process.env.FR_TOOLS_MODE"
- id: approval-policy        # 纯覆盖行示例：仅翻转 disabled，不动 name/config（dsh base patch 即整体一个大 insert，后续层按键覆盖）
  disabled: true
```

编译产物为 dougong loader 文档：

```json
{ "plugins": [ { "name": "llm-primary", "source": {"kind": "dylib", "path": "<libdir>/libfr_llm_deepseek.so"},
                 "config": {"model": "deepseek-flash"}, "isolate": null } ] }
```

**产物解析规则**（编译期定形态）：行 `name` 含路径分隔符或以 `.so`/`.wasm` 结尾 → 按字面路径（2026-10-22 Q6 勘误：insert 行 name 以 `./`/`../` 开头者，装载期 MUST 锚定到所在补丁文件目录转绝对——对齐 dsh `anchorInsertedPluginNames` index.ts:550-561；覆盖行 name 为匹配器，不解析不锚定；无 `./`/`../` 前缀的含分隔符 name 保持字面路径）；否则按 slug（`-`→`_`）解析：在 `FR_PLUGIN_PATH` 各目录（冒号分隔、序即优先级）→ 安装库目录 `<prefix>/lib/fr/` 中依次查找 `lib<slug>.so`（dylib）与 `<slug>.wasm`（wasm），先命中者定形态；两处都未命中 → 该行进入 `Report::failures`（fail-closed，按 6.4 启动失败策略处理）。编译产物 MUST NOT 出现 `builtin` source。

`inject/provide` 不在文档声明——来自插件 descriptor（dougong 铁律）。`isolate` 列承载 realm：会话级装配在会话 realm 内放置同名插件。

**实现边界（dougong 侧事实，已亲自核实源码）**：dougong loader 仅支持上述扁平 JSON 文档（`Config::parse` 只验 JSON 形状、名字唯一非空、config 为对象或 null，`dougong-loader/src/lib.rs:71-126`），reconcile 结果只取决于最终文档、与到达路径无关（`replace` + `apply`，diff 驱动 insert/update/retire；isolate 变化 = retire + re-insert）。**分层、行覆盖、YAML 在 dougong 中一概不存在**——它们全部是 fr-config 的职责，且编译产物必须是上述合法 loader 文档；`Report{inserted, updated, retired, unchanged, failures}` 与失败不阻塞其余槽的语义直接沿用内核。dougong `harness_demo.rs` 五阶段（Pending 停等 → 全量收敛 → realm 解析 → 单行 config 热换 → 删行精确 retire）是 fr-config 行为对齐的参考实现。

### 6.3 配置 schema 校验（dougong 缺口，fr-schema 补齐）

dougong 只验 JSON 形状（`require_object`）。fr 的 config schema 真源在**宿主侧**、以**声明式描述树为单一真源**（2026-10-22 Q7 裁决，等价 dsh schemastery 的校验+投影双重角色）：每插件的 config schema 为 fr-schema 描述符（受限子集，同构 dsh native graph 骨架 type/meta/dict/list/value；M1 面 = string/number/integer/boolean/object/array/dict，meta 注解仅 default 与 description；子集外声明在描述符层即不可构造——fail-closed）。同一声明派生两侧能力：`validate`（装配期与激活期共用；2026-10-24 Q45A 裁决：null 为声明回退面——根、非必需子属性、数组项与 dict 值接受 null 视同省略走默认，必需位拒绝并镜像投影的 `not:{type:'null'}`，与 dump 文档 $comment 自述同源；Q46A/Q47A：对象键唯一与非有限 number 默认在声明构造期即不可构造，两派生面分歧态与非有限默认静默投影 null 态结构性排除）与 `to_json_schema`（JSON Schema 2020-12 关键词面，对齐 dsh `ConfigJsonSchemaObject`，config-schema/types.ts:7-26；投影全脸含 dsh projector 的每节点 null 接受——必需子属性附加 `not:{type:'null'}`、非必需并入 `type` 表，以及根与嵌套值位的 `#/$defs/loaderExpression` anyOf 包裹，注解键在包裹位前提；projector.ts:90-97/100-122/426/447 实证，2026-10-23 Q27A 裁决）；插件 config 的 Rust 类型 + serde 解码仅为消费便利层，非校验权威（dsh 同为单一声明源：schemastery 对象同供校验与 dump 投影）。

schema 集中声明于 **fr-schema 库**（2026-10-22 Q8 裁决：独立 crate，纯声明+校验+投影、无 IO；宿主直链，插件工件静态链接同一 crate 作激活期再校验的链接副本），fr-config 依赖它做装配期校验：按插件 slug 查注册表，**查无 schema 跳过该行校验**（2026-10-22 Q9 裁决，对齐 dsh absent 标注 config-schema/types.ts:42——第三方工件宿主侧本无其 schema，不构成装载障碍）；有 schema 且校验失败 → `Report::failures` 不阻塞其他槽；插件工件在激活体顶部用链接副本对 config **再校验**（双侧校验），激活期校验失败按插件装载失败 fail-closed。`fr dump-config` 输出合成装配树（YAML 文本逐字节同型对齐 dsh `--dump-config`，2026-10-22 Q18-Q20 裁决：`# == <源文件>[, patched by <层>…]` 分隔注释按连续同源行分组、`!!js` 表达式逐字打印不求值、快照算法 = 层前缀各做单次 applyEntryPatches 同参展平、整篇可再 parse 且等于同参启动挂载结果；错误三连 `fr: failed to read config` / `fr: failed to parse config` / `fr: config <path> must be a top-level YAML array of entries`），`fr dump-config-schema` 输出合成装配的 JSON Schema 2020-12 文档（对齐 dsh `--dump-config-schema`：`$schema` 2020-12 + 扩展键定名 **`x-fr`**（Q18A，对齐 dsh `x-cordis`：{profile, complete, entries, diagnostics, patchSchema}）+ entry 五态 schema/partial/absent/unsupported/error + diagnostics 逐条 stderr（`fr: <level>: [<path>] <message>`（无 path 时 `fr: <level>: <message>`））+ complete 为假时退出码 1）；三个 dump 态互斥且拒收 app 位置参数（2026-10-23 Q30B 宿主切片落地 fr CLI 形态：子命令 `fr dump-config` / `fr dump-config-schema`；dsh 三旗标互斥报错在子命令形态下结构性成立、文案不移植；子命令自首个无法识别的参数起整体视为 app 内参拒收——`error: config dumps take no app arguments, got <逐参数 JSON 串列>`（含 `-h`）；参数校验错误族逐字对齐 dsh：`error: --profile <name> is required` / `error: --profile needs a name` / `error: select a profile only once` / `error: --patch needs a path` / `error: --from-default-profile needs a name`；`--default-only` 与 `--patch` 同给报 `error: --default-only prints the bundle layers and takes no --patch`；dump-config 致命错误（错误三连）以单行 stderr 诊断与退出码 1 终止（dsh 未捕获 throw 的 fr 等价）；根调用 `-V/--version` 输出版本退出码 0、`-h/--help` 输出用法退出码 0、其余根调用以用法错误退出码 1 拒绝，属 fr 自有 launcher 面，M1 宿主全量（第 20 节 Phase 18）时扩展入口模式）；`--default-only` 为恢复诊断（Q19A，对齐 dsh `--dump-default-config`）：仅 bundle 层、不读不解析 profile patch 与家目录 patch（坏 patch 文件亦可 dump）、不接受 `--patch`；`from-default-profile`（Q20A，对齐 dsh `--from-default-profile`）= 以出厂模板**替换**自定义 profile 后装载（区别于首用初始化绝不覆盖），dump 与 boot 共用，CLI 旗标已随 Q30B 宿主切片落地（2026-10-23）。这两个目录文档在 fly-rafter 同样由真实装配生成并验证——承袭“文档即生成物”。

### 6.4 关键默认值（继承自 dsh base patch，品牌名替换后）

| 项 | 默认值 |
|---|---|
| 默认模型 | provider `deepseek-official`（Anthropic 协议适配），model `deepseek-flash` |
| 沙箱模式 | `FR_PERMISSION_MODE ?? 'workspace-write'`，workspace root = 进程启动 cwd |
| 审批策略 | 非 danger-full-access 时 `'ask'` |
| 会话存储 | `<FR_HOME>/sessions`；storages `<FR_HOME>/storages` |
| 会话标题 | 无 LLM 时回退 5 词/40 字节（上限 80 字节）；LLM 标题 targetWords 5（CJK 10）、maxInput 4096 字节、超时 60s |
| bash 工具 | `timeout-ms` 60000（装配生效值：bash-local schema 缺省 120000、上限 600000，base patch bash-sandbox 行覆盖为 60000——两层并存均复现） |
| 重复工具提醒 | 阈值 `[3, 5, 8]` |
| glob | `sample-over-cap-glob-results: false` |
| todo | `allow-parallel-in-progress: true` |
6.4 之外的默认装配事实（dsh base cordis.patch.yml，品牌映射后同型）：默认装配树 90 行插件 id 集合为 `fr dump-config` 同型 diff 锚点；另有 agent-instructions maxBytes 65536、session-projection-cache 200 事件/5000ms、web searchProvider=deepseek-official 与 fetchProvider=http、tool-web fetch:true 与 searchTimeoutMs 60000、repeat argumentsPreviewChars 500、标题 maxOutputTokens 4096、tools 默认 mode native、storage-domain backend json、permission presets 三档表（read-only/workspace-write/danger-full-access 对应沙箱与审批组合）。

**.env 分层（2026-10-22 用户裁决纳入 fr-config 范围，Q11A/Q12A/Q13A/Q14A 定稿；对齐 dsh app-boot index.ts:238-259 品牌映射后）**：

- 层序与原子性：环境解析次序 = 继承进程 env > 项目 `.env`（自 cwd）> 家目录 `.env`（`<FR_HOME>/.env`）；两文件先全部解析并校验、后统一应用（任一层 bootstrap 违例 → 两文件均不应用，dsh index.ts:244-251）；`cwd == FR_HOME` 时家目录层不读（去重）。
- 双轨机制：应用序 project → user，逐名仅在更高层未设时 materialize 进进程 env（Rust 侧 `set_var` 为 unsafe，仅限启动期单线程、任何线程/异步运行时启动前调用），使 `!!js` env 表达式与子进程 environ 可见；同时返回不可变环境快照（层序 process > project-env > user-env 的逐名来源查询 `get`/`get_from`；消费方在后续里程碑接线，dsh launch-environment 包同构）。`.env` 中已设名 MUST NOT 覆盖更高层已存在的值。
- bootstrap 专名（任何 `.env` 层拒绝、大小写不敏感）：49 个精确名 = `PATH`、`HOME`、`USERPROFILE`、`SHELL`、`NODE_OPTIONS`、`NODE_PATH`、`NODE_EXTRA_CA_CERTS`、`LD_PRELOAD`、`LD_LIBRARY_PATH`、`LD_AUDIT`、`BASH_ENV`、`ENV`、`SHELLOPTS`、`BASHOPTS`、`PERL5OPT`、`PERL5LIB`、`PYTHONSTARTUP`、`PYTHONPATH`、`RUBYOPT`、`RUBYLIB`、`JAVA_TOOL_OPTIONS`、`_JAVA_OPTIONS`、`JDK_JAVA_OPTIONS`、`PYTHONHOME`、`GIT_SSH`、`GIT_SSH_COMMAND`、`GIT_EXTERNAL_DIFF`、`GIT_PAGER`、`GIT_EDITOR`、`GIT_ASKPASS`、`SSH_ASKPASS`、`GIT_CONFIG_GLOBAL`、`GIT_CONFIG_SYSTEM`、`GIT_CONFIG_COUNT`、`EDITOR`、`VISUAL`、`PAGER`、`BROWSER`、`DEEPSEEK_BASE_URL`、`DEEPSEEK_SEARCH_BASE_URL`、`SSL_CERT_FILE`、`SSL_CERT_DIR`、`HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY`、`NO_PROXY`、`REQUESTS_CA_BUNDLE`、`CURL_CA_BUNDLE`、`NODE_TLS_REJECT_UNAUTHORIZED`（dsh index.ts:136-157 逐字；`DEEPSEEK_*` 保留原名——provider 名 deepseek-official 未变）；前缀 = `FR_`、`XDG_`、`DYLD_`、`BASH_FUNC_`。
- 家目录层例外：仅 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY` 四键可设；项目层设代理名仍拒绝（警告文案与 dsh 同型：指向 `<FR_HOME>/.env` 的第二出路）。
- 失败语义：bootstrap 违例 = 该层解析即报错 → 启动终止（fail-closed）；读错误非 ENOENT = stderr 一行警告 + 该层按空层跳过（非致命）；ENOENT = 静默空层。
- 解析语法：Node `util.parseEnv` 方言（# 注释、单/双引号值、双引号内转义与跨行多行值），fr 自实现对齐、以 Node 官方源码为钉测蓝本（Q14A）；dsh 单层 `loadEnv` 变体仅测试夹具使用，fr 不实现（负向钉）。
- home 解析（D0）：fr-config `resolve_home` = 显式 configured > `$FR_HOME`（trim 后空白视为未设）> `~/.fly-rafter`；`~`/`~/` 前缀展开后归一（对齐 dsh home-paths resolveRoot）。

---

## 7. 会话系统

### 7.1 SessionEvent（判别联合，字段与 dsh `packages/core/session/src/types.ts` 逐字一致）

公共字段：`type`、`seq`、`time`、`data`、`ignorable?`、`surfaceOp?`、`sourceEventSeqs?`。事件词表机制（2026-10-23 Q34A 裁决；dsh 为构建期生成 64 类型目录 KNOWN_SESSION_EVENT_TYPES，known-event-types.ts:22-85，读路径拒未知非 ignorable 类型）：fr-session 内核类型静态 + 各插件于激活期声明其拥有的持久事件类型名（dougong 五步契约第 2 步注册点），fr-session 聚合为读路径已知集，重复声明同类型 = 装配错误 fail-closed；descriptor 自由 JSON 键不作为声明通道（dougong-dylib lib.rs:511-551 未知键忽略、宿主 trait 不回透 descriptor，一切皆插件下知识不中央化）。plugin 记录通道（2026-10-23 Q33A 裁决；dsh appendPluginRecord/pluginRecordOf，core/session/src/index.ts:492-512）：fr-session 提供 append-record 服务入口（ignorable:true 强制、`plugin:` 小写段语法校验、types.ts:525 语法正则），读回 API 等价 pluginRecordOf；M1 无调用方，调用方约束入 SESSION 合约 Boundaries。

durable 事件全集：

| type | data 要点 |
|---|---|
| `turn/start` / `turn/end` | end 携带 reason 七变体（2026-10-23 勘误 E1，dsh types.ts:202-233）：`completed` / `aborted`（reason: `{kind: user\|parent\|hook{reason}\|disposed}`）/ `error`（LlmFailure）/ `max-tokens` / `blocked` / `interrupted`（crash 孤儿 turn 由 resume 追加 closer 关闭，loop 永不 live 发出）/ `forked`（仅 fork seed 携带） |
| `step/start` / `step/end` | |
| `user/message` / `developer/message` / `system/message` | 完整消息；user/message 的 data 为 UserMessage **直载**（无 `{turn,step,message}` 包裹；developer/system/assistant/tool-result 四类均 `{turn,step,…}` 包裹，2026-10-23 勘误 E2，dsh types.ts:310-331）；system/message 承载提示词 surface 节点流 |
| `assistant/message` | 内嵌完整带时间戳原始 stream + usage + interrupted 标记 |
| `assistant/attempt` | 失败/重试尝试（不进模型历史） |
| `tool/call` | name + **原始未解析 arguments JSON 字符串** + callId |
| `tool/result` | content + isError + error{name, code, reason} + meta |
| `request/header` | EpochHeader：config + tools + adapterDefaults（reason: initial/resume/change/series） |
| `request/context` | |
| `session/end-seed` | |
| 扩展事件 | `tool/ptc-dispatch-start` / `tool/ptc-dispatch`（parentCallId/subCallId 配对）、`approval/policy` / `approval/asked` / `approval/decided`（插件可声明合并扩展，机制同 dsh） |

消息角色：System / Developer / User / Assistant / ToolResult，均带 MessageSource 判别。ContentBlock：text、reasoning、image、file、tool-call、tool-addition、tool-removal。
assistant/message 内嵌完整带时间戳原始 stream：以四类 record（text-chunks/reasoning-chunks/tool-call-chunks/chunk）打包，dt 存差分时间；id/name 不全的 tool-call-delta 落 raw chunk，block-start/block-end/usage/finish 恒 raw（dsh assistant-stream.ts:107-190）。assistant/attempt 仅存 {turn,step,stream}。approval 与 ptc 五类扩展事件为 log-only：持久化但永不进模型可见表面。usage 跨 attempt 累加，任一 attempt 无样本则该 step 省略 usage（dsh json-stream.ts:266-286）。

**未知必需事件必须拒绝重建**（`ignorable: true` 语义照搬）。

### 7.2 持久化（只实现 v4）

- 文件：`session.v4.jsonl`，可选 zstd 压缩（`session.v4.jsonl.zstd`）；世代命名，**永不改名/删除已发布文件**
- 写路径 = 编码 → 校验 → 独占发布后继文件（link+unlink 禁 rename、逐级目录 fsync、append 失败 truncate 回滚、zstd 撕裂尾恢复完整记录）；SessionHeader：version/id/createdAt/isSeeded/delegationDepth 加可选 cwd/parentSession/origin/agentPreset（无 seedLength 字段且显式拒绝；继承切点在最后一个 tagged `session/end-seed`；dsh session-persistence-jsonl/src/format.ts:113-118、core/session/src/index.ts:98-100）
- 不实现 v0→v3 迁移链（决策）；读到非 v4 文件报明确错误
- 物理不变量：首发=临时文件（wx，0600，fsync）→ link()+unlink 独占发布（禁 rename，EEXIST 互斥）→ 逐级目录 fsync；append 失败必须 truncate 回滚原 size 再抛；zstd 撕裂尾中已刷盘完整记录须恢复重写；写租约（目录内核锁）串行化并发写；文件名世代与头 version 不一致报错，storedVersion 大于当前版本报 unsupported（dsh session-persistence-jsonl/src/index.ts:1282-1461）
- fr 裁剪对照：dsh 有完整 v0→v4 相邻迁移链；fr 只实现 v4，验收对照不得以 dsh 迁移行为为准

### 7.3 surface 与 replace-op

压缩通过 `{op: 'replace', startSeq, endSeq}` 重写表面，新内容引用 `sourceEventSeqs`；旧内容永久留在日志中，保证确定性重放。system prompt 以 `system/message` 节点流存在于表面，支持 in-history 增量追加（缓存友好）与 first-node 归一化两条路由；空渲染清空活跃尾部 system 节点且 head 被 replace 为空文本（head 亦占一节点，dsh runtime-context.ts:104-110）。
surface 硬约束（dsh surface.ts）：仅 system/developer/user/assistant message 与 tool/result 五类入表面，非表面事件携带 surfaceOp/sourceEventSeqs 即抛错；replace 的 startSeq/endSeq 为表面节点 seq 双闭区间且必须早于当前事件 seq；sourceEventSeqs 必须非空、无重复、全部更小、覆盖全部被遮蔽节点，assistant/message 禁止携带；tool/result 替换只许改 content（深相等比较时双方 content 置 null）；node-0 为 system/message 时只许 system/message 恰好单节点重写；replaceGeneration 与 contentGeneration 双计数；sourceEventSeqs 落盘为折叠编码（连续 run ≥3 折叠为 [start,end]，seq-ranges.ts:18-67）。

### 7.4 deriveMessages

每次请求前从日志投影消息数组并 deepFreeze：按 request/header 世代 + 表面 + 工具增删（developer/message）重建；`tool/ptc-dispatch*` 一律忽略（子调用不进模型历史）。**冻结请求必须可逐字节重现**——这是对照测试的锚点。
投影细则：空 assistant（承载 max-tokens usage）投影为 null；缓存按 contentGeneration 变化整表重建、纯尾增长只投影新节点（dsh session/src/index.ts:984-1005）。request/header canonical 形态：空 tools 省略字段；adapterDefaults 仅在 reasoningEffort/maxTokens 之一显式为 true 时保留；相等比较对 tool schema 用 JSON.stringify（顺序敏感）——顺序不同即视为 change 落新 header（dsh request-header.ts:21-52）。tools 投影（2026-10-23 Q36A 补遗；dsh tool-history.ts 全实现，PRD 原未载）：request/header 进 headers 表，`reason==='series'` 或 `startsSeries` 或同名工具定义变更（JSON.stringify 比较）即重置基线（弃 prefix reuse）；developer/message 的 tool-addition 经 headerSeq 解析定义并追加进 updates；快照 = `{tools: 基线, updates: [{messageId, additions}]}`，active≠available 时 legacy 回退 `updates: []`；fr-session 交付等价实现（fr-llm toolUpdate 能力差异表的供方、请求组装必需件）。

### 7.5 fork

`session/fork`：以 sourceEventSeqs 前缀派生新会话（机制同 dsh `fork.ts`）；子代理与 fork 会话不可被 `--session-id` / `session/resume` 采纳。
实现要点：该门禁在 dsh 的 core/session 内不存在（host 层 assertAdoptable 才有），fr 必须在 resume 入口自行实现四拒：preset 不匹配、subagent/fork、无 cwd、cwd 与当前不一致，另加 live Agent 占用拒绝与写租约后二次复查（dsh headless index.ts:212-292）。

### 7.6 abort 补偿

abort 时为未派发的工具调用补合成错误 `tool/result`，保证重放合法（同 dsh ToolCallRecovery 语义）。
两级补偿精确形态：调度器跳过 = ABORTED_BEFORE_DISPATCH（name AbortError，文案 'Error: tool call aborted before dispatch'）；步级/崩溃恢复 = TOOL_NOT_STARTED（未启动）或 TOOL_OUTCOME_UNKNOWN（已启动结果未知，name ToolNotStartedError/ToolOutcomeUnknownError，文案取 CLOSER_TEXT 精确常量）；恢复事件 seq 从 last.seq+1 连续、time 复用最后真实事件（保证确定性）；step 抛错先补 recovery.results 再重抛，finally 无条件补 step/end（dsh tool-calls.ts:250-260、repair.ts:15-197）。

---

## 8. Agent 主循环（插件）

### 8.1 插件形态

`fr-agent-loop`（dylib 工件）：inject `llm`、`tools`、`system-prompt`、`session-persistence`；provide `agent` 服务（`send / steer / inject / followup` 入 inbox）。单实例为每个会话维持一个循环驱动——每会话一个循环线程跑自然阻塞控制流（2026-10-27 Q79-A 裁决），会话间隔离由驱动体内部状态承载，出站调用的能力域 = 循环插件激活的 inject 集（dougong 激活 = 每插件实例一次、无每会话 realm；dsh「fiber」系 cordis 概念，见 19.2 条 24）；循环实现仅存在于 fr-agent-loop 工件，宿主代码不含循环逻辑。

### 8.2 控制流（与 dsh `agent-loop/src/agent.ts` 逐步对齐）

1. 输入入 inbox → 唤醒 driver → `while (turn())`
2. **turn()**：append `turn/start` → 循环 `preStep()`
3. **preStep()**：inbox.claim → `system-prompt.assemble()`（sections + contexts + tools）→ 派发 `agent/pre-step` **waterfall**（监听者可改写/拒绝输入；默认把 runtime-context 快照并入 messages）→ 拒绝或空输入直接收尾 turn
4. **step()**：渲染 prompt → `agent/request` waterfall 提出 LlmCallConfig → `llm.prepareCall` 绑定适配器（无适配器容忍中间件路由）→ system prompt 提交 surface（in-history / incapable 路由）→ append `user/message` → 按需 append `request/header`、工具增删 `developer/message`、`request/context` → `deriveMessages()` 冻结请求 → 发起流，chunk 实时 emit `agent/assistant-stream`
5. **流结算**：error/aborted → append `assistant/attempt` + `agent/request-error` waterfall 决定重试或抛错；正常 → append `assistant/message`；`finish.kind == 'max-tokens'` 粘滞结束 step；无 tool-call → completed；有 → 执行工具
6. **工具执行**：按 executionMode 分组（exclusive 串行屏障 / parallel 有界滚动池），逐组走 `tools.execute` 管线（第 9 节）；`concludeTurn` 类调用终结 turn
7. **收尾**：`step/end`；有 next-step 输入（steer/工具结果上下文）继续下一 step；否则 `agent/turn-stopping`（serial）→ `turn/end`；队列有 pending 开新 turn
状态机细则（dsh agent.ts）：相位 idle/maintenance/running，status 仅跨相位发 agent/status。preStep 空输入三分支：waterfall 拒绝→turnEnds={blocked}；step 0 空→completed（占首边界不花模型调用）；turnEnds 已设后空→静默 break 沿用原原因。max-tokens 粘滞不得被 completed 降级；turn-stopping 仅在 turnEnds 已设且 nextStep 队列空时派发；每 turn 换全新 AbortController 使旧信号闩失效。inbox claim：一次性取走全部 next-step、next-turn 至多 1 条；splice 规范化且 message id 跨队列唯一，每次变更加 agent/inbox/spliced。重试结算：error/aborted→append assistant/attempt→agent/request-error waterfall（默认 undefined）→非 retry 抛 LlmError；user/message 仅首次尝试 admitted；NO_ADAPTER 容忍中间件路由（config=proposal 直发），缺 provider/model 直接报错。

### 8.3 失败恢复

step 抛错时补齐缺失 `tool/result`（7.6）；适配器级重试策略由 provider 插件经 `provider_retry_policy` 声明。
provider_retry_policy 结构：mode 'normal'（maxRetries 默认 5，retryableCodes 默认 [EMPTY_RESPONSE, RATE_LIMIT, SERVER, TIMEOUT, TRANSPORT]）| 'always'；backoff initialDelayMs 500 / maxDelayMs 10000 / jitterRatio 0.1 对称抖动；执行方是 llm-retry 插件挂 agent 失败步扩展点，LLM 核心不自执行（dsh retry-policy.ts:222-262,211-215）。

---

## 9. 工具系统

### 9.1 注册与 schema

`tools` 服务（ToolRegistry）：`register`（名称、JSON Schema、executionMode、presentation 元数据、说明 section order 1000–3000）；MCP 工具以 raw JSON Schema 动态注册。schema 类型推断与呈现元模型对齐 dsh `packages/core/tools/src/schema.ts`、`presentation.ts`。

### 9.2 执行管线（对齐 dsh `tools.execute`）

```
createExecution（参数 JSON 快照/冻结）
→ tools/pre-execute waterfall        # allow / deny / {kind:'ask'} 交 ApprovalService
→ guards（单调串，防重复调用风暴）
→ tools/execute waterfall
→ 工具体
→ tools/post-execute
tool/call 在 prepare（pre-execute）之前追加，tool/result 由 contiguous 游标按模型序在 finalize 后提交并 cite callSeq（dsh tool-calls.ts:146-168）
管线细则（dsh tools/src/index.ts）：ptc 坍缩调用（模型直接调用的 run_code 专属工具）在策略管线之前终结（UNKNOWN_TOOL 附"只能经 run_code"路由文本，完全绕过 pre-execute/guards/post-execute）；guards 仅在 pre-execute allow 后求值（global 层先、agent 链 farthest-first，返回首个拒绝、单调不可翻案），guard 拒绝走 post-result 且仍过 post-execute；post-execute 默认 accept，block→isError+feedback，value 与 content 双替换抛 TypeError，失败结果禁 value 替换；finalize 快照+冻结 exec 后再 emit tools/result；成功结果须过 output schema 校验，全部失败归 INVALID_TOOL_OUTPUT。
```

### 9.3 调度

`exclusive` 组成串行屏障；`parallel` 有界滚动池。concludeTurn 语义调用终结 turn；abort 为未开始调用补合成错误结果。
调度细则：isConcurrencySafe 仅严格返回 true 才归 parallel，未声明/异常/非 true 一律 exclusive（fail-closed）；exclusive 组 = 仅首个调用（屏障），其余 parallel 排队；parallel 池上限 = agentLoop.config.maxParallelToolCalls（默认 10，volatile 可调）；每次启动前重读 executionMode（lazy 重分类，registry 变化可形成新屏障）；concludeTurn 仅成功结果可携带（failure 类型不可）。PTC 侧镜像调度：单驱动 lane——先提交队首 settled（含 post-execute）再按容量启动，仅 body 阶段并发、策略阶段全序（dsh tool-calls.ts:86-213、ptc.ts:447-522）。
管线监听注册面（2026-10-28 Q101′A）：`tools` 服务提供 pre-execute/execute/post-execute 决策段的插件监听注册（回调端点 service+method，注册序=装配行序=触发序，dsh 事件总线语义等价）；repeat-tool-reminder 与 timeout-policy 两 guard 为独立插件 crate（fr-guard-repeat-reminder/fr-guard-timeout，base 恒装对齐 dsh base patch ：408/:448）经此接入，通知面（tools/result、tools/change、repeat 链重置）走 dougong 原生事件（listen+emit 镜像）。**2026-11-03 增补（17h-b Q1=2 用户裁决）**：决策段增第四段 `dispatch-log`（dsh `tools/ptc-dispatch-log` waterfall 的 Q101′A 载体，spill-policy 限界 PTC dispatch 日志消费臂）——注册/存储/两腿帧同三段判例；其调用点属 run_code bridge（Phase 18，Q96-A），M1 生产态注册存而未调（生产态死码已裁决接受）；spill-policy 端点经 compaction 服务承载（grant tools→compaction 判例同 guard）。

### 9.4 run_code / PTC（保留，执行基底 = node 子进程，全链路 1:1）

- 程序 = TypeScript async 函数体，**仅可擦除语法**；由全新 Node 子进程以原生 strip-only 模式执行
- wire：4 字节 BE u32 长度前缀 + JSON 体（无换行帧）；硬数值对齐 dsh config.ts:31-44（timeout 120s、max 600s、maxOutputBytes 64MiB、maxOldGenerationSizeMb 512、maxMessageBytes 128MiB、maxPendingCalls 128、graceMs 3s）、有界写队列、流式 stdout、崩溃分类（8 类精确触发条件见 dsh index.ts:200-339）；实现于 fr-ptc（tokio + 子进程）
- 能力面：工具以全局 async 函数注入（`await tools.name(args)`），参数/返回值必须 lossless JSON；`console` 为保留 log 槽，输出计入共享字节预算，超限 → `output-limit`
- 边界：程序不读会话状态，文件系统访问按沙箱策略执行（非绝对禁止，dsh ptc-runtime-node/src/index.ts:48）；进程在沙箱策略执行世界中启动（11 节）；**沙箱 seam 不表达网络限制**（如实承袭 dsh 事实）；`timeout-ms` 预算 → `'timeout'`
- 失败分类全集：`exception | timeout | abort | worker-exit | invalid-output | output-limit | protocol | sandbox-unavailable`，全部 fail-closed
- 绑定名校验：binding global 须 `^[A-Za-z_][A-Za-z0-9_]*$`，拒 ECMAScript 与 Python 保留字并集及 console、__dsh_main__、__builtins__、__name__、__debug__；error member 名另拒 name/message/stack/args/with_traceback/add_note 与 dunder；`__proto__` 不拒绝——以 null-prototype 宿主加 defineProperty 注入普通 own key（dsh bindings.ts:7-53、ptc.ts:686-694）
- 声明生成：从当前注册工具 schema 生成 TS 绑定声明文本，经系统提示词 `TOOLS_SDK` section（order 5000）下发模型；`run_code` 为 registry 保留传输（`mode: ptc`），不参与可过滤能力层
- 子调度：回流完整管线（含审批升级 approveEscalation），append `tool/ptc-dispatch-start|dispatch`；`max-parallel-sub-calls` 默认 10，submission-ordered；沙箱策略切换中止在跑程序
- `execution-mode: persistent-in-memory`（opt-in）：每 state owner 一个受限持久 REPL 进程
- node 缺失：该工具调用 fail-closed 报错，系统其余部分零影响；Python 后端不在范围（19.1）
- 语言 flavor 仅 TypeScript（对齐 `TYPESCRIPT_FUNCTION_FLAVOR` 文本）
- 实现细则：程序包成 `async function __dsh_program__(){...}` 后交 Node 原生 stripTypeScriptTypes（非可擦除语法直接抛错归类 exception），child 侧 AsyncFunction('use strict') 求值。声明生成：工具按 name 字典序、键非裸标识符用 JSON 引号、JSDoc 单行折叠并转义 `*/`、additionalProperties 非 false 追加 Record、敌意 schema 降级 unknown 不抛。子调度：dispatch-start 于真正获得槽位时追加；tool/ptc-dispatch 经 tools/ptc-dispatch-log waterfall（听众抛错 contained 回退原文）；背压 logWork 超过 maxParallel 时 commit 等待；abort 排队未启动者 abandon 不记日志。审批升级 approveEscalation：permissions/justification 成对非空；同模式免审、须严格更宽（目标仅 workspace-write 与 danger-full-access）、rejected/cancelled/unavailable 全抛、allowed-once 仅授本次。persistent-in-memory：每 state owner 一进程、单并发、换沙箱策略须先 release（dsh ptc 各文件）

---

## 10. 系统提示词组装

- 有序 PromptSection / Context 注册 + `{{var}}` 插值 + `tool-order`（对齐 dsh 的 toolOrder，`system-prompt/src/index.ts`）
- SECTION_ORDERS：`HARNESS_IDENTITY: -1000` → `TOOLS_SDK: 5000` → … → `9900`；CONTEXT_ORDERS：`WORKING_DIRECTORY: 100`、`SANDBOX_POLICY: 110`、`APPROVAL_POLICY: 115`（SECTION_ORDERS 全表 32 项在 system-prompt/src/index.ts:131、CONTEXT_ORDERS 全表 7 项在 :170，以源文件为权威）
- 身份句：`You are an AI agent powered by Fly Rafter.`（`include-harness-identity` 默认 true；`persona-prefix` 默认 `''`）
- **其余全部 section 文本逐字取自 dsh**（工具说明、plan-mode 全文、压缩引擎提示词等）；计划模式文案以 base patch `plan-mode` 行为准
- 项目指令：AGENTS.md/CLAUDE.md（含 local 变体）加载后渲染为 user 消息加 system-reminder 帧注入（非 system section；变更与删除以 Updated/removed 语义再注入，dsh agent-instructions/render.ts:315-321）；各工具说明 section 由工具插件注册（order 1000–3000）
- dsh 默认提示词极少（身份句一句 + 工具自带 section + plan-mode + 压缩提示词），fly-rafter 同构
- 组装确定性细则：section 注册 order 升序、同 order 按 name code-unit 序、重名抛错、scoped 同名遮蔽 global。toolOrder：保留标记 `<unlisted-tools>` 恰好出现一次、未列出工具按字典序插入 rest 位、工具 provider 返回保留名即抛。`{{var}}` 变量名限 `^[a-z][a-z0-9_]*$`，畸形/未注册/未定义抛错并指明所在 section，替换值不二次扫描，interpolate:false 保留字面。complete section 至多一个，waterfall 返回后恢复为唯一 prompt section；refreshContext 只重跑 context provider。AGENTS.md 机制：候选 AGENTS.md/CLAUDE.md 加 local 变体，projectRoot 自 cwd 向上找 .git marker；单文件上限 1MiB 超限整文件跳过，maxBytes 渲染预算二分截断到恰好适配，同组去重保留最早；文件变更/删除以 Updated/removed 语义再注入，fs 工具触碰嵌套指令文件触发再投影（dsh system-prompt/src/index.ts、agent-instructions/src）

---

## 11. 权限与沙箱

### 11.1 审批（ApprovalService，对齐 dsh `user-approval`）

- 会话策略 `ApprovalPolicy = 'ask' | 'never'`（默认 ask；danger-full-access 权限模式下 never；`never` 对一切 ask 自动拒绝，dsh `user-approval/src/index.ts:139`）；持久化为 `approval/policy` 事件（log-only 不进模型 transcript，最后一条生效），切换时注入 user-message 通知模型（文案逐字 `The approval policy changed from "x" to "y" (changed by the user).`，dsh user-approval/src/index.ts:184-195）
- `request()` 契约：必须处于 open turn 内（审计对 `approval/asked` + `approval/decided` 必须 turn-enclosed）；应答链（UI answerer）缺席/失败 → **fail-closed `'unavailable'`**，越权返回值一律归一化为 `'unavailable'`（dsh `user-approval/src/index.ts:62` 契约文档句、:55 结果词表 `['allowed-once','rejected','cancelled','unavailable']`、:283-291 兜底与归一化，已一手核实）；唯一授予值 `'allowed-once'`，无持久 allow-list
- 集成：`tools/pre-execute` waterfall 返回 `{kind:'ask'}` → serviceAsk；沙箱升级（如 bash 的 `sandbox_permissions`）走同一 seam
- 实现细则：approval/policy 事件 log-only 不进 transcript，`source:'delegation'` 标记委派种子 override；setPolicy 同值 no-op；hasOpenTurn 从日志尾倒扫 turn/start|turn/end；'never' 在 dispatch 之前由服务自身判 rejected（防 prepend listener 绕过；answerer 不派发，asked/decided 审计对仍完整产生——2026-10-29 Q-C 勘误，dsh request() 无条件 append 审计对）；结果 waterfall 以 Promise.then 先入链（同步 throw 与异步失败同路 contained）；abort 竞速先赢 resolve('cancelled')，晚到答案丢弃（dsh 侧 signal 竞速形态；fr M1 裁决 2026-10-29 Q-E：AbortSignal 不跨 dylib wire，竞速载体=工具管线 worker-vs-abort，先到 abort 的调用以取消性合成错误结果结算）；ApprovalRequestId 每请求 fresh randomUUID；effectivePolicy = 会话 override ?? config.policy ?? 'ask'（dsh user-approval/src/index.ts）
- answerer 由入口提供：TUI 审批卡（18.2）；headless 无 answerer → 一律 fail-closed

### 11.2 沙箱策略（对齐 dsh `sandbox-policy`）

| 预设 | 沙箱 | 审批 |
|---|---|---|
| `read-only` | read-only | ask |
| `workspace-write`（默认） | workspace-write，root = 进程 cwd | ask |
| `danger-full-access` | danger-full-access | never |

`FR_PERMISSION_MODE` 可覆盖。每次请求把解析后的策略文本写入 runtime-context 快照（完整当前值跟随保留历史之后，保缓存安全）。执行体后端链：Linux bubblewrap → Landlock，macOS Seatbelt，Windows ACL restricted-token；不可用即 fail-closed（`sandbox-unavailable`）。文件系统 fence 与观察策略对齐 dsh `fs-sandbox` / `fs-observation-policy`（观察策略属 fs 工具域，随 Phase 16 工具切片落地验证——2026-10-29 Q-F 裁决）。

---

## 12. 上下文管理与压缩

- 契约与默认后端对齐 dsh `compaction` / `compaction-basic`（summarizer 提示词逐字引用其 `summarizer.ts:33`）
- 工具结果剪枝：`threshold-chars 8192 / head 4096 / tail 1024`
- 图片卸载（`compaction-image-offload` 语义）；溢出存储 spill：`max-inline-tokens 12500`
- `/compact` 命令（16 节）触发；压缩以 surface replace-op 落地（7.3）
- 自动触发：上下文达到 dsh compaction 契约触发条件时无需 /compact 自动压缩；session-projection-cache 200 事件/5000ms 与 session-checkpoint-policy、token-meter 随 base 装配（dsh cordis.patch.yml）

---

## 13. 模型接入层

### 13.1 seam 与流协议

`LlmAdapter` trait（对齐 dsh；Rust 方法名按 5.1 用 snake_case）：唯一必须实现 `stream(options: GenerateOptions) -> StreamChunk 流`；另有 `provider_info / resolve_model / prepare_call / list_models / provider_retry_policy / image_request_pricing / image_request_target`（除 stream 外全部有默认实现；dsh llm/src/index.ts:208-303）。`GenerateOptions`（Rust 结构体，snake_case 字段）：provider/model/messages/tools/tool_history/temperature/max_tokens/stop/signal/session_id/purpose(`compaction` | `session-title`)。`prepare_call()` 支持代际绑定防竞态。

**StreamChunk 七种**（字段对齐 dsh `llm/src/types.ts:470`）：`block-start / text-delta / reasoning-delta / tool-call-delta / block-end / usage / finish`（finish 携带重放信封）；block 索引关联交错 delta；tool arguments 保持原始 JSON 字符串直到 `tool/call` 事件也 unparsed 存储；**usage 必须在 terminal finish 之前**。
装配与结算细则：落在已 block-end 索引上的 delta 忽略、重复 close 忽略、delta-only 协议兜底建块、tool-call 缺 id/name 兜底 `call-<index>`；无 finish 默认 `{kind:'stop'}`；max-tokens 丢弃全部 tool-call 块且 ReplayEnvelope.blocks 同步过滤（两输出永不分歧）；中断只保留有非空白内容的 text/reasoning，tool-call 一律省略；ReplayEnvelope 丢块同位置过滤、长度不等整体丢弃。prepare_call 代际绑定：PreparedAdapterCall 冻结模型元数据与派发入口，stream 一次性（二次派发 INVALID_PREPARED_CALL）并校验 callConfigEquals。toolUpdate 能力差异（2026-10-26 Q74-B 勘误 + 2026-10-27 A2 勘误重写）：三 provider 均无 toolUpdate 能力声明——anthropic 的 in-history 需 supportsMidConvoSystemMessages+supportsMidConvoToolChanges 双 compat 旗标，ANTHROPIC_COMPAT_GATE 双 withhold（catalog.ts:292-307）=手声明路由不可配，dsh 侧可达性全靠 pi-ai 内置 catalog（data/anthropic.json 实证），fr 按 19.2 条 20 无 catalog → 结构性不可达；fr-llm-openai 两协议维持 Q74-B 判定（COMPLETIONS/RESPONSES_COMPAT_GATE 双 withhold + detectCompat 恒 false → conversationUpdates 恒返回空）——一律基线折叠语义（system 更新折入 leading system、工具全集每请求重发），延迟装载不可用（真源 llm-pi-ai models.ts:75-92 + anthropic-messages.ts:1141-1142；原 Q59-a 引证 stream.ts:202-227 有误，该段系 toStreamChunks error→finish 处理）。
重试策略解析（2026-10-25 Q60-A 裁决，决策 38）：`resolveRetryPolicy` 诊断消息与 dsh `retry-policy.ts:128-193` 逐字同文——形 `{path}.{field} must be ...`，backoff 臂路径带 `.backoff` 中段（调用方传完整 path 前缀，对齐 dsh config.ts:500/327 调用形）；normal 臂校验顺序 maxRetries→retryableCodes（empty / must contain only non-empty strings / must not contain duplicates）→backoff，always 臂仅 backoff；dsh `mode`/unknown-key 两臂由 fr 类型层与 provider 反序列化层承载（无运行时文本，非缺口）。

### 13.2 三个 provider 插件（第一天交付）

| 插件 | 协议 | 说明 |
|---|---|---|
| `fr-llm-deepseek`（默认） | Anthropic Messages | base-url `https://api.deepseek.com/anthropic`，头 `anthropic-version: 2023-06-01`；含 Files API 与图片；SSE 解析。**不带任何 dsh 私有 wire 扩展**（无 `dsh_session_log` / `dsh_plugin_packages` / `x-deepseek-harness-*`，决策 19.3） |
| `fr-llm-openai` | OpenAI-compatible | base-url/model/key 全可配，覆盖任意兼容端点 |
| `fr-llm-anthropic` | Anthropic Messages | Anthropic 官方端点 |
协议细则：deepseek messagesApiRoot 强制补 `/v1`；SSE 经 eventsource-parser，帧 event 与 body.type 不一致→MALFORMED_RESPONSE；message_stop 校验必须有 stop_reason、全部块 closed、空内容+stop→EMPTY_RESPONSE、非 max-tokens 时逐条校验 tool-call arguments 为合法 JSON 对象；stop_reason 映射 end_turn/stop_sequence→stop、tool_use→tool-calls、max_tokens→max-tokens；usage message_start 起底、message_delta 覆盖式更新。pi-ai 形态永不中途 throw（错误事件→usage+error/aborted finish），toolcall_end 把已解析参数 JSON.stringify 回原始字符串（与 deepseek 逐段拼接同契约）。错误分类：401/403→AUTH、quota/402→QUOTA、429→RATE_LIMIT、上下文溢出→CONTEXT_WINDOW_EXCEEDED、5xx→SERVER、retry-after 解析为 providerRetryAfterMs（dsh llm-deepseek/src、llm-pi-ai/src）。

**三 provider 形态与命名（2026-10-25 Q56A/Q57B/Q58 裁决，决策 37）**：(1) crate 切分维持三 crate 平切（56-A）——fr 按"行为与协议 1:1"对齐 dsh，不镜像其 TS 包结构；fr-llm-openai 自行实现 openai-completions 与 openai-responses 两协议 client（含各自流式翻译与错误分类），fr-llm-anthropic 实现 anthropic-messages client，dsh llm-pi-ai 的 harness 侧设施（catalog 物化/compat 门/凭据 seam 适配/draft 探测）中 M1 可达面按各 crate 自持。(2) fr-llm-openai 与 fr-llm-anthropic 第一天**不内置模型 catalog**（57-B）：路由的 models 全手声明，请求引用未声明模型即报错；偏离 dsh pi-ai「catalog 路由零配置可用」，见 19.2 条 20。(3) attribution（User-Agent）：`product='fly-rafter'`、`version` 取 CARGO_PKG_VERSION，`url='https://github.com/greatwallisme/fly-rafter'`（58-1a，2026-10-25 用户给定；去 `.git` 后缀对齐 dsh attribution.ts:43 仓库主页形态）；格式 `product/version (+url)`，缺省不可抑制。(4) 重放信封 response.kind：deepseek 侧 `'deepseek-messages'`（协议中立，逐字保留）；openai 族 `'fr-openai'`、anthropic 族 `'fr-anthropic'`（替代 dsh `'pi-ai'`）；不可用重放降级哨兵 `'fr-foreign'`（替代 dsh `'dsh-foreign'`）——adapter 私有 durable 元数据的值域属自有命名，非会话 v4 结构字段（58-2）。(5) fr-llm-deepseek Files 面：上传文件名前缀 `'dsh-'` **逐字保留**（provider 端可见面逐字；语义后果 = 同一 endpoint+key 命名空间下与 dsh 共享上传池，配额回收会回收 dsh 上传的文件，用户裁决接受）；upload-index 路径 `<FR_HOME>/llm-deepseek/files-v3.json`（目录名对齐 dsh 包名，home 前缀随 FR_ 规则）（58-3b）。

鉴权：环境变量 / 配置（headless 与 SDK 形态不挂交互式凭证库——对齐 dsh headless 禁用 `credentials` 的做法；TUI 可后续在配置层扩展）。

---

## 14. MCP 客户端

- transport：stdio 与 Streamable HTTP（对齐 dsh `mcp-client/connection.ts`、`transport.ts`）
- 服务器配置含命名空间；工具以 raw JSON Schema 动态注册进 `tools` 注册表
- 资源工具 3 件：`list_mcp_resources` / `read_mcp_resource` / `list_mcp_resource_templates`

---

## 15. 子代理系统

| 能力 | 说明 |
|---|---|
| 进程内 spawn | `subagent` / `subagent_fork`：子 agent + 子会话置于子 realm；`list_subagent_models`、`send_message`、`interrupt_agent`、`list_agents` 配套（语义对齐 dsh subagent 包） |
| ACP 委派桥 | `subagent-acp`：把任务委派给外部 ACP agent（复用 fr-acp 的 ACP 客户端代码） |
| 不做 | claude-code / codex 委派桥（决策） |

---

## 16. 斜杠命令框架

- `commands` 服务：注册/分发/补全元数据；交互入口（TUI）消费；headless 不适用（任务文本非命令输入）
- 内置命令：`/compact`（触发压缩）、`/goal`、`/feedback`（对齐 dsh `command-compact` / `command-goal` / `command-feedback`）

---

## 17. 内置工具规格

**参数级 schema 权威来源：dsh `docs/tool-catalog.md`**（本节给清单与关键语义，实现时逐工具对照 catalog 冻结参数表，并以同一生成脚本思路产出 fly-rafter 的 tool-catalog 供 diff 验证）。

| 组 | 工具 | 关键语义 |
|---|---|---|
| shell | `bash`、`pwsh`、persistent `bash`/`pwsh` | 沙箱执行、`run_in_background`；persistent 版为 PTY 持久会话（preset scoped 挂载，minimal 默认；不全局同名注册）；`timeout-ms` 装配默认 60000（bash-local 缺省 120000 上限 600000，patch 覆盖） |
| 文件 | `read`、`write`、`edit`、`read_image`、`glob`、`grep`、`str_replace_editor` | `grep` 经内置 ripgrep 子进程（解析 `PATH` 上的 `rg`，`FR_RIPGREP` 可指认；打包期捆绑）；`str_replace_editor` opt-in 替代编辑器 |
| web | `web_search`、`web_fetch` | provider 可换（deepseek-official / exa / perplexity / http 适配位） |
| 任务状态 | `todo_write`；`create_goal`/`get_goal`/`update_goal`；`job_kill`/`job_list`/`job_output`；`schedule_create/delete/list/update` | todo 允许并行进行中项；jobs 为后台作业管理；schedule 为 cron 定时 |
| 交互 | `ask_user_question`、`exit_plan_mode | ask 渲染为结构化选项（TUI 18.2）；headless 下 ask 类工具 fail-closed |
| 会话查询 | `session_search`、`session_trace`、`session_event_read`、`session_event_search`、`session_event_trace` | 查询本机会话库 |
| PTY | `terminal_open/read/send/signal/list/close` | 默认装配六件套（`fr-tools-builtin`；`enable-run-in-background`/`max-result-bytes` 行配置驱动） |
| 技能 | `skill`、`load_workspace_dependencies` | |
| 代码智能 | `lsp` | |
| 目录 | `working_directory` | |
| 内省管理 | `cordis_inspect_list`、`cordis_inspect_query`、`plugin_manager` | 插件内省与运行时管理；**plugin_market 不做** |

---

## 18. 入口规格

### 18.1 headless（字段级，M1）

**装配**：不挂任何 Host/HTTP/Web 运行时；禁用交互式凭证插件；无 UI answerer。

**启动诊断**：boot 期致命错误（装配失败/配置错误族）stderr 单行摘要 + 完整报告落盘 `$FR_HOME/logs/startup-<时间>-<uuid>.log`（报告含时间戳/版本/平台/架构/配置值原文，头部警告 "WARNING: Raw diagnostics may contain configuration or credential values from plugin errors. Review before sharing." 逐字；对齐 dsh startup-diagnostics.ts:34-67），随后退出码 1（bin.ts:43-47）。

**CLI**：

```
fr headless [TASK] [--session-id <id>] [--json] [--help]
```

- `TASK` 缺省或为裸 `-` 时：从 stdin 读一次整段任务文本（逐 chunk 收集）
- 无 TASK 且 stdin 为 TTY → usage error（exit 非 0）
- 给了 TASK 就不读 stdin；不解析任何交互命令

**输出**：

- 默认：仅最终答案文本到 stdout；provider reasoning delta 实时流到 stderr（`fr: reasoning:` 标题）；错误 `fr: <code>: <message>` 到 stderr；exit 0 = 完成，1 = 中止或出错
- `--json`：stdout 为**换行分隔 JSON 事件流**：
  - 首事件 `{"type":"session","sessionId":...}`；末事件 `{"type":"final", ...}`（无损最终答案）
  - 中间事件 `status` / `text` / `thinking` / `tool_call` / `tool_result`
  - `text`/`thinking` 从**已提交** assistant message 投影（重试/丢弃 attempt 不出现；按 step 提交而非逐 token）
  - 截断规则：除 `final` 外所有字符串/对象值封顶 8 KiB（标 `truncated:true`），单行封顶 32 KiB，嵌套 64 层截断
  - 运行错误输出 `error` 事件且无 `final`

**审批**：无 answerer，一切 ask → fail-closed `'unavailable'`（模型收到拒绝结果）；`FR_PERMISSION_MODE=danger-full-access` 时策略为 never，工具直接放行。

**多轮**：单次调用内无交互 follow-up；`--session-id <id>` 采纳已持久化会话继续（不存在的 id 直接失败；拒绝采纳子代理/fork 会话与 agent preset 不匹配的会话）。默认新 `session-<uuid>`。
输出与续用细则：--json 首事件含 cwd 字段且在订阅前写出；final 事件不经截断（无损豁免）；截断二级降级梯（整行超限→仅标量字段+truncated:true→仍超→只剩 {type,truncated:true}）；行限 32767（32KiB 扣换行）；深度 64 记 [truncated: depth]。`-` 必须是唯一任务参数；语法错误在 --json 下也发 error 事件再 exit 1；--session-id trim 后判空但原串交付（空白属身份）；headless 提交后等待根会话与全部托管子孙结束（子代理收尾提前唤醒以 seq 未变且无子判定）；tool_result 仅在 surfaceOp==='append' 时投影；错误汇总取 durable log 最后一段非空 assistant text 加 turn/end reason（dsh startup.ts、index.ts、json-stream.ts）。

### 18.2 TUI（字段级，M2）

**技术栈**：ratatui 0.29（`unstable-rendered-line-info`）+ crossterm 0.28 + pulldown-cmark 0.10 + unicode-width 0.2。TUI crate 为**纯投影层**：订阅类型化会话/领域事件，`Model::apply(event)` fold 进状态，`draw()` 只读渲染；事件循环在 `fr-tui` 入口侧：`spawn_blocking` 轮询线程 → tokio mpsc → 主循环 `tokio::select!`（按键 rx / 事件 rx / 审批信号 / 问题信号 / 补全 debounce 120ms / 100ms 重绘 ticker / shutdown watch）。通信全走 channel（事件 unbounded mpsc；审批/问题 park-resume gate；watch 关停）。

**布局（band-stack 单列，无侧栏）**：自上而下 header(1) / 分隔线(1) / 内容时间线（弹性）/ docked 卡区 / activity 行 / 输入上分隔线 / 输入编辑框 / 输入下分隔线 / 排队提示行（有队列才占位）/ help 行 / footer 统计行。输入框随 wrap 实测行数增长（clamp MAX_INPUT_ROWS）；footer 贪心打包占多行；手动滚动暂停 auto-follow，滚回底部自动恢复；`max_scroll` 每帧实测；极矮终端（<8 行）按序降级（排队行/help/activity/输入框）；渲染异常降级为 notice 不 panic。docked 卡不遮时间线；审批/问题等 modal 才是 overlay。

**键位表**：

| 键 | 行为 |
|---|---|
| Enter | 发送 |
| Ctrl+Enter / Alt+Enter / Ctrl+J / 行尾 `\`+Enter | 插入换行（多行一等公民） |
| Backspace/Delete、←→、Home/End、Ctrl+A/E/U | 编辑（readline 语义） |
| ↑/↓ | 光标在首/末行时翻 prompt 历史（带 draft 保护） |
| Ctrl+C | running 时中断；idle 时双击退出（3 秒窗口） |
| Esc | running 时中断；modal 中关 modal |
| PageUp/PageDown / 鼠标滚轮 | 时间线翻页 ±5 行 / 滚动 |
| Shift+Tab | 循环 permission mode（read-only → workspace-write → danger-full-access） |
| Ctrl+O / Ctrl+T / Ctrl+R | 展开最新工具卡 / 任务面板 / 子代理实时视图 |
| `?`（输入为空时） | 帮助 overlay |
| bracketed paste | 整段粘贴（IME 安全） |
| kitty keyboard protocol | 启动时探测 CSI u，支持则区分 Press/Release 与 Ctrl+Enter |

**审批卡**（ApprovalDialog）：浮动 modal，`tool:`/`kind:` 元信息 + 命令全文（手动 wrap，尾部必须可见，超长 `… +N more lines` 标注）；三选项 `Yes, proceed (y)` / `Yes, and don't ask again this session (a)` / `No, don't run it (n)`；**y/a/n 单键直判**，Up/Down+Enter 导航；选中行 `>` 标记反色。modal 独占键盘，Esc/Ctrl+C 永远可退出。

**ask_user_question 渲染**：全屏对话框；数字 1-9 直选、Space 多选切换、Enter 激活、Tab/Shift+Tab 翻问题页、Esc 拒绝、常驻 Other 自由输入行；单问题单选选中即提交，多问题结束进 review 页。

**渲染**：markdown 经 pulldown-cmark → styled Lines；**仅 4 语义色 + bold/italic/underline**（不与终端主题冲突）；表格宽度自适应收缩 + 单元格内 wrap；流式 holdback（未闭合表格整段扣住）；标题去 `#`；行内 code 着色；**代码块基础语法高亮与链接 URL 展示**（2026-12-14 fr 扩展，见 19.2 条 101）。Palette：accent/warn/error/add/remove/user_bg/ok/dim + 按工具族着色；ColorMode 协商 None/16/256/TrueColor，尊重 `NO_COLOR`/`TERM=dumb`/tmux。diff 渲染（unified，add/remove 色）。工具卡三态：queued 静态 `◌` / running 闪烁 / 终态 `· 1.5s` 耗时。交互输出全走 stderr，stdout 留给数据。

**思考（reasoning）显示**（2026-11-12 用户裁 方案 2/Q-A=a/Q-B=a/Q-C=b）：落定 `assistant/message` 的 reasoning 块投影为时间线思考块（全部 reasoning 块合一段，位于正文块之前；纯 reasoning 消息也产块）；流式缓冲与落定块统一渲染为暗灰斜体 `Reasoning` 小标题 + 暗灰斜体正文；丢弃尝试（`assistant/attempt`）永不渲染。显隐门控 `show-reasoning` 为会话态、渲染期过滤（切换即时影响已落定块与流式行）：初值来自 TUI 行配置键 `show-reasoning`（fr-schema `fr-tui` rail 声明，boolean，默认 `true`；缺省回退 `true`）；切换入口 `/details reasoning [on|off]`（裸 `reasoning` = 取反；notice 逐字 `Reasoning blocks shown.` / `Reasoning blocks hidden.`；fr-tui 本地命令，不经 commands 服务往返）。偏差面见 19.2 条 52。

**会话恢复（resume）显示**（2026-11-13 用户裁 Q1=a/Q2=a/Q3=c，tui_bug.md 观察项 F）：`--session-id` 采纳后、TASK 提交与 live 事件消费前，经 `session-persistence` SESSION_READ（method 9，Q107-A read face）读全量日志并重放折入 Model——对齐 dsh TUI boot `rebuildTranscript(true)`：append-origin 全保留（被 compaction 遮蔽的消息在时间线仍可见，dsh `session.events` 快照语义）；替换面事件（surfaceOp=Replace）不渲染块，live 与重放同一折叠门（checkpoint 摘要卡退役，`Compacted…` marker 仍由 `compaction/summary` 渲染）；重放边界纪律：孤儿 `tool/call` 与 `tool/result` 按 append-origin assistant 消息 tool-call 块 id 配对过滤（dsh `transcriptToolCallIds` 同构，live 路径不过滤）；瞬时类（`assistant/attempt` 等）维持忽略。回填失败 fail-closed：SESSION_READ 失败（含 16MiB 回复容量帽超限）→ stderr 错误 + exit 1（与采纳四拒同构；dsh preflightResume「session cannot be loaded」同文族）；新会话（无 `--session-id`）不执行回填读。伴生三面（Q3=c）：route 预检——回填事件 findLast `request/header`（缺则回退最后 `assistant/message` source）取路由，provider 不在 llm METHOD_LIST_PROVIDERS 注册表 → 启动失败，文案逐字 `session is complete, but route is currently unavailable (provider/model)`（dsh resume.ts 同文）；header 标题——boot 经 `session-title` METHOD_GET(1702) 读快照，有 title 则 header 品牌行与 session id 行之间插 dim 副标题行（dsh HeaderComponent 形态），无则维持两行（2026-12-17 条 133 改为单行身份回退链并隐藏 session id）；goal 恢复——严格折 goal-source `user/message` 源内嵌的 `goal/change` 变更记录（dsh `decodeGoalEvent` 语义：round 0 的 goal-source 消息在 `source.change` 携完整变更，版本/操作/相位/转换校验 fail-loud；恢复目标存在且 phase≠complete → notice 逐字 dsh 文案；fr 无 goal 提供方故该 notice 现状不可达——dormant 缝，goal 功能面属 19.2 条 45 M2+ backlog，同日志同行为即 1:1）。

**终端生命周期**：TerminalGuard RAII（raw mode + alternate screen + bracketed paste + kitty 探测）；信号处理；SSH/tmux/CI 降级。

**代码搬运（决策 16）**：从 `~/project/shadow/crates/shadow-tui` 拷入四块零耦合模块并保留出处头注释——`src/render/markdown.rs`（1440 行）、`src/render/diff.rs`（289 行）、`src/complete.rs`（725 行：fuzzy 补全与 @ mention 语法）、`src/env/`（1639 行：TermContext/TerminalGuard/kitty/信号）。其余（band-stack、Model::apply、键路由、审批卡、问题对话框）按上述规格为 fly-rafter 重写，禁止依赖 shadow-tui crate 本体。

**斜杠与补全**：`/` 命令补全与 `@` 文件补全，fuzzy 评分 + 120ms debounce。

**P2 管理面（2026-12-11 用户裁“先残余、再补 P2”，fr 自有扩展）**：TUI 增加六个本地命令，均不经 commands 服务往返：

- `/plugins`：只读 `pluginInventory LIST`，列出当前 profile 的装配行（entryId · moduleName · enabled/disabled）；不提供安装、启停或重载。
- `/mcp`：只读 `mcp-resources LIST_SERVERS`，列出当前会话可见的 active MCP server 名；不提供增删或重载。
- `/config`：只读 `settings LIST_NAMESPACES`，按 namespace 查看装配值、base/user 与 revision；服务端已做 secret redaction，TUI 不展开秘密槽。设置写面仍走 profile patch，TUI 不提供写表单。
- `/key`：`/key` 显示内置 `DEEPSEEK_API_KEY`/`OPENAI_API_KEY`/`ANTHROPIC_API_KEY` 的 set/unset 状态；`/key <ref>` 打开 masked prompt 并写 `credentials SET`；`/key unset <ref>` 写 `credentials UNSET`。秘密值不进 history、completion、transcript 或 notice。
- `/changes`：折叠本会话 durable `workspace/changes` 事件，按 `workspaceChanges SUMMARY/DIFF` 查看最近 turn 的变更文件与 diff；不打开桌面、不提供右栏交付物。
- `/terminal`：当前会话单终端面。`/terminal` 打开 retained terminal 选择器；`/terminal new [<shell>]` 经 `terminals SHELLS/CREATE` 新建并 attach；`/terminal <id>` attach；`/terminal close <id>` / `/terminal rename <id> <title>` 走浏览器面。overlay 只轮询当前 attach 流；`Esc` detach，`Ctrl+C` 作为 `0x03` 发送给 shell。不做多 tab、分栏或 dock。

服务缺席、空表或拒绝时 MUST 以点名 notice 呈现，绝不 panic 或静默；所有 list 面有行数上限，所有 overlay 在退化尺寸下不得 panic。上述命令属 fr 人机界面增强，不改变会话日志、协议 wire 或现有服务语义；偏差面见 19.2 条 88。

### 18.3 ACP 服务器（协议契约级，M3）

- 遵循 **ACP v1**（agentclientprotocol.com；对齐 dsh 依赖 `@agentclientprotocol/sdk@1.4.0` 行为）；stdio JSON-RPC，stdout 只承载协议流量；一连接多会话并行
- `agentInfo`：`fly-rafter-acp/0.0.1`
- 方法面（对齐 dsh `packages/acp/acp/README.md` Protocol contract）：`initialize`（通告 v1 + session/list/resume/close + Streamable HTTP MCP）、`authenticate`（直接成功）、`session/new`（新建持久会话；workspace + stdio/HTTP MCP 先校验后发布；返回完整配置选项态）、`session/list`（持久可恢复根会话，newest-first 分页，默认页大小 100）、`session/resume`（恢复非活动持久会话，不重放旧更新）、`session/close`（静默取消 → 排干更新 → 子孙处置 → 持久化 flush → 处置该会话 scope）、`session/set_config_option`（`model` / `reasoning_effort`，返回完整结果态）、`session/prompt`（每会话同时仅一个 in-flight prompt；text/resource-link/受支持图片；settlement 等根 + 子孙全部完成）、`session/cancel` 与 `$/cancel_request`（未知 id no-op）
- 下行 `session/update`（每会话串行）：已提交助手消息/thought、通用工具生命周期、配置变化、context 用量；**不含**原始 provider delta/重试/专有呈现。`session/request_permission`：一次性 allow/reject，客户端可自动应答
- 映射：一个 ACP session = 一个持久 agent+session；模型选择在 prompt 准入时快照并 pin 整个 turn
- 明确不支持（与 dsh 一致）：`session/load`、删除、fork、额外目录、SSE/ACP-transport MCP、modes、commands、plans、terminals、客户端文件系统操作、elicitation
- 配置：`provider` / `model` / `session-list-page-size`（默认 100）
- 生命周期细则：image 能力条件通告（attachment 支持栅格式且模型声明 image 输入），audio/embeddedContext 恒 false；resume 要求 cwd realpath 物理等同、拒绝活跃/activating 会话、恢复优先日志记录的路由；list 过滤活跃/子代理/fork/cwd 异常项，createdAt 降序同刻按 id 字节序，keyset 游标 base64url 且强校验 canonical；prompt 准入期两次 agent 存活校验、图片未通告即 invalid、严格 canonical base64；模型 pin：准入时 snapshot→按 messageId 存 pendingSelections→claimed 时 pinTurn（turnSelection 优先于 selected）→turn/end releaseTurn；更新经 outputTail promise 链每会话串行，交付失败仅记 outputError 不阻断；settlement 循环 race(whenIdle, cancelled)→waitForChildren→outputTail→seq 未变才退；config id 仅 'model'/'reasoning_effort'，未知 id 报错（dsh acp/src/index.ts、session.ts、model-control.ts）

### 18.4 SDK（协议契约级，M4）

**传输**：换行分隔 JSON-RPC 2.0 over stdio。帧规则（对齐 dsh `protocol/src/transport.ts`）：有 `id`+`method` 为请求，仅 `id` 为响应，仅 `method` 为通知；malformed 行忽略；handler 失败变错误帧。错误码：handler 缺失 `-32601`（仅 transport 层）；handler 抛错与未知方法 `-32603`（SDK server 恒装 handler，未知方法实得 -32603；dsh transport.ts:226-237、server.ts:374-375）；对端错误透传 wire code + data。

**请求方法**：

| 方法 | 参数 | 结果 |
|---|---|---|
| `initialize` | `cwd, provider, model, reasoningEffort?, maxTokens?` | `serverInfo: {name: 'fly-rafter-sdk-runtime', version: CARGO_PKG_VERSION}` |
| `session/prompt` | `sessionId`（未知 id 惰性创建）、`contentBlocks: (ContentBlock \| ImageBlock)[]`；图片块 `{type:'image', data: base64, mimeType: png/jpeg/webp/gif}` 经 durable attachment store 准入 | `messageId`（入队回执） |
| `session/resume` | `sessionId`（不存在或被占用则拒绝；仅恢复不入队 prompt） | `{}` |
| `session/wait` | `sessionId`（等该会话及其托管子孙全部结束；从不创建） | `{}` |
| `session/working-directory/get` | `sessionId` | `cwd` |
| `session/working-directory/set` | `sessionId, path`（相对基于当前目录） | `cwd` |
| `shutdown` | 无 | `{}`（进程级；协议内无 session/close） |

**下行通知**：`session.event` `{sessionId, event: SessionEvent}`（运行时内所有会话含子孙的完整事件逐条实时下发）；`session.status` `{sessionId, status: 'idle'|'running'}`；`subagent.started` `{parentSessionId, childSessionId}`；`subagent.finished` `{provider, agentId, parentSessionId, childSessionId, status: 'ok'|'error', stopReason, lastAssistantMessage?}`。

**不提供官方客户端 SDK**（2026-10-21 用户裁决）：协议即契约，调用方按需自行封装；不交付 Python SDK。
服务器细则：请求 id 由客户端生成（`req_<uuid>` 格式，dsh protocol/src/transport.ts:122），服务端义务为原样回显；params 非对象（数组/标量）坍缩为 `{}`；subagent.finished 仅 info.local 子女；status 映射 completed→ok、max-tokens 仅 maxTokensAsSuccess 才 ok（默认 false；shipped sdk profile 经 bundle patch 把环境变量映射为 unset→true，fr 采同语义、env 名按 FR_ 前缀规则转写，2026-11-10 裁决 48）；initialize 校验 reasoningEffort 非空串与 maxTokens 正安全整数，且为就绪边界——等待装配 settle 后才应答、未完成前 prompt/resume/工作目录三族一律拒绝，无适配器时仅 provider=='deepseek-official' 允许惰性挂载并预检路由、已注册适配器不重挂、非 deepseek 无适配器直接拒绝；同一会话并发 prompt 的创建去重合并、重叠 prompt 排队不互相阻塞；working-directory get/set 对未知 id 同样惰性创建且不启动模型 turn；通知全量转发不过滤（过滤=客户端职责）、已提交通知先于 session/wait 响应、resume 历史不补发、status 转发不归属 turn 结果、未知事件类型按信封透传不拒不解释；wait 从不创建会话、退出有 failure 则抛；shutdown 单飞：等全部在途创建→清 map→逆序 pop disposers→drainDescendants→并行 dispose→失败聚合，竞速关停只退出一次、在途 resume 先完成再释放（dsh sdk/server/src/server.ts、index.ts；2026-11-10 源码级勘补，见决策记录 48）。

### 18.5 Web（M5；详案附录 v3）

能力清单（对齐 dsh web profile 的用户可见面）：本地 HTTP 服务器默认 `127.0.0.1:3080`；会话列表与续用；对话时间线（流式 markdown、工具卡、reasoning）；附件上传/拖拽/粘贴（图片草稿预览）；审批与 ask_user_question 界面；斜杠命令；plan mode 与 goal 面板；会话 fork；设置。技术栈在详案附录定（Rust 侧服务器 + 前端框架选型），本 PRD 不约束实现细节。

Web 入口实现依据（2026-11-22 详案附录 v3 已随 2026-12-21 过期文档清理删除；其有效内容吸收到本条、§19.2 决策与各切片需求）：①装配 B 案（`fr-web` 只保留 webserver+web-runtime 两行合并，connection/gateway/api/领域服务分层）；②dsh web roster 全量移植（terminal/job/workspace/files/schedule/subagents/directory-picker/message-feedback/session-feedback/session-reference/office-to-pdf/plugin-manager）；③前端组件真源 = 真机 dsh 参照（`doc/dsh-web-reference/`；2026-12-01 重建真源，原静态样本页已作废并删除）；④新建 settings 服务（`fr-settings`）；⑤附件上传（`fileUploads.upload` + `/api/session/uploadFileBinary` + `/api/file`）；⑥命令形态 `fr --profile web`。范围 = 九项 + roster 全量 + settings/upload/export/deliverables；19.1 排除项与 account/dynamic-cordis/product-analytics 不在 M5。M5 验收标准见 §19.2 决策记录与 web 合约，与本条共同构成 M5 验收基线。

---

## 19. 明确排除与有意偏差记录

### 19.1 排除清单（用户确认裁剪）

| 项 | 原版位置（dsh） |
|---|---|
| 语音输入全家（voice-input bundle、speech-to-text 及转写 provider） | `packages/experimental/voice-input-*`、`packages/speech-to-text/` 等 |
| Agent Teams 9 工具（spawn_teammate/team_task_*/wait_agent） | `packages/experimental/` |
| 浏览器/计算机使用（browser-use、computer-use、stagehand 6 工具） | `packages/browser-use/`、`packages/computer-use/` |
| ralph | `packages/experimental/tool-ralph` |
| 遥测（OTel 导出、匿名用户 ID、`dsh_session_log` 回传） | `packages/telemetry/`、`packages/identity/`、`session-log-deepseek` |
| HMR 热重载、插件市场（plugin_market） | `packages/boot/hmr/`、plugin_market 工具 |
| Electron 桌面端 | `apps/desktop*` |
| PTC Python 后端（实验） | `packages/experimental/ptc-runtime-python` |
| Python SDK 客户端（协议消费者自行封装） | `python/` |
| 会话格式迁移链 v0→v3 | `packages/session/session-format*` |
| 子代理 claude-code / codex 委派桥 | `subagent-claude-code`、`subagent-codex` |
| Auto review 集成动态钩子（registerAuto/autoAdmit 同步准入门、`permission-presets/catalog-changed` 事件发射）——M5 前无消费者不实现；AUTO_PRESET 词表与 derive 分支为服务面完整性随批 2a 落地（2026-10-28 Q98-B/Q112-A） | `packages/interaction/permission-presets/src/index.ts` |

> 2026-12-17 范围扩展裁决：workflow、create_worktree、webhook 与 hooks 桥移出本清单；present 已随 W5-g 实现，原合并行仅保留 ralph（详见 19.2 条 134）。

### 19.2 有意偏差（与 1:1 口径的关系声明）

1. `!!js` patch 表达式 → 受限声明式条件子集（第 5 节；dsh 中该语法的真实用法盘点 22 处见第 5 节适配表——env 三元与裸 env 读、profile 门控、sdk-app 路径解析类；fr 子集覆盖前三类并以 profile-context 布尔承载门控，2026-10-22 Q3A 勘误）
2. 品牌/命名替换（第 5 节表）——文本级唯一改动为身份句（2026-10-21 用户裁决定稿）
3. 插件配置键由 dsh 的 camelCase 转为 kebab-case（用户裁决 2026-10-21，见第 5 节适配表与 5.1）：不承诺与 dsh 配置文件互换；协议 wire 层（会话事件、工具 schema、SDK/ACP 参数）不受影响，仍逐字 1:1
4. 除上述各条与 19.1 排除项外，**不存在其他已知偏差**；实现中发现新的不可避免偏差必须先记录到本节并经用户确认（2026-10-21 PRD 定稿基线）
5. PRD 勘误与源码补遗（2026-10-21 源码核对）：正文 12 处与 dsh 源码不符已按源码修正（会话头 seedLength、tool/call 时序、绑定名规则、PTC wire 帧、程序 fs 访问、CONTEXT_ORDERS 行号、AGENTS.md 注入形态、image_request_target、SDK 未知方法错误码、空渲染语义、审批切换文案、独占发布细节）；另将 dsh 源码级技术关键点（默认装配树锚点、surface 硬约束、两级补偿、header 判定算法、缓存友好路由、管线与调度细则、PTC 实现细则、组装确定性、审批细则、流装配结算、三 provider 协议细则、入口输出细则、ACP 与 SDK 生命周期细则）并入正文各节。全部依据见 doc/dsh-source-notes.md（file:line 证据）
6. 装配语义勘误（2026-10-22 Q1-Q3 裁决）：6.1 "按 id 整行替换"勘误为 dsh 实际的**按键覆盖**语义（id/name 匹配器、逐键覆盖、config 整键替换不深合并、未命中 id 或 name 不匹配均警告跳过、行序=首次插入序）；行模型增补 `insert`（根级插入，不做 group——base patch 未用、dougong 无组概念）；`!!js` 子集按 bundle patches 全量盘点（22 处）扩充：env `??` 默认链、相等比较、平台三元、裸 env 值、字面量、profile-context 布尔（dsh `ctx.get('profileContext')` 的 fr 等价物）；"dsh 中该语法仅用于平台门控与 env 读取"的原表述勘误；sdk-app `getBuiltinModule` 路径解析类 6 处不做（对象属桌面打包面，19.1 已裁）。依据 `vendor/include/src/index.ts:57-127`
7. 装载文件布局勘误与裁决（2026-10-22 Q1-Q5）：6.1 家目录 patch 括号路径 `~/.fly-rafter/profiles/` 勘误为 `<FR_HOME>/fr.patch.yml`（dsh 真源为 home 根 cordis.patch.yml，profile-context.ts:78）；profile 清单定为 `<profile>/profile.yml`（`bundles:` 仅引用宿主内置命名 bundle，未知名 skipped 警告非致命——dsh 的 npm 包栈与 pnpm 机制在 fr 无对应物，插件市场已裁）；profile 模板自动初始化纳入 M1（1:1 dsh 首用 init：绝不覆盖既有文件，未知名报错）；入口默认 bundle 为嵌入 YAML 常量、与用户 patch 同一解析路径（dsh bundle 与用户 patch 同 schema，app-boot index.ts:268）；M1 默认 bundle 为最小 headless 集，完整品牌映射抽取后置。依据 `packages/boot/app-boot/src/{profile.ts,profile-context.ts,index.ts}`
8. insert 行相对路径锚定勘误（2026-10-22 Q6，代码评审发现）：6.2「按字面路径」缺 dsh 的锚定语义——dsh 在补丁解析期把 insert 行 name 为 `./`/`../` 相对路径者锚定到补丁文件所在目录（anchorInsertedPluginNames，app-boot index.ts:550-561；覆盖行 name 为匹配器不解析）；fr 对齐实现于装载期，无此锚定则相对路径落成 CWD 相对而偏离 dsh
9. 配置 schema 真源形态勘误（2026-10-22 Q7-Q9 裁决）：6.3 原「Rust 类型 + serde + 校验函数」措辞修正为**声明式描述树单一真源**（fr-schema 描述符等价 schemastery 校验+投影角色；Rust 类型 + serde 降为消费便利层）——对齐 dsh 单一声明源机制（schemastery 对象同供校验与 dump 投影，app-boot config-schema/types.ts）；schema 库独立为 fr-schema crate（宿主与插件工件链接同一 crate 双侧校验）；装配期查无 schema 的行跳过校验（dsh absent 标注语义，types.ts:42），第三方工件宿主侧无 schema 不构成装载障碍
10. .env 分层规格勘误与定稿（2026-10-22 Q11-Q14 裁决）：6.4 原「NODE_* 前缀」概称勘误——dsh 无 NODE_ 前缀，bootstrap 名单实为 49 精确名（app-boot index.ts:136-157 逐字；DEEPSEEK_BASE_URL/DEEPSEEK_SEARCH_BASE_URL 保留原名，provider 名 deepseek-official 未变）+ FR_/XDG_/DYLD_/BASH_FUNC_ 四前缀（DYLD_、BASH_FUNC_ 为非品牌前缀，原文漏记）；补钉失败语义五点（违例即终止、两文件先全解析校验再统一应用的原子序、非 ENOENT 读错误警告跳层非致命、ENOENT 静默、大小写不敏感检查）与 cwd==home 家层去重；应用机制定为双轨 = materialize 进进程 env（unsafe set_var 启动期单线程）+ 不可变环境快照（Q13A）；`.env` 解析语法定为 Node util.parseEnv 方言自实现对齐（Q14A，dotenvy 载体否决——变量扩展等超集语义漂移）；home 解析 = FR_HOME（空白未设）> ~/.fly-rafter（D0，fr-config resolve_home）。依据 `packages/boot/app-boot/src/index.ts:114-259`、`packages/util/{launch-environment,home-paths}`
11. dump 三态与品牌定名（2026-10-22 Q18-Q20 裁决）：x- 扩展键定名 `x-fr`（对齐 dsh `x-cordis`）；`fr dump-config` 输出为 YAML 带分层注释逐字节同型（`# ==` 分隔、`!!js` 逐字不求值、前缀快照单次 applyEntryPatches 算法）；`--default-only` 恢复诊断纳入（对齐 dsh `--dump-default-config`，仅 bundle 层、不读不解析用户层、禁 `--patch`）；`from-default-profile` 出厂模板替换纳入（对齐 dsh `--from-default-profile`，dump 与 boot 共用，CLI 旗标宿主期落地）；三 dump 态互斥且拒收 app 位置参数。依据 `apps/cli/src/{args,dump-config,dump-config-schema}.ts`、`packages/boot/app-boot/src/index.ts:635-`、`packages/boot/app-boot/tests/config-dump.spec.ts`
12. `!!js` 方言结构值位 fail-closed 范围（2026-10-22 Q25B 定稿，行为先于本条存在）：识别值位（行首 `key: `/`- ` 前缀后）之外的结构值位（flow 式 `{p: !!js x}`、异形键 `a.b: !!js v`）fr 拒绝整个文档（错误含 "outside a recognized value position"），dsh 的 js-yaml 自定义 type 在任意值位接受——该偏差自 Q3A 子集定稿起存在，Q25B 重申保留（静默丢标签求字面量比拒绝更危险）；字符串值内容中 tag 形文本不是结构值位，Q25B 起逐字装载、不拒绝也不翻转（块标量、引号多行、普通多行标量同理）
13. dump-config-schema 文档体裁剪（2026-10-22 Q26B 裁决，条目由 2026-10-23 评审轮补记——决策 25 原引用悬空）：`$defs` 不载 includeConfig/includePatch 与 names 表 builtin 常量（fr 装配无 builtin 形态，PRD 4），include/group carrier 面裁剪；entry 的 `tree` 字段类型保留、M1 不产出；acceptsMissing/x-cordis native 元数据折叠后置（投影面 nullable + 值位包裹已随 Q27A 落地，见决策 26）
14. message projection 机制后置（2026-10-23 Q35B 裁决）：dsh core/session 为改变既有消息内容的插件事件设纯解释器接口（SessionMessageProjection，MESSAGE_PROJECTION_EVENT_TYPES = {'image/offload'}，缺定义读路径抛错，surface.ts:529-531）；fr M1 不预留该机制（M1 无写入方），Phase 17 随 image/offload 消费方补加；此前 fr 读路径遇 image/offload 日志按 dsh 同语义报错（已知类型缺解释器），M1 正常不可达
15. Windows 写租约后置（2026-10-23 Q39A 裁决）：dsh session-persistence-jsonl 写租约为双平台实现（POSIX 非阻塞 flock + 锁后 inode/dev 复验 ×3 + 锁文件永不删，lease.ts:60-135；win32 = 路径派生命名内核信号量，win32.ts 全文 + lease.ts win32 分支）；fr M1 仅实现 POSIX 侧（crates/fr-session/src/persist/lease.rs），win32 命名信号量移植后置（M1 验收环境 Linux，不可验证的代码面不落地）；Windows 目标构建以明示编译门拒绝（fail-closed，非静默缺位），M1 平台门开启时随 dsh win32.ts 逐字移植
16. 后继世代 EEXIST 采纳语义（2026-10-23 F15 用户裁决 B 案，偏离 dsh）：dsh 发布路径对目标日志已存在一律拒发（storage 层 plain Error，audit 判 [069] 场景原文失真的 dsh 真值即此）；fr 改为**逐字节比对后一致则采纳**——materialize 前置守卫与 link() EEXIST 竞态回退两处同规则：待写内容与既有文件逐字节一致 → 采纳（幂等 no-op，零写入），不一致 → 拒绝（文案 "refusing to materialize \"<id>\": a divergent log already exists on disk"）。理由：同内容重发布是安全幂等操作（崩溃后重试场景），拒绝它只制造人工恢复负担；不一致仍 fail-closed。钉测 republishing_identical_log_adopts_and_divergent_refuses（read.rs）

17. 写侧 turn/step 正数准入（2026-10-24 用户裁决 B 案，偏离 dsh）：dsh live append 对 system/message 与 developer/message 的 turn/step 不做正数校验（读侧校验器才拒——`assertV4SystemMessageFields` 的 `system/message turn|step must be positive` 族与 `assertV4DeveloperData` developer 分支的 `developer/message {field} must be positive` 族），坏事件可 live 提交，首次 flush 后日志开门即拒、永久不可恢复；fr 改为写侧 admission 即拒（文案 `session event system/message turn must be positive`、`session event system/message step must be positive`、`session event developer/message turn must be positive`、`session event developer/message step must be positive`），turn/step 编号自 1 起。镜像范围钉死为上述两族存储侧 positivity 检查；turn 链单调性（`turn/start does not open the expected turn` 族）仍为读侧专属不变量，不随本条入写侧

18. 写侧 system/message 保护头准入（2026-10-24 用户裁决 B 案，偏离 dsh）：dsh live fold（packages/core/session/src/surface.ts）接受 surface 非空且无保护头时的 system/message append，而存储侧关系校验器以 `system/message requires a protected first surface head` 拒绝（fr 已逐字移植该读侧门），会话首次 flush 后每次开门必拒、永久不可恢复；fr 写侧折叠加同规则同文案检查——surface 非空且保护头缺席时拒收 system/message（空 surface 首插建立保护头、单节点 system/message 重写转移保护头，与读侧 fold_surface 语义逐点一致，seed 重放路径同受检）

19. 清单与 profile 名诊断的引擎性差异（2026-10-24 Q53A 裁决）：dsh profile.ts:798 不存在文案尾部带补救命令 `create it with 'dsh plugin --profile <name> add <package>'`，fr M1 无 plugin 命令、打印不存在的命令属误导，截除为 `fr: profile "<name>" does not exist`；清单解析错误文案为引擎自有（dsh 清单 package.json 裸抛 V8 SyntaxError / fr 清单 profile.yml 经 YAML 解析器保留 `failed to parse <path>: <原因>` 包装）——解析器与格式均异，不可字节对齐。其余清单诊断（读失败/非对象/非法名）已逐字对齐（6.1，Q53A）
20. openai/anthropic 路由第一天不内置模型 catalog（2026-10-25 Q57B 裁决，偏离 dsh）：dsh llm-pi-ai 的 catalog 路由零配置可用（pi-ai 内置模型目录提供 contextWindow/maxTokens/thinkingLevelMap/compat 缺省），fr-llm-openai 与 fr-llm-anthropic 第一天要求路由 models 全手声明、引用未声明模型即报错；理由：pi-ai 目录数据无 Rust 侧可复现来源，手抄违反抽取纪律，脚本抽取（Q57-A）成本与 M1 排期不匹配且目录内容随上游漂移。后续需要零配置路由时按 Q57-A 通道（脚本从 pi-ai 源抽取生成 Rust 常量表）另行裁决；直接后果（2026-10-27 A2 裁决）：anthropic 的 in-history 工具变更/延迟装载/双占位符（DeferredToolPlaceholder+__pi_deferred_placeholder__）/tool_addition·tool_removal wire 块/inline-tools beta 在 fr 结构性不可达（in-history 需双 withhold compat 旗标，仅 catalog 路由可设），fr-llm-anthropic 与 openai 同走基线折叠

21. 凭据诊断文案设施适配（2026-10-26 Q66-B 裁决，偏离 dsh）：dsh llm-deepseek-api-key 的 MISSING_CREDENTIAL 与 assertUsableApiKey 的 INVALID_CREDENTIAL 两臂共三条文案引用 fr M1 不存在的设施（"store ... through the credentials service (the web Models page writes it)"、"(the web Models page writes it)" 两形）；fr 改为自有设施措辞——缺失臂 `...; set ${ref} in the fly-rafter configuration, or export ${ref} in the launching environment`，blank 臂 `...; set ${ref} to the raw key in the fly-rafter configuration, or export it in the launching environment`，illegal 臂 `...; set ${ref} to the raw key alone in the fly-rafter configuration`。错误码与触发条件逐字不变（MISSING_CREDENTIAL/INVALID_CREDENTIAL、原始 length>0 过闸后 trim 判空语义同 dsh）。钉测 resolve_api_key_pins_dsh_texts 随文案更新

22. pi-ai 品牌诊断文案适配（2026-10-26 Q76-B 裁决，偏离 dsh；决策 43 既裁、本条随切片 5 收口登记）：dsh llm-pi-ai 诊断文案中的品牌词 `pi-ai`/`llm-pi-ai` 在 fr-llm-openai 改写为 `fr-llm-openai` 措辞——含 UNSUPPORTED_OPTION/NO_ADAPTER/UNKNOWN_MODEL/UNSUPPORTED_REASONING_EFFORT/UNSUPPORTED_CONTENT 五码文案、watchdog 超时与 caller abort 文案、EMPTY_RESPONSE 兜底与 pending/overflow/aborted 兜底文案、history-shape 三拒文案、base64 offload 文案、settle 兜底族；错误码值（PI_AI_ERROR/STREAM_CLOSED 等）与触发语义逐字不变（Q66-B 判例同构：码是机读路由面，品牌词是归属措辞）

23. x-stainless 遥测头值域（2026-10-27 裁决 3「补齐对发」，偏离 dsh wire 值）：openai-node SDK 在每次请求发送 x-stainless-* 遥测头族（client.js:1205-1213 + detect-platform.ts），dsh 经 SDK 恒发 js/node 环境真值；fr-llm-openai 补发同族同名、条件集逐位同形（retry-count 恒发、timeout 仅显式配置时秒取整发），值域为 fr 客户端自身事实——Lang=`rust`、Package-Version/Runtime-Version=CARGO_PKG_VERSION、OS/Arch=宿主机映射 SDK 词表（MacOS/Linux/Windows/FreeBSD/OpenBSD 与 x32/x64/arm/arm64，其余 `Other:<raw>`）、Runtime=`fly-rafter`、Retry-Count 恒 `0`（D11 单次网络尝试）。理由：fr 非 openai-node 运行环境，伪造 js/node 值与决策 37-3 归因原则（fr 发自家身份、不冒充 dsh/SDK）矛盾；头族语义为「客户端环境自报」，如实自报即语义正确
24. 循环插件形态措辞勘误（2026-10-27 Q82-A 裁决）：原 8.1「每会话一个循环插件 fiber，置于该会话 realm」系 cordis 架构语言（fiber/会话 realm 为 cordis 概念），在 dougong 事实下不可实现——dougong 激活 = 每插件实例一次（HostExports vtable per-activation、能力集 = 该激活 inject 集、无每会话激活/每会话 realm 机制；作用域/隔离语义归应用层系 dougong requirements.md 结构性排除第 9 项既裁）；勘误为 fr-agent-loop 单实例为每会话维持循环驱动（Q79-A 每会话一循环线程），会话隔离由驱动体内部状态承载。行为口径不变：循环实现仅存在于 fr-agent-loop 工件、宿主不含循环逻辑

25. Shell 管理环境前缀（2026-10-29 Q16a-1A 裁决，偏离 dsh）：dsh 在每次 shell 命令注入 `DSH_*` 管理环境事实（DSH_HOME/DSH_SHELL/DSH_SESSION_ID/DSH_PROFILE/DSH_PROFILE_DIR + 插件贡献键，键校验 `DSH_` 前缀 + `[A-Z][A-Z0-9_]*` 后缀，环境清理按 DSH_ 前缀剥除 ambient），fr 全量改 `FR_*`（FR_HOME/FR_SHELL/FR_SESSION_ID/FR_PROFILE/FR_PROFILE_DIR，贡献键校验与 ambient 剥除同前缀替换）——依据 CLAUDE.md 环境变量 `FR_` 前缀硬约束与 fr 既有判例（FR_DSH_SOURCE/FR_PERMISSION_MODE/FR_SESSIONS_ROOT）。连带面：bash description 的 `Managed \`$DSH_*\` variables...` 句与 pwsh description 的 `Managed \`$env:DSH_*\` variables...` 句同位替换为 FR_*（提示词逐字口径的受控偏差，其余文本逐字）；FR_HOME 值 = fr-config resolve_home 判例（`FR_HOME` > `~/.fly-rafter`），对齐 dsh resolveDshHome 结构。托管域分级全量复刻（Q16a-2A）与 pwsh 全平台注册（Q16a-3A）为 1:1 无偏差，不入本节

26. plugin_manager 生态面结构性缺席（2026-11-01 Q16f-A 裁决 A，偏离 dsh）：dsh plugin_manager 的 npm bundle 生态——install_bundle/remove_bundle 经 pnpm 装卸、approvedBuilds 构建脚本许可、registry 回退链、engines.dsh 版本豁免（list/set_version_exemptions）、live profile HMR 即时应用——在 fr/dougong 无载体（插件=静态装载 Rust 工件：无 npm、无 HMR、无运行时装卸）。fr 面=schema/wire/description/presentCall/危险审批前置（approveEscalation danger-full-access，justification 文案逐字）1:1+baked OFF（dsh base `tool-plugin-manager` 行 disabled:true 同构 opt-in gate）；启用面=list_plugins/list_bundles 列 fr 装配插件（只读 rows 面 1:1+offset/limit 分页）、set_plugin/set_bundle 写 fr.patch.yml 对应行 enable（application='restart-required' 臂成立；RESTART_STEPS 文案品牌映射 fr）、install_bundle/remove_bundle/list_version_exemptions/set_version_exemption 四动作=ManagementError 结构化拒绝（13 码与 nextStep 文案逐字，品牌词映射 fr）。

27. cordis_inspect 空注册表（2026-11-01 Q16f-B 裁决 A，偏离 dsh）：dsh 双内省工具的 Inspect Provider registry 由 cordis-host-runner 供给（creator mode；client 臂=连接页面的 manifest 同步+超时语义）；fr/dougong 无 inspect registry 概念。fr 面=schema/wire 1:1+baked OFF（dsh base 不挂同构 opt-in gate）；启用面=cordis_inspect_list 恒返回空 entries（绝不伪造数据）、cordis_inspect_query 未知 provider/method 结构化错误、platform 'client' 臂=client 不可达结构化错误（fail-closed）。（2026-11-29 preset-mode 切片状态更新：闸已翻开为全局注册——用户裁决「打开闸 + 归入 cordis」——两把工具经 preset executor 的 restriction 对非 cordis 会话会话级遮蔽，空注册表语义不变；非 preset 的 legacy 会话可见两把工具为该裁决的可观察后果，空表诚实面照旧。）

28. web_fetch HTML→Markdown 转换器设施替换（2026-11-01 Q16f-D 裁决 A，偏离 dsh）：dsh 用 turndown+@joplin/turndown-plugin-gfm（DOM 规则引擎）；fr 用 crates.io html-to-markdown-rs 3.19.1（MIT，astral-tl 解析器；strip_tags+HiddenContent 承载 removeNonVisibleContent 语义、GFM 管道表格 colspan/rowspan 钳制、whitespace_mode 归一）——转换器内部实现差异使 HTML 页面的 markdown 输出与 turndown 不逐字节同（表格对齐填充/空白归一/边缘标签细节）；wire 面（输出=markdown 文本、TRUNCATION_FOOTER、非 HTML 直接透传）与结构语义 1:1 不变。Q71-B 编解码设施判例同构（内部实现差异不入 wire 面偏差）。用户裁决 2026-11-01。

29. plugin_manager 磁盘面 rows 破缺与 FR_PROFILE 事实（2026-11-02 步⑤裁决，偏离 dsh，细化条 26）：dsh list_plugins 行=宿主 plugin-inventory 快照（live loader entries：有效 enabled 含 !!js 求值与祖先组禁用、fiberPhase 实况、meta 本地化元数据、protectedModules/owner 只读判定）；fr 启用面行源=`<FR_HOME>/profiles/<FR_PROFILE>/fr.patch.yml` 与 `<FR_HOME>/fr.patch.yml` 组合视图（profile 层先、home 层后；bundle 层行与 `--patch` overlay 不可见）——行=组合视图按 id 取末位胜者（有 name 才成列，entryId=patchId=id）、enabled=字面 disabled==true 才 false（!!js 表达式不可评估读作 enabled）、fiberPhase 恒 null、meta 恒缺、只读判定臂不建（每 patch 行自为写目标）。FR_PROFILE 为工具侧直读的启用面事实（shell env 面内建 profile-pair 缺席钉死不变，条 25 的 FR_* 托管注入面不受影响）；FR_PROFILE 缺席时 execute 在审批前置后以 fr 自创文案拒绝（`plugin_manager requires an active profile: set FR_PROFILE`）。list_bundles 行=空（bundle 载体不可见）→remove_bundle 恒 not-removable、set_bundle enable 臂恒 not-bundle。用户裁决 2026-11-02（步⑤四问裁决①）。

30. plugin_manager 写面注释丢失（2026-11-02 步⑤裁决，偏离 dsh）：dsh writePluginEnabled/saveManifest 用 js-yaml parseDocument 保注释编辑；Rust 无 comment-preserving YAML 载体，fr 以 serde_yaml_ng 解析-改写-全文重写（仅目标文件、仅 set_plugin/set_bundle 写时发生；行语义=patch.ts 同构减锚点：findLast 匹配行 setIn disabled、仅 {id,disabled} 标量行 implied 删除、无匹配追加、implied no-op；serde_yaml_ng 无锚点，故锚点保护半缺构）。用户裁决 2026-11-02（步⑤四问裁决④）。

31. plugin_manager 拒绝族 fr 自创文案与 set_bundle 写载体（2026-11-02 步⑤裁决，细化条 26）：13 码 ERROR_STEPS 与 5 理由 RESTART_STEPS 逐字（三处品牌词 DSH→fr、dsh.bundle→fr.bundle：not-bundle/stop-profile/incompatible-version），FAILURE_STEPS 8 kind 逐字随 ChangeResult.packageResult 形状承载（fr 恒不产出 packageResult）；四生态动作 face=按动作形状分流——install_bundle/set_version_exemption→ChangeResult failed+operation-error+diagnostic（fr 自创：`bundle installation has no carrier in fr: plugins are static Rust artifacts assembled at startup, with no npm runtime, no package registry, and no live reload` / `version exemptions have no carrier in fr: plugins are static Rust artifacts with no runtime compatibility machinery`）；remove_bundle→dsh 流程原样（not-removable+nextStep 逐字）；list_version_exemptions（dsh 读动作无 ChangeResult 形）→工具错误（`version exemptions have no carrier in fr: there is no runtime compatibility machinery to query`）。set_bundle 写载体=dsh 真源同构（profile.yml `bundles:` 选择编辑，非 patch 文件；条 26"写 fr.patch.yml 对应行"表述压缩，以本条为准）。用户裁决 2026-11-02（步⑤四问裁决②③）。

32. skill-filesystem watcher 机制替换（2026-11-02 步⑥三问三裁问 3=A，偏离 dsh）：dsh watcher 为逐目录订阅的 root/ancestor 状态机机体；fr M1 为单线程签名轮询——逐根存在性+浅层 mtime 签名，变更连续稳定达 `watch-stability-threshold-ms`（默认 200）后失效注册表缓存；`watch-max-projects`（默认 128）以 owner 计数承载（超限逐出最旧项目根、owner 在册者保留）。dsh 机体不复制；配置键族逐字承载。

33. skill 目录与 env 名品牌映射（2026-11-02 步⑥三问三裁派生既裁，备案）：dsh 项目根技能目录 `.dsh/skills` → fr `.fr/skills`（`~/.dsh`→`~/.fr` 品牌映射判例的自洽延伸）；user root `dshHome/skills` → `<FR_HOME>/skills`（FR_HOME 解析复用 ShellEnvRegistry 判例：override > `FR_HOME` 环境变量 > `~/.fr`）；agentsHome 默认 `~/.agents` 与项目根 `.agents/skills` 为跨工具惯例目录名，不映射、逐字保留；env `DSH_AGENTS_HOME`→`FR_AGENTS_HOME`、`DSH_BUNDLED_SKILL_DIR`→`FR_BUNDLED_SKILL_DIR`（FR_ 前缀硬约束，条 25 判例同构）；config 键 dshHome→fr-home、agentsHome→agents-home、bundledSkillDir→bundled-skill-dir（12 键族 kebab 直转，条 3 判例）。**更正（2026-11-13 用户裁决，家目录唯一化）**：本条原备案把 `~/.dsh`→`~/.fr` 的品牌映射与 PRD 主体（行 24/194/289、D0 home 解析判例、条 25）的 `~/.fly-rafter` 并存，导致默认家目录分裂为 `~/.fly-rafter`（fr-config/fr-storage）与 `~/.fr`（fr-attachment/fr-system-prompt）两个实体——用户定性为设计缺陷。裁决：家目录全仓唯一 = `~/.fly-rafter`（PRD 主体为准，本条 `~/.fr` 判例作废）；fr-attachment `resolve_home` 与 fr-system-prompt instructions 根的 fallback 字面量已统一为 `.fly-rafter`；既有 `~/.fr/attachments` 数据一次性迁移入 `~/.fly-rafter/attachments`（迁移逻辑不入代码）；schema 描述/提示词显示面同步。`FR_HOME` 环境变量解析次序（override > env > 默认）不变。**再更正（2026-11-16）**：上述更正只覆盖了家目录，遗漏本条自身的项目根技能目录 `.fr/skills`——该值同样是 `~/.fr` 判例的延伸、同样作废。项目根技能目录定为 `<project_root>/.fly-rafter/skills`（与家目录同名，`<project_root>` 仍按 `.git` 锚点上溯）；`fr-tools-builtin` 的 `skill_filesystem` 项目根与 `shell_env` 的 home fallback 字面量已同步改为 `.fly-rafter`。brand map 只余一处目录名，`~/.agents` 与 `.agents/skills` 跨工具惯例目录不映射。



34. skill registry scope 层链 M1 单层（备案）：dsh SkillRegistry 为 global→scope 链多层合并（层内 rank 升序→providerOrder→localOrder；scope 层供 agent presets 载体）；fr M1 单一 global 层（scope 层无装配载体，Q69-B 既裁），层内合并序与同名裁决逐字（rank→provider 注册序→provider 内局部序；同名首胜+`a higher-priority skill already exists` 警告文案逐字）；collect 缓存键相应缺 scopes 维度（cwd+revision 双键）。

35. `skills/change` 失效通知事件无消费者（备案）：dsh skill registry 失效时发布 skills/change 事件通知消费者（供监听者即时刷新）；fr M1 该事件无消费者（catalog listener 每步重算目录，Q69-B 既裁），注册表失效为裸 revision bump+缓存清空，不发布事件。

36. skill catalog toolVisible 门载体（2026-11-02 步⑥c裁决，机制替换备案）：dsh 门=每步 `ctx.tools.get('skill', agent) === skillTool` 精确定义身份（防 scoped 遮蔽与 restrict 两臂）；fr M1 为注册活性位——激活时登记、注销仅 teardown disposer 且与监听者同亡（M1 结构下 tools registry 拒重名注册、restrict 无 scoped context 不可达，dsh 门要防的两臂无载体），每一可达态观察行为与 dsh 等价（结构死臂注记，live-agent/bash-pwsh switcher 判例同族）。skills 服务面方法号同日裁决：METHOD_PRE_STEP=1500（问2=A 原 0 值与 in-artifact 号段不相交结构事实冲突——dylib 形态全部 provide 共享一张 export table、call 只透传 method 无服务名，1200/1300/1400 高段步进判例延续），单方法 `{session,messages}→{messages}` 形状钉不变。用户裁决 2026-11-02（步⑥c两问裁决）。
37. fr-token-meter 独立插件 crate（2026-11-02 裁决，PRD 4.5 清单勘误+备案）：dsh token-meter（packages/llm/token-meter，重放折算度量器，usage 锚+表面增量重定价，固定估算器无配置）为独立插件，原 4.5 清单漏列；fr 对齐为独立插件 crate provide `token-meter` 服务缝，压缩消费其 TokenMeasurement（logRevision/baseline/surfaceDeltaTokens/totalTokens/surfaceTokens/nodes）；度量数学 1:1（同会话同模型压缩决策不漂移）。
38. dougong ABI v5 出站 dispatch 升级（2026-11-02 裁决，dsh ctx.on 形态的 fr 载体声明；2026-11-03 用户裁决修正落地形状）：dougong 推翻其 v3 需求文档 §5.5（仅此一条），新增 `HostExports.dispatch`（五模式出站同步派发，waterfall 恒等续体，失败传播，B6 帧栈姿态门；裁决全文见 dougong doc/maintenance/dispatch_requirements.md 与其 design doc D32）；fr 六监听（compaction-basic 四+image-offload 两）以 descriptor listen+CPS 监听者自注册，fr-agent-loop 于四触发点 dispatch 出站——dsh ctx.on 形态 1:1，fr-agent-loop 零监听注册面。**17g 落地形状修正（用户裁决 2026-11-03，选项 1）**：descriptor listen 实载四事件（agent/pre-step、agent/status、session/event、agent/request-error）；image-offload 的 summary-error 消费臂**进程内直调**（RecoverHook 内建臂，dsh waterfall 注册序 short-circuit 语义 1:1）而非 kernel 自监听——结构性原因（非行为偏差）：dougong per-instance 锁+wait graph（D-V3-3）对事务内自派发重入同实例确定性拒绝（ln），声明的自监听者在唯一 dispatch 点（引擎事务内 relay dispatch）必被拒绝且 ln 中断连带打死外部监听者槽；行为等价性：M1 组装无外部 summary-error 监听者，内建臂命中即 recover=true 跳过 dispatch=short-circuit，不命中走 17f relay dispatch（恒等回声=false），与 dsh 注册序首个 short-circuit 完全同值。
39. compaction-image-offload 纳入（2026-11-02 裁决，需求补遗）：provider 驱动 IMAGE_OFFLOAD_REQUIRED 恢复件（agent/request-error 卸载重试+compaction/summary-error 恢复臂+image/offload 投影，dsh compaction-image-offload 197 行）经需求修订流程补入 REQ-FR-COMPACTION 第 12 条；PRD 19.2 条 14 的 message projection 机制随本切片补加（消费方到场的既定路径）。
40. session-persistence root 可选（2026-11-09 22d 裁决 1A，偏离 dsh）：dsh 目录 `root: string` 必填无默认（packages/session/session-persistence-jsonl/src/index.ts:94）；fr 增可选 `root`（kebab 键）——显式值优先，缺省烘焙链 `FR_SESSIONS_ROOT` > `<FR_HOME>/sessions` > `~/.fly-rafter/sessions`（PRD 6.4）。理由：fr 的会话根为家目录环境面（FR_SESSIONS_ROOT/FR_HOME 既有判例），强制每行显式 root 与 6.4 冲突；dsh「防 cwd 漂移」意图由家目录锚定缺省承担，显式值语义与 dsh 同。
41. tool-subagent provider 单行双 provider（2026-11-09 22d 裁决 3A，偏离 dsh）：dsh 每 tool-subagent 实例一个 provider（spawn/acp 等）并配独立 toolName（packages/subagent/tool-subagent/src/index.ts:50）；fr 单行注册两个 in-process provider（spawn/fork）并固定挂 `subagent`/`subagent_fork` 两工具；`provider` 键必填（`spawn`|`fork`）仅选择 `subagent` 工具的缺省 provider，`subagent_fork` 恒 fork。理由：fr M1 无外部 provider 族（subagent-acp 属 M3），单行装配结构固定。
42. profile 多 bundle 栈的测试面缺席（2026-11-09 22d 裁决 A，结构 N-A，非行为偏差）：M1 仅内置 headless 一个命名 bundle（profile 模板 bundles 为空列表），`profile.yml` 的 `[a, b]` 多 bundle 按序叠加载体已实现但无第二个内置 bundle 可测；随后续里程碑新增内置 bundle 时补测。清单序逐层叠加的机制已被单 bundle 与空列表路径覆盖。
43. dylib 镜像驻留的运行时面缺席（2026-11-09 22d 裁决 A，结构 N-A）：dougong D5/R1 规定宿主永不 dlclose 插件镜像（换版本即重启进程），fr 无任何卸载调用；场景「变更补丁行并 reconcile 后镜像驻留」依赖 live patch reconcile，而 fr M1 为启动期一次装配（PRD 6.1 层栈在 boot 完成），无运行时可观察面。fr 不实现 live reload。
44. isolate 变更语义的载体缺席（2026-11-09 22d 裁决 A，结构 N-A）：fr M1 装配产物 isolate 恒 null（`host_boot` 钉 `spec.isolate.is_none()`，18a 声明面），「isolate 变更触发 retire 加重插」无运行时载体；台账保持，随会话级 realm 装配需求再启。
45. 默认装配名单与 dsh base 的差集（2026-11-09 22d 裁决 A，M1 范围锚点；2026-11-10 决策 50 标题族入列勘误）：fr M1 默认装配 = 20 个 bundle 行（llm-primary/llm-openai/llm-anthropic/approval-policy/sandbox/permission-presets/session-persistence/session-projection-cache/agent-loop/system-prompt/tools/tools-builtin/shell/compaction/mcp-resources/ptc/subagent/session-title/session-title-llm/headless-entry）+ 宿主 manifest 设施行（net/attachment/storage/llm/token-meter/guard-timeout/guard-repeat-reminder/llm-retry/working-directory）；该 id 集由 `default_assembly_matches_the_frozen_m1_manifest` 冻结。dsh base 96 个 id 中，M1 未设对应行的 23 个逐条登记如下——19.1 排除（遥测/插件市场/HMR）：otel、session-telemetry-otel、hmr；19.2 条 26 baked OFF：plugin-manager、tool-plugin-manager；M5 Web 入口随行补齐（2026-11-22 裁定，非 19.1 排除）：remote-access；M2+ 映射 backlog（交互式凭证/设置面/命令族/workflow/timer）：credentials、deepseek-account、llm-deepseek-account、settings、config-editor、authorization、commands、command-feedback、command-goal、command-compact、workflow-ptc、tool-workflow、plugin-package-inventory-deepseek、timer；dsh 内部设施结构性缺席：typert、typert-loader、typert-gateway。其余 dsh 包由 M1 合并行覆盖（如 tool-bash/tool-pwsh/jobs 并入 fr-shell 与 fr-tools-builtin，compaction/spill 并入 fr-compaction，web 组并入 fr-tools-builtin）。M2+ 全量品牌映射以本条为逐条对账基线。（2026-11-14 36f 回填：`credentials` 已落地为 fr-credentials 服务缝+fr-credentials-local 本地存储，挂 tui bundle；headless/SDK 不挂交互式凭证库见 4.3 鉴权行，故 M1 默认装配名单不变。）
46. /feedback 不产生匿名用户 ID（2026-11-09 M2 用户裁 6A，偏离 dsh）：dsh command-feedback 的成功文案为 `Feedback recorded for session <id>\nAnonymous user: <id>.`，匿名 ID 由 dsh-anonymous-user-id（Node `node:crypto`/`node:fs`/`node:path`、`$DSH_HOME/.anonymous-user-id`）生成；PRD 19.1 已排除匿名用户 ID，且 fr 无反馈上传面、匿名 ID 无消费方，故 fr 的成功文案为 `Feedback recorded for session <id>.`；`feedback/record` 事件仍逐字记录（`{text?, category?}`，log-only）。

47. M5 Web 入口装配拆分（2026-11-22 用户裁 B 案，结构裁决）：dsh web 面按 B 案拆分——`fr-web` 只保留 `webserver` + `web-runtime`（+ `frontend-static` child，既裁两行合并）；`connection` / `typert-gateway` / `api-remotes` / `session-controller` / `file-upload` / `session-log-download` 各自成 Web 专项插件或模块（`fr-web-connection` / `fr-web-gateway` / `fr-web-api`）；`remote-access` / `settings` / `workspace` / `schedule` / `agent-preset` / `feedback` / `office-to-pdf` / `plugin-inventory` 为领域服务插件。理由 = PRD 4.5 依赖方向与“一切皆插件”；A 案（单 crate 全合并）否决。`web` profile 行与 4.5 布局同步（4.5 增 12 行）；`fr-web` 与 `fr-web-connection` 的 webServer/connection 互消费用惰性 `ctx.inject`，descriptor 无静态 inject 环。

48. settings 写面重启生效（2026-11-25 W3-a 用户裁决，偏离 dsh）：dsh settings 写入经 cordis configEditor 落盘后被 loader watcher 感知、插件热重装即时生效，且 `describe` 可实时看见外部编辑；fr 全仓无 watcher/无运行期 reconcile（条 43 判例：PRD 6.1 层栈在 boot 一次完成）。fr 裁定：`settings.update/replace/mutate` 写入持久化到 settings 文档并即时 bump revision + 发射 `settings/document-updated`（UI 状态一致性保持），**行值重启生效**；`describe` 读文档即时事实（本进程内的写入立即可读），无文件 watcher 臂（外部编辑本进程不可见，条 49 的物化语义以写入时点为准）。理由：热生效需要宿主级单行 reconcile 机制，该机制不存在且为内核裁决面（条 43），不为单一切片引入。随条 48 的必然收敛：dsh 的 volatile 字段判定（schemastery `.volatile()`，仅 volatile 字段可编辑、非 volatile 路径写入拒绝「not volatile」）在 fr 失去可观察后果——volatile 的语义即「live 生效 vs 重启生效」，fr 全部写入重启生效，故 fr 写面接受行 schema 的全部声明字段与未声明行的任意字段，不移植 not-volatile 拒绝臂；fr-schema 无 volatile 标记位，不扩枚举。

49. openSettingsDocument 打开器设施替换（2026-11-25 W3-a 用户裁决，偏离 dsh）：dsh 用 Electron 桌面原生文本编辑器打开 settings 文档（`dsh-native-command` openNativeTextFile）；fr 无桌面层，fr 裁定 spawn `xdg-open <path>`（不等待其退出；spawn 失败/无桌面环境 → `gateway/internal` 如实拒绝，不伪造成功），品牌面 `fr-native-open` 命名。头部环境检测：`DISPLAY`/`WAYLAND_DISPLAY` 两环境变量皆缺 → 直接拒绝（fail-closed，不 spawn 必败进程）。

50. settings 写面 !!js 文档保护（2026-11-25 W3-a code-review 裁定，偏离 dsh）：dsh 的 settings 写入经 configEditor 的 js-yaml parseDocument 往返，`!!js` 标签随文档原样保留（写入不触碰表达式）；fr 的写入载体按条 30 判例 parse-edit-rewrite（serde_yaml_ng 无标签/注释保留），全文重编码会把用户手写 `!!js` 行替换为**本进程环境求值的字面量**（与 boot 求值还可不一致）——静默破坏条件行为。fr 裁定：settings 文档含 `!!js` 或单杠 `!js` 别名时所有写法拒绝（`settings/rejected`，消息「the settings document carries unevaluated !!js rows; …edit fr.patch.yml by hand instead」），文档不动；头部含 `!!js` 的 bundle 行不在用户文档、不受影响。附带收敛：条 48 已裁 volatile 不移植；行 schema 写时校验已随 2026-12-19 裁决 142 落地（声明行按 fr-schema registry 校验 merge_layers(base, 新用户段)，违规 settings/rejected 且不落盘/bump/emit；registry 查缺行保持 absent；当前写非法值不再漏到下次 boot）。

51. settings describe 秘密键名剥离（2026-11-25 W3-a code-review 裁定，偏离 dsh）：dsh 的 redaction 由 schemastery `role('secret')` 声明驱动（redact.ts 结构遍历剥离）；fr-schema 无 role 位（条 48 已裁不扩枚举）。fr 裁定：describe 的 value/user 面经**秘密键名防御剥离**——叶子键名（大小写不敏感）命中 `api-key`/`apikey`/`api_key`/`password`/`secret`/`token` 即从投影移除，并在 `secrets[]` 登记 `{path, set}`（dsh SettingsSecretView 同形）；value/user 中该字段永不回传浏览器。理由：凭据字面量经共享 FR_HOME 的 fr.patch.yml 用户层（如 fr-llm-deepseek `api-key`）会逐字泄漏给所有 web principal，安全面不可降级；键名启发是该约束下与条 48 一致的机制替换。

52. agentPresets 注册表以 fr 装配行声明、plugins 子清单不运行时 mount（2026-11-25 W3-b 用户裁决全量方案的结构登记，偏离 dsh）：dsh 的 preset = `@deepseek-ai/dsh-agent-preset` 装配行声明（config={id,name?,description?,order?,plugins:<entry list>}），registry（`agent-preset-registry` 恒挂行）在 register 时经嵌套 Loader（mountPreset/bindScopeParent/scope 引用计数）把 plugins 清单装成**每会话可换绑的子树**，select 经 generation 重绑真实切换会话运行的服务组合。fr 的 dougong 装配是 per-boot 静态（条 43 判例；无嵌套 loader/scope），plugin 行不存在运行期重装。fr 裁定（2026-11-25 用户否决缺席/最小注册表两案后全量批准）：(a) preset 声明 = 装配行 `name: fr-agent-preset`（config 同 dsh 形：id/name/description/order/plugins 原样保留含 !!js 表达式）；(b) registry 本体（fr-agent-preset 激活）= 枚举装配文档全部 preset 行 + `config.default` → defaultId + plugins 结构审计（entryListProblem 对位，审计失败行 broken 如实上报）；(c) `agentPresets.remoteExportList/readDocument/select` 三方法 wire 面、错误词表（`agent-preset/not-found`/`invalid`/`locked`/`conflict`）、守卫序（串行/blank 判据 turnBoundary/幂等/append 记录）与 dsh 逐字；(d) select 的真实后果面 = durable `agent-preset/selected` 记录（session-append）+ `agentPreset` 投影推进 + bus emit（白名单 Live）+ headless adopt 的 preset-mismatch 拒绝链真实生效——与 dsh 可观察行为一致；(e) **不运行时 mount**：plugins 子清单作为只读元数据保留（readDocument 按 Loader 方言 YAML 渲染），运行组合差异由 (d) 的后果面承担；registry 的 scope 引用计数/generation 换绑为 dsh 内部机制、无 wire 可观察面，fr 以装配静态性吸收。web 档四份 preset 行（standard/ptc/minimal/cordis）以 dsh presets/*.patch.yml 为基底移植（fr 同名插件行直接对位；dsh 独有件如实省行）。**(e) 的复核结论（2026-11-29，dougong 0.12.0 / ABI v10 之后)**：真挂载的内核能力已全部就位（`realm_spawn`+config / `realm_audit` / `realm_delegate`，D36/D37），但对 fr 的四份 preset 清单做穷举分类（58 行）后确认**零个插件行符合 dsh 的 agent 平面判据**：按 dsh 原文「a host row that injects a service is the criterion for host-plane ownership」，54 行全部有 inject 边（21 行 fr-tools-builtin、16 行 inject `agent`、10 行 fr-shell、3 行 fr-time-context、4 行 fr-tools），余下 4 行是 `preset-*` 声明行本身。其中 `fr-compaction`/`fr-subagent`/`fr-ptc` 直接 inject `agent`，而 `agent` 由会话 realm 的spawner（`fr-agent-loop`）提供——实测其上对 `agent` 的调用会得到 `reentrancy_cycle` 确定性拒绝（不会挂死，v9/0.11.0 已修）。因此 `plugins` 子清单**继续以只读元数据保留**，残留差异的根据从「内核缺能力」改为「fr 的插件切分与 dsh 不同构 + dsh 判据本身把这些行判为 host 平面」，这是比原登记更强的结论：不是 fr 做不到，而是按 dsh 自己的判据这些行本就不该进 realm。**能力状态（同轮记录，避免把「未使用」误读为「不可用」）**：`realm_spawn`+config / `realm_audit` / `realm_delegate` 三个内核能力对 fr **全部可达且已封装**（`fr-agent-loop/src/outbound.rs` 的 `realm_spawn`/`realm_audit`/`realm_delegate` 三封装 + `fr-wire/src/vtable.rs` 的共享静默臂），只是当前 `realm_delegate` 与 `realm_audit` 的生产调用点为零 —— 它们按需再用，不是不可用。

53. llm configurable 目录与 discovery 挂 fr-llm-deepseek（2026-11-25 W3-b 用户裁决，对位结构差异）：dsh 的 `listConfigurableProviders` 目录与 `remoteDiscoverModels` 侦察注册在适配器插件（pi-ai 多目录 + 363 行 HTTP GET /models 侦察；deepseek-api-key 单条目录无侦察）；fr 对应物 = fr-llm-deepseek（单条 deepseek 目录 + 目录内 provider 答 DEFAULT_MODELS + 草稿 baseURL 走 ureq GET {base}/models 侦察，4MiB 双段帽/readListing/usableProbeKey 逐字对齐 dsh discovery.ts）。fr-llm-openai/anthropic 在 dsh 无对应物（dsh openai 族在 pi-ai 内），不注册目录。`llm/adapters-updated` 事件由 fr-llm 壳在路由注册/注销时发射（白名单 provision Dead→NewEmit）。remoteDiscoverModels 的 signal 臂：fr wire 无取消通道，同步执行由 ureq read window 承担超时（cancellation:false descriptor）。

54. TUI 功能缺口补全（2026-12-11 用户裁「实现 TUI 功能缺口」，P0 全批 + P1 主要项；2026-12-11 TUI/Web 能力对齐审计为缺口源，原审计文档已随 2026-12-21 过期清理删除，裁决定于本条记录）：TUI 增本地命令面 `/model`（provider/model 目录 + `agent SET_OPTIONS` 切换）、`/status`（`agent STATUS` + 投影诊断）、`/resume [<id>]`（持久列表 + 日志重放 + `RESUME`/`DISPOSE` 切换）、`/new`（`/clear` 别名）、`/rename`、`/fork`、`/schedule`、`/queue`、`/attach`、`/pin` `/unpin` `/archive` `/unarchive`；全部经本地三值 settle，参数错误保留草稿。tui bundle 增 `workspace` 与 `schedule` 行（后者修复四个 `schedule_*` 工具在非 web 入口的 `internal_error` 断链），descriptor inject 增 `schedule`/`workspace`/`session-projection-cache`。`@image` 提及经 `attachments SAVE_IMAGE` 进 `image` 块（拒绝回退 file 块），`@session:<id>` 经 `session-query OBSERVE` 注入有界文本引用；forked 会话（`parentSession` 且非 subagent origin）可被 `--session-id` 采纳，subagent origin 仍拒绝；Shift+Tab 的权限循环改读 `permission-presets CATALOG`；footer 增 `plan on` / `goal <phase>` 段。可观察差异：TUI 的附件输入不再是结构性 N/A（PRD 18.2 原「无附件面」表述由本条扩展），终端内不做图形内联，只渲染 `[image: name WxH]` 占位；plan 文档 overlay（`/plan show` 与 plan-review `Ctrl+P`）与子代理 Enter/i/p（只读预览/中断/发消息）亦已落地；`/status` 增 contextBreakdown 的 system/tools/messages 分解；剩余 P2 面板类能力；P2 首两片 `/jobs`（列表/只读输出/kill）与 `/files`（目录/只读文本预览）已落地。

### 19.3 wire 层声明

与 DeepSeek 官方 API 的交互仅使用标准 Anthropic Messages 协议。不实现 `dsh_session_log` 会话日志回传、`dsh_plugin_packages` 上报与 `x-deepseek-harness-*` 头。官方 API 在无这些扩展时正常工作，仅无 DeepSeek 服务端会话持久化。

---
89. 队列 Steer 的 owning-session 原子 append（2026-12-12 用户裁决「扩展现有 append」）：dsh 在同一进程 `agent` 对象内先移除 next-turn occurrence、再把原消息插入 next-step，两个操作没有跨插件边界；fr 若把这两步分别发给 `session-persistence`，第二次 append 失败会产生「原消息已永久删除但没有 next-step 副本」的丢消息中间态。裁定为在既有 owning-session `SESSION_APPEND` 事务承载下一对相邻的原生 `agent/inbox/spliced`（next-turn remove → next-step append，保持原消息 id、rpcId 与附件），一次校验整批、一次 owning-store append、按序 feed 两条既有事件，之后才由 agent-loop fold 并发布投影；请求携 `type:'agent/inbox/spliced'` 与 occurrence/message identity，拒绝将 occurrence 替换成另一份内容。**不新增 service selector、事件类型或外部 RPC vocabulary**；普通 append 的 `event` 返回保持不变，该内部原子路径按 `events` 返回两帧给 agent-loop。纯 inbox fold/planner 归入 fr-wire 共享，避免 fr-session 反向依赖 fr-agent-loop；inbox 仍在 owner driver 线程就地折后 `update` 推送实时 view，registry 的读时冷恢复/push hydration 语义不变。

与验收

| 里程碑 | 范围 | 验收标准 |
|---|---|---|
| **M1 headless** | workspace 骨架与质量门；fr-config 分层编译；fr-session（v4 全量）；fr-agent-loop；fr-tools 管线 + 第 17 节全部工具（`subagent-acp` 桥除外）；fr-approval/fr-sandbox；fr-compaction；fr-system-prompt；三 provider；fr-mcp；fr-ptc；进程内子代理 spawn/fork；fr-headless（以上全部插件以 dylib 工件经真实装载走通） | 1. `fr headless "任务"` 走通完整 turn 周期并产出 v4 会话文件；2. `--json` 事件流通过 schema 校验；3. 同一任务在 fly-rafter 与 dsh（同模型同参数）产出的会话日志结构逐事件同型（工具名/事件类型/字段名 diff 为空）；4. 审批 fail-closed、`--session-id` 续用、abort 补偿各有集成测试；5. `fr dump-config` / `dump-config-schema` 可用；6. 质量门四关全绿 |
| **M2 TUI** | fr-tui 全量（18.2） | 1. 18.2 键位表逐项有 TestBackend 测试；2. 审批卡 y/a/n、问题对话框数字直选实测通过；3. 流式 markdown 与 holdback 渲染测试；4. `tmux capture-pane` 实机验证脚本入库；5. 四搬运模块保留出处头注释 |
| **M3 ACP** | fr-acp + subagent-acp 桥 | 1. 以标准 ACP 客户端完成 initialize/new/prompt/update/permission/close 全流程；2. session/list 分页与 resume 语义测试；3. 委派桥端到端用例 |
| **M4 SDK** | fr-sdk | 1. 协议帧/错误码/通知逐条符合 18.4 表；2. `session/wait` 覆盖子孙会话 |
| **M5 web** | 详案附录 v3（B 案）先行，评审后再动工 | 附录 v3 §13 九条 + roster 全量 |

每个里程碑收尾：更新生成式文档（tool-catalog / config-catalog 等价物）并与 dsh 同名目录 diff 评审。

---

## 21. 测试与质量策略

- **质量门**：`cargo fmt --check`、`cargo clippy -- -D warnings`（lint 配置与 dougong workspace 对齐：rust lints + clippy all/pedantic/nursery/cargo 及选定 restriction 项，见 dougong `Cargo.toml` `[workspace.lints]`）、`cargo test`、`cargo doc`（无警告）——四关全绿才可合并；工具链钉死与 dougong 同步（1.99.1 补丁级，含 wasm32-wasip2 与 musl target）
- **测试组织**：单测随 crate；集成测试放 `crates/*/tests/`；临时测试文件即写即删
- **对照测试（1:1 锚点）**：golden session 回放——构造 v4 会话文件，断言 `deriveMessages()` 重建的冻结请求与 dsh 同场景一致；`--json` 事件流与 SDK/ACP 帧各有 wire 一致性测试
- **TUI**：`TestBackend` 全量渲染断言 + tmux capture-pane 实机验证
- **测试本质**：用例以暴露缺陷为目标，客观分析结果；禁止为绿灯放宽 lint 或断言
- **文档即生成物**：tool-catalog / config-catalog 等价物由脚本从真实装配生成并校验，防文档漂移

---

## 22. 风险与对策

| 风险 | 对策 |
|---|---|
| node 运行时依赖（仅 PTC） | fail-closed + 明确报错；CI 装 node 覆盖 PTC 测试；文档声明可选依赖 |
| bubblewrap 缺失（Linux 沙箱） | 后端链降级 Landlock；两者皆缺 → `sandbox-unavailable` fail-closed，不静默放行 |
| ripgrep 分发 | 运行时解析 PATH / `FR_RIPGREP`；打包期捆绑；缺失时 `grep` 工具明确报错 |
| dsh 源码漂移（上游更新） | 本 PRD 锚定 v0.2.1-rc.2；参照物路径固定；升级为显式决策 |
| 全插件化下循环性能（事件分发开销；插件边界跨越全部为 C-ABI Invoker 通道，JSON 字节序列化） | 会话内热路径（assistant-stream chunk）批量分发为硬性要求；基准测试进 M1 验收 |
| 提示词文本抄录错误 | 提示词全部以脚本从 dsh 源文件抽取生成常量，禁止手抄 |

---

## 23. 决策记录（2026-10-21 访谈确认）

1. 基座 dougong 0.3.0，crates.io 依赖（本机可叠 path 覆盖），内核改动随里程碑发版
2. 字面全插件：agent 主循环也是插件；宿主 = 装配器 + 事件泵
3. 1:1 口径 = 行为与协议对齐；内部结构按 dougong 重造
4. 身份句换 Fly Rafter，其余提示词逐字保留
5. 命令 `fr`，家目录 `~/.fly-rafter/`
6. PRD 中文、工程级详尽、分层深度（headless/TUI 字段级；acp/sdk 契约级；web 能力级）
7. 功能清单：核心子系统全保留；子代理仅 ACP 桥；工具组 12–21 全保留；内省管理裁 plugin_market；实验/边缘/遥测/HMR/插件市场全裁
8. run_code/PTC 保留，node 子进程执行 TypeScript，全链路 1:1
9. 入口顺序 headless → TUI → acp → sdk → web；desktop 裁剪
10. headless 一次性任务 + `--json` 事件流 + 审批 fail-closed + `--session-id` 续用
11. TUI：ratatui + crossterm，shadow 范式 + 四模块搬运
12. 三 provider 第一天交付；无私有 wire 扩展
13. 会话格式只实现 v4
14. Python SDK 裁剪：SDK 仅 JSON-RPC 服务器入口，客户端由调用方自行封装
15. 命名硬约束（Rust 风格，禁 TS 风格）：代码标识符 snake_case，自有用户可见命名 kebab-case；dsh camelCase 插件配置键转 kebab-case（19.2 条 3），协议 wire 层保持逐字 1:1
16. 插件仅 dylib 与 wasm 两形态（2026-10-22 用户裁决）：第一方组件全部为 C-ABI dylib 工件（内核家族仅依赖 dougong-abi），wasm 仅承载第三方沙箱扩展；loader builtin 表在 fr 装配中从不使用；fr-config 为宿主直链库（非插件，先于装载存在）；宿主进程内面 = dougong 内核 + dougong-loader + fr-config + 宿主壳（CLI 解析/事件泵/入口分发）；跨边界载荷一律 Invoker 通道 JSON 字节，共享形状经 fr-wire 纯 serde 库按副本共享
17. 装配合并语义对齐 dsh 源码（2026-10-22 Q1-Q3 裁决）：按键覆盖（id/name 匹配器、逐键覆盖、config 整键替换、missed warn-skip、首次插入序）；`insert` 根级插入、不做 group；`!!js` 子集 = env `??` 默认链、相等比较（`==`/`===`）、平台三元、裸 env 值读取、字面量、profile-context 布尔（含 `!` 取反）
18. 装载文件布局（2026-10-22 Q1-Q5 裁决）：家目录 patch = `<FR_HOME>/fr.patch.yml`（对齐 dsh home 根）；profile 清单 = `<profile>/profile.yml`，bundles 仅引用宿主内置命名 bundle、未知名 skipped 非致命；profile 模板自动初始化纳入 M1（首用建清单+空白 patch，不覆盖既有；fr 模板 bundles 为空——入口默认 bundle 恒在层 1）；入口默认 bundle 为嵌入 YAML 常量走同一解析路径；M1 默认 bundle 为最小 headless 集（完整品牌映射抽取后置）
19. insert 行相对路径锚定对齐 dsh（2026-10-22 Q6 裁决）：装载期把各文件层 insert 行 name 以 `./`/`../` 开头者锚定到补丁文件目录转绝对（词法归一，不做符号链接解析）；入口内置 bundle 全为 slug 名不受影响；覆盖行 name 不锚定；无 `./`/`../` 前缀的含分隔符 name 保持字面路径
20. 配置 schema 框架（2026-10-22 Q7-Q10 裁决）：声明式描述树为单一真源（fr-schema：validate 与 to_json_schema 同源派生，子集外声明不可构造）；fr-schema 独立 crate，fr-config 依赖其做装配期校验（slug 查注册表、查无跳过、失败进 failures 不阻塞），插件工件静态链接做激活期再校验；dump-config-schema 产物为 JSON Schema 2020-12 文档；M1 框架以自造描述符钉测交付，真实 schema 逐插件 crate 落地时挂注册表
21. .env 分层机制（2026-10-22 Q11-Q14 裁决）：bootstrap 名单 = dsh 49 精确名逐字（DEEPSEEK_* 保留原名）+ FR_/XDG_/DYLD_/BASH_FUNC_ 前缀，大小写不敏感检查；失败语义五点对齐 dsh（违例终止 / 两文件原子先校验后应用 / 非 ENOENT 读错误警告跳层 / ENOENT 静默 / cwd==home 家层去重）；应用 = materialize（unsafe set_var 启动期单线程）+ 不可变环境快照双轨（快照消费方后置）；解析器 = fr-config 自实现对齐 Node util.parseEnv（否决 dotenvy 超集漂移）；fr-config 增 resolve_home（FR_HOME 空白未设 > ~/.fly-rafter，D0）
22. dump 数据面规格（2026-10-22 Q18-Q20 裁决）：dump-config-schema 输出扩展键 = `x-fr`；dump-config 输出 YAML 分层注释逐字节同型（`# ==` 分隔注释、`!!js` 逐字、前缀快照单次 applyEntryPatches）；`--default-only` 恢复诊断与 `from-default-profile` 出厂模板替换纳入规格（CLI 旗标宿主期落地，数据面先行）
23. dump base 锚点与离线工具口径（2026-10-22 Q23A/Q24A 裁决）：profile 布局增根文件 `fr.yml`（dsh `cordis.yml` 品牌映射），每次装载无条件重写，boot 与 dump 共用同参 base，错误三连落在该文件读/解析上；dump 离线工具 = dsh structural-trust 逐字移植——层文件 shape-only 解析（顶层 YAML 数组 + 每项映射即过，任意键保留、`!!js` raw），raw compose 完整移植 `applyEntryPatches`（group 递归索引、insert 带 id 指向 group、五条 dsh 警告文案原样、`%C` = JSON.stringify），boot 严格解析不动；fr 与 dsh 组合结果仅在合法 fr 文件上有定义，越格式文件 dump 仍可出树（dsh dump 同构诊断面）
24. `!!js` 方言结构感知保真（2026-10-22 Q25B 裁决）：`!!js` 归一化从行锚定正则改写升级为结构感知差分解析——raw 解析为字符串内容真值（serde_yaml_ng 对 `!!` 二级句柄 tag 一律静默丢弃，既证）、翻转解析为标签位置真值、剩余 `!!js` 以守卫 tag `!fr-js-position-guard` 检出识别位外结构值位 fail-closed（文案不变）；字符串内容中 tag 形文本逐字装载（19.2 条 12）；dump 输出侧同步废除内容行误翻——`!!js` 标签行照常双叹号、内容行 `!js` 逐字（双序列化行差分，异常回退正则），dump == boot 对任意字符串成立
25. dump-config-schema 文档体 = 公共骨架（2026-10-22 Q26B 裁决）：x-fr 五键与 entry 五态照载（决策 22），文档 `$defs` 取公共骨架、include/group carrier 面裁剪（19.2 条 13）；diagnostics stderr 格式勘误为 `fr: <level>: [<path>] <message>`（无 path 时 `fr: <level>: <message>`，dsh dump-config-schema.ts:44-46 实证 level 冒号后带空格、path 方括号前带空格）
26. dump 投影全脸与评审轮三项裁决（2026-10-23 Q27A/Q28A/Q29A）：configN 投影 = `to_json_schema` 全投影（每节点 null 接受 + 根与嵌套值位 `#/$defs/loaderExpression` anyOf 包裹；dsh projector.ts:90-97/100-122/426/447 实证，钉住文件 config0 形态逐位核符）；同名异 schema 投影按（名，声明身份 = `&Schema` 指针对应 dsh 节点身份）分裂为独立 configN，ambiguity 警告与 complete 门自此活化为真代码路径；「complete 为假退出码 1」场景退回 `pending_req_fr_config_complete_1`，宿主 CLI 切片落地时重绑（原绑定不含退出码验证，属虚假绑定）；呈确认三项未否决按成立——serde_json `preserve_order`（wire 对齐机制本体）、x-fr 五键序 `{profile, complete, entries, diagnostics, patchSchema}`、品牌映射字符串清单（决策 25 节所列）。validate 侧对显式 null 的接受口径（dsh Ajv 面行为）留待 fr boot 校验落地时对齐，本轮仅投影面。

27. dump CLI 流面（2026-10-23 Q30B 宿主切片裁决）：fr 启动器为子命令形态（`fr dump-config` / `fr dump-config-schema`），对齐 dsh apps/cli/src/args.ts 行为语义——子命令自首个无法识别参数起为 app 内参并整体拒收（`error: config dumps take no app arguments, got <逐参数 JSON 串列>`，`-h` 同罪）；参数校验错误族五文案逐字、均退出码 1；`--default-only` 旗标仅属 dump-config（对 dsh `--dump-default-config` 旗标名做 kebab 映射，互斥文案同步映射）；dsh 三旗标互斥报错在子命令形态无可触达调用、不移植；dsh dump 期 stdout→stderr 重定向（trusted module 防护）在 fr 静态注册表下结构性缺席（同决策 25 口径，非偏差）；dump-config 致命错误以单行 stderr 诊断 + 退出码 1 终止（dsh 未捕获 throw 的等价，消息为错误三连）；根调用 `-V/--version`（版本，exit 0）/ `-h/--help`（用法，exit 0）/ 其余（用法错误，exit 1）为 fr 自有 launcher 面；M1 期 dump 的入口包层恒为 headless（EntryKind 单变体），入口扩展（M2+）时再引入入口选择面。
28. 会话事件词表与记录通道（2026-10-23 Q33A/Q34A/Q35B/Q36A + 勘误 E1/E2，Phase 13 真源全读后裁决）：事件词表 = 激活期声明聚合（Q34A）——fr-session 内核类型静态 + 各插件 apply 期声明自有持久事件类型，聚合为读路径已知集，重复声明装配错误；descriptor 扩展键与装配配置两路否决（前者宿主 trait 不回透 descriptor、后者人工漂移风险）；plugin 记录通道 M1 实现（Q33A，ignorable 强制 + `plugin:` 语法 + 读回 API，M1 无调用方）；message projection 机制后置（Q35B，19.2 条 14）；ToolHistory 投影补遗 §7.4 并由 fr-session 交付（Q36A）；§7.1 勘误二处——turn/end reason 七变体（补 interrupted/forked + aborted 结构化 reason）与 user/message data 直载（E1/E2，dsh types.ts:202-233/310-331 源码实证，未否决按成立）。
29. 持久化恢复校验的知识范围与平台面（2026-10-23 Q39A/Q40B 切片 E 裁决）：Windows 写租约后置（Q39A，19.2 条 15——M1 仅 POSIX flock 侧，win32 命名信号量随 M1 平台门逐字移植）；恢复侧校验器知识范围（Q40B，否决"他插件知识不入 fr-session 核心"的推定）——dsh validateDeliveryAccepted（session-log-deepseek/delivery-accepted 专检，validation.ts:107-123 + relationships.ts 事件循环内消费）**逐字移植**进 fr-session v4 校验器（与 title-llm 源 kind 字面 'dsh-session-title-llm' 的逐字保留同口径：1:1 优先于知识归属洁癖，该类型经插件词表声明后校验即激活，与 dsh KNOWN 集行为同构）
30. 绑定审计修复与 EEXIST 采纳偏差（2026-10-23 审计簿 F1-F20 全落地 + F15 B 案裁决）：修复清单 F1-F20 全勾（审计簿 §九附验证证据；lifecycle 75 passed / 0 failed / 27 skipped）；F15 用户裁 B——[069] 场景保持「一致则采纳」原文，实现偏离 dsh 拒发语义改为幂等采纳（19.2 条 16），系本 PRD 首条经用户批准的行为性 1:1 偏差

31. 写侧 laxity 收口双偏差（2026-10-24 用户裁决 B 案）：turn/step 正数与 system/message 保护头两处「live 接受、flush 后开门即拒」的读写不对称改为写侧 admission 即拒（19.2 条 17/18；判据 = 切片 H 登记的 turn-0 laxity 与 2026-10-24 /code-review finding 7 合并呈裁）——早失败优于 flush 后不可恢复；镜像范围钉死为存储侧 positivity 两族与保护头规则，turn 链单调性等 dsh 同款其余不对称不扩入写侧
32. fr-schema validate null 口径收口与声明面构造纪律（2026-10-24 Q45A/Q46A/Q47A，/code-review 轮裁决）：validate 对显式 null 采纳与投影镜像的回退口径——决策 26 预留的「validate 侧对显式 null 的接受口径」就此收口，非必需节点（根/非必需子属性/数组项/dict 值）接受 null 视同省略走默认、必需位拒绝（镜像 `not:{type:'null'}`，dump $comment "a fallback on null/omission unless required rejects it first" 三方一致，dsh schemastery 省略即默认的同构对齐）；`Schema::Object` 属性名唯一以 `Properties` 构造期拒绝（validate 交集 vs 投影 last-wins 的分歧态不可构造）、`Schema::Number` 默认非有限以 `Finite` 构造期拒绝（`Value::from` 静默投影 null 的态不可构造），均 fail-closed 于声明构造期。三者皆 1:1 对齐或 fr 内部纪律，无 19.2 偏差；dsh 侧 dump 路径只挂接 schema 不引导校验行值（collect.ts:203-215），行值消解属 schemastery 运行时
33. 持久化句柄弃置纪律与 wire/条件子集两处对齐（2026-10-24 Q48A/Q49A/Q50A，/code-review 轮裁决）：JsonlSessionHandle 弃置即关闭——最后一份存活句柄（clone 共享 live_handles 计数）drop 时运行与 close() 同一 close 体（drain 路由缓冲 → 释放写租约 → tracker 声明回收），弃置句柄既不泄 worker 线程也不再钉住会话；backend/tracker 扫描面改直调 HandleInner 操作、from_inner 临时句柄形态废除，service 持自有句柄表承接 create/fork/resume 存活语义（"a live resume holds the claim" 自此真实成立，旧实现镜像机制寄生于泄漏的 tracker Arc 属缺陷依赖，已随本裁决拔除）；KnownMessage 各角色变体加 `#[serde(flatten)] extra` 保生产者附加键（dsh SessionEvent.data 为纯 TS 编译期类型、运行时无剥键，types.ts:494-505 实证，日志未知键无损往返 = 1:1 对齐；Message::Known 装 Box 系 clippy large_enum_variant 既定修法，fr 内部形态非协议面）；cond strict_eq 数字按 JS f64 值相等（dsh `!!js` 表达式即真 JS 语义，`1 === 1.0` 恒真、2^53 上精度损失属语义本体）。三者皆 1:1 对齐或 fr 内部纪律，无 19.2 偏差
34. patch 装载诊断文案逐字对齐与 from-default-profile 库层守卫（2026-10-24 Q51A/Q52A，/code-review fr-config 轮裁决）：boot 侧 patch 读取/解析诊断对齐 dsh parsePatchList 族逐字（app-boot index.ts:520-590）——读失败 `fr: failed to read patches|overlay <path>: <原因>`、解析失败 `fr: failed to parse <label> <path>: <原因>`、非序列 `fr: <label> <path> must be a top-level YAML array of loader patch entries`、非映射行 `fr: <label> entry <N> in <path> must be a mapping (a loader patch entry)`（N 1-based）；label 按层 patches（可选/家目录层与内嵌 bundle 资产，资产以 bundle 名充 file 位——dsh boot 读 bundle patch 文件实为 overlay 标签，fr 内嵌资产无文件身份且 boot/dump 两侧必须同文案，定性为不可达内部面）与 overlay（--patch 层），与 dump 侧既定约定一致；Error::Io/Profile/PatchParse 的 thiserror 包装前缀（config io error:/profile error:/patch parse error:）废除改裸输出（EnvBootstrap 先例——dsh 抛错文本即 stderr 整行，此前 dump 侧钉测 contains() 掩盖了双前缀），PatchLine 行包装保留（fr 自有校验面）；`--from-default-profile` 未伴随 profile 时 load_stack fail-closed 拒绝（`--from-default-profile requires --profile`，dsh resolveBoot 在 CLI 层先行拒绝故 dsh 无此库态，文案为 fr 自有面）；load_stack 参数收拢为 StackRequest（dsh prepareProfile options bag 同构，消 clippy too_many_arguments）；manifest 族文案偏离（dsh profile.ts:617/622/173/798，Q53）呈裁决待办本轮未动。皆 1:1 对齐或 fr 自有面，无 19.2 偏差
35. manifest 族诊断文案逐字对齐与两处登记偏差（2026-10-24 Q53A，/code-review fr-config 轮裁决）：清单读失败/非对象（dsh readProfileManifest profile.ts:617/622）与非法名（:173，`dsh:` 硬编码前缀品牌化为 `fr:`、JSON.stringify 引号经 json_quote 镜像）、未知 profile（:798 前段）四文案对齐 boot 侧，bin 参数沿 Q52A 通道穿入 read_profile_manifest；两处登记偏差见 19.2 条 19（补救命令后缀截除 + 清单解析错误引擎文案）；parse 错误行不做「裸抛改写」，fr 包装保留。无其他 19.2 新增
36. 基座升级 dougong 0.3.0 与 ABI v3 采纳（2026-10-25，用户令随 0.3.0 发版继续开发）：workspace 四依赖随发版升至 0.3.0（lockfile dougong/-abi/-dylib/-loader/-wasm 五件同步）；fr-session plugin_shell `setup` 导出签名升 v3 形（收 `*const HostExports`；vocabulary 壳无出站能力需求，指针不囤积——vtable 仅 setup 调用期有效，teardown 后调用属上游文档化 UB）；PRD 基座版本三处勘误 0.2.0→0.3.0，并把「git 依赖」措辞勘正为 crates.io 依赖（Phase 11 起实际机制即 crates.io 版本依赖，`[patch]` path 覆盖通道保留），intake QUALITY-9 条款同步。0.3.0 交付 ABI v3 出站通路（HostExports require/emit，即 Q44 备选 44-C「一等公民对外通路」的落地形态）与稳定性/性能/可观测性三轨道（默认全关零行为改变）；fr 侧出站织物架构（Q44 44-A/B/C 取舍，影响 agent-loop 形态与「循环插件 fiber」措辞治理）留 Phase 15 动工前集中呈报裁决，本轮不动 PRD 4.3/8.1。上游 changelog「既有面零回归」（in-process API/loader reconcile 语义/descriptor schema 不变），四关与合约门禁零回归（326 tests 基线逐位一致）。无 19.2 偏差
37. 三 provider 形态与命名裁决（2026-10-25 Q56A/Q57B/Q58，LLM 真源全读 wave 1+2 ≈11500 行后集中呈报）：Q56-A 维持三 crate 平切（fr-llm-deepseek/openai/anthropic），1:1 口径=行为与协议对齐、不镜像 dsh TS 包结构（dsh 真实形态=llm-deepseek 直连+llm-pi-ai 库背书多路由，openai/anthropic 无独立 adapter 包）；Q57-B openai/anthropic 第一天不内置模型 catalog、models 全手声明（偏离 dsh catalog 零配置→19.2 条 20）；Q58-1a attribution product='fly-rafter'、version=CARGO_PKG_VERSION、url='https://github.com/greatwallisme/fly-rafter'（同日用户给定，去 .git 后缀对齐 dsh attribution.ts:43 主页形态）；Q58-2 重放信封 kind：deepseek-messages 逐字（协议中立）、openai 族 'fr-openai'、anthropic 族 'fr-anthropic'（替代 dsh 'pi-ai'）、降级哨兵 'fr-foreign'（替代 'dsh-foreign'）——adapter 私有 durable 元数据值域=自有命名（'fr:' 前缀品牌化同判例），非协议偏差不入 19.2；Q58-3b Files 上传前缀 'dsh-' 逐字保留（同命名空间与 dsh 共享上传池、回收互通，用户裁决接受），upload-index 路径 <FR_HOME>/llm-deepseek/files-v3.json。Q59 于同日裁决 a：PRD 13.1 勘误对齐 dsh 真源（models.ts:75-92——responses 系在 compat 声明 supportsAdditionalTools 或 supportsToolSearch 时同为 addition-only，并非一律无），intake LLM-11 条款与场景同步修正，勘误属 PRD 与真源对齐非 19.2 偏差
38. 重试策略诊断文案逐字对齐（2026-10-25 Q60-A，fr-llm 切片评审轮）：resolveRetryPolicy/resolveBackoff 全部八条拒绝消息逐字同文 dsh retry-policy.ts:128-193——形 {path}.{field} must be ...，backoff 臂带 .backoff 路径中段（调用方传完整 path 前缀，对齐 dsh config.ts:500/327 调用形）；normal 臂校验顺序 maxRetries→retryableCodes→backoff 同 dsh 臂内顺序（原实现四处正文改写与缺失 .backoff 中段经 /code-review 发现后用户裁决 A 案对齐）；dsh mode 臂与 validateKeys unknown-key 臂由 fr 类型层/反序列化层承载，无运行时文本，非缺口非 19.2 偏差；钉测 diagnostics_pin_dsh_texts（七消息臂 + 两顺序断言）+ 既有测试 empty 句改 .retryableCodes 形态
39. fr-llm seam 边界读与 trait 形态三裁决（2026-10-25 Q61A/Q62B/Q63A，切片 2 批 B 收口）：Q61A `AssistantStreamRecord` 的 exact-keys 由 fr-wire serde `deny_unknown_fields` 在解析期承载（等价 dsh assistant-stream.ts:530-534 exactKeys；LLM 合约 Allowed 增列 crates/fr-wire/src/stream.rs 单文件，钉测 stream_record_rejects_unknown_keys）；Q62B `LlmAdapter` 的 list_models/resolve_model/prepare_call 三默认方法按 AFIT async 声明（签名形状对齐 dsh Promise 面；基类体立即解析同 dsh，真 I/O 在 dsh 亦不在三方法内而在 stream 路径与独立 discovery seam——llm-pi-ai 覆写皆本地读包 Promise 实证；代价=trait dyn 不兼容，runtime 注册表切片以泛型/装箱面承载，测试以 Waker::noop 最小执行器驱动）；Q63A Accumulator 对未知 chunk kind（`StreamChunk::Other`）落 raw record 无损保留（fr-wire merge-extensible 既有裁决的下游扩展语义，非 dsh 偏差不入 19.2）。三者无 19.2 偏差

40. 凭据文案设施适配与 sha2 依赖例外（2026-10-26 Q66-B/Q67-B，切片 3 收口）：Q66-B 凭据诊断三条文案由 dsh 的 credentials-service/web-Models-page 设施引用改为 fly-rafter configuration 自有措辞（19.2 条 21，错误码与触发语义逐字不变）；Q67-B upload-index 命名空间摘要 deepSeekFileScope 采纳 sha2 crate（0.10.9，lock 图中既有传递条目，增 fr-llm-deepseek 一条直接依赖边）——Q65-A「零新增外部 crate」姿态的首个记录例外，理由：SHA-256 为密码学原语，手写实现违反「依赖不得盲目手写、先搜 crates.io」附注，FIPS 向量钉测钉住行为（deep_seek_file_scope_pins_sha256，含尾部斜杠归一臂）。钉测齐后 upload-index 纯面在切片 3 内完整收口
41. 切片 4（fr-llm-deepseek 网络执行面）设施五裁决（2026-10-26 Q68-C/Q69-B/Q70-B/Q71-B/Q72-A）：Q68-C 切片顺序裁网络执行面（先于 openai/anthropic 两 provider crate）；Q69-B 生产 HTTP 载体 = ureq 3.5（默认 rustls）阻塞式客户端内置 fr-llm-deepseek——插件自有工作线程阻塞读 → channel → `Stream` 适配，SSE 增量读，Files multipart 手拼字节，idle watchdog 竞速 + read_timeout 兜底（对齐 dsh undici「abort 落在 in-flight read 上则丢弃错误」的同构行为，注释载明），零 tokio 进插件（:107 宿主层 tokio 不越界），dsh `fetch?: typeof fetch` 注入缝保留（钉测注入录制响应）；Q70-B dsh-timeout（util/timeout/src/index.ts 212 行）移植为独立 crate fr-timeout（TimeoutReason/clamp_timeout/deadline/idle_watchdog/timeout_of 同构，MAX_TIMER_DELAY_MS 2^31-1 与 '{code} after {n}ms' 文案逐字），4.5 布局增行（宿主无关库，各插件工件链接副本）；Q71-B request-image 归一化管线（attachment-local readRequestImageFile 全语义）随本切片实现于 fr-llm-deepseek（request_image.rs「未来归属 attachment crate」附注既判）——编解码设施 = image 0.25（解码 + JPEG 编码）+ libwebp-sys 高级 API（lossy WebP 梯，method=0 对齐 WEBP_ENCODING_EFFORT=0；webp 薄封装不暴露 method 故直用 -sys），IMAGE_ENCODING_QUALITIES [85,75,60]、REQUEST_IMAGE_TRANSFORM_VERSION 'request-image-v6' 与 descriptor 字段逐字；sharp(libvips) 与 image+libwebp 的像素级输出不逐字节同（编解码器内部实现差，同 libvips 版本漂移性质，不入 19.2），wire 可见面（mediaType 梯 alpha→webp/opaque→jpeg、尺寸、variantId 描述符、pass-through 判据、verify 语义、缓存布局与文案）逐字对齐；compression-limiter 不移植（JS 事件循环原生绑束设施，fr 阻塞线程面无对应问题，注释载明）；Q72-A request-extensions 全量移植（no-op 默认 + 字段碰撞/序列化失败降级/accept-after-2xx 三语义 + host 三条首现 warn 文案）。无 19.2 行为偏差；Q73-A（用户裁决）deepseek 适配器执行面的错误通道映射——dsh `generate()` 为 throw 路径（TIMEOUT/ABORTED/LlmError 透传/TRANSPORT 四臂，LlmRuntime catch 结算）而 fr `LlmAdapter::stream` 的 `Stream` 无错误通道（Q62B 既裁 trait 形状不可改）：执行面内部保留完整 `Result` 通道，`stream()` 包装在流终结前若持有错误则 emit `StreamChunk::Other({'type':'fr-error','message','code'})` 后终止——`'fr-error'` 属 adapter 私有值域（Q58-2 自有命名判例同构，非协议字段不入 19.2），runtime 注册表切片消费该记录映射为 throw 语义

42. 切片 5 批 0（fr-llm-openai）裁决（2026-10-26 Q74-B + D5–D14 + D10b/D10c，真源全读 ~6000 行 TS 后呈报）：Q74-B toolUpdate 合约勘误重写——fr-llm-openai 两协议均无 toolUpdate 能力声明，对齐 dsh hand-declared 真源（COMPLETIONS/RESPONSES_COMPAT_GATE 旗标双 withhold + detectCompat 恒 false → conversationUpdates 恒返回空；原 Q59-a 勘误引证 llm-pi-ai/src/stream.ts:202-227 有误，该段系 toStreamChunks error→finish 处理），合同「其余 provider 适配语义」行与「toolUpdate 能力差异」场景同步修订，基线折叠语义承载工具变更（工具全集每请求重发），延迟装载对 fr-llm-openai 不可用；fr-llm-anthropic 的 in-history 行不动（其真源读在彼切片）。批 0 推定追认：D5 api 值域仅 openai-completions/openai-responses（azure/codex 不入，dsh PROTOCOLS 表 :47-51 无）；D6 transport/websocket 配置键省略（pi-ai 对此二协议不读）；D7 cost 恒零（NO_COST 同构，catalog.ts:38）；D8 constrained-sampling/grammar tools 不移植（dsh 双重不可达：piTool 三字段剥离 context.ts:131-133 + supportsOpenAIGrammarTools withhold catalog.ts:271；strict mode 保留可配）；D9 discovery/login/settings-directory/registry 面全排除（dsh settings 生态，M1 headless 无此面）；D10 auth=env-only（api-key-env 命名可配、值仅来自进程环境；命名缺失 MISSING_CREDENTIAL 按 Q66-B 措辞判例；未命名无 key → pi-ai 'No API key for provider: X' 逐字；D10c=a 文件型密钥源不做）；D10b 路由形态=providers dict 多路由（dsh 真源同构，每 route 独立 api/baseURL/models/compat/retry-policy/api-key-env 全套 profile 键）；D11 pi SDK 层重试不移植（dsh 恒 maxRetries:0 单次网络尝试，adapter.ts:141-143 注释逐字「agent recovery layer owns visible attempts」；网络波动重试由 recovery 层按 providerRetryPolicy 承担，fr-llm retry_policy.rs 已实现，DEFAULT_RETRYABLE_CODES 含 TRANSPORT/TIMEOUT）；D12 重放信封结构逐字（pi-ai v2 blocks 三型签名：text/thinking/reasoning/tool-call）+ kind 'fr-openai'/'fr-foreign'（决策 37 既裁细化）；D13 User-Agent 单一 attribution（getPiUserAgent 被 dsh requestHeaders 覆盖既证）；D14 maxTokens 恒发送+context 钳制链移植（buildBaseOptions：contextWindow−estimate−4096 下限 1；estimate 3.5 chars/token、image 4800 chars、usage 加速路径）。真源勘误备案：fr-llm-openai 真源为双层（llm-pi-ai dsh 壳 4265 行 + pi-ai npm 包 1.1.0 协议本体 + dsh 补丁 73 行流中 parseStreamingJson 移除×6——工具参数仅 toolcall_end 解析），fr 移植面约 6000+ 行 TS；本批无 19.2 行为偏差（Q74-B 系对齐真源的合同勘误）

43. 切片 5 批 4 设施插件与文案三裁决（2026-10-27 Q76-B/Q77-A/Q78-A，openai 执行壳真源全读 + crates.io 实查后呈报）：第一原则「一切皆插件，不许过度耦合」重裁设施归属——Q77-A fr-net 设施插件契约自持（Fetch trait/HttpRequest/HttpResponse/TransportError/HttpMethod 归 fr-net rlib；ureq 3.5 生产后端全仓唯一站点归 fr-net，Q69-B 载体既裁不变），fr-llm-deepseek 机械改引（http.rs 拆家，真 socket 钉测随迁）；Q78-A fr-attachment 设施插件契约自持（AttachmentRead trait + RequestImageAttachment + request-image 归一化管线与 image/libwebp-sys 编解码栈从 fr-llm-deepseek 迁出归 fr-attachment，AttachmentError 随迁；切片 3 request_image.rs「未来归属 attachment crate」附注兑现），deepseek 改引契约；两 crate 均为 cdylib+rlib 插件形态（descriptor provide "net"/"attachments"；生产接线属 runtime-registry 切片既裁范围）；跨插件设施=独立插件 provide 服务 + 消费缝注入，禁共享库膨胀与 adapter 内嵌后端。Q76-B pi-ai 品牌诊断文案适配 fr-llm-openai 措辞（Q66-B 判例同构：错误码值如 PI_AI_ERROR 与触发语义逐字不变；19.2 条目随批 5 收口登记）。随裁决完成阻塞 I/O 架构复核：网络+文件面全阻塞、worker 线程承载（泵线程零阻塞立为后续切片不变式），tokio 不引入（工作负载低并发等待主导收益≈0；跨插件契约受 dylib C-ABI 与 wasm 零能力 WASI 形态强制为同步面；宿主事件泵 tokio 不越界）。crates.io openai SDK 实查备案：async-openai 0.42.2（tokio/reqwest 全家桶）与 Q69-B 不相容、无阻塞式 wire SDK 候选；openai npm SDK 7.19.0 仅作行为真源与钉测锚点（非代码移植，Q65-A/Q75 同法）

44. 切片 5 批 5 收口三裁决（2026-10-27 用户裁决 1A/2A/3 + 随附 wire 保真修正）：1A——convert.rs `tool_arguments` 文档从代码（失败臂→`{}` 空对象）：dsh 侧 ToolCall.arguments 恒已解析对象、raw-keep 与 `{}` 两态均不可观测（fr 自由度），`{}` 与 Q75-C 流式宽容解析面构成单一降级规则且守住 `function.arguments` 字段的对象类型契约；2A——provider 合约「采样参数透传 wire」场景 Then 勘误为按 provider 分述（deepseek 三者透传 stop→stop_sequences；fr-llm-openai 透传 temperature/max_tokens 并拒绝 stop UNSUPPORTED_OPTION——pi-ai StreamOptions 无 stop 键实证，原文「三者按协议字段透传」与真源相悖）；3——x-stainless-* 遥测头补齐对发（19.2 条 23：头族与条件集同形、值域=fr 自身事实）。随附修正：SDK 无条件发送 `Accept: application/json`（client.js:1206，流式请求亦然，服务端按 body stream 参数定响应面，无 text/event-stream 协商）——adapter 补发该头。批 4b 期间另逮两真 bug 随实现修正入档：settle.rs is_context_overflow 原硬编码 Error stop 面（done 路径 stop/length 溢出案 2/3 从不触发，修为按 settlement.stop 映射）；request deadline 起算点原在 POST 后（修为协议执行器入口起算）
45. 切片 6（fr-llm-anthropic）批 0 裁决（2026-10-27 用户裁决 A1/A2 通过 + D16-D24/C1 追认，D15 另裁）：A1 采样参数透传增 anthropic 臂——透传 temperature/max_tokens、拒绝 stop（UNSUPPORTED_OPTION，dsh 壳层 adapter.ts:360-362 对全部 pi-ai 协议统一拒绝）；A2 toolUpdate 勘误——fr-llm-anthropic 的 in-history 结构性不可达（supportsMidConvoSystemMessages+supportsMidConvoToolChanges 双 compat 在 ANTHROPIC_COMPAT_GATE catalog.ts:292-307 双 withhold=手声明路由不可配，dsh 可达性全靠 pi-ai 内置 catalog data/anthropic.json；fr 按 Q57-B 无 catalog），三 provider 一律基线折叠、延迟装载/双占位符（DeferredToolPlaceholder+__pi_deferred_placeholder__）/tool_addition·tool_removal wire 块/inline-tools beta 不实现（死臂注释载明真源）；D16 pi-ai provider-auth env 链（ANTHROPIC_AUTH_TOKEN→OAUTH_TOKEN→API_KEY→federation 五 env，catalog 路由专属）不移植，鉴权=api-key-env 单路缺省名 ANTHROPIC_API_KEY、无 key 报 'No API key for provider: anthropic' 逐字（D10 同构）；D17 github-copilot 分支不移植（双重不可达）；D18 retryProviderRequest=maxRetries 0 单次直通+signal aborted→'Request aborted' 映射（重试归 recovery 层，D11 同构）；D19 X-Stainless 头族对发（19.2 条 23 增 anthropic 臂：X-Stainless-Timeout 恒发秒截断缺省 '600' 与 openai 条件发系 SDK 真源差异；X-Stainless-Retry-Count 恒 0）；D20 会话亲和头恒不发（双 withhold+非 openrouter 默认 false），sessionId 无 wire 面；D21 cacheRetention 全语义移植（short 缺省/long→ttl '1h' 条件 supportsLongCacheRetention/none 不发，system+末 tool+末消息末块三点位）；D22 thinking 可达臂全移植（budget 链+adaptive=forceAdaptiveThinking offer+effort 五级 low..max+thinkingBudgets profile 键+off→disabled 条件 thinkingLevelMap.off!==null+interleaved-thinking beta+fine-grained beta 条件默认不发），不可达臂死臂注释（managed-effort/server-side-fallback/inline-tools）；D23 strict tools（supportsStrictTools offer 默认 false+11 关键字+minItems 0/1+format 白名单 10+legacy input_schema 归一）；D24 显式 anthropic-beta 头覆写路径保留；C1 协议无关件复制进 crate（slice 5 先例）+cdylib/rlib 双输出。批 0 真源备案：三层=dsh 壳+pi-ai anthropic-messages.ts 1639 行（sourcemap 提取）+@anthropic-ai/sdk 0.129.0（vendor sha256 dafba13…，无 dsh 补丁）；betas 为头非体（SDK resources/beta/messages/messages.ts:91/:126 转 anthropic-beta 头 CSV）；URL 恒 /v1/messages?beta=true；非 2xx 在 SDK fetch 层抛 APIError（'${status} ${error.message}' 文案族，Connection error./Request timed out./Request was aborted. 与 openai SDK 同文族）。D15 裁定（2026-10-27 同日用户裁决）=(a) 1:1 移植 OAuth stealth 值检测面——api-key-env 解出的 key 值含 'sk-ant-oat' 即自动切换全套 stealth（Bearer authToken、user-agent 'claude-cli/2.1.280'、x-app: 'cli'、system 首块恒插 'You are Claude Code, Anthropic's official CLI for Claude.'、工具名按 Claude Code 17 词表大小写归一（收发双向）、betas 追加 claude-code-20250219+oauth-2025-04-20），行为与 dsh 逐字对齐、provider 端可见面 1:1 不入 19.2（pi-ai anthropic-messages.ts:96-132/978-980/1013-1034/1167-1182 真源）
46. 切片 7（fr-agent-loop）批 0 五裁决 + B2 流消费（2026-10-27 Q79-A/Q80-B/Q81-A/Q82-A/Q83-A + Q84-B2，真源全读 agent-loop 2478 行 + core/agent 1656 行 + headless bundle 420 行 + dougong v3 契终核后呈报）：Q79-A 循环自持线程——fr-agent-loop 每会话一个 OS 线程跑自然阻塞控制流（判例 Q42A' fr-session worker / fr-llm adapter 工作线程），入站五入口（send/steer/inject/followup/cancel）= 宿主 call() 快速入队 + condvar 唤醒即返，出站 = v3 require（请求响应面）+ emit（事件面）；插件线程 teardown 返回前 join（v3 文档化 UB 纪律，join 不可超时 detach——线程在跑即 UB 窗口）。Q80-B+Q84-B2 流消费 = 通知 + 批量拉取——provider emit 极小通知 {session_id, generation_id}（乱序/重复/丢失皆无害，语义 = 该拉了，丢失由下次通知或步边界兜底补偿），循环线程非阻塞 require('llm','drain') 批量拉 provider 侧 per-generation FIFO 缓冲（次序由 provider 保证，绕开 emit 次序无承诺契约 dylib-plugin.md:174-176；背压天然：provider 缓冲即流量、循环拉取即消费）。全仓服务方法快路径不变量：服务方法 = 内存操作级快路径，一切慢工作（网络流/长 I/O）= 插件自有 worker 线程 + 通知/拉取——慢模型不阻塞循环线程（循环线程长等待只在自有 condvar 上，teardown 唤醒路径不经过 provider；卡流由 provider 内已实现的 idle watchdog + timeout-ms 自终局），防线 = 合约不变量 + 假 provider 永不返 chunk 的 teardown 即时收敛钉测 + 评审；on_event 处理器内禁 require 禁阻塞（锁序风险 + 占泵 worker）。Q81-A 本切片循环侧建消费端封装（fr-wire 编解码 + 类型），tools/system-prompt 以测试桩驱动，真 crate 随 Phase 14/15 装配对接。Q82-A PRD 8.1 fiber 措辞勘误（19.2 条 24）。Q83-A 切片序：切片 7 = fr-agent-loop、切片 8 = fr-system-prompt（含 scripts/extract-prompts 抽取脚本先行落地该片 + agent-instructions 域）。配套机制裁决：whenIdle 跨 ABI 重建 = agent/status 事件 + 查询型 require（阻塞等 idle 的 require 违反快路径不变量）；initiator 因果归因 = 载荷显式携带（dsh AsyncLocalStorage ambient 作用域面结构性消失，行为等价）

47. Phase 18（入口装配 headless）开工六裁决（2026-11-04 用户裁决 1A-6A，dsh headless 真源全读后集中呈报；调研底稿 .planning/2026-10-21-agent-spec-contracts-from-prd/research-phase18-dsh-headless.md 八节 341 行逐条引证）：1A isolate_realm——驱动线程挂 dougong isolate realm（fiber_realm 场景偿还物；dsh 对应面=cordis Fiber vendor/cordis/src/fiber.ts:184 + per-agent scope agent-loop/src/agent.ts:130 createScope；fr 驱动线程已存在，realm 挂载开工时先核 dougong loader 装配面 ~/project/dougong doc/research/dougong-design.md:79,106-107 后落码）；2A provider retry 执行者=独立 fr-llm-retry 插件（dsh llm-retry 独立插件 llm-retry/src/index.ts:194-256：挂 agent/request-error、持久 llm/retry+llm/retry-started 事件+投影状态、超限回落向循环抛错；策略所有权在 provider=llm/llm/src/retry-policy.ts:149-195，fr-llm retry_policy.rs 已有；plugin-first 判例 Q77-A/Q78-A）；3A working-directory=独立 fr-working-directory 插件（dsh session/working-directory 独立插件 base/cordis.patch.yml:166，注入文本逐字 "Current working directory: <JSON>." working-directory/src/index.ts:172-174 + 变更通知 :195-197；4.5 布局增行）；4A 启动失败诊断落盘面对齐 dsh=$FR_HOME/logs/startup-<时间>-<uuid>.log + stderr 单行摘要 + 退出码 1（dsh startup-diagnostics.ts:34-67 + bin.ts:43-47；18.1 增钉该面）；5A cmdline/appExit=宿主值注入形态（dsh 挂宿主值 cmdline/index.ts:84-89；dougong 等价面开工时按其契约核对后定案细节）；6A session-title 基准口径=对拍基准两侧禁用该行（19.1 增排除行；fr 不实现标题面）——本项随 2026-11-10 决策 50 标题族纳入实现而撤销：19.1 排除行已删、双行入列 M1 装配、golden 对拍升级含标题行（22e fixture 重生成）。均非 19.2 行为偏差（1A/2A/3A/5A 系 fr 结构落位，4A 系 1:1 增面，6A 系验收基准口径与范围排除）。另开工勘察事实项（非裁决）：各 crate cdylib 工件现状逐 crate 核 crate-type（M1 验收真实 dylib 装载）。

48. M4 SDK（fr-sdk）批 0 四裁决（2026-11-10 用户裁决 Q1A/Q2A/Q3A/Q4B，dsh packages/sdk 全读勘察后集中呈报；dsh checkout 0.2.1-rc.2）：Q1A maxTokensAsSuccess 装配默认采 dsh shipped sdk profile 语义——bundle sdk-entry 行 env 映射（FR_MAX_TOKENS_AS_SUCCESS unset→true、给定则 JSON.parse、非法值装配编译期拒绝；dsh 同构 bundle/sdk-app/cordis.patch.yml:21 env DSH_MAX_TOKENS_AS_SUCCESS，env 名按 FR_ 前缀规则转写；非法值拒绝判例 apps/cli/tests/profiles/sdk/keyless-smoke.e2e.ts:437），fr-schema rail 默认 false 不变（dsh server/src/index.ts:35-37 同构，约束手拼 composition）；Q2A serverInfo.version 恒发 CARGO_PKG_VERSION（归因原则同 19.2 条 23：fr 发自家版本事实，不冒充；dsh 恒字面量 '0.0.1' 系 pre-release 占位，协议无版本协商、客户端不校验——protocol/README.md:120）；Q3A 18.4 请求 id 归属勘误（正文已修）——`req_<uuid>` 系客户端 transport 生成（protocol/src/transport.ts:122），服务端义务=原样回显任意客户端 id；Q4B 勘察所得 dsh 源码级行为细则走 requirement 级全管线钉入 REQ-FR-SDK（wd get/set 惰性创建、initialize 就绪边界三拒、重叠 prompt 排队+并发创建去重合并、通知先于 session/wait 响应、resume 历史不补发、shutdown 竞速只退一次、图片无 attachment store 拒绝、未知事件类型信封透传、session.status 不归属 turn 结果+适配器已注册不重挂；dsh server.ts 锚全见 REQ-FR-SDK Source Trace）。另备案两条组合等价（非偏差）：dsh fallback 挂载（server.ts:170-173）在 fr=bundle llm-primary 行恒在的组合等价；dsh 无 cancel/审批应答 wire 面=fr 不新增（18.4 方法表即全集）。

49. M4 SDK（fr-sdk）批 1 三裁决（2026-11-10 用户裁决 Q1A/Q2A/Q3B，fr-sdk 实现前置勘察发现 spec Decision 行与 dsh 权威源码两处不符 + 一处 fr 载体缺口后集中呈报；dsh server.ts 五订阅/index.ts/transport.ts 已全读核verified）：Q1A listen 事件数勘误——Decision 行"四事件"改五事件 session/event、agent/error、agent/status、subagent/start、subagent/end（fr-wire 名；dsh server.ts 构造器五订阅 1:1，agent/error 为 wait 活 failure 语义所必需 server.ts:109-115）；session/created 不在 listen 列——subagent.started 改由 subagent/start 首边派生（fr-sdk 按 childId 去重，委派与 fork 同路径覆盖 plugin_shell.rs:273，等同 dsh created+header.parentSession 的 SDK 进程内覆盖面）；Q2A inject 列表勘误——"inject [agent, working-directory]"改全集 [agent, working-directory, attachments, llm, subagents]（dsh descriptor 只列两项系 cordis ctx.get 无声明强制 server.ts:52,175,245；dougong require 未声明即 STATUS_UNDECLARED，图片准入/路由预检/子孙探针三场景必需 attachments/llm/subagents）；Q3B subagent.started/finished 的 parentSessionId 载体=fr-subagent 生产端——subagent/start|end payload 增 fr-additive `parent` 字段（dsh scoped-carrier parent server.ts:129-147 的 wire 载体；Activation.parent_id 在四发射点均在手边 manager.rs:882,1197,1816,1915；fr-subagent requirement"载荷含"语言兼容加字段，无需改其需求），并同片落地创建边时序前移（submit_initial 的 START 发射移到初轮输入入队之前——dsh announce 先于初轮输入的确定性顺序 1:1；现状发射在 followup 之后，与子会话首事件存在调度竞速）；fr-sdk 按 childId 去重取首条 START 为 started 边、END 为 finished 边（每 child 恰一次）。选项 A（fr-sdk 经 session-persistence 窗口读 header.parentSession+正向缓存）已勘察并在席否决（用户明裁 B）。
50. 标题族纳入实现（2026-11-10 用户两批裁决：Phase 28 方向裁决追加「session-title,session-title-llm 要实现」+批 2 定稿 all-prompts 延后/golden 升级含标题行/条 21 文案维持）：19.1:650 排除行删除（本条）；19.2 条 45/47 回填（20 行装配+6A 撤销注记）；4.5 增三 crate 行 fr-session-title（服务插件）/fr-session-title-llm（纯库）/fr-session-title-first-prompt-llm（provider 插件）+ fr-schema/fr-timeout 既有缺口补行与例外集补全；intake 全管线 REQ-FR-SESSION-24；fr-wire 增 session-title 服务缝（kebab，fr-wire 判例）；词表 declare 激活 v4 预留两 kind（18f 判例）；服务四法（get/rename/refresh/register）seam 级全量、不新增入口 rename wire 面；触发=path 1 单路（session/event request/header 监听+route 匹配）——dsh onMainRequest（llm/stream 全局前置观测）唯一实载面=all-prompts 中途修订（dsh provider.spec.ts:449），fr all-prompts 延后（dsh 实验态同口径）故其缺席为既有裁决直接推论、19.2 条 47 6A 注记承载；消息源字面 'dsh-session-title-llm' 逐字（19.2 条 29 同款保留）；跨字段校验 fallback-max-bytes≤max-title-bytes 走激活期再校验（002/22d 判例）；golden 对拍升级含标题行（22e fixture 重生成）。
51. 投影激活拆分（2026-11-12 用户裁方案 A+Q1A/Q2B，Phase 30 环族清剿）：dougong 0.9.0 lane 根修后等待图正确拒绝的投影环族（sp 持锁 fold 转发 ↔ 各族 fold 端点回读 sp）唯一结构性终止=fold 调用永不从 sp 持锁态发起——`session-projections` 服务缝由独立插件激活 fr-session-projections provide（cdylib；冷读腿经 session-persistence persisted cold-read 读面，根配置单源，用户裁 Q1A），fr-session 退化为纯日志插件（仅 provide session-persistence、零跨实例 require）；六方法行为面与 wire 形状不变（REQ-FR-SESSION-23 场景继续钉住），注册族（presets/wd/token-meter/sandbox/tools-builtin/subagent）grant/require 按目标服务名寻址零改自动重定向（inject 序保证新激活先 committed）；fr-wire 常量真源与选择子号段不动；四 bundle 增行+host_boot 清单扩员；合同落点=独立需求组 REQ-FR-SESSION-PROJECTIONS（用户裁 Q2B；行为面仍归 REQ-FR-SESSION-23）；4.4 缝归属句+4.5 布局行随本条修订
52. TUI 思考显示切片两偏差（2026-11-12 用户裁 Q-B=a/Q-C=b，Phase 32/tui_bug.md；能力本体与视觉形态已入 18.2 思考显示段，均非偏差）：`/details` 仅实现 reasoning 臂——dsh runDetails（tui@7248b5ec8f index.ts:1161-1190）的全局工具卡可见性三态（`collapsed|expanded|hidden`）与无参选择器覆盖层（`showDetailsSelector`）不移植（fr Ctrl+O 为逐卡两态展开、PRD 18.2 已判给「展开最新工具卡」，全局三态状态面不存在）：可见性 token 与未知参数同按 dsh 未知参数文案逐字报错（`Unknown /details argument "collapsed". Usage: /details [collapsed|expanded|hidden] [reasoning [on|off]]`）；`/details` 无参降级为当前思考显隐状态 notice（fr 自有文案；dsh 打开选择器覆盖层）。帮助面板增 `/details` reasoning 提示行（fr 自有文案；dsh 帮助面为「命令列表+键位」双段、无此行）。用户裁决 2026-11-12（四问集中呈裁 Q-A=a/Q-B=a/Q-C=b/Q-D=a）。
53. session-title provider 关闭窗零宽（2026-11-11 裁决，Phase 28b 标题族；2026-11-13 review P0-1 补登记入册）：dsh 标题 provider 的 closing window（首个 disposal 开始后允许新 provider 注册、closing provider 的迟到结果永不提交）在 fr 载体折叠为零宽——provider 消失即传输失败，disposal 即服务终态（`session-title service disposed` 拒绝一切后续注册），「disposal 开始后允许新注册」条款在 fr 无可观察状态；「迟到结果拒绝」由 supersede 场景的既有钉测承载（`supersession_cancels_and_refuses_stale_results`）。合同场景「provider 单槽注册」保持 pending 直至 mid-run provider 替换机制存在；可观察子集（重复注册拒绝矩阵+disposed 拒绝）由 `provider_registration_is_single_slot` 钉住。
54. credentials-local pre-release flat 布局迁移不实现（2026-11-14 36f 用户裁 Q4a）：dsh credentials-local 的 flat→version:1 就地迁移路径（credentials-local/src/index.ts:245-269,813-832）只因 dsh 发布过 flat 布局的 pre-release 文档；fr 从无 credentials 文档史，该路径落地即不可表示的死代码。version:1 布局为本片唯一文档面；pre-release flat 文档按「无 version 键」响亮拒绝（dsh 同款拒绝文案保留）。
55. lsp 域三包落位与 abort 探针（2026-11-14 36g 用户六裁 Q1a/Q2c/Q3a/Q4a/Q5/Q6）：①工具由独立插件 fr-tool-lsp 承载（Q93-A「fr-tools-builtin 单插件 provide 全部域服务+注册全部工具」在 lsp 域变更——工具行与 `tool-lsp` 配置组迁出 builtin namespace，dsh `tool-lsp` 自有插件包的 1:1 对位）；②fr 在 tools 面增设只读 `abort-state`（`METHOD_ABORT_STATE = 20`，`{token}` → `{aborted, timeout_code?}`）——dsh 的取消状态是进程内 `exec.signal`，wire-body 工具无法观察，这是 fr 增设面；③fr-lsp-stdio 的 inject 增 `tools`（探针载体；dsh inject 为 `[fs,lsp,subprocess]`）；④lsp 服务（fr-lsp）与提供者（fr-lsp-stdio）随 ABI v8 所有权面接线（`caller_activation` 取 owner、`watch` 释放、`activation_alive` 惰性兜底）；⑤三行全休眠：headless/tui/acp/sdk 四 bundle 不挂（servers 必填非空使默认 bundle 结构性不可装，dsh shipped 面同态），启用经部署 patch。

56. 单帧解压输出上限（2026-11-17 用户裁决，偏离 dsh）：dsh 的 `decompressZstdFrame`（`zstdDecompressAsync`）对解压输出无上限，fr 增设 `MAX_FRAME_PLAINTEXT_BYTES`（256 MiB）并在解码过程中即拒超限帧（`decompress_zstd_frame` 改流式累加 + 每块检查，不再走一次分配全文的 `decode_all`）。理由：会话日志位于共享或可写的 sessions 根下，属不可信输入；几百 KiB 的 Zstandard 即可膨胀到数 GiB，无上限时冷读与 `list()`/`stat()` 头帧扫描会以分配中止进程而不是有界拒绝。上限远高于真实帧——写入侧每帧 = 一个头或一个 durable append 批次，超过该值已意味着敌意或损坏工件。忠实于 dsh 行为不等于复制其无界解压这一缺点。
57. runner 失败分类的结构化证据门控（2026-11-19 用户裁决「加门控」，偏离 dsh）：dsh `classifyRunnerFailure`（`packages/sandbox/sandbox/src/diagnostics.ts:65-87`）对 bwrap/seatbelt 用 signature-only 规则（`allowedExitCodes` 缺省，注释说明这两个 launcher 的公开契约不保留失败码），非零退出 + stderr 任一行的签名子串即判「runner 未启动」。后果是安全方向的：被沙箱包裹的命令自己打印 `bwrap: ` 前缀行并退出非零时，fr/dsh 会把「命令失败」升级成 `sandbox_unavailable`，而该文案建议操作员放宽到 `danger-full-access`。fr 的偏离分两层：（1）`RunnerFailureRule.leading_line_only`（bwrap、seatbelt 两条无 exit 门的规则为 true；带 exit 码门的 landlock(125)/windows-acl(127) 不受影响）要求匹配行是 stderr 首条非空行；（2）更关键的结构化证据 `stdout_empty`——runner 把调用方 argv 包在 `--` 之后，launcher 在 exec 前失败时被包裹命令根本不运行、stdout 必空。纯签名文本无法区分「launcher 写的行」与「命令写的同一行」，单行 stderr 的歧义只能靠这条结构事实消解。**已知残余**：fr-ptc 的程序路径不收集子进程 stdout（协议走控制通道），故该路径只有首行门控、无 stdout 证据；该残余与 shell 路径的偏离同入本条登记。钉测 `a_signature_only_rule_needs_an_empty_stdout_witness`（fr-sandbox）。
58. TUI answerer 等待预算（2026-11-19 裁决，偏离 dsh）：dsh 的 answerer 面是 `AbortSignal` 竞速（`user-approval` 的 `req.signal`），signal abort 才返回 `'unavailable'`，无固定时限；fr 的 `tui-interaction` answerer 原实现是无超时无取消的 `rx.recv()`（审核 entries P1-2），在「UI 线程已退出」「UI 卡死在 draw」两形态下永久悬挂调用方线程且持有 dougong 实例锁。fr 修法为三层有界等待：`stop` 存活闸（teardown/UI 退出立即 fail-closed delegate）、200ms `recv_timeout` 切片、600s 总预算兜底（`interaction_wait_budget` 可注入）。**偏离与残余**：固定 600s 上限截断了「等用户慢慢作答」的合法长思考——人类决策超过 10 分钟时 answerer 回 delegate（审批链上 delegate 即交回上层 fail-closed 路径，不授予）；dsh 无此上限但有 signal 取消。fr 的 TUI answerer 不新增 wire cancel 方法：answerer 的 `extern "C"` 调用持实例锁，外部 `CANCEL` 再进同一实例会自锁；由 UI 线程在 `turn/end`、`agent/error`、切会话、teardown 时向已 park 的 reply lane 直接回 fail-closed delegate（`{"answer":"delegate"}` / `{"delegate":true}`）是唯一无环的取消载体。600s 预算只保留为「UI 存活但无事件」的最后兜底；非 TUI answerer 的通用 wire cancel 仍归 M10 跨入口切片。钉测：`a_stopped_ui_answers_the_approval_delegate_within_a_bounded_time` / `a_stopped_ui_answers_the_question_delegate_within_a_bounded_time` / `an_elapsed_wait_budget_answers_the_fail_closed_delegate`（fr-tui）。
59. workspace-changes 域（W5-g，2026-11-26 用户裁决②「deliverables 实现真服务」）：新建 fr-changes 插件（dsh `@deepseek-ai/dsh-workspace-changes` 逐源移植：paths/numstat/capture/compare/git/recorder 六模块 + dsh Config 五帽）。**（1）装配行补行**：附录 v3 §9.1 行表无 workspace-changes 行，本条目补登——fr-changes 只挂 web bundle（与 dsh workspace-changes 仅挂 web-app bundle 同形），provide `workspaceChanges`，inject `session-persistence`，descriptor listen `session/event` + `session/disposed`。**（2）capture 通道=wire 同步 require 对位**（2026-11-26 用户裁决，方案 A）：dsh 的 `fs/write-intent`/`fs/edit-intent` prepend 瀑布 listener 在**实际写盘之前**同步捕获 before 快照（真源 `tool-fs/src/write.ts:121-124` + `workspace-changes/src/index.ts:170-176`：瀑布内 `await next()` 取 intent 后 capture，瀑布 resolve 完才 `writeText`）；fr 无跨插件瀑布（Q101′A），改为工具侧写前同步 `require('workspaceChanges', CAPTURE_BEFORE, {sessionId,targetKey})`——fr-tools-builtin 的 write/edit/str_replace 三条写路径在 intent 决定后、`write_text` 前调用，fr-changes 完成 before 捕获后应答，工具体才写盘（时序 1:1）。能力经 D31 grant（fr-changes setup 授予 `builtin-tools` 与 `webApi`），两消费者**不声明**静态 inject（headless/acp/sdk bundle 无 fr-changes，静态边会令全树 Pending）；require 失败/缺席=照常写（dsh 无该插件时同形）。**（3）捕获失败不阻断工具调用**：dsh 瀑布 listener throw 会失败该工具调用；fr 的 capture-before require 失败一律 advisory（观察面不设门）——这是有意的容错差异，防止诊断插件故障阻断写操作。**（4）turn-stopping 时位**：dsh 在 `agent/turn-stopping`（turn/end 提交前）记录 summary；fr 的 fr-agent-loop `serial_turn_stopping` 只有进程内 listener 面、无内核 bus 镜像，fr-changes 改在 `session/event` 的 `turn/end` 上记录——summary 内容语义 1:1，workspace/changes 事件的公告时序从 turn/end 前变为 turn/end 后（可见偏差，登记于此）。**（5）tools/pre-execute actor 映射不移植**：dsh 用 `tools/pre-execute` 的 exec→recorder WeakMap 反查捕获目标；fr 的 fs 工具体直接携带 sessionId（`agent` 参数），映射结构性消失。**（6）compare 引擎与 timeout**：dsh 用 jsdiff `structuredPatch`（context=3 + timeout→coarse 全替换）；fr 用成熟 `similar` crate（Myers diff + grouped_ops(3)），`coarse` 只在「两侧无公共行」时置位（阻塞引擎无法诚实实现 jsdiff 的墙钟超时竞速；无公共行的结果与 jsdiff coarse hunk 逐字同形）。**（7）deliverables 真路由**：`/api/changes.summary` 与 `/api/changes.diff` 从 W1-d 缺省 404 升级为真值（require `workspaceChanges`，#[summary] 剥 cwd/snapshot 五字段投影、#[diff] 原样比较文档，均 `cache-control: no-store`，404 文案分流「Change summary unavailable.」/「Change comparison unavailable.」）；`present.open`/`changes.open` 的 409 桌面臂保留（fr 无桌面打开器）。**（8）macOS xcode stub 探测不移植**：dsh `resolveGit` 的 darwin `/usr/bin/git` stub 分支是 darwin-only 死代码（fr Linux 部署面），落为 dead-arm 注释。**（9）git 面直连**：dsh GitRunner 走 `ctx.subprocess`；fr-changes 直接驱动 `fr-shell` subprocess seam（`fr-mcp-core`/`fr-ptc` direct-rlib 判例，绕开 wire 的无谓 tool_call 字段），命令语义（scrubbed env GIT_CONFIG_COUNT/GIT_TERMINAL_PROMPT/GIT_OPTIONAL_LOCKS/LC_ALL、私有 object store、`add --all --ignore-errors`、`diff-tree -M --numstat -z`）逐源保留。
60. 投影注册协议的 owner 侧 view 端点（W5-e-2，2026-11-26 用户裁决 B 案「根修」）：dsh 的 `ProjectionDefinition.wire.view` 在注册插件内执行，`snapshot()`/`cachedSnapshot()`/change feed 三处都用它产出客户端值，且**无 `wire` 声明的单元对客户端不可见**；fr 此前只有一张中央裁剪表（`fr-wire::delivery_view::client_view_of`，仅 `plan`/`goal` 两键），其余已注册投影把**内部 fold 状态**直发浏览器（`subagentCatalog` 的 chunked-list、`subagent` 身份对象、`tokenUsage` 的 `last` 槽、`permissions` 的 knob、以及 `turnBoundary`/`titleInput`/`sandboxMode` 三个本应不可见的键）。**（1）协议形态**：`session-projections#METHOD_REGISTER` 增可选 `view: {service, method}`（与 `fold` 同形的端点引用），缺失即声明 host-only 单元；`METHOD_VIEW` 逐行调 owner 的 view，应答缺 `value` 键等价于 dsh `viewSchema.parse` 抛错（省略该行且不计入 `asOfSeq`）。**（2）共享键的一致声明**：同 key 两个注册方的 view 声明不同即拒绝共享——否则交付形状随激活顺序漂移。**（3）push 不回调 owner（结构差异，登记于此）**：dsh 的 `apply` 在 registrant 内同步算 view；fr 的 relay 若在 `serve_update` 期间回调 pusher 会构成 owner → relay → owner 跨实例环（dougong 等待图确定性报 `reentrancy_cycle`，设计文档 D-V3-3 2026-10-25 修正），故 push 载荷新增可选 `view` 字段由 registrant 携带自算 wire 值，relay 原样发布、缺失即不发帧。可观察语义一致（dsh 的 view 同样只在 registrant 内执行），差异仅在值随 push 携带而非回调。**（4）中央表废除**：`fr-wire::delivery_view` 删除；web-api `view_rows` 与 gateway `projection_changed` 原样透传 relay 的 wire 值（二次裁剪会把已裁的 `{active,pending}` 当 host 形再裁一次，实测令 `pending` 恒 false）。**（5）九处 owner 端点**：fr-tools-builtin 921-924、fr-subagent 921-924、fr-token-meter 7-9、fr-session-title 1707、fr-permission-presets 4、fr-working-directory 907、fr-agent-loop 20；`turnBoundary`/`titleInput`/`sandboxMode` 三个 dsh 无 wire 的键不注册（此前会被直发）。
61. Web 子代理读面的三处对位取舍（W5-e-2）：**（1）`session.list` 列子会话**：dsh `ApiSessionList.list` 只跳过无 `cwd` 的记录（子会话照列），浏览器用 `sessionVisible` 隐藏；fr 此前在适配器侧过滤 `origin=subagent`，导致侧栏无法解析子会话的父标题、也无法把子会话作为可寻址会话——现对齐 dsh。**（2）`catalog-diagnostic` 单臂**：dsh 的 `validateAddress` 分 `corrupt`（身份为 null）与 `unsupported`（身份 seq < inheritedEventCount）两因；fr 的 `subagent` 身份投影不携带 inheritedEventCount，且该区分只在 fork 继承子会话时有意义，故本实现只答 `corrupt`，不修改身份投影形状（避免为一条诊断臂扩数据）。**（3）父会话离线臂不实现**：dsh `SubagentReadOnlyComposer` 的 `parent-unavailable` 依据宿主 summary 的 `subagent.parentAvailable`，fr 无该字段；按「不猜」纪律只实现 `one-shot` 与 `unknown`（身份为 null）两臂，离线臂留空而不是用启发式推断。**（4）目录树单层**：dsh 逐级请求各会话自己的 catalogue（递归展开）；fr 一次投影一个会话，树按已持有会话的 catalogue 渲染单层，子级展开走「选中该子会话再读它的 catalogue」，不另设逐级请求面。**（5）前端几何**：谱系面以新 stylesheet `web/src/styles/subagent.css` 承载 dsh `SubagentHeaderLineage.module.css` 的 331 行（模块类名到语义类名 1:1，`.menu`→`.saMenu` 等以免与样本 `roster.css` 的同名规则相撞），只读 composer 复用样本既有 `.subagentComposer`/`.subagentBadge`。
62. 投影 view 端点的读放大特性（W5-e-2 code-review F4，登记为可接受性能特性而非缺陷）：`METHOD_VIEW` 现在对每个 `ver` 匹配、且声明了 view 的单元各调一次 owner 端点，因此 `session.control` 的 baseline 与 `session.projections` 读在长会话列表上是「会话数 × 单元数」的同步跨插件链，整条链在 relay 的实例锁内串行。dsh 的 `snapshot()` 在同一进程内直接调 `wire.view`，无跨边界的每次调用开销；fr 的跨 dylib 边界把该开销显性化。**已做的收敛**：单个端点失败只丢该键（不失败整次读——见 code-review F2 修复），所以一个 owner 的瞬时不可用不会放大成全站投影不可用。**未做的优化**（记录备查，非本片范围）：基线读可改为「按会话批量一次调用」或「owner 侧预计算并随 push 缓存 wire 值」，两者都会改变 relay 的协议形态，留作后续性能切片的候选。判据：当前实测（web_entry / 全量四关）未见可观察退化，故按特性登记而非降级实现。
63. Web 反馈面的分类词表取 dsh 7 类 durable id（W5-e-3，2026-11-26 用户裁决）：原样本页（已删除）的反馈弹窗用 6 个示意标签（回答不准确/遗漏上下文/工具使用不当/过度冗长/风格不符/其它），而 `messageFeedback.put` / `sessionFeedback.record` 的 `category` 字段只接受 dsh `FeedbackCategory` 的 7 个 durable id（`task-result`/`instruction-following`/`product-interaction`/`service-stability`/`resource-cost`/`security-privacy-permission`/`other`）。6 个示意标签无法单射到 7 个 id（如「回答不准确」与「遗漏上下文」都属任务结果域而「过度冗长」属资源使用域），任何映射都是自造且有损。**裁决**：chip 用 dsh 7 类真实词表与 zh 字典原文（任务结果 / 指令理解与遵循 / 产品功能与交互 / 稳定性和速度 / 资源使用与费用 / 安全隐私与权限 / 其他），几何仍沿用样本 `fbDialog`/`fbCategories`/`fbChip` 逐值；样本的 6 标签视为占位示意，不作可提交词表。这是组件真源（现行 = 真机 dsh 参照 `doc/dsh-web-reference/`）与 wire 真源（dsh durable 词表）冲突时 wire 胜出的判例。
64. `messageFeedback.put` 的 `ifVersion` wire 声明与冷写臂根修（W5-e-3，结构差异）：dsh 的 `MessageFeedbackPutRequest.ifVersion` 类型是 `MessageFeedbackVersion | null`（必需字段，首写传 `null` 表示「尚无项」）。fr-schema 的 `Schema` 九种形态没有任何一种能表达 `string | null`（`Union` 的 alternatives 各自不支持 null 作为合法值——`validate_value` 对非 required 节点提前 return，但 required union member 的 null 会逐 alternative 失败）。**落地**：descriptor 把该字段声明为 `any` kind + `required: true`，由 roster 适配器的 `version_is_legal` 执行精确的 `null | 非空字符串` 闸（缺失 / 数字 / 空串拒绝并点名字段）；这与 `address`/`content`/`turnWindow` 等嵌套参数「网关只查 kind，适配器自校验」的既有判例同构。**根修的缺陷**：修复前三层（descriptor 的 string kind、adapter 的 `missing_fields` 要求非空字符串、engine 的 `optional_str`）联合把显式 `null` 打回 `gateway/bad-request: messageFeedback call requires non-empty string fields: ifVersion`（探针实测），导致反馈面的第一个 👍 永远失败。`delete` 的 `ifVersion` 是裸 `MessageFeedbackVersion`（dsh types.ts），保持字符串必需、不接受 null。engine 不改：`Option<&str>` 的 `None` 折叠与 dsh `request.ifVersion !== (existing?.version ?? null)` 同构。
65. 交付物卡的两处载体缺席（W5-e-3，结构 N-A）：**(1) 打开臂**：dsh 的 `PresentedFileCard` 主操作是「在侧边栏预览」（`openFile`）加一个原生打开菜单（`/api/present.open` / `/api/changes.open`）。fr 无右栏预览载体（前端无 sidebar-right 面板），且 `/api/present.open` 结构性返回 `409 Host desktop unavailable.`（PRD 19.2 条 59(7)，无桌面打开器）。**裁决**（2026-11-26 用户）：保留样本的「打开」按钮，点击走 `/api/present.open`，把后端的 409 拒绝文本经 toast 如实呈现；不伪造成功，也不实现无载体的「侧边栏预览」文案。**(2) 差异查看**：`ChangedFiles` 的行点击打开右栏 `changes-review` tab（`/api/changes.diff`），该 tab 类型无右栏载体，本片不实现——`/api/changes.diff` 后端路由仍在（真值），前端查看器与 review tab 登记为后续切片（随右栏载体）。两处都属「能力缺席如实呈现」而非降级实现。
66. 附件准入上限的暴露形态差异（W6-a，结构 N-A）：dsh 把附件准入上限建模为一个 `imageLimits` 会话投影（`api/session-controller/src/list.ts:93-104`：`init: () => null` + `wire.view: () => attachments.imageLimits`），前端 `InputBar` 读该投影做提交前准入。fr 无法用投影实现：投影 relay 在持有自身实例锁时调用 unit 的 view 端点，而 `fr-web-api` 自身要调用 relay（`session.projections`），`webApi` 自持 view 会闭合 `webApi → relay → webApi` 成 dougong `reentrancy_cycle`（本片真实装载探点实测命中：`cross-instance require chain would deadlock`）。把 view 挪去 `attachments` 需新增 `attachments` 授权 relay 的 D31 边，而 `fr-attachment` 是 manifest 恒挂行、四个入口 bundle 全部活跃，为一个 web 面改全局装配不成立。**裁决**（2026-11-26）：同一六键文档（`{maxImageBytes,maxImagesPerMessage,maxMessageImageBytes,maxImagePixels,maxImageDimension,mediaTypes}`）由 unary 面 `fileUploads.limits{}` 暴露，`fr-web-api` 逐字转发 `attachments#image-limits`；前端改读该面做提交前准入。可观察值完全一致（同一 `fr-attachment` 快照），差异仅「投影推送 vs unary 读」的传输形态。另记：准入上限读不到时（`gateway/internal`）前端不做本地拦截——后端仍 fail-closed 拒绝超限 prompt，按猜测的天花板拒绝用户的文件比放行更糟；与 dsh `imageLimits !== undefined` 守卫同义。
67. 附件上传的两处载体形态差异（W6-a，结构 N-A）：**(1) 无 Worker 分载**：dsh 的二进制上传臂经 Web Worker + `XMLHttpRequest` 取得 `onprogress`（`client/file-upload/src/client/runtime.ts:225-290`），主线程不承担传输；fr 的 `scripts/check-web.sh` 门是 node-only（无 Worker / DOM），本片把传输抽成注入式 `post` 接缝（dsh `FileUploadTransport` 同形），生产实现走主线程 `fetch`。可观察契约不变（一次 POST、一个 HTTP-200 JSON 信封），差异仅在「进度事件来源与线程分工」：`fetch` 不上报请求体进度，`onProgress` 由调用方按已消费字节自报。**(2) 目录拖入**：dsh 桌面端可展开目录（`attachment.directoryDesktopOnly` 只在桌面可达）；fr 浏览器侧按同一文案拒并跳过该 drop member，不做静默展开。

68. `/export` 命令的挂载形态差异（W6-b，结构 N-A）：dsh 的 `/export` 是独立插件 `@deepseek-ai/dsh-session-log-export`，只挂 web-app bundle（`packages/bundle/web-app/cordis.patch.yml:76`），TUI 无此命令。fr 的 `fr-commands` 同时挂 tui+web 两个 bundle，故本片以配置开关 `web-commands`（默认 false，web 行置 true）控制 `export` 内置是否注册：可观察面与 dsh 逐字（web 的 `commands.list` 含 export、TUI 不含），差异仅在「独立插件 + bundle 挂载」vs「同 crate + 配置开关」。另：dsh 的前端靠 client-local `command/executed` 事件触发下载；fr 的 `commands.execute` 是 unary 应答且已带 `commandId`+`result`，浏览器由自己的请求判定，不新增事件面。

69. `/model` 贡献项与 `modelSelection` 投影的 fr 落位（W6-b）：**(1) 形态**：`/model` 在 dsh 是 client contribution（`ui-model-selection` 的 popupSelect，非 host command），fr 同形——它是前端贡献项，`commands.list` 不含 model，选中走 `session.modelCatalog` + `session.selectModel`。**(2) 投影 owner**：dsh 的 `modelSelection` 投影（key=`modelSelection`、stateVersion=2、`apply` 认 `model/selection` 与 `request/header`、view=`{lastUsed,next}`）注册在 `api/session-controller`；fr 落在 `fr-agent-loop`（它已 inject `session-projections`，沿 W5-e-2 的 owner 自持视图端点判例，不开 reentrancy 环），`model/selection` 类型名加入 `fr-wire` 词汇、由 setup 的 ensure 声明，事件由 `fr-web-api` 的 `selectModel` 成功后追加（append 失败不撤销已生效的 live 选择，与 dsh 警告并保留一致）。**(3) 输入面**：dsh 的斜杠/引用菜单在 contenteditable 上（多行）；fr 的 composer 是单行 `<input>`（W1-e-3 既定），触发检测只用 caret 偏移与 `selectionStart`，多行草稿为既有差异（非本片引入）。

70. `@` 引用无 chip 渲染（W6-b，结构 N-A）：dsh 的 `conversation.user.text.node` slot 把已插入的 `@path` 引用渲染成 chip（`ui-reference/FileReference.tsx`），并提供点击预览。fr 无 user-text 节点体系，本片只实现「插入 mention 文本」与「model 序列化恒等」（dsh `codec: {clipboardText: ref => ref, serialize: ref => Promise.resolve(ref)}`），不实现 chip 渲染与点击预览。生成器与传输语义（两路并行候选、drill/settle、引号路径、面包屑）逐字对位。

71. 会话 fork 的 `allowMigration` 臂结构性不可达（W6-c，结构 N-A）：dsh 的 `SessionForkRequest.allowMigration`（`api/session-controller/src/index.ts:442-456`）在源会话未驻留且持久化状态为 `migration-required` 时答 `session/migration-required`，提示调用方先打开源会话完成格式迁移。fr 的 `fr-session` 是 v4-only 工件（PRD 19.1 排除 v0–v3 迁移链，`PERSISTED_LIST` 不携带 `formatStatus`），没有任何可迁移状态，故该臂不可达：descriptor 保留声明以对齐 wire 形，但适配器**不伪造** `session/migration-required`。前端对应的 `forkRequiresOpen` 通知与「打开原会话」动作同为结构性死臂（用户可见面在 fr 永不出现），按「不猜」纪律保留客户端对既有通知形状的构造能力但不主动触发。

72. workspace 挂靠的 wire 面新增（W6-c，结构差异）：dsh 的 `Workspace.attachSession` 是进程内对象方法（session controller 建子会话后直接调用），不在附录 §11.4 的十个 workspace Remote 方法表里。fr 的 `fr-web-api` 与 `fr-workspace` 分属不同插件，跨插件调用必须开 wire 面：新增 `workspace#METHOD_ATTACH_SESSION = 14`（既有 selector 带 0–13，14 为下一空位），载荷 `{workspaceId, sessionId}` → `{workspace}`，幂等转发到既有 `Registry::attach_session`。祖先回溯亦为 fr 载体差异：dsh 经 `sessionQuery.traceSession(id)` 取祖先链；fr 的 `session-query#observe` 只答单会话，故沿 `PERSISTED_LIST` 的 `header.parentSession` 向上走（`MAX_ANCESTOR_WALK = 8`，与子代理递归上限一致），仅在源 `origin === 'subagent'` 时回溯（dsh `forkWorkspace` 对非子代理源原样返回直接查找结果）。

73. 归档确认对话框不实现（W6-c，结构 N-A）：dsh 的「停止并归档」确认对话框（`ui-workspace/session-actions/ArchiveSession.tsx` 的 `SessionArchiveConfirmDialog`）依据 `workspace/session-active` 拒绝携带的 `details.activity` 清单，让用户在停止运行中工作前确认。fr 的 `Registry::archive_session` 在无 provider 组合时恒不拒绝（`crates/fr-workspace/src/registry.rs:512-543` 注释明示「a composition without providers archives freely, so fr's absent provider set never refuses and stopActivity has no providers to ask」），`session-active` 不可达，故归档直接执行 + `archived` 撤销通知；不实现确认对话框与 activity 清单，**不伪造** `session-active` 拒绝。另记：dsh 的 `pinSession` 成功后还会把该会话前置到其 saved order（`view.pinSessionOrder`，读完成时点的 memberships 并持久化 order 表）；fr 以 `pinnedSessionIds` 为唯一真源、由前端 `WorkspaceGroups` 按 pin 集合前置（可观察结果等价，组内人工顺序保留），不新增写序面。

74. settings 写应答对齐 dsh 的完整命名空间视图（W6-d，协议对齐修正）：dsh 的 `settings.update/replace/mutate`（`api/settings-controller/src/index.ts:115/132/151`）应答是完整 `SettingsNamespaceView`（`ns/autoGenerate/schema/value/base/user/applies/secrets/revision`，含 bump 后的 revision 与秘密剥离），其前端 `SettingsDescribeMirror.acceptView` 直接把它折入 describe 镜像做 revision 围栏。fr 在 W3-a 只回 `{value}`（快照的 `composed_after_write`），缺 revision 与 secrets，前端无法折入。2026-11-27 用户裁决「修后端对齐 dsh」：`fr-settings` 的 `write_arm` 改为写后 `view_after_write` 重读并回 `NamespaceView::to_value()`；无 fr-schema 声明的行答 `schema: null`（写面本就接受全部装配行，答错会让已提交的写被一次读失败掩盖），`describe` 的 absent 过滤不变（无声明行仍不进 namespaces）。随此修订：REQ-FR-WEB-SETTINGS-2 的应答分句改为「完整 redacted 命名空间视图」并补两条场景。

75. 设置页的节按 fr 装配行 id 组织（W6-d，结构差异）：dsh 的设置节键是其 profile entry id（`general`/`models`/`agent-loop`/`bash-sandbox`/`pwsh-sandbox`/`subagent`/`web-search-deepseek`/`session-log-deepseek`/`ui-theme`），每个 entry 由独立的 `ui-settings-*` 包注册进 `settings.section` 槽。fr 的 `settings.describe` 以装配行 id 为 ns（`web-entry`/`llm-primary`/`agent-loop`/`shell`/`subagent`/`tools-builtin`/`approval-policy`/`sandbox`/`compaction`），且无 cordis 客户端槽体系。2026-11-27 用户裁②：节注册表按 fr 行 id 自建，不映射 dsh 名、不改 fr 装配行名。可观察面一致（每个可配置行都有对应卡），差异仅在节的命名与分组边界。字段集来源同 dsh 语义的两档：schema 驱动（`web-entry` 的 11 字段、`approval-policy`、`sandbox`、`compaction`、`tools-builtin` 等由行 schema 遍历生成）与前端常量表（`agent-loop`/`shell`/`subagent` 的少量字段，dsh `settingsNumberField` 同构）。

76. 外观偏好落浏览器本地，不写设置文档（W6-d，结构 N-A）：dsh 的 `ui-theme` 是 Host 插件，七个 volatile 字段（`preference`/`fontSize`/`codeFontSize`/`terminalFontSize`/三个 font-family）经 `settings.describe` 暴露并被 `ctx.configForms.get('ui-theme')` 读写，Host 还在 index 注入 boot CSS + body script 装 palette（`ui-theme/src/boot-theme.ts`）。fr 的 web bundle 不组合任何 theme 行（`doc/catalog/config-catalog.md` 的 web profile 43 行清单无对位），原样本页的深色开关本就是纯 DOM 属性切换（原样本页已删除；现行真机参照见 `doc/dsh-web-reference/`）。故 fr 的外观偏好落 `localStorage`（`fr-theme-preference`/`fr-font-size-*`/`fr-font-family-*`），生效为 `body[data-ds-dark-theme]` 与 `--dsh-content-font-size`/`--dsh-code-font-size`/`--dsh-terminal-font-size` 三个 CSS 变量，首帧由 `components/theme.ts` 的 `bootAppearance()` 在挂载前应用；**不**调用任何 `settings.*`。这不是范围裁剪：fr 无 theme 宿主行，宿主侧持久化没有载体，浏览器本地是唯一不伪造的落法。同理 `session-log-deepseek`（上传偏好）在 fr 无上传域（条 26 无 npm/远端载体），该节如实不渲染。

77. web runtime 旗标面经 web-startup 解析后覆盖行配置（W6-e，结构差异）：dsh 的 `web-startup` 是独立插件（`packages/bundle/web-app/src/startup.ts`），把 `--host/--port/--tls-cert/--tls-key/--public-url/--trusted-host/--no-open` 解析为 Cordis 服务 `webStartup`，各 web 行以 `!!js ctx.webStartup.host ?? '127.0.0.1'` 惰性解析。fr 的 `!!js` 子集在编译期求值、只支持 env 字面量/`??` 链/相等比较/平台三元/profile-context 布尔，**不能读服务**。2026-11-28 用户裁决：旗标值由 `fr-web` 的 `web_startup` 模块在 activation 期解析，并在 listener 绑定前覆盖声明行配置（旗标胜配置，等价 dsh 的 `??` 优先序）；`--help` 打印 web 旗标面并经 `web/exit` 事件以 exit 0 退出、不绑端口。可观察面（旗标语义、拒绝文案、URL 行、暴露警告、SSH 抑制）与 dsh 逐字一致，差异仅在值的传输路径。

78. 静态 dist 面与 web runtime 粘合由 fr-web 入口自持（W6-e，结构差异）：dsh 的 `frontend-static`（fallback 认领 + index 渲染）与 `web-app`（URL 行/浏览器交接/`FR_WEB_URL`）是两个独立 bundle 行。fr 把两者都落在 `fr-web` 入口：`FR_WEB_DIST`（目录）存在时认领 fallback 席位，`serve_static`/`render_index` 由 listener 自持（W1-a 既有机制），URL 行与浏览器交接由 `runtime_glue` 模块承担。可访问面一致（index 过认证、资产公开、`<base href="./">`、`__FR_BOOT_READY__` tail、URL 行、暴露警告）；不新增 crate。`FR_WEB_URL` 的模型 shell 注册需 `fr-tools-builtin` 的 shell-env registry 暴露 wire 注册面（原无跨插件注册方法），该面已随 2026-12-19 裁决 143 接线（builtin-tools 方法 206 注册固定值 contributor；fr-web-connection 在 surface-context 为真时以 web-runtime/FR_WEB_URL 注册广告根，fr-web 仍零静态 inject）。
79. 默认模型选择由独立 `agent-default-model` 服务承载，撤销 host facts 烘 model（W6-f，结构差异）：dsh 的 `agent-default-model` 是 base bundle 的一个独立行（`packages/core/agent-default-model/src/index.ts`），所有入口经 `ctx.agentDefaultModel.currentSelection()` 读 `provider`/`model`/`reasoningEffort`；`saveSelection` 经 `configEditor` 服务写回 profile 入口。fr 此前把这个选择烘成 host 专有 facts（`crates/fr/src/assembly.rs` 的 `model_facts` 从 `llm-primary` 行 config 拼，再由 `entry_facts`/`relay_facts` 送到各入口），而 dsh 的 `llm-deepseek` 行根本不声明这些键——该 facts 是 fr 的发明物，且 headless/TUI 各读一份、web 一份都没有，形成天然多源并直接导致 web 下 turn 不驱动（REQ-FR-WEB-W6F）。2026-11-28 用户裁决：新增 `fr-agent-default-model` cdylib 插件逐源对位 dsh 服务，五 bundle 各加一行并携带 dsh base patch 的 `deepseek-official`/`deepseek-flash`；`llm-primary` 行移除 `provider`/`model`/`reasoning-effort`；headless/TUI/web-api 三个消费方改经该服务读；host 的 `model_facts`/facts `model` 段整体撤销（`entryConfig` 保留，TUI 的 `show-reasoning` 门仍读它）。`saveSelection` 不实现：fr 的 settings 行只在 web bundle，静态 inject 会让其余四入口 `inactive_dependency` 永久 Pending，且 headless 合约早已备案「写回结构性缺席」；服务保持零依赖以保证五 bundle 皆可激活。ACP 保持读自身行 `provider`/`model`、SDK 保持读 `initialize` 参数（dsh 对位）。`agent-default-model` 的 wire 面是 fr-own（dsh 为同进程函数调用，无 wire 对位）。

80. `$events` 事件源由 web-api attach 注册（W6-f，结构差异）：dsh 由 `packages/api/remotes` 插件 `apply()` 调 `ctx.typertGateway.registerRemoteEvents(remoteEventSource(ctx), { home: homedir() })` 注册转发事件源。fr 的 gateway 已自带转发桥（`broadcast_listened_event`），但生产路径从未注册 Host facts（`METHOD_REGISTER_EVENTS` 零调用者），使 `$events` open 恒答 `gateway/service-unavailable`、浏览器整个实时传输打不开。fr 由 `fr-web-api` 的 attach 在注册描述符与路由之后调同一 `register-events` 座补齐（`home` 取 `$HOME`，仅用于显示路径缩写，缺席时为空、不作访问判据）。同时 `session/follow` 与 `session/page` 的快照读取改走 `session-query#observe`（活优先），对齐 dsh `inspect`/`inspectApiSession` 的 `ctx.sessionQuery.observeSession`，消除冷读 cursor 滞后导致的 `session event stream skipped seq N`。

81. Web 时间线以转义纯文本渲染正文与思考，不做 markdown 富渲染（W6-g，结构差异）：dsh 的 `ui-chat` 用 `MarkdownText`（`ui-primitives/src/markdown/`）经 micromark/mdast/shiki 渲染正文与思考的 Markdown（标题、列表、代码高亮、表格等）。fr 的 web 前端不引入这些依赖（W1-e-3 合约明示「无 markdown 渲染库；文本按 React 默认转义＝样本 escapeHtml 等价语义」），故正文块与思考块都以 React 默认转义呈现纯文本；reasoning 按样本 `thinkRow` 形状（`reasoningRoot`/`reasoningTitle`/`reasoningSummary`/`thinkBody`，折叠摘要取首行、展开显全文）渲染，同样不做 markdown。可观察面：文字内容逐字一致、思考可折叠，差异仅在富文本排版（无标题层级/列表项目符号/代码高亮/表格栅格）。2026-11-29 用户裁决本轮补 reasoning 行、markdown 富渲染仍延后。

82. time-context 的挂载位置由 bundle 行决定，preset 声明不决定插件在场；CLDR 别名表由脚本生成（2026-11-26 time-context 切片，结构差异）：dsh 的 `@deepseek-ai/dsh-time-context` 只出现在 web-app 的 `standard`/`ptc`/`cordis` 三个 preset 子清单里（`minimal` 不声明），它的在场由 `agent-presets-registry` 把 `plugins` 子树真挂成 cordis scope 决定——该包源码里 `preset` 出现 0 次，它自己不做任何预设判断。fr 的 preset 子清单是只读元数据、不运行时 mount（条 52(e)），因此 fr 侧该插件是否运行由 **bundle 行**决定：五个入口 bundle（headless / tui / acp / sdk / web）各携带一行 `time-context`；web presets 的 `standard`/`ptc`/`cordis` 子清单按 dsh 补回该行作元数据、`minimal` 不含（记录 dsh 组合），但真实运行是 bundle 行对所有 web 会话生效。可观察差异：**web 的 `minimal` preset 会话也会收到时钟读数**，而 dsh 不会；其余入口的行是 fr 新增（dsh 在那些 bundle 里没有该行），可观察面为「时间戳 + 系统时区偏移 + 经过时间」完整、浏览器区行恒 `unavailable`（无浏览器来源时 dsh 同一文案）。第二处差异：dsh 的 canonical 时区校验读 ICU/CLDR 的 `resolvedOptions().timeZone`（`Etc/UTC` 折叠为 `UTC`、`US/Eastern` 折叠为 `America/New_York`），jiff 与 bundled tzdb 只记录等价偏移、不记录哪个拼写规范，故 fr 生成并入库一张 CLDR 别名表（`scripts/generate-time-context-zones.py`，108 行，带 `--check` 漂移闸）；附带后果：CLDR 偏好而 tzdb 缺的反向名（如 `America/Asmera`）在 fr 侧按 `is unsupported` 拒绝，dsh 侧可格式化——该差异只在这样的反向名上可观察。

83. time-context 的监听集合收窄为单一 `agent/pre-step`，会话状态由「读时折叠已提交日志」重建（2026-11-26 time-context 修正，结构差异）：dsh 的 `@deepseek-ai/dsh-time-context` 只注册一个监听器（`ctx.on('agent/pre-step', ..., {prepend:true})`），它读的 `sessionProjections.stateOf(agent.session, 'timeContext')` 是会话对象自身维护的进程内投影——监听器只读、绝不写投影，投影随真实提交的事件前进。fr 的插件是独立 dylib，拿不到那个进程内视图，因此：(a) 监听集合与 dsh 逐字相同，只有 `agent/pre-step` 一个，不订阅 `session/event`/`session/created`/`session/disposed`；(b) 每次判定前经 `session-persistence#session-read` 以 `{id, from: 游标}` 增量折叠该会话已提交的日志，游标记在插件侧。可观察后果与 dsh 一致：中止（abort）、下游 `reject`、链路失败丢弃的读数从不落盘，因而也从不进入调度——不存在「幽灵注入」把后续 10 分钟压掉。附带差异：`turn/start` 镜像与读数的相对到达顺序不再影响步内基线（dsh 的进程内投影天然按提交序，fr 的日志折叠同样按提交序），故 dsh 那条 `/* v8 ignore */` 的「later step follows a recorded injection」不变量在 fr 侧由日志顺序直接保证。第二处：dsh 的 prepend 监听器让运行时上下文快照先于读数入批（`[...claimed, context, reading]`）；fr 的 kernel 链短路会跳过 driver 的进程内 runtime-context tail，因此 `fr-agent-loop` 在解码短路决策后按「claimed 前缀之后、下游追加之前」插入快照，恢复同一顺序（`insert_runtime_context_after_batch`）。

84. 基座升级 dougong 0.11.0 / 0.12.0 与 ABI v9/v10 采纳（2026-11-28 至 2026-11-29，preset 运行时挂载能力立项后的下游吸收；用户授权两次发版）：workspace 四条 dougong 依赖 0.10.1 → 0.11.0 → 0.12.0（lockfile dougong/-abi/-dylib/-loader/-wasm 五件同步），ABI 由 v8 升至 v10。上游两次发版的能力面：**v9（0.11.0，D36）** = `realm_spawn` 增 `config`/`config_len` 形参（realm 内子激活接收逐实例 config，语义与 loader 路径 D34 同型）+ 新入口 `realm_audit`（投射 realm 内子激活的服务名集，供挂载方判定服务泄露）+ 子激活 require 自身 spawner 服务由「30s 挂死」改为确定性 `reentrancy_cycle` 拒绝（原 B4 独立提案项在同版落地）；**v10（0.12.0，D37）** = 新入口 `realm_delegate`（realm 所有者显式把单一 realm 的调用权授给一个已提交激活；单向、不可传递、随 owner 生命周期回收），部分推翻 D33 §4 第 4 项「任意跨 realm 触达绝对不做」。fr 侧破裂面经临时 `[patch.crates-io]` 实测量出为**零侵入**（两次升级都只有 `crates/fr-wire/src/vtable.rs` 一处：静默臂表补 `realm_audit`(v9)/`realm_delegate`(v10) 的 unused 臂与 `realm_stubs` quiet 臂、`inert_host_exports()` 补字段、模块文档计数同步），全部插件 crate 走共享 `realm_stubs`，不需要逐个改；`fr-agent-loop/src/outbound.rs` 增 `realm_spawn` 的 `config: Option<&[u8]>` 与 `realm_audit`/`realm_delegate` 面封装。四关全绿（build / fmt / clippy 零警告 / `cargo test --workspace` 4301 passed 0 failed / doc 零警告），测试数与 v8 基线逐位一致，证明 ABI v9/v10 对 fr 完全向后兼容。契约卡 54 处「cdylib 插件（ABI v8）」统一改为 v10（`fr-wire` 卡同轮把 `realm_stubs` 计数从「三个」更正为五个）。**能力已备、按需再用**：`realm_delegate` 的 fr 生产调用点为零（只有封装 + 静默臂），preset 真挂载在 dsh 判据下无可兑现对象（见条 52(e) 复核结论），因此这两个内核能力当前作为可达但未驱动的面存在。无新增 19.2 偏差（本条的采纳不改变任何 fr 可观察行为——纯基座版本吸收）。

85. web 启动的端口与可达性诊断两处提示（2026-12-06 用户裁决，偏离 dsh）：两个「打不开 web 界面」的真实外部成因——(1) `fr --profile web` 默认绑 `127.0.0.1` 并打印 loopback URL，SSH/VSCode Remote 下该 URL 的 `127.0.0.1` 指浏览器所在机器而非服务器，不转发即不可达；(2) 残留的 `fr --profile web` 进程占住端口使新实例 bind 失败（`Address already in use`）。dsh 对两者都只打印原始事实（前者靠操作者自知，后者直接抛 `EADDRINUSE`）。fr 增加两处提示：a）bind 失败且错误为 `AddrInUse` 时在原始文案后追加一句点名「可能已有 fr web 在服务该地址」并给出 `pkill -f 'fr (--profile )?web'`（该模式命中 `--profile web` 与文档化的 `fr web` 简写）或换 `--port` 的处置（`crates/fr-web/src/http/listener.rs` 的 `bind_failure`）；b）SSH 启动、print-url 打开、绑定地址为 loopback、且未配置 `public-url`（广告根即打印根，loopback 不再描述该 URL）时，在 URL 行后打印一行可达性提示，给出 `ssh -L <port>:<host>:<port>` 转发或 `--host <可达地址>` 换绑两条出路（`crates/fr-web/src/runtime_glue.rs` 的 `reachability_hint`，随 `plan` 产出、`announce` 打印）——转发主机名取 `bind_url_host` 的 URL 形（IPv6 loopback 记作 `[::1]`、loopback `%zone` 丢弃），使示例命令可直接粘贴且绝不把原始 host 文本（可能含 `%` 后缀元字符）插入 shell 命令。两处均不改变既有可观察行为（原有 URL 行、暴露警告、SSH 抑制、退出码全不变），只在既有诊断上加可操作的下一步。SSH 交接受抑制、URL 行照常（条 77/78 的 dsh 对齐面不动）。用户 2026-12-06 裁决「(a)+(b) 都做」。

86. minimal preset 的持久 shell 面按会话挂载（2026-12-10 用户裁决「方案2」，修正条 52(e) 的 bake-off 后果）：dsh 的 `presets/minimal.patch.yml` 经 `persistent-shell` 组挂载 `dsh-tool-bash-persistent`（模型名 `bash`，跨调用保持 cwd/env）——fr 原先把整个 terminal 家族 bake 关死（`BAKED_TERMINAL_TOOLS=false`），且 preset 行只做 restrict 减法，导致 minimal 会话只剩 `read_image`，与其声明面和 dsh 可观察行为都不符。裁定：(a) 五个入口 bundle 的 `fr-shell` 行统一开启 `terminal-backend: true`（只开 PTY 后端；六个 `terminal_*` 工具仍 bake-off，无模型面）；(b) `fr-tools-builtin` 增 method 78，按 agent 构造 persistent bash/pwsh 的 scoped 注册文档；`fr-agent-preset` 执行清除、注册与失败回滚，空表即清除（replace 幂等，平坦 require 链避免跨实例重入）。(c) `fr-agent-preset` 的驱动挂载把 preset 行的 `persistent-bash`/`persistent-pwsh` 编译为 `ToolPlan.mounts` 并先于 restrict 应用，`session/disposed` 时清除 overlay；(d) `tools` 的 scoped 层按注册表既有语义遮蔽同名全局项，且不受 inherited-global restriction 过滤——因此 minimal 的 allow 仍只列 `read_image`，wire schema 为 `{read_image, bash}`，普通 bash 全局项保持被遮；(e) `availableNames`（工具指引门）改为只计继承全局层、并排除被 scoped 遮蔽的名字：scoped 注册是挂载面、不携带全局 `requiresTool` section（dsh 的 persistent-bash 包不注入 section），故 minimal 不渲染普通 bash 指引。可观察差异相对 dsh：无（dsh minimal 的 bash 即持久变体）；Windows 上 fr 的 minimal 清单未列 `persistent-pwsh`，该入口无 shell（既有省略，另记）。


87. TUI opaque-id 命令改为选择器交互（2026-12-11 用户裁「交互反思」）：上一批本地命令把 `/resume`、`/model`、`/preset`、`/schedule delete|history`、`/queue drop|steer` 的目标做成必须手输的 opaque id/位置（`/resume` 需 36 位 UUID，`/model` 需 `provider/model [effort]`），实际不可用——notice 会滚出屏幕、UUID 不可记忆、effort 词表不可发现。裁定：凡目标是不可记忆的 opaque id，裸命令 MUST 打开可过滤选择器（`picker.rs` 纯状态 + `ui.rs` 覆盖层 + `keys.rs` 单一键路由）：键入对 label/detail/value 做 fuzzy 过滤，↑/↓ 循环跳过 disabled，PageUp/PageDown 步进 5，Home/End，Enter 确认并关闭，Esc/Ctrl+C 取消，Ctrl+U 清空过滤；行携 `value`（opaque 载荷）与 `label`/`detail`（显示），当前项标 `*`，disabled 行点名原因；空结果 `No matches.`，过滤行显示 `N of M` 匹配计数；选择器打开时隐藏输入光标，paste/滚轮归选择器，审批/问题 modal 仍优先。具体：`/resume` 选择器仅列当前 cwd（`header.cwd == model.cwd`，用户 2026-12-11 明确“不跨项目”），按 createdAt 降序，行=标题 · 相对时间 · id8 · [fork]，Ctrl+V 经 `session-query OBSERVE` 打开候选尾部只读预览；`/model` 选择器选路由，声明 efforts 的模型进入第二级 effort 选择器；`/preset` 名册选择器；`/fork` 裸命令打开 checkpoint 选择器（首行 end，其余为本会话 user prompt 的 durable seq；有参直接 fork）；`/schedule delete|history` 无 id 打开提醒选择器；`/queue drop|steer|edit` 无位置打开队列选择器（确认回 durable message id；`edit` 选中后把 `/queue edit <n> <text>` 预填到输入行）；`/files` 与 `/attach` 裸命令打开可导航浏览器（目录行重进、`../` 父目录、文件行只读预览或 `@path` 提及、500 条截断说明）。显式 id/route/位置参数保留为脚本/熟练用户快捷路径；`/resume <id>` 与 `/model <route> [effort]` 的语义不变。可观察差异相对 dsh：dsh TUI 无此套选择器（fr 的 `/resume` 参考形态来自 shadow），属 fr 的人机界面增强，不改变协议/会话日志/服务 wire。 本条细化条 54 的交互面，不改变其服务/协议语义。

88. TUI P2 管理面（2026-12-11 用户裁“先残余、再补 P2”，fr 自有扩展）：dsh 的历史 TUI 没有 `/plugins` `/mcp` `/config` `/key` `/changes` `/terminal` 这套管理面，fr 按 2026-12-11 TUI/Web 能力对齐审计的剩余 P2 口径（原审计文档已随 2026-12-21 过期清理删除）新增六条本地命令。`/plugins` 只读 `pluginInventory LIST`（当前 profile 的装配行；无 profile 或空表点名 notice，不提供 install/enable/disable/reload）；`/mcp` 只读 `mcp-resources LIST_SERVERS`（当前会话可见的 active server 名；fr 自增 `METHOD_LIST_SERVERS=6`，不提供增删/重载）；`/config` 只读 `settings LIST_NAMESPACES`（namespace/value/base/user/revision，服务端 secret redaction 原样；不提供写表单，设置写仍走 profile patch）；`/key` 经 `credentials DESCRIBE/SET/UNSET` 管理内置 provider refs，masked prompt 的值不进 history/completion/transcript/notice；`/changes` 折叠 durable `workspace/changes` 事件后按 `workspaceChanges SUMMARY/DIFF` 查看最近 turn 的变更文件与 diff（不打开桌面、不做右栏交付物）；`/terminal` 经 `terminals` 浏览器面（LIST/SHELLS/CREATE/ATTACH_OPEN/ATTACH_POLL/RENAME/CLOSE）提供当前会话单终端 attach，`Esc` detach、`Ctrl+C` 作为 `0x03` 发送给 shell，不做多 tab/分栏/dock。服务缺席、空表或拒绝一律点名 notice；所有 list 面有界。可观察差异相对 dsh：新增命令本身与终端内联交互属 fr 人机界面增强，不改变会话日志、协议 wire 或既有服务语义；`/changes` 复用既有服务，但 TUI 只显示最近一次有记录的 turn，不提供历史 turn 浏览。另：为使 `/config`/`/plugins` 在真实启动中可用，宿主 boot 必须在 single-threaded 点写 `FR_PROFILE` 与 `FR_PROFILE_DIR` 进程事实（此前代码只在文档中声称 Phase 18 装配器设置，实际缺失）；该修复不改变任何 wire 形状。
90. TUI 编辑器、鼠标与覆盖层交互补齐（2026-12-14，fr 自有 UX 增强，参考 pi）：fr-tui 新增统一输入视觉行布局（`input_layout.rs`：按显示宽度折行、预留光标列、CJK/组合字符安全，绘制/测量/光标/鼠标命中共用一份结果；输入区超过 `MAX_INPUT_ROWS` 跟随光标滚动）；引入 `unicode-segmentation`（=1.13.3）使左右移动与删除按字素簇；主编辑器补视觉行上下（粘性列）、Home/End 视觉行首尾、词级移动/删除、kill-ring/yank/yank-pop、撤销/重做（Ctrl+-/Ctrl+Z/重做 Ctrl+Shift+Z，按词合并撤销单元）、Ctrl+] 字符跳转、Shift+Enter/Ctrl+J 换行与统一反斜杠续行；粘贴按焦点路由并规范化 CRLF/CR，只读覆盖层不污染底层输入；焦点模型隐藏被覆盖层遮住的主输入光标并在 picker 过滤行/question Other/secret/subagent prompt 显示自身光标，secret/subagent prompt 支持 caret 编辑与多行；question 长 detail 与 answer list 可滚动，approval 命令区按可用高度滚动并固定选项/提示行；picker 显示 selected/total，行文本按宽度截断；帮助层改为模态（Esc/?/q 关闭，Ctrl+C 穿透）；鼠标滚轮按坐标命中覆盖层/时间线，点击输入放置光标、点击 picker/question/approval 行经合成 Enter 走同一键路由；时间线暂停跟随时活动行显示提示。本切片不改变会话日志、协议 wire 或既有服务语义；相对 dsh 的差异仅为 fr 的 TUI 交互/可发现性增强（dsh 无此套鼠标点击与覆盖层滚动面），header/footer/工具首行/停靠面板/子代理卡片按显示宽度截断（CJK 安全省略号，footer context ≥70%/≥90% 分别使用 warn/error 色）；该批当时未实现项（大段粘贴折叠、主题、synchronized output、内联图片、terminal attach 完整键鼠转发等）随后由条 92 与后续切片继续消费 `opt.md` 台账。
91. 投影 checkpoint 与会话事件扇出的热路径修复（2026-12-14，性能修复，不改变可观察语义）：长会话（实测当前会话 7MB/2000+ 事件）在模型思考期间 CPU 峰值来自会话投影缓存每 5s 的写回：`serve_checkpoint` 每次冷读整份日志并对每个已注册 fold 单元（当前 TUI 装配约 15 个）调用 fold 端点；`WireFoldCaller` 无论 `fromSeq` 都序列化完整 `events` 数组（约 7MB×15≈105MB JSON/次，编码+解码实测约 1s 单核 CPU，另加冷读）；由于 timer 在 `step/start` 之后 5s 触发，峰值正好落在模型长时间思考期间。修复：`SESSION_READ {id, from}` 已有切片面，投影冷读新增 `cold_read_from` 只取最小未折叠水位之后的尾部（无 cell 首次加载仍从 0 全量读；detached 持久冷读保持全量）；`STATE_OF` 对已有 cell 同样从 `observedSeq+1` 续读；`WireFoldCaller` 在 `fromSeq` 存在时只向 fold 端点发送 `seq > fromSeq` 的事件（所有端点本已按 `seed`+`fromSeq` 跳过已折叠前缀），并用借用请求结构避免构造中间 `serde_json::Value` 树。checkpoint rows、state-of 值、六方法 wire 形状与 `SESSION_READ` 协议保持不变；coldSnapshot/hydrate 语义不变。
92. TUI 编辑器交互续批（2026-12-14，fr 自有 UX 增强，参考 pi，继续消费 `opt.md` 台账）：`input_layout.rs` 改为字素簇分段并让粘贴标记原子化（可容纳时整体折行、窄行仅视觉拆分、点击吸附标记边界）；新增 `paste.rs` 大段粘贴折叠（规范化 CRLF/CR、tab 与 C0 控制字符；超过 10 行或 1000 字符存入模型粘贴注册表并显示 `[paste #N +L lines]`/`[paste #N C chars]`，提交时展开，短粘贴保持内联；移动/删除把标记视作单原子，撤销/重做快照携带注册表，输入清空统一走 `Model::clear_input` 重置注册表）；picker 过滤行升级为带光标的单行编辑器（Left/Right/Home/End/Delete/Backspace、粘贴、Ctrl+U，窄弹窗横向跟随光标，选中行 detail 同步高亮）；历史浏览保存并恢复草稿光标与粘贴状态，切换历史可撤销；只读预览覆盖层（file/job/plan/info/subagent/terminal）页脚统一显示当前行范围与滚动百分比；帧绘制以 CSI 2026 `?2026h/?2026l` 同步输出包裹（`sync_output.rs`，出错也写出结束标记）；terminal attach 支持粘贴转发、普通方向/Home/End/Delete/Insert/Page/功能键/Ctrl/Alt 组合键发往 PTY（Shift+滚动键本地回滚，Esc 仍 detach），滚动偏移改为距底部回滚量（默认 0 跟随最新输出，新输出到达仍跟随）。本切片不改变会话日志、协议 wire 或既有服务语义；相对 dsh 的差异仅为 fr 的 TUI 交互/可发现性增强。仍留在 `opt.md` 台账的未实现项包括主题系统、内联图片、OSC 133/转录搜索、可配置键位、外部编辑器、工具专用渲染/词级 diff/markdown 代码高亮等。
93. TUI 编辑器渲染与补全续批（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md`）：补全补普通路径 token（`./`、`../`、`~/`、相对/绝对含 `/` 路径；首 token slash 命令与普通词不触发），新增 `CompletionKind::Path` 与宿主目录列举（保留前缀、目录尾斜杠、文件应用加空格）；补全菜单支持 PageUp/PageDown 八行翻页、加载中与空结果状态行（`searching…` / `No matches.`）、超宽候选按显示宽度截断并在 stale 菜单显示 searching 提示；行中光标前反斜杠 + Enter 也按续行处理；输入区空时显示 placeholder，`/command` 与 `@mention` 分段高亮；footer 左组（项目/mode/agent/plan/goal/usage/rate/ctx/hit）贪心换行、ctx 显示 `used/window` 总量（人类可读 k/M）、模型·provider·effort 右对齐到末行或独立右对齐行；活动行 running 时显示当前运行工具名与耗时。仍不改变协议/日志/服务 wire；剩余项（搜索/OSC133、键位配置、工具专用渲染、diff/markdown 增强、主题、main-screen、图片等）继续留在 `opt.md` 台账。
94. TUI 卡片/Diff/用户消息渲染续批（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md`）：tool 卡头部按常见工具从 JSON 参数提取摘要（bash command、read/write/edit/read_image path、grep/glob pattern、web url/query，其余取首个字符串值），收起成功卡显示 `… N lines · ctrl+o expand`，错误卡尾部补 `ctrl+o expand`；edit diff 增加 `file <path>` 头、新旧行号列、tab 转 3 空格，并为相邻 remove/add 配对的公共前后缀之外的改动片段加 BOLD+REVERSED 词级高亮；用户消息按显示宽度手动折行，首行 `› `、续行两空格缩进，彩色模式整行填充背景；活动行在双击退出等待态显示 `press Ctrl+C again to exit` 提示。不改变协议/日志/服务行为；剩余项继续保留在 `opt.md` 台账。
95. TUI 键位与覆盖层反馈续批（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md`）：空闲 Ctrl+C 在输入非空时先清空草稿并解除退出等待（不丢长草稿），空输入仍按 PRD 18.2 双击退出窗口；空闲 Esc 清空非空草稿，空输入 Esc 无动作；空闲空输入 Ctrl+D 直接退出（输入非空时仍为 delete-at-caret）；secret prompt 支持 Ctrl+R 显隐切换、显示字符数，关闭/提交后重置为掩码；reasoning 全局隐藏时时间线不渲染内容且活动行显示 `reasoning hidden (/details reasoning on)` 提示（小写避免与既有隐藏断言冲突）。不改变协议/日志/服务 wire；Ctrl+Z 挂起等其余项继续留在 `opt.md` 台账。
96. TUI transcript 搜索覆层（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` IX-04 搜索部分）：新增 `src/search.rs`，按大小写不敏感扫描 User/Assistant/可见 Reasoning/Notice/Context/Tool（name/arguments/result）/Command/Compaction/Steer 文本，匹配列表封顶 200 并标记 truncated；`Model.search` 持查询、caret、selected 与缓存 revision；`Ctrl+Shift+F` 打开搜索覆层，查询行按光标编辑（左右/Home/End/Backspace/Delete/字符/Ctrl+U/粘贴），↑/↓ 循环选择匹配并实时跳转时间线（`TimelineCacheEntry` 增 `block_index`，按块高度偏移滚动并把 follow 置为是否到底），Enter 跳转并关闭，Esc/Ctrl+C 关闭；覆层渲染 Search 标题、查询行与光标、当前匹配窗口（选中 `>`、匹配词 BOLD+REVERSED 高亮）、匹配计数/truncated 与按键提示。仍不改变协议/日志/服务 wire；剩余项（OSC 133、键位配置、主题、OSC 8/代码高亮、外部编辑器、main-screen、图片、terminal true-screen 等）继续留在 `opt.md` 台账。
97. TUI 只读预览几何与滚动条统一（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` OV-01/IX-03）：plan/file/job/info/subagent 预览从全屏 Clear 改为共享 `preview_overlay_rect` 的居中浮动卡片（宽度 `area.width-4` clamp 20..100、高度 `area.height-4` clamp 8..28，退化尺寸仍安全），header/footer 等背景上下文保留；内容超过一屏时在最右列绘制一列滚动条（轨道 `│`、按比例定位的滑块 `█`）；页脚继续显示行范围/百分比。question 按 PRD 全屏对话框、terminal attach 维持全屏终端视图，不在本批改动。不改变协议/日志/服务行为；剩余项继续留在 `opt.md` 台账。
98. TUI 主题系统（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` UI-09）：`fr-tui` 行配置 schema 新增 `theme` 键（枚举 auto/dark/light，默认 auto，非法值在插件侧回退 auto）；`theme.rs` 新增 `Theme` 与 `Palette::light()`（浅背景使用深蓝/深绿/深红等高对比语义色、浅色 user_bg，dim/footer 为深灰）；setup 从 facts 的 entryConfig 读取 theme（裸 config 文档同样可读）并存入 ShellState，adopt 传给 UI 线程，启动时 `theme.palette()` 解析：dark 原调色板、light 亮色调色板、auto 依据 `COLORFGBG` 背景索引（7/15）选择亮色否则暗色；`doc/catalog/config-catalog.md` 通过 `scripts/gen-config-catalog.py` 再生成。不改变协议/日志/服务行为；剩余项（Markdown 代码高亮/OSC 8、外部编辑器/剪贴板、main-screen、内联图片、terminal true-screen、可配置键位等）继续留在 `opt.md` 台账。
99. TUI 外部编辑器/剪贴板/任务面板续批（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` IN-10/OV-06）：`KeyAction` 新增 `EditExternal`（主编辑器 Ctrl+G 把当前展开输入交给 `$VISUAL`/`$EDITOR`，临时写文件、短暂 disable_raw_mode/离开 alternate screen/bracketed paste/mouse capture，编辑器退出后恢复模式并读回文本替换输入、清空 paste 注册表；失败发 notice）与 `CopyText`（Ctrl+X 复制最后一条 assistant block 文本）；剪贴板优先依次调用 wl-copy/xclip/pbcopy，全部不可用时回退 OSC 52（RFC4648 base64，经 TUI 渲染 writer 写出）；任务面板标题显示 `tasks (N)`，超过六条时显示前五条加 `… +N more tasks` 摘要。启用 ratatui `unstable-backend-writer` feature 以访问渲染 writer。不改变协议/日志/服务行为；剩余项（图片剪贴板、Markdown 代码高亮/OSC 8、main-screen、内联图片、terminal true-screen/鼠标/resize、可配置键位、OSC133 等）继续留在 `opt.md` 台账。
100. TUI 终端鼠标转发与补全点击续批（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` IX-05/IN-12）：新增 `mouse::handle_mouse_outcome`，terminal attach 可写时把 Down/Up/Drag/Moved（含 Shift/Alt/Ctrl 修饰）编码为 SGR 1006 鼠标报告通过 `TerminalSend` 发往 PTY，滚轮仍在 TUI 本地回滚历史；补全覆盖层记录每行命中矩形（`Model::completion_hits`），点击补全行更新选中并经合成 Tab 走同一键路由应用，Moved 悬停只更新选中；补全菜单打开时 Enter 与 Tab 同样应用当前候选（stale 时仍拒绝）。不改变协议/日志/服务行为；剩余项（Markdown 代码高亮/OSC 8、main-screen/退出转录、内联图片、terminal true-screen/resize、可配置键位、OSC 133、剪贴板图片粘贴、footer git 分支等）继续留在 `opt.md` 台账。
101. TUI Markdown 代码高亮与链接 URL（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` UI-06；对 PRD 18.2「无语法高亮」作扩展）：fenced 代码块记录语言提示，按行以现有语义色做轻量词法着色（关键词 accent+BOLD、字符串 quote 色、注释 quote+DIM+ITALIC、数字 accent，其余保持 DIM 基线），不新增调色板角色；链接文本结束后追加 `(url)` 后缀（表格内并入单元格文本）；受 ratatui 单元格缓冲限制不输出 OSC 8 转义，URL 可见但点击打开仍由终端/外部能力决定。
102. TUI main-screen 与退出转录（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` UI-11）：TUI 行配置 schema 新增 `alternate-screen`（boolean，默认 true；false 时不进入 alternate screen，内容留在主屏 scrollback）与 `exit-transcript`（boolean，默认 false；true 时 UI 循环结束并恢复终端后把 `Model::plain_transcript()` 纯文本写到原渲染终端）；`Model::plain_transcript()` 按块输出 User `›`/Assistant/可见 Reasoning/Notice/Context/Tool/Command/Compaction/Steer；schema、setup 解析与 ShellState 传递落地，config catalog 再生成。
103. TUI 提示跳转/footer 分支/附件占位卡片（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` UI-02/IX-04/UI-12 局部）：主编辑器 Alt+Up/Alt+Down 按时间线缓存块高度跳转到上一个/下一个非空用户 prompt 并更新 follow；启动时读取 `git -C cwd rev-parse --abbrev-ref HEAD` 填入 `Model.git_branch`，footer 项目段显示 `leaf (branch)`；`[image: ...]`/`[file: ...]` 占位行在用户消息与 Markdown 渲染后转换为 `▣ ...` 带色卡片行（仅元数据卡片，不实现 Kitty/iTerm2 图形协议）。仍留在 `opt.md` 的硬项：OSC 133 转义输出、可配置键位体系、terminal true-screen ANSI 渲染与 resize、剪贴板图片粘贴、OSC 8 转义。
104. TUI 终端真屏幕与剪贴板图片续批（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` IX-05/IN-10）：`terminal_view.rs` 在输出出现 ANSI CSI 时启用 `AnsiScreen` 小缓冲，解释光标定位/上下左右移动/列定位、CR/LF/BS/TAB、自动换行滚动、擦屏 J、擦行 K、擦字符 X，并忽略 SGR/私有用序列，`lines()` 输出裁剪后的真屏幕行；没有 ANSI 的输出保持原 retained 行路径不变。主编辑器 Ctrl+V 返回 `PasteClipboardImage`，宿主按 wl-paste/xclip/pngpaste 顺序读取剪贴板栅格图字节，写临时 PNG 并在光标处插入 `@/tmp/...png` mention，提交时沿用 attachments SAVE_IMAGE 管线；无图时发错误 notice。不改变协议/日志/服务行为；仍待实现：可配置键位体系、OSC 133 标记输出、OSC 8 实际超链接转义、terminal resize 传播（服务无 resize 方法）。
105. TUI 可配置键位/终端 resize/OSC133 退出标记（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` IX-07/IX-05/IX-04）：新增 `keymap.rs` 与 TUI 配置 `keybindings`（Schema::Dict<string>，可选）把动作名映射到键串，支持 ctrl/control/shift/alt/meta 与 enter/esc/tab/backtab/backspace/delete/insert/home/end/pageup/pagedown/方向键/f1-f24/单字符，未知动作或非法 chord 忽略，重复 chord 保留首个；主键路由在模态/补全消费后分派 search/external-editor/copy-assistant/paste-image/undo/redo/newline/submit/help/task-panel/subagent-panel/toggle-card 动作。终端 attach 视图记录 cols/rows 并新增 `resize_command`，UI ticker 在终端尺寸变化时通过 attach poll deposit 发送 `{type:"resize",sequence,cols,rows}`（扣除边框/footer）。`Model::plain_transcript()` 的退出转录为 User 包裹 OSC 133 A/B、Assistant 包裹 C/D 标记；live alternate-screen 帧内仍受 ratatui 单元格缓冲限制无法逐格注入 OSC 8/133 转义。schema/catalog 再生成。
106. TUI 逐块 reasoning 切换（2026-12-14，fr 自有 UX 增强，继续消费 `opt.md` UI-07 局部）：`Model.reasoning_overrides: HashMap<block_index,bool>` 记录逐块可见性覆盖，`block_lines` 按块索引优先取覆盖值否则取全局 `show_reasoning`；Ctrl+O 在最新 Tool/Context 卡之外也会切换最新 Reasoning 块的覆盖并强制重建时间线缓存（隐藏全局仍保留已有活动行提示）。这补齐逐块切换/隐藏提示；live alternate-screen 的 OSC 8/133 原始转义仍受 ratatui 缓冲限制，仅在退出转录中输出 OSC 133 标记并在 Markdown 文本中展示 URL。
107. 上下文压力计量口径对齐与模型输出能力/请求默认上限拆分（2026-12-16 用户裁决「都改」，有意偏离 dsh）：(a) token-meter `measure` 在匹配请求 envelope 且捕获到 provider usage 时一律以 provider usage 为基线（dsh 在 usage < heuristic anchor 时回退 Estimated 全启发式基线，曾把未回放 reasoning 计入压力并导致 footer 31% 时压缩在内部按 55% 触发）；(b) TUI footer 的 `ctx` 分子优先读取与自动压缩相同的 token-meter `MEASURE totalTokens`，`contextPressure` 投影仅作降级回退，并在 user/system/developer/assistant/tool-result/request-header/request-context/turn-end 与 compaction 事件后刷新；(c) fr-llm-openai/fr-llm-anthropic 模型条目 `max-tokens` 只声明模型输出能力，不再自动成为每次请求 maxTokens；新增 `request-max-tokens` 显式声明请求默认上限（须 ≤ max-tokens），仅该值进入 adapter `defaultMaxTokens` / 压缩 reservedCompletionTokens 预留。理由：示例配置把模型能力 383000 写进 `max-tokens` 后，压缩阈值被预留公式压到 `min(800000, 1000000-383000-65536)=551464`（55.1%）；拆开后 1M 窗口默认阈值回到 80%，且适配器仍按剩余上下文 clamp 实际 max_tokens。
108. TUI 输入/滚动/工具卡 UX 对齐 pi（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-02/G-03/G-04/G-05/G-10；键位冲突按用户 2026-12-17 裁决以 pi 默认覆盖并向 PRD 18.2 登记偏差）：(a) Question Other 成为完整单行/多行文本编辑（字节 caret、字素/词移动与删除、Home/End、Ctrl+U/K/A/E、Ctrl+Z/Ctrl+Shift+Z、粘贴按 caret 插入、光标由共享 input_layout 定位）；(b) 输入区可见行上限动态取 `max(5, floor(rows*0.3))` 并保持滚动偏移、在上下边框显示隐藏行提示，边框按 reasoning effort 着色；新增 fr-tui rail 键 `editor-padding-x`(0..=3, 默认 0)、`output-pad`(0..=1, 默认 1)、`show-hardware-cursor`(默认 false，反显假光标)，config-catalog 再生成；(c) `$VISUAL/$EDITOR` 往返按 alternate-screen 配置对称恢复，主屏模式不切换 alternate screen；(d) PageUp/PageDown 改为 viewport 高度减 4 行重叠翻页，Ctrl+Home/Ctrl+End 改为时间线顶/底（覆盖编辑器 Ctrl+Home/End 首尾），时间线溢出时绘制右缘滚动条并支持点击/拖动，离开底部显示可点击 `↓ Jump to latest message · Ctrl+End` 浮层，keybindings 增加可选半页/行/顶底滚动动作；(e) Ctrl+O 改为全局展开/收起全部 Tool/Context 卡（任一折叠则全展开，否则全收起；无卡片时回退切换最新 Reasoning 块，保留逐块语义），时间线记录可见块矩形并支持点击任意旧卡/Context 卡切换展开，不改变会话日志/协议/服务 wire。
109. TUI 渲染层对齐 pi（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-11/G-12/G-13/G-14/G-15）：(a) 工具专用渲染器——bash 展开 `$ command`+输出/收起末 5 行提示，read 行号+按扩展名语言高亮+10 行预览/400 行上限，write 新增行预览，edit 支持 edits[] 多段 diff，工具卡按 queued/running/success/error 着色背景（ColorMode::None 不画）；(b) job/file/subagent 只读预览共用折行卡片（标题/滚动条/状态行），file 预览带行号与高亮；(c) 隐藏 reasoning 显示可点击 `Thinking...`、落定 reasoning 走 markdown 渲染；(d) Markdown 启用 GFM 删除线/任务列表与语言族关键字/注释高亮；用户消息走 markdown 渲染并保留 `› ` gutter、user_bg 背景与 `▣` 附件卡片行。LaTeX/Mermaid/内联图片/OSC 8 转义仍待 PRD/用户范围裁决。
110. TUI 搜索内联高亮与跳转续接（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-06）：搜索对象改为渲染后的时间线缓存行与流式尾部，Unicode 大小写折叠并映射原始字节范围；匹配按 block/stream/line/range 保存，时间线对匹配切分 span 着色并区分当前匹配，reveal 按行折行高度精确定位；面板内 Enter/Ctrl+G/F3 下一个、Shift+Enter/Ctrl+Shift+G/Shift+F3 上一个且保持打开，Esc 关闭记住查询/选中项，F3/Shift+F3 或 keymap search-next/search-previous 关闭后可重开继续跳转。
111. TUI 队列生命周期对齐 pi（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-07；键位冲突按用户 2026-12-17 裁决以 pi 默认覆盖并登记 PRD 18.2 偏差）：QueuedPrompt 增 full_text 与 mode(Steer/FollowUp)；running Enter=steer、Alt+Enter=follow-up（idle Alt+Enter=Enter）、Alt+Up 取回全部未 claimed 队列（session-projections STATE_OF inbox 对账、Steering 先于 Follow-up、空行连接置于草稿前、INBOX_MUTATE remove、提示 Restored/No queued messages、拒绝时保留本地文本并 warn、claimed 不取回），Esc/Ctrl+C 中断先回填再 CANCEL（显式 keepInbox:false）且不自动重发；pending 区逐项 Steering:/Follow-up: 预览 + overflow + Alt+Up 提示；/queue edit 与 QueueEdit 选择器改为取回完整文本到编辑器（拒绝行内覆盖文本）；Ctrl+Up/Down 接管用户提示跳转。未新增宿主原子 cancel-with-restore 接口（现有 INBOX_MUTATE + CANCEL keepInbox 顺序满足最低验收，Host 压缩队列在 fr 不存在）。
112. TUI footer 与补全菜单信息补齐（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-18/G-20）：footer 增会话标题、缓存累计 R/W、可选 $cost（Model.usage_cost）与 ctx (auto)（Model.auto_compact），数据源缺省时省略；fr-tui rail 增 `autocomplete-max-visible`（3..=20 默认 5）驱动菜单可见行与 PageUp/PageDown 页步长，菜单增 `(selected/total)` 计数、fuzzy 匹配字符高亮、命令动态当前值描述（/model、/details、/preset、/permission）、file/path 候选 basename+path 双列（description 携完整路径，应用值不变）；bare @ 路径索引优先 git ls-files 尊重 .gitignore 并降级内存遍历；config-catalog 再生成。
113. TUI 状态栏并入输入上边框与瞬时 toast（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-19）：退役常驻 activity band（idle 不再占行），活动文本嵌入输入上边框（tight 终端隐藏）：llm/retry 的 attempt/max/delayMs 驱动 braille spinner 倒计时与 Esc 取消提示，compaction 显示 reason/耗时，running 显示 spinner+工具+耗时，idle/exit/scrolled-up/reasoning-hidden 文案保留；新增 Model.toast（2.5s 过期，draw 清除），Ctrl+O 全卡切换显示 `Tool output: expanded|collapsed` 于下边框。
114. TUI 审批卡交互细节（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-24 借鉴部分；安全语义保持 fr/dsh）：审批卡新增鼠标 hover 状态（› 标记+下划线）、长命令滚动条与 offset/total 位置、`waiting for decision` 及 `a = this TUI session only (not persisted, not shared with other clients)` 说明；不引入 pi 项目信任模型，wire 仍 allowed-once/rejected/cancelled/delegate，a 仅内存前缀允许。
115. TUI 覆盖层/选择器交互与 resume 搜索（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-08 部分/G-09）：picker 内容自适应高度、picker/question 滚动条与鼠标 hover（› + 下划线）；resume 选择器默认 Current Folder、Tab All、Ctrl+S 排序、Ctrl+N named-only、Ctrl+P 路径列、Ctrl+V 预览，过滤支持 re: 正则与 "phrase" 精确子串；`/tree` 只读会话树留待后续评估。
116. TUI 屏幕选区与 copy-on-select（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-01）：时间线/输入区支持鼠标拖拽屏幕选区（含边缘自动滚动），基础画面以 REVERSED 高亮选区，最后一帧 cell symbols 用于精确文本提取；释放时 copy-on-select 经 copy_text（OSC 52 回退）复制，Ctrl+X 优先复制选区、否则最后 assistant；点击外部或滚动清空。键盘 Shift+方向选区留待后续。
117. TUI 键位注册表与交互式设置/主题（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-16/G-17）：keymap 增 ActionSpec 注册表（分类/默认 chord/描述/诊断），/hotkeys 列出当前绑定；Ctrl+Z 改 suspend、撤销 Ctrl+-、重做 Ctrl+Shift+Z；/settings 可搜索卡片切换 theme/show-reasoning/editor-padding-x/output-pad/show-hardware-cursor/autocomplete-max-visible，theme 有 auto/dark/light 子菜单，运行中更新 palette 并 settings MUTATE ns=tui-entry 持久化（失败仅 warn）；/theme [auto|dark|light|system] 本地命令；头部显示版本号；终端颜色查询 OSC 4/10/11/2031 未实现（auto 用 COLORFGBG）。
118. TUI 子代理面板/预览增强（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-25 部分）：Ctrl+R 空面板文案、label 优先行格式与 running/idle 状态/短 id/计数/溢出/PageUp/PageDown/Home/End，i 仅对 running 中断，composer Esc 保留草稿可恢复，delegation card spinner/overflow；子代理预览增 tool call/result/thinking/compaction 行与 Markdown 折行渲染并每 500ms 刷新。父工具卡实时进度、队列/送达状态与并行编排未实现。
119. TUI `/terminal` attach VT 与滚动缓冲（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-23）：AnsiScreen 支持 SGR 颜色/样式（named/256/RGB）、滚动区域与 IL/DL/ICH/DCH/SU/SD，draw_terminal 按样式渲染；新增 `terminal-scrollback`（500..=50000，默认 4000）配置并应用于 attach 视图。
120. TUI 终端能力与模式/退出输出（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-21/G-22 部分）：新增 env/capabilities（OSC8 链接、OSC133 状态标记、OSC9;4 进度、OSC4/10/11/2031 颜色查询与 auto 主题启动探测）；退出 transcript 对 URL 包 OSC8；ui_loop 在 running/compacting/idle 切换时写 OSC133 与 9;4。新增 `tui-mode`（fullscreen|regular）与 `fullscreen-exit-output`（transcript|resume-hint，缺省 transcript 对齐 pi）、`/tui-mode` 命令与 /settings TUI mode 行运行中切换并持久化；regular 模式禁用 alternate screen/鼠标捕获，但仍为固定视口（未实现逐行 scrollback 文档模式，列为后续偏差）；实时画面逐块 OSC133/OSC8 与内联图片/LaTeX/Mermaid 未实现。
121. TUI `/tree` 会话树与 resume 内联重命名（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-08 续）：/tree 本地命令构建当前 cwd 的 parentSession 谱系只读 picker（缩进/标记/当前与 live disabled，Enter 复用 switch_session，Ctrl+V 预览）；Resume picker Ctrl+R 内联编辑标题经 session-title RENAME 目标 id 重命名并更新行；Ctrl+D 仅提示 session-persistence 无删除存储会话接口（host 限制）。
122. TUI 审批卡 keymap hints/等待时钟与 tmux 告警（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-24/G-17 续）：审批卡支持 approval-confirm/allow-session/deny 自定义 chord，hints 由 keymap 派生；显示 waiting for decision · waiting Ns（approval_opened_ms + ticker 重绘）；tmux 无 enhanced keyboard 时首帧 Warn notice 提示 extended-keys on。
123. TUI 输入框 Shift+方向屏幕选区（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-01 续）：复用 input_layout/caret 屏幕坐标，Shift+Left/Right/Up/Down/Home/End 建立或扩展屏幕选区，普通编辑/移动清空；Ctrl+X 仍优先复制选区。
124. TUI 子代理实时进度（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-25 续）：UI core 将已知子会话（目录或运行 delegation）的 `session/event` 折入独立 progress 侧通道而不污染父 transcript；记录最新 activity（tool call 摘要、assistant 文本、turn/compaction 状态）、turn 数及累计 input/output/cacheRead/cacheWrite token；未知/外会话事件忽略，`subagent/end` 保留 `finished: <stopReason>` 供目录面板显示；子代理面板行与固定 delegation card 追加 activity 与 `↑/↓`、`R/W` 用量段。不改变 `subagents SEND/INTERRUPT` wire 语义，发送模式与并行编排仍待服务面扩展。
125. TUI 子代理工具卡实时进度（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-25 续）：subagent/subagent_fork 工具卡从 activation 结果（`started subagent <id>` 或 JSON `subagentId`）关联子会话 progress 侧通道，并在卡片头部下追加 `↳ · <activity> · <usage>` 实时行；不改变父 transcript 块集或 `subagents` 服务 wire。
126. TUI 只读预览搜索与复制（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-12）：`Model.preview_search` 维护查询/caret/选中项/匹配行/viewport；file/job/subagent/plan/info 预览支持 `Ctrl+F` 或 `/` 编辑查询（左右/Home/End/Backspace/Delete/Ctrl+U/字符插入），Enter 结束编辑，`n`/Enter 下一项、`N`/Shift+Enter 上一项并滚动到匹配行；Esc 先关搜索再关预览；渲染按大小写折叠匹配并高亮全部/当前匹配；`Ctrl+X` 以 `CopyPreview` 复制当前预览全文，footer 显示 `find: <query> (current/total)`。不改变会话日志、协议 wire 或服务语义。
127. TUI 动态可滚动帮助面板（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-17 续）：`?` 帮助改为 `ui::help_lines(&Model)` 动态生成，包含 keymap `/hotkeys` 实际当前绑定、静态命令提示、session/cwd/mode/theme/tui-mode 以及 provider/model/effort/agent preset/ctx 摘要；`Model.help_scroll` 支持 ↑/↓/PageUp/PageDown/Home/End 滚动，可见行数随终端高度 clamp 4..12，帮助模态吞键与 Esc/?/q 关闭语义保持不变。不改变会话日志、协议 wire 或服务语义。
128. `/terminal` OSC 标题与超链接解析（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-23 续）：`AnsiScreen` 识别 OSC 0/2 标题和 OSC 8 超链接（BEL/ST 终止），避免 OSC 载荷泄漏为文本；超链接 URI 去重存储并给单元格加下划线，关闭序列恢复；`TerminalView` 暴露 `osc_title`/`link_at`，`draw_terminal` 在信息标题后追加程序 OSC 标题。仍不做点击打开链接或完整 VT 私有模式兼容。
129. TUI grep/glob/web/read_image 专用工具渲染器（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-11 续）：`grep` 按文件头与行号 gutter 渲染并用 pattern 高亮命中（regex 优先、非法正则回退折叠字面量）；`glob` 以 bullet 区分目录/文件名；`web_search` 区分外部内容声明/来源/警告；`web_fetch` 高亮 Fetched 头与外部内容/截断提示；`read_image` 用 `▣` 强调图片占位。各类均支持收起/展开 hidden 行提示，错误结果保留 error 文本路径。不改变工具 wire 或会话日志。
130. TUI 附件元数据卡片（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-15 续）：`message_text` 为 image 块追加媒体类型与字节大小、为 file 块追加字节大小；`decorate_attachment_lines` 将占位标签与元数据分段着色为 `▣` 卡片行；图片内联图形仍随 G-21 延后。不改变会话日志/协议 wire。
131. TUI Session tree/Resume 节点复制（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-08 续）：picker 统一支持 `Ctrl+Y` 返回 `CopyPicker(selected.value)` 复制选中节点 opaque 值，Resume/Tree footer 提示追加 `^Y copy`；不改变选择、禁用或确认语义。
132. TUI 审批超时倒计时（2026-12-17，fr 自有 UX 增强，消费 `opt.md` G-24 续）：`Model.interaction_timeout_ms` 由 ShellState answerer wait budget 经 run_ui/ui_loop 注入；审批卡在 waiting 行后显示 `auto-delegate in Rs if unanswered`，随 ticker 重算剩余秒数；不改变 Esc/Ctrl+C/answer wire 语义，OSC 7501 blocked program-status 仍待终端集成裁决。
133. TUI header 会话身份与实时标题（2026-12-17 用户裁决，fr 自有 UX 增强，取代 18.2 的两行副标题口径）：header 单行不再常驻 opaque session id（`/status`、`/resume` 与退出提示仍保留完整 id）；身份按「会话标题 → 首条 user prompt（折叠空白、截断 40 显示列）→ 项目 label（空会话）」回退，标题/prompt 后跟 `项目 (branch)`，并仅在有效时显示状态徽标（compacting/running、plan、goal phase）。boot 仍经 `session-title` GET 折入标题，同时 `Model::apply_event` 折叠 live `session/title` 事件（last wins），使首条 prompt 后的自动标题与 `/rename` 即时更新 header；footer 移除重复的会话标题段（其余统计段不变）。不改变会话日志、协议 wire 或服务语义；`header_shows_the_title_when_present` 等测试钉住无 id 显示与回退链。
134. 范围扩展：SSH 远程、Hooks 桥、workflow、create-worktree、webhook、terminal/persistent-shell/LSP 工具族纳入后续实现（2026-12-17 用户裁决）：原 19.1 排除项中的 hooks 桥（`hook-protocol`、`hooks-claude-code`、`hooks-codex`，含 `hook/invoked`、`hook/result` 持久化事件与 Claude Code / Codex `hooks.json` 命令钩子桥）、workflow（`workflow`、`workflow-ptc`、`tool-workflow`）、create_worktree（`worktree`、`tool-worktree`）与 webhook（`webhook`、`webhook-github`）移出排除清单；新增 SSH 远程（`ssh`、`fs-ssh`、`sandbox-ssh`、`subprocess-ssh`、`ssh-helper-runtime`）纳入后续实现；已存在但默认休眠/未闭环的工具族——terminal 六件套（`tool-terminal`）、persistent shell（`bash`/`pwsh` persistent 会话）与 LSP（`lsp`、`lsp-stdio`、`tool-lsp`）——按完整交付项（含默认装配/启用面与验收）纳入。实现口径仍为行为与协议 1:1 对齐（工具名、schema、配置键 kebab-case、事件与 wire 逐字，必要结构差异按 19.2 登记）；本裁决不改变其余 19.1 排除项。各域的实现顺序、里程碑挂接与验收标准在后续修订中细化。
135. TUI 输入栏与退出输出修复（2026-12-17 用户报障）：(a) 输入焦点始终上报硬件光标位置（即使默认 `show-hardware-cursor=false` 画反显假光标也会把终端光标定位到 caret，随后隐藏），保证终端/IME 的预编辑与候选窗锚定在输入栏真实光标格（pi Focusable/CURSOR_MARKER 同构）；(b) 外部编辑器（Ctrl+G）返回后经 `Terminal::clear` 重置 diff 基底并全帧重绘，避免编辑器写入同一终端缓冲后残留旧格导致输入栏变形（与 Ctrl+Z、`/tui-mode` 切换、启动清屏同一处理）；(c) 退出输出默认改为不打印任何内容（`resolve_exit_output` 缺省 None，`fullscreen-exit-output` schema 可选无默认），仅在显式配置 `fullscreen-exit-output: transcript|resume-hint` 或 `exit-transcript: true` 时输出，关闭 fr 后回到干净 shell（此前 120 的默认 transcript 经用户 2026-12-17 报障纠正）。
136. create_worktree 域落地（2026-12-17，用户裁决 134 范围扩展）：新增 `fr-worktree`（provide `worktrees`，dsh `packages/experimental/worktree` 1:1；inject `working-directory`/`fs`/`subprocess`/`sandbox`/`sandbox-policy` + 探针载体 `tools`——dsh 进程内 `AbortSignal` 不可跨动态通道，沿用 55 的 abort-state 判例）与 `fr-tool-worktree`（provide `worktree-tool`，inject `tools`/`worktrees`，注册 `create_worktree`；描述与参数 schema 由 `scripts/generate-tool-catalog.py` 从 dsh tool-catalog 抽取）。配置键 kebab-case（`directory`/`name-prefix`/`git-command`/`node-command`/`timeout-ms`/`grace-ms`/`max-output-bytes`）；服务面 wire 增可选 `token`/`tool_call` 取消载体（`fr_wire::services::worktrees`）。两行保持 dsh shipped 休眠态不进入默认 bundle，经部署 patch 启用；行为（目录分配、Git 过滤禁用、保留产物错误文案、working-directory 进入）逐项对齐 dsh。
137. terminal/persistent-shell/LSP 工具族落地（2026-12-17，用户裁决 134 的第一个工具族切片）：(a) terminal 六件套（`terminal_open`/`terminal_read`/`terminal_send`/`terminal_signal`/`terminal_close`/`terminal_list`）随 `fr-tools-builtin` 在五个入口 bundle 默认注册，`tool:pty` section 与 terminal finalize listener 随家族挂载；行配置 `enable-run-in-background`（默认 true）驱动 `terminal_send` 的 `run_in_background` 参数/描述与后台禁用错误，`max-result-bytes`（默认 262144、最小 64）驱动后台 `outputLimitBytes` 与 render/finalize 截断；PTY 后端仍由 `fr-shell` 的 `terminal-backend: true`（五 bundle 已开）提供。(b) persistent shell（持久 `bash`/`pwsh` 会话）保持 dsh shipped 语义：不全局注册（与普通 `bash`/`pwsh` 同名冲突），由 preset 的 `persistent-bash`/`persistent-pwsh` 行经 scoped overlay 挂载（minimal preset 默认携带；standard/ptc/cordis 不挂）；行配置 `backend-type`/`timeout-ms`/`max-output-chars`/`description` 真正驱动 PTY spawn、命令超时、输出截断与持久工具注册描述，preset 行描述覆盖仍优先。(c) LSP：五个入口 bundle 默认挂 `fr-lsp`（`lsp` 服务）与 `fr-tool-lsp`（`lsp` 工具），无 provider 时工具保持可见并返回结构化 `LSP_UNAVAILABLE`；`fr-lsp-stdio` 因 `servers` 必填非空不进入默认 bundle，经部署 patch 启用。preset executor 的 managed allow 表同时纳入 `lsp` 与 `terminal_*`，使四份内置 preset 会话保持 dsh preset 的可观察工具面（不继承这两族全局工具）。本条取代条 55⑤「三行全休眠」与条 86(a) 中「六个 terminal_* 工具仍 bake-off」的表述，其余 55/86 裁定（owner/watch/alive、abort 探针、inject 增 tools、工具独立插件、minimal 持久 shell 挂载）不变；相对 dsh shipped base bundle 的有意差异（dsh base 不挂 lsp 服务/工具与 tool-terminal，terminal-bundle 为 opt-in）即为 134 要求的默认装配面，按 19.2 本条登记。

138. Hooks 桥落地（2026-12-18，用户裁决 134 范围扩展）：新增 `fr-hook-protocol`（纯 rlib：dsh `hook-protocol` 的 matcher/输出解码/决策归并/事件载荷/runner 与两桥共享桥运行时）、`fr-hooks-claude-code`（插件名 `fr-hooks-claude-code`，provide `hooks-claude-code`，dsh `packages/experimental/hooks-claude-code` 1:1）与 `fr-hooks-codex`（插件名 `fr-hooks-codex`，provide `hooks-codex`，dsh `packages/experimental/hooks-codex` 1:1）。两行保持 dsh shipped 休眠态不进入五入口默认 bundle，经部署 patch 启用。配置键 kebab-case：Claude 为 `config-path`/`plugin-root`/`project-dir`/`default-timeout-ms`（默认 600000）/`stderr-summary-max-chars`（默认 500）；Codex 为 `config-path`/`model`（默认空串）/`default-timeout-ms`/`stderr-summary-max-chars`。持久化事件 `hook/invoked`/`hook/result` 字段逐字对齐 dsh（`turn`/`point`/`dialect`/`matcher?`/`handlerId`；`turn`/`point`/`handlerId`/`decision`/`exitCode?`/`stderrSummary?`/`durationMs`），仅 session 与 turn 齐备时成对落盘；方言 payload、退出码 0/2/other 语义、deny>ask>allow 归并、unsupported/async 跳过告警、matcher literal/pipe vs regex、CC stdin 尾换行与 `CLAUDE_PROJECT_DIR` 环境、Codex SessionStart/UserPromptSubmit 纯 stdout 作 additionalContext、CC 专属 ask 均按 dsh 逐项移植。结构性偏差：(a) dsh 进程内 tools 扩展点监听改为 tools `pre-execute`/`post-execute` 回调端点（fr-wire 新增 `hooks_claude_code`/`hooks_codex` selectors，setup 期 grant tools 访问）；(b) dsh `agent/created` 的进程内 `agent.inject` 在 fr 由 fr-agent-loop 新增串行内核事件 `agent/created`（`{sessionId, source}`，create=startup/resume=resume）承载，桥在监听器暂存 SessionStart context 并在首个 `agent/pre-step` 前置进 claimed 批次（不产生对应的 `agent/inbox/spliced` 日志事件，模型可见 `user/message` 的 source kind 与顺序保持）；SubagentStart 仍经 agent inject 非唤醒注入活子会话；(c) fr 增设 `agent/turn-stopping` 串行内核事件（`{sessionId, turn}`，MODE_SERIAL）供跨插件 Stop 监听器在 turn 收尾前 steer；(d) 钩子命令经 shell 服务以 unowned transient job 执行（resolve→start→jobs wait→shell result→remove，不写 owner session 的 job 事件），取消载体为 tools abort-state / agent STATUS `cancelPending` / 宿主 `activation_alive(self)` 存活翻转（5s cancel settle grace）；(e) matcher 正则用 `fancy-regex`（覆盖 JS 常见回溯/lookaround 子集）替代 V8 RegExp；(f) 告警/错误前缀为 `fr-hooks-*` 插件名，配置读失败/解析失败的系统错误文案沿用 Rust 错误文本。

139. Webhook 域落地（2026-12-18，用户裁决「实现 webhook」，范围扩展 134）：新增 `fr-webhook`（provide `webhookRuntime`，dsh `packages/experimental/webhook` 1:1）与 `fr-webhook-github`（provide `webhook-github`，dsh `packages/experimental/webhook-github` 1:1）；两行保持 dsh shipped 休眠态，不进入五入口默认 bundle，经部署 patch 启用；fr-schema 增 `fr-webhook`（空对象）与 `fr-webhook-github`（`source`/`path`/`secret-env`/`max-body-bytes` 必填，kebab-case）。结构性偏差：(a) dsh `WebhookRule.run` 是进程内回调；fr 以规则插件端点契约承载——`webhookRuntime#register` 载荷 `{id, kind, run:{service, method}}`，worker 调 run 端点传 `{delivery}`，reply 为 `null` 或 `WebhookSessionRequest`；无跨 dylib `AbortSignal`，取消由宿主 `watch` 的 release-by-owner 通知与每规则取消标志在每个异步边界检查（对应 dsh `signal.throwIfAborted()`），release/teardown 等待 active invocations 收口（规则端点须及时返回）；fr 无用户 JS 规则模块，规则为 Rust 插件（fr-own；dsh 的 example `.mjs` 规则不移植）；规则 owner 由 `caller_activation` 记录，规则插件 setup 调 `host.watch(webhookRuntime, release-by-owner)` 实现 effect disposer 自动注销。(b) `agentPresets.acquireScope` 无载体（fr registry 为静态不可卸载配置）：预检以 `agentPresets#resolve` 校验存在性并拒绝 `broken`，创建后以 `agentPresets#select` 同步落 durable `agent-preset/selected` 并应用 plan（取代 dsh `agents.create` setup 内的 mount+append）；`workspace#detach_session` 增 fr-own 方法 15 承载回滚 `detachSession`（dsh 为进程内对象方法）。(c) `permission-presets` 服务增 fr-own 方法 5 `resolve` / 6 `set`（dsh 领域方法 `resolve(name)`/`set(session,name)` 的 wire 投影；`set` 走无 notice 的 plain `approval/policy` 追加），并对同会话 initial-permission pin 与 set/command 加串行锁，消除 fr `session/created` 异步 pin lane 与 webhook set 的竞写。(d) `webServer` 增 fr-own 方法 23 `unregister-route` 与路由注册可选 `maxBodyBytes`：精确路由 body 仍由 fr 载体缓冲（`maxBodyBytes` 为 per-route 上限），超限 413 响应文本 `request body is too large` 对齐 dsh handler；handler 收到已解码 body/headers，无法观察流式 aborted 细节，载体将其映射为 400。(e) session 创建的初始模型选择直接把捕获的 `currentSelection`（含 `reasoningEffort`）写入 agent create options（dsh 在 setup 内装 `agent/request` listener 的结构替代；显式 model 不读默认选择、不传 reasoningEffort，沿用 adapter 默认）。(f) webhook 用户消息 source 以 `MessageSource::Other` 原样携带 `kind:"webhook"` 与 `provider`/`source`/`deliveryId`/`ruleId`/`form:"notice"`/`summary`（fr-wire 未知 source kind 透传）。(g) `webhook-github` 在 setup 以 `grant` 把 `webhook-github` 端点面授给 `webServer` 载体调用；因 fr-web 的监听器在 web 入口 adopt 时才绑定，精确路由注册延迟到 `web/api/attach` 事件（listener id 1，与 `fr-web-api` 同一边）且幂等一次，teardown 注销；路由返回 `text/plain; charset=utf-8` 文本响应。

140. Workflow 域落地（2026-12-18，用户裁决 134 范围扩展）：新增 `fr-workflow`（纯 rlib：dsh `packages/workflow/workflow` 的服务缝词表、`validateMeta` 校验、meta 语句探测、provider/cap 解析、guest 结果解析与结果渲染信封，错误码/文案/UTF-16 截断逐字对齐）、`fr-workflow-ptc`（插件名/schema 键 `fr-workflow-ptc`，provide `workflowEngine`，dsh `packages/workflow/workflow-ptc` 1:1，guest 脚本 `js/guest.js` 从 dsh `guest-source.ts` 逐字抽取；inject `subagents`/`ptcRuntime`/`sandbox-policy`/`working-directory`/`session-persistence`/`jobs`）与 `fr-tool-workflow`（插件名/schema 键 `fr-tool-workflow`，provide `workflow-tool`，dsh `packages/workflow/tool-workflow` 1:1；inject `tools`/`workflowEngine`/`system-prompt`；注册模型工具 `workflow` 与 order 2600 的 `tool:workflow` section，描述/参数/用法文本由 `scripts/generate-tool-catalog.py` 从 dsh tool-catalog 抽取）。两行进入五入口默认 bundle（dsh base bundle 同含两行）；web presets 按 dsh 对齐（standard/cordis 启用、ptc disabled，executor managed allow 表纳入 `workflow` 并使 ptc/minimal 屏蔽）。配置键 kebab-case：engine 为 `provider`（默认 `spawn`）/`max-concurrent-agents`（默认 0=自动 `min(16,max(1,cores-2))`）/`max-total-agents`（默认 1000、最小 1）/`max-items-per-call`（默认 4096、最小 1）/`sync-timeout-ms`（默认 5000、最小 1）；tool 为 `tool-name`（默认 `workflow`）/`max-result-chars`（默认 50000、最小 1）/`enable-run-in-background`（默认 true，关闭时同时隐藏参数并拒绝调用）。行为面：`workflowEngine` 方法 describe/start/poll/cancel/dispose，start 同步校验 meta、拒绝 `export const meta` 语句、宿主脚本解析、provider 存在性与总 agent 上限、父会话 policy 与 PTC typescript 运行时；后台运行登记 owned job（kind `workflow`，completion 结果与 detail/render 信封同 dsh），`workflow/phase|log|agent-start|agent-end|end` 内核事件与 `tool-workflow/run-start|agent-start|agent-end|run-end` 持久记录（仅在顶层/父调用记录；append 失败后停止后续记录并告警）；foreground 结果映射 completed/cancelled/error 为工具值或错误文案，presentCall 为按 `meta.name` 命名的 generic 卡片；`workflow` 工具在调用 agent 缺失、后台禁用、后台 jobs 不可用等失败文案对齐 dsh。结构性偏差：(a) dsh 进程内 `WorkflowRun.result` Promise、run 方法/dispose 与取消回调均不可跨 dylib；fr 以非阻塞服务 handle + 10ms 轮询约定承载（`workflowEngine#poll` 返回 `{status:"running"}` 或 `{status:"settled", result}`；cancel/dispose 幂等），guest 脚本经 `workflowEngine` 回调端点（方法 100–104：begin/start-child/child-result/dispose-child/progress，载荷 `{runTag, args}`）回到宿主，wait 端点以 `{"pending":true}` 轮询；(b) fr-ptc 增第二个 provide 服务 `ptcRuntime`（方法 100–104：describe/start/poll/cancel/parse），通用 run handle 语义同上，binding 端点载荷包装 `{runTag, args}`，wait 端点 10ms 轮询；`fr-workflow-ptc` setup 以 `grant("ptcRuntime","workflowEngine")` 与 `grant("jobs","workflowEngine")` 分别允许 PTC 绑定回调与 jobs 外部生产者 cancel 端点调用宿主引擎；`ptcRuntime#parse` 在宿主侧以 Node `--input-type=module --eval` 执行 `new vm.Script` 等价检查，内嵌 launch 无 Node 可执行则跳过宿主解析由 guest 异步报告（`fr-ptc` 嵌入式运行时特有偏差），错误文案按 dsh `workflow script does not parse: ...` 前缀包装；(c) dsh 子代理 activation 的进程内句柄改为 fr-subagent 的显式交付模式（`delivery: "parent"|"caller"`，caller 模式不向父会话发 `subagent-settled` 通知也不注入返回指引，结果保留至 dispose）并新增方法 22 `provider-exists`、23 `activation-result`、24 `activation-dispose` 供引擎查询子代理存在性与收取/处置结果；workflow 子代理以 `delivery:"caller"` 启动，支持 `outputSchema` 结构化结果与独立 `provider`/`model` 路由覆盖；(d) dsh `jobs.start` 的进程内 starter/cancel/done 闭包改为 fr-shell jobs 的外部生产者方法 1014 `register-external`（登记 `kind/label/owner/toolCall/cancel:{service,method,payload}` 并返回 `jobId`，kill 时经 caller 转发取消端点）、1015 `append`（log 通道）、1016 `progress`、1017 `settle`（completed/failed/killed 与 result/detail）；workflow 后台进度镜像（phase/log/agent 行与 progress 行）与 job 结算由引擎线程驱动；(e) dougong 实例锁使 `on_event` 监听器无法在工具 execute 阻塞期间进入引擎插件，故 dsh 在 tool-workflow 插件内的持久记录与后台 job 镜像/结算合入 `fr-workflow-ptc` 引擎侧（外部可观察事件与记录字段逐字一致，不新增插件间事件监听）；(f) `fr-tools` 原始 schema 子集不接受 dsh 输出 schema 的 `result: {type:"json"}`，fr 注册表以 `result: {required:true}`（无类型约束）承载等价契约；`fr-schema` 增 `fr-workflow-ptc` 与 `fr-tool-workflow` 两行（键 kebab-case、未知键拒、默认值/上下界同上），`fr-wire` 增 `workflow`/`ptc_runtime`/`workflow_tool` 服务常量与 `jobs` 1014–1017、`subagents` 22–24 方法；`fr-config` 五入口 bundle 与 web presets、`fr-agent-preset` managed allow 表、`fr-ptc` descriptor provide 清单随两行更新；`doc/catalog/config-catalog.md` 由生成器更新；e2e `crates/fr/tests/workflow_e2e.rs` 以真实 cdylib 装配运行 foreground 脚本、双 spawn 子代理、工具结果与持久记录序列并断言父会话无子代理结算通知，以及 background 脚本的后台 job 登记/结算/job_output 结果交付；(g) dougong per-instance 锁使工具 execute 调用期间同插件其他服务串行化：模型在 workflow 子代理仍在启动/执行时调用 `job_output wait:true` 会阻塞 `fr-tools-builtin` 的 `plan-mode` pre-step 桥直至该 wait 返回（子代理随后继续，后台 job 结果经完成通知或 wait 返回后的 `job_output` 可正常收取）；这是既有 fr 工具载体锁模型对并行后台编排的串行化限制（dsh 在单事件循环内无此阻塞），登记为 19.2 条 140 结构性偏差，e2e 按完成通知后收取结果的路径验证 background 流程。其余 134 裁定（行为与协议 1:1、结构差异登记 19.2）不变。

141. SSH 远程域落地（2026-12-19，PRD 19.2 条 134 范围扩展）：新增 `fr-ssh`（cdylib+rlib，插件名/schema 键 `fr-ssh`，provide `ssh`，inject 空；dsh `packages/ssh/ssh` 1:1 行为——Config 键 kebab-case `host`/`launch`（`kind: node-script|executable`）/`helper`/`helper-hash`/`workspace`/`request-timeout-ms`(30000)/`max-frame-bytes`(64MiB)/`max-pending`(128)/`lease-ms`(30000)，校验 host 别名与绝对路径/pairing/上下界；OpenSSH master argv `-T -M -S <control> -o ControlPersist=no -o BatchMode=yes -o StrictHostKeyChecking=yes -o ForwardAgent=no -o ClearAllForwardings=yes -o ServerAliveInterval=10 -o ServerAliveCountMax=3 <host> <launch>`，launch 逐字 shell 引用；hello `{protocol:2,workspace,leaseMs,bootstrapPath?}` 后校验 protocol/hash/kind/bootstrapHash；`ptcLaunch` executable→embedded、node-script 需 verified bootstrap；心跳 leaseMs/3 独立容量、超时/取消不复放、连接丢失 fail-closed；方法 0 describe/1 hello/2 ptcLaunch/3 requestStart/4 requestPoll/5 requestCancel/6 streamAddress/7 streamRelease；客户端 rlib 提供可复用 Config/protocol/schemas/security/connection/client 供 helper 与三提供者链接）、`fr-ssh-helper-runtime`（rlib+`fr-ssh-helper` 可执行体，dsh `ssh-helper-runtime` 与 `helper.ts` 行为：严格首请求 hello 与二次/关闭拒绝、lease 过期与信号/EOF 清理、`fs.resolve/lstat/stat/list/readText/stream/next/streamClose/readBytes/readRange/write/edit` 及 fr 扩展 `fs.mkdir`（8MiB whole-text 帽、128 text stream 帽、target/policy 严格 schema、pull 流在子线程迭代、取消关闭迭代器）、`sandbox`（danger-full-access 拒绝 `does not need`、ConfinedArgv 事实）、`executable`（SUBPROCESS_EXECUTABLE_NOT_FOUND 码与 relative 拒绝）、`terminal.environment` 与 `process.prepare/start/done/wait/terminate`（128 容量、15s 预留失效、per-process 0700 目录与 0600 Unix socket、每流 256-bit capability）、`terminal.write/resize/inspect/activity/signal`（activity 保守 unknown/0）、collect 快照 RPC `{tail:base64,totalBytes}` 与 spill、pipe/inherit 原始流、stdin 流回压、清理聚合错误 `SSH remote process cleanup failed`）、`fr-fs-ssh`（插件名 `fr-fs-ssh`，provide `fs-ssh`，inject `ssh`，配置空对象；provide 方法 0 describe/1 resolve/2 stat/3 lstat/4 readText/5 streamOpen/6 streamNext/7 streamClose/8 readBytes/9 readByteRange/10 listDir/11 writeText/12 editText/13 mkdir/14 watch；把 fr FsTarget/policy/kebab intent 转 dsh camelCase helper schema 并映射 13 码 FsError；watch 无 RPC 拒绝 `Filesystem watching is not supported by this provider.`；setup grant `builtin-tools` 调 `fs-ssh`）、`fr-sandbox-ssh`（插件名 `fr-sandbox-ssh`，provide `sandbox-ssh`，inject `ssh`；方法 0 describe/1 confine，转 policy 并校验 facts，任何 helper 失败由调用方 fail-closed 为 `SANDBOX_UNAVAILABLE`，runner rule `leading_line_only` 由 allowed_exit_codes 缺失推导；setup grant `sandbox-policy` 调 `sandbox-ssh`）、`fr-subprocess-ssh`（插件名 `fr-subprocess-ssh`，provide `subprocess-ssh`，inject `ssh`；方法 0 describe/1 spawn/2 read/3 wait/4 terminate/5 resolveExecutable/6 write/7 closeStdin/8 waitOutput/9 dispose/10 hostExit 与 terminal 段 100 environment/101 spawn/102 write/103 resize/104 inspect/105 activity/106 signal/107 terminate/108 done/109 read；按 fr WireSpawnSpec 形状转 dsh spawn schema，连接 stdout/stderr 静态 collect cap 与 stdin 流，快照更新校验 `SSH helper returned invalid collected output coordinates`/`SSH helper rewound collected output`、匹配不可收集模式拒绝 `SSH helper returned mismatched output collection modes`、输出 reader 保留绝对字节偏移与 UTF-8 替代解码、terminate 幂等与 dispose 释放 forwarding token；setup grant `shell` 调 `subprocess-ssh`）；既有装配接线：`fr-tools-builtin` 增行键 `fs-backend: local|ssh`（FrDomain 增 `RemoteFs` trait 与 WireRemoteFs 经 HostLink 调 `fs-ssh`，processPathFromHostPath 远端起返回 null，修复 fs 面 METHOD_MKDIR 1016 dispatch/describe 缺口）、`fr-shell` 增行键 `execution-backend: local|ssh`（ShellService 增 `new_with_remote`，subprocess 面 1–10 直接转发 `subprocess-ssh`，LocalExecutor 经 ManagedProcess/OutputSource 与 remote.rs 远程 spawn+镜像，SandboxExecutor 复用同一 remote 路径）、`fr-sandbox` 增行键 `backend: local|ssh`（CONFINE 经 `sandbox-ssh`，失败一律带 `SANDBOX_UNAVAILABLE: ` 前缀）；schema 增 `fr-ssh` 完整行与三提供者空对象行，catalog 生成更新；五入口默认 bundle 不挂 SSH 行（dsh shipped 休眠态，经部署补丁插入 fr-ssh/fr-fs-ssh/fr-subprocess-ssh/fr-sandbox-ssh 并在行序上置于默认消费者之后以建立 grant，且把三后端键设为 ssh）；结构性偏差：(a) rustls 无 TLS-PSK 且 PRD 21 禁 OpenSSL，`security.rs` 以 capability 派生 HKDF-SHA256 + 双方随机数 HMAC 握手 + AES-256-GCM 认证记录承载逐流认证（保留「capability 仅经认证管理 RPC、缺失/错误 capability 不可达、原始字节不进记录层、错误证明后合法客户端仍可连接、双向认证/半关闭」安全性质；不实现 Node `PSK-AES256-GCM-SHA384` wire 互操作），因此 fr 客户端只与 fr helper 配对，dsh Node helper/客户端不能直接互连；(b) fr-shell 本地 subprocess 无 fd 7 control 通道，helper 对 `stdio.control:"pipe"` 在 start 前拒绝 `Remote subprocess provider did not establish fd 7`，fr WireSpawnSpec 不产生 control 请求；(c) `fr-subprocess-ssh` 的 spawn 在服务调用内同步完成 prepare/connect/start 后立即返回 handle（不做 dsh 客户端式异步准备期句柄，streamed stdin 写入在 spawn 返回后排队），terminate 在服务调用内等待远端清理完成；(d) `fr-subprocess-ssh` 暴露的方法号是本仓内部 provider 面（dsh `subprocess-ssh` 直接实现 `ctx.subprocess` 接口无自有服务面），fr 因服务名称单占槽而经 grant 委托机制接入，`fr-fs-ssh`/`fr-sandbox-ssh` 同理由（`fs`/`subprocess`/`sandbox` 本地提供者仍由既有 crate 单占）；(e) helper 用 fr 本地 provider 实现（fr-tools-builtin FsDomain/fr-shell subprocess+terminal/fr-sandbox LocalSandboxProvider），以 `plugin` feature 关断插件导出符号避免多 rlib 链接冲突，helper hello 的 `nodeVersion` 填 `fr-ssh-helper <version>` 仅满足 wire 字段形状（无 Node 运行时/嵌入 PTC worker；`ptcLaunch` 对 executable 仍回报 embedded 形状以保持接口）、launch `node-script` 仅保留配置/协议兼容不提供 JS helper 产物；(f) dsh helper process manager 的 native fd7 control、最小 5s 预留 TTL 测试面、未知 TLS identity 拒绝与细粒度并发 prepare/start 竞争在 fr 端口以同步 prepare/start 与 30s 预留关闭简化，collect 快照线程 10ms 轮询发送变化快照、final done 快照为准；(g) fr-terminal 后端（`fr-shell` 的 PTY 工具与持久 shell）在 SSH 行下未切换到远端终端提供者，`fr-subprocess-ssh` 已实现 terminal 服务和远端 helper PTY 但 fr-shell 原挂本地 BashTerminalBackend（已于 2026-12-19 裁决 145 接线：execution-backend: ssh 下注册 RemoteTerminalBackend，经 subprocess-ssh terminal 段 100–109 驱动远端 PTY；覆盖 terminal_*、persistent bash/pwsh 与 TUI /terminal）。其余 134 裁定（行为与协议 1:1、结构差异登记 19.2）不变。

142. settings 写面行 schema 校验落地（2026-12-19 裁决，关闭 19.2 条 50 的写校验缺口）：fr-settings `write` 在 `!!js` 文档保护之后、文档落盘之前，对声明行按 fr-schema registry 做写时校验——校验对象为「bundle 基值 ⊕ 新用户段」的有效表单值（merge_layers(base, next_section)，保留稀疏 patch 语义且与既有写测一致）；违规以 settings/rejected 拒绝（fr_schema::validate_plugin_config 的 `<plugin> config: <path>: <message>` 文案），文档不动、revision 不 bump、document-updated 不发射；registry 查缺的行保持 absent 不校验；`!!js` 文档优先保留原拒绝文案。钉测 a_write_violating_the_row_schema_refuses_without_touching_the_document。
143. FR_WEB_URL 模型 shell 注册接线（2026-12-19，关闭 19.2 条 78 尾句）：fr-tools-builtin builtin-tools 服务新增方法 206 METHOD_REGISTER_ENV_CONTRIBUTOR，载荷 {name, variables:{key:{description}}, values:{key}} 注册固定值 FR_* contributor（dsh shellEnv.register 拒绝族逐字，key/name/值校验与重复拒绝由 ShellEnvRegistry 执行）；fr-web 的 attach payload 增 surfaceContext，fr-web-connection 静态 inject 增 builtin-tools 并在 surface-context 为真且广告根非空时以 web-runtime/FR_WEB_URL（描述 "Advertised URL of the Fly Rafter Web GUI serving this session."、值=广告根，不含 token）注册；注册拒绝使 attach fail-closed（运行面承诺变量）。可观察面=模型 shell fr_env 含 FR_WEB_URL；结构上由 fr-web-connection 代 surface-context 注册（fr-web 仍零静态 inject，无 reentrancy 环）。钉测 register_web_url_sends_the_contributor_envelope_to_builtin_tools + static_wire_contributor_registers_and_enforces_duplicates + the_attach_payload_falls_back_to_the_listener_origin。
144. ShellEnvRegistry profile 内置键修复（2026-12-19，纠正 19.2 条 25 的 M1 缺席注记）：宿主 launcher 已在启动期发布 FR_PROFILE/FR_PROFILE_DIR 进程事实（19.2 条 88）；ShellEnvRegistry 增 with_launch_profile() 读取二者并纳入 collect 内置键（两者均非空才成对出现，缺席保持缺席），fr-tools-builtin setup 以之构造 registry；模型 shell 现可见 FR_HOME/FR_SHELL/FR_SESSION_ID/FR_PROFILE/FR_PROFILE_DIR 五键（dsh profileContext 可选槽 1:1）。钉测 collect_carries_the_profile_pair_when_present。
145. SSH 下远端终端后端切换（2026-12-19，关闭 19.2 条 141(g)）：fr-shell 增 RemoteTerminalBackend（实现 TerminalBackend）经既有 subprocess-ssh terminal 段 100–109 驱动远端 PTY；LocalPtySession 抽出 TerminalSessionHandle（local TerminalHandle 与 RemoteTerminalHandle 双实现），远端句柄 monitor 轮询 terminal.done/read、reader 喂 pump、写入/调整/inspect/signal/terminate 走对应的远端方法；ShellService::new_with_remote 在 execution-backend:ssh 且 mount_terminal 时注册 RemoteTerminalBackend（否则继续本地 BashTerminalBackend），bash/pwsh 沙箱策略与 confined_argv 仍经 fr-sandbox→sandbox-ssh（远端 runner argv）；覆盖 terminal_* 工具、persistent bash/pwsh 与 TUI /terminal。钉测 remote_backend_spawns_and_closes_over_the_subprocess_terminal_face；结构差异仍按 141 登记。
146. TUI 内置全功能 preset 与开发装配层（2026-12-20，用户裁决「TUI 必须覆盖目前已实现功能，方便开发和调试」）：新增 TUI 入口附加内置层 `tui-presets`（`crates/fr-config/src/bundles/tui/presets.yml`，`builtin_bundle_extras("tui") = ["tui-presets"]`，随 TUI bundle 之后进入 boot/dump 层栈），内含 fr 自有 Agent preset 声明行 `preset-full`（id `full`、name `Full mode`、order 5）及可选能力行。`full` 的插件清单把当前 fr 全部 48 个托管工具纳入 allow（标准/cordis 工具之外补 `terminal_*`、`lsp`、`create_worktree`、`working_directory`、session-query 五件套、持久 bash/pwsh、workflow、cordis inspect），executor 的行映射覆盖全部 48 项（`PRESET_MANAGED_TOOLS`）。`tui-presets` 同时挂载 `full` 引用的可选能力：`fr-worktree` + `fr-tool-worktree`（本机默认启用）、`fr-lsp-stdio`（默认 rust-analyzer，`FR_LSP_COMMAND` 覆盖）、`fr-hooks-claude-code`/`fr-hooks-codex`（`FR_HOOKS_CLAUDE_CONFIG`/`FR_HOOKS_CODEX_CONFIG` 未设时 disabled）以及 `fr-ssh`/`fr-fs-ssh`/`fr-subprocess-ssh`/`fr-sandbox-ssh`（`FR_SSH_HOST` 未设时 disabled；设置后 tools-builtin/shell/sandbox 三后端键切换为 `ssh`）。`fr-agent-preset` 注册表 `boot_layers` 随 profile 读取入口自身 bundle 与附加层，因此 TUI 名册为四个 dsh preset + 内置 `full`（web 仍只有四个 dsh preset；默认 preset 保持 `standard`，在 TUI 内 `/preset full` 切换）。此条仅作用于 TUI 入口的附加层：headless/acp/sdk/web 的 `fr.patch.yml` 与默认装配不变，其中 web 忽略本裁决；hooks/SSH/webhook 等原休眠行在 web/其余入口仍按条 55/134/138/139/141 经部署 patch 启用。`example/patch/fr.patch.tui-full.example.yml` 改为只把默认 preset 设为 `full`（合并进 `<FR_HOME>/fr.patch.yml` 生效）；MCP、外部 ACP 子代理（`fr-subagent-acp`）、webhook 需按用户配置插入，不在内置层伪造。钉测：`built_in_tui_full_preset_covers_every_managed_tool`、`every_preset_leaf_row_has_a_table_entry`（扫描 web+tui 两层）、`example_full_patch_registers_a_complete_default_preset`、`the_tui_profile_roster_carries_the_built_in_full_preset`、`the_tui_presets_layer_declares_full_and_the_optional_feature_rows`。
147. IDE 选区感知（2026-12-21，fr 自有能力，独立插件 `fr-ide` + VSCode 扩展 `editors/vscode/`）：VSCode 扩展起 `127.0.0.1:0` loopback WebSocket 服务端并写 `<FR_HOME>/ide/<port>.lock`（`pid`/`workspaceFolders`/`ideName`/`transport`/`authToken`；`FR_HOME` 未设为 `~/.fly-rafter`），握手头 `x-fr-ide-authorization`，推送 JSON-RPC `selection_changed`（`text`/`filePath`/`fileUrl`/`selection{start,end,isEmpty}`）。`fr-ide` 插件（provide `ide`，inject `working-directory`）后台 supervisor 每 2s 扫描锁目录，每个存活锁起 pump 线程连接 loopback 并按端口缓存最新快照；断线/清锁只清本端口，相同快照重发为 no-op（不复活已丢弃 pill）。服务面（`fr_wire::services::ide`）：`METHOD_DESCRIBE`、`METHOD_STATE {sessionId}→{pill,summary}`、`METHOD_CONTEXT {sessionId}→{text}`、`METHOD_DISMISS`、`METHOD_CONSUME`；每次读取经 `working-directory#METHOD_GET` 取当前会话 cwd，在读点判定 `filePath` 是否落在工作区内（词法规范化 + canonicalize 回退），域外窗口快照不进入 pill/摘要/上下文，`/cd` 后旧快照按新 cwd 重新求值。插件发射 fr 自有内核事件 `ide/selection-changed` 驱动 TUI 重绘；仅挂 TUI bundle（headless/acp/sdk/web 默认装配不变）。TUI 消费：输入栏显示期虚拟前缀 pill（不写入 `model.input`，不参与 `/`、`@`、补全与历史；宽字符/折行/光标/点击由 `input_layout::layout_composer` 统一计算），空输入 Backspace 丢弃 pill（Ctrl+X 保留复制语义）；提交时经 `ide CONTEXT` 取 `<ide-context>` 文本块（200000 字符帽、内嵌块标签中立化），成功后 `ide CONSUME`；服务端渲染的 `<ide-context>` 不显示在用户消息正文中，TUI 从其 `current file`/`selected` 派生一行 dim 摘要（`Block::IdeSummary`）显示在输出区用户消息下方（durable 日志回放同样派生）；会话日志 v4 schema 不增字段（摘要为 `<ide-context>` 投影），历史导入过滤该块。结构性偏差：连接侧不按 `workspaceFolders` 预筛（supervisor 无会话上下文，所有本地存活窗口连接、归属在读点强制）；扩展 TypeScript 源码在 `editors/vscode/` 非 workspace crate；`ide` 服务/事件为 fr 自有面（19.2 登记），`fr-schema` 增 `fr-ide` 空对象行并再生成 config-catalog。

148. SSH 远程执行后续优化需求（2026-12-20 用户裁决，未实现；需求草案已移入 `.planning/2026-12-22-ssh-opt/requirements.md`）：按用户明确语义，SSH 对 fr 是「工具」而非会话级后端锁定——多远端主机注册表 + 工具参数级 `host` 路由（同一会话可切换主机/并发隔离）；认证支持 SSH 证书（用户证书 + CA 校验）、密码（预先写入加密 vault，禁止明文配置/日志/argv/env，建议纯 Rust `age` 加密 vault + zeroize）与 helper hash 完整性 pin；不使用系统 OpenSSH（移除 `Command::new("ssh")` 与 streamlocal 转发），改用纯 Rust SSH 库并支持 Windows 客户端、自动重连、SSH channel 多路复用 helper 流、首次主机指纹确认与 known_hosts 兼容；远端缺失 helper/sandbox runner 时按架构探测并自动上传校验；TUI 使用 SSH 时自动弹窗展示主机/命令/输出/状态；不保留旧 `FR_SSH_*` 单主机与 `node-script` 兼容面。实现前须按合约流补正式 REQ/场景并登记 PRD 19.2 偏差；当前代码仍为单主机 OpenSSH master（19.2 条 141/145）。
149. TUI 剩余 parity 批（2026-12-22，fr 自有 UX 增强，消费 `doc/tui_opt.md` G-14/G-21/G-23/G-24/G-25/G-08）：(a) `render/latex.rs` 提供 LaTeX 数学到 Unicode 渲染（希腊字母/运算符/上下标/分式/根式/`\text`/矩阵环境、递归深度帽与 markdown 转义）并将 `$...$`/`$$...$$`/`\(...\)`/`\[...\]` 接入 markdown 预处理与流式块范围保护；`render/mermaid.rs` 渲染 flowchart/graph 与 sequenceDiagram（节点/边标签/分组/分号语句，未知类型回退代码块）。(b) OSC 7501 program-status：启动合并探针（CSI-u + OSC 7501）后按 terminal 应答启用，`working`/`blocked`（permission/question/auth，仅问题 header 首行且绝不发送 prompt 正文）/`idle`/`done`/`error`/`clear` 状态随 UI 帧发送，退出清理一律清除；`?1`/`?6`/`?7`/`?1048`/`?2004` 私有模式、origin 相对移动边界、应用光标键与 bracketed paste 转发，`/terminal` 单元格 OSC 8 点击打开 http(s) 链接（桌面门 + 有界等待/回收 opener）。(c) `subagents SEND` 增可选 `delivery: "steer"|"followUp"`（默认 steer），TUI 子代理 composer Enter=steer / Alt+Enter=follow-up，按子代理记录 queued/sent/claimed/failed 交付态（面板显示失败 detail）；`Manager::send_message_with_delivery` 保持父/子相邻与权限语义。(d) session-persistence 增 fr-own `METHOD_PERSISTED_DELETE=1013`（`{id}→{deleted}`，跨进程 `SessionWriteLease` 排他、live/pending 拒绝、后端目录删除与 cold cache 失效、dylib 门与派发登记），resume picker `Ctrl+D` 进入确认态（`y`/Enter 确认、`n`/Esc 取消），成功后移除行，`deleted:false` 也移除陈旧行并提示；范围仍不含终端内联图片（遵守决策 54），`regular` 固定视口/逐行 scrollback 文档模式与实时逐块 OSC 8/OSC 133 留作后续。不改变会话日志 v4、协议既有 wire 字段语义或服务注入拓扑。

150. TUI G-08/G-09/G-25 交互优化（2026-12-22，fr 自有 UX 增强，消费 `doc/tui_opt.md` 残余细项）：(a) `/tree` 行携带 TreeMeta（parent/prefix/title/named/fork/subagent）；`Ctrl+O`/`Ctrl+Shift+O` 循环 All/No subagents/Forks/Named 过滤，`Ctrl+←/→` 折叠/展开子树，`Ctrl+R` 复用 session-title RENAME 编辑节点标题并保留连接符与当前标记；picker 标题显示当前过滤，节点显示折叠标记，footer 提示更新；(b) question 由整屏 Clear 改为 `question_overlay_rect` 居中自适应卡片（36..100 宽、10..24 高，超长内容继续内部滚动/滚动条），`frame.question`/`question_inner` 与鼠标 hover/click/滚轮命中改为卡片矩形；未引入通用 focus stack（模态优先级仍由既有路由表集中维护）；(c) 子代理中断 `i` 改为二次确认：首次 `i` 置 `subagent_interrupt_confirm`，面板/预览显示确认提示，`i`/`y`/Enter 确认、`n`/Esc/Ctrl+C 取消，确认期间吞掉其他键；`subagent/end`、关闭面板/预览、清除行都会清空确认态；(d) workflow 可视化保持 `/workflows` 运行列表/可滚动详情 overlay（run 状态、phase、agent 计数、日志、error），不提供 DAG/流程图视图。不改变会话日志 v4、协议 wire 或服务注入拓扑。
