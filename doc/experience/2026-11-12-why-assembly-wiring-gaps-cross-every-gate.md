# 为什么 fr 会漏接线：/plan 缺陷的底层原因（装配完备性盲区判例）

| 项 | 值 |
| --- | --- |
| 记录时间 | 2026-11-12 |
| 触发缺陷 | TUI `/plan`（开启）必炸 `plan-mode requires the turnBoundary session projection`；同根断裂面：`exit_plan_mode` 工具（mid-turn set）、goal 工具 `open_turn_events`（`GOAL_TOOL_DRIVER_REQUIRED`）、session_query `caller_of` 静默降级 |
| 根因位置 | fr-agent-loop 从未把 `turnBoundary`/`inbox` 投影注册进 fr-session-projections（dsh 真源 `packages/core/agent-loop/src/index.ts:378-380` 激活期注册） |
| 历史证据 | `git log -S turnBoundary -- crates/fr-agent-loop/`：2e26b4f（切片 7）引入 fold 纯函数，此后全程零 `METHOD_REGISTER` 调用——**注册不是丢失，是从未写下** |
| 修复 | Phase 33（fold 端点载体，commit 待填）；经验本文 |

## 0. 表面原因与底层原因的分界

表面原因（一句话就能说完，也因此毫无防再发价值）：「agent-loop 忘了注册投影」。

底层原因是一条例外规则的合取：**每一个都是独立的必要条件，去掉任何一个，这枚地雷都不会埋下**。逐条拆开。

## 1. 底因一：wire 化把装配错误从「构造期崩溃」降级为「运行时可选缺失」

dsh 与 fr 的本质差异不在「谁有 bug」，而在**接线完整性由什么载体强制**：

- **dsh（进程内对象引用）**：`sessionProjections` 是一个真实的 registry 对象。注册方与消费方共享同一进程作用域——plan-mode controller 消费投影时拿到的是对象引用，`ReactLoopInbox` 的构造函数**显式接收** projections registry（`inbox.ts:70`：「the standard Inbox projection registered by AgentLoop」是构造前提）。在这个架构里，「没注册就没法消费」是物理事实：引用不存在就是 `undefined`，构造期或首调期立刻炸，且炸点就在写代码的人眼前。
- **fr（wire 协议字符串解析）**：字面全插件架构把一切消费变成 `require(service_name, method, payload)`——服务名是**运行时字符串**。消费方（fr-tools-builtin 的 plan_controller）与注册方（fr-agent-loop）是两个独立 dylib，编译期互不可见；`STATE_OF("turnBoundary")` 对未注册 key 返回 `None`，不炸、不报错、不产生任何编译期或加载期信号。链路一路绿到唯一 fail-closed 的消费点（`has_open_turn`）才变成错误。

**翻译税的本质**：wire 化买到了字面全插件的时间可组合性（热插拔、realm 隔离、独立编译），代价是把 dsh 由对象图免费提供的「接线必达」保证变成了纯运行时约定。对象图里漏接线是编译错误；wire 图里漏接线是一个安静的 `None`。这一类 bug 是架构翻译的**结构性产物**，不是实现者的随机失误——但不做对拍机制，它就必然发生。

## 2. 底因二：「激活期副作用」落在 1:1 对齐口径的解释盲区

PRD 的 1:1 口径是「**行为与协议**对齐 dsh」：工具名、提示词文本、会话格式、SDK/ACP wire 逐字。这个定义域清晰覆盖了数据结构与协议文本——所以 22f 能把 35 个工具 schema 对到逐字节、22e 能对拍 golden session 日志。

但 dsh 的接线义务不写在这些面上。它们写在**激活期 effect 清单**里（`ctx.effect(() => ctx.sessionProjections.register(...))`、`ctx.agents.setFactory(...)`、declare/grant/listen）。这些副作用：

- 不是 wire 协议（没有报文可比对）；
- 不是提示词（没有文本可逐字）；
- 不是会话格式（golden 对拍看不到它们——注册表状态不进日志）。

于是 1:1 对齐清单在结构上**没有「装配图」这个维度**。实现者读 dsh 源码时的抽样模式是「读要移植的函数」——`turn_boundary.rs` 的 fold 函数逐字移植了（fold 语义、camelCase 钉测都齐），但 `index.ts:378` 那行 effect 属于「义务」不属于「函数」，勘察时没有义务清单可对照，它就消失了。**义务随引用走，fr 的引用断了，义务没有跟着走。**

这不是口径本身的错——「行为」完全可以解释为包含装配行为——是解释者（本会话的实现链）选择了窄解释且无机制纠正窄解释。

## 3. 底因三：五道门全是合同的投影，合同漏一条 = 全链盲区

fr 的门禁栈：合同 → 场景绑定测试 → lifecycle → guard → cargo 四关。逐层看它们为什么全绿：

| 门 | 它实际验证什么 | 为什么拦不住 |
| --- | --- | --- |
| 合同三门 | 合同内部质量（确定性/可测性/覆盖度） | 验证已写条款的质量，不验证条款全集的完备性 |
| 场景绑定测试 | 绑定的真测通过 | 注册场景根本没被写下 |
| lifecycle | 每场景的选择器跑真测 | 42/42 过=「诚实的绿」——验证存在物，不质问缺席物 |
| guard | 全仓合同一次验证 | 同一合同系的投影，合同漏=守卫漏 |
| cargo 四关 | 写出来的代码是对的 | 零警告零错误约束质量，不约束完备性 |

**每一道门验证的都是「写了的东西写得对」，没有一道门验证「该写的东西写全了」。** 完备性只有两个可能的信息源：合同全集（本次漏）与真机行为验证（TUI 冒烟剧本直到本次修复才加 /plan 探点）。两头都空，地雷畅通。

## 4. 底因四：替身边界与假阴性路径让浅覆盖显得很深

两层叠加：

1. **替身边界**：fr-commands 的 `/plan` 文案族测试用 fake CommandHost stub 掉 plan-mode 服务应答（`tests/builtins.rs:622-638`）；plan_controller 的单测用 fake PlanSeams。两层替身在各自合同场景内都是**诚实且必要的**（域逻辑本就该隔离测），但它们的并集把「真实装配链」留成了无人区——没有一个测试站在真装配上问过「STATE_OF('turnBoundary') 到底返回什么」。
2. **假阴性路径**：`/plan off` 在 plan 未开启时经 `set()` 的 Noop 早退（`plan_controller.rs:149-151`）**根本不会触达 has_open_turn**——任何只测 `off` 的浅验证都会绿。假阴性路径的存在让浅覆盖不仅不足，而且**自我证实**。

## 5. 底因五：fail-closed 纪律的发现时点副作用

fail-closed 是对的（数据无损、错误明确、绝不静默放行——本次 v4 日志 reasoning 与 plan 状态均完好）。但它的报错只出现在 **TUI 交互路径**：headless/ACP/SDK 的 e2e 全都不调 plan-mode SET，所以三条主入口的 e2e 全绿给了强但错误的整体信心。错误文案唯一暴露给真人的路径，恰好是实机验收覆盖最薄的面。**fail-closed 决定了「炸得干净」，不决定「炸得早」。**

## 6. 这是第三例同型缺陷——底型的正式命名

| 案例 | 接线义务 | 为什么漏 |
| --- | --- | --- |
| 22h skills 破环 | agent-loop grant 三消费方 + 子 realm 声明链 | grant 只授权父激活，子 realm require 仍 undeclared——「单边 grant 不够」（22h 裁决原话） |
| tui_bug.md reasoning | Block::Reasoning 构造点 | 变体+渲染分支在，合同零场景，死代码穿门 |
| 本次投影注册 | agent-loop 注册 turnBoundary/inbox | fold 函数逐字移植，激活 effect 无对拍清单 |

共同底型：**跨激活接线义务没有强制性载体**。对象图架构里义务由引用承载；wire 架构里义务只能由「机器可验的外部载体」承载——合同 MUST 条款、装配对拍清单、或 boot 期注册表断言。三者缺位时，每一条新接线都是一枚新地雷。

## 7. 防再发机制（结构化对策，不是「下次小心」）

1. **激活副作用对拍清单**（补 22f 缺的维度）：以 dsh 各包 `index.ts` 的 activation effects 全集（register/grant/declare/listen/provide/setFactory）为基准，逐包对拍 fr 对位 crate 的 setup。一次性普查落 findings，此后每片开工勘察必过这张清单。
2. **合同模板**：凡合同里出现「消费服务 X 的投影/状态」场景，必须携带对应「提供方激活期注册 X」场景——消费方存在即证明注册义务存在。本片已按此补四场景。
3. **真装配链钉测**：fake vtable 驱动**真实 setup** 的钉测形态（本片 `setup_registers_turn_boundary_and_inbox_with_fold_grant`）作为跨插件接线测试的判例形状——替身可以stub 服务应答，但 setup 本身不许 stub。
4. **host_boot 注册表断言**（候选，待裁）：boot 健康检查已断言 artifact 清单，扩一维「期望投影注册表/期望 grant 表」差集断言，把装配完备性变成开机即验的门。
5. **冒烟剧本对命令面全覆盖**：命令面板 LIST 被测过，EXECUTE 的投影依赖链没有探点——五内置命令逐一加 EXECUTE 探点（本次 /plan 已入）。

## 8. 诚实的归因

以上五条底因里没有一条指向「运气差」。1:1 口径的窄解释是我做的，勘察的抽样偏差是我做的，「合同没写所以不做」是我对七步流第 3 步的误读（它约束不越界，不免除完备性对拍义务）。dsh 不会以同样方式出这个 bug，不是因为 dsh 的工程师更细心，而是因为对象图架构让这类遗漏**没有藏身之处**；fr 选择了 wire 架构，就必须为它补建 dsh 免费获得的强制载体——这个认识晚了三例，本判例是补建机制的起点。

## 附：本次修复的验证账（判例锚点）

- 合同四新场景 lint Quality 100%；agent spec lifecycle 42/42 quality 1.0
- tui 冒烟 /plan 探点首轮实跑即绿（修复前同探点必炸）
- `fold_endpoint_folds_the_cold_log_rows` / `fold_endpoint_reconstructs_pending_inbox_input` / `setup_registers_turn_boundary_and_inbox_with_fold_grant` / `tmux_smoke_covers_approvals_questions_holdback_and_exit` 四选择器绑真测
