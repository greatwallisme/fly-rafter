spec: task
name: "M5 W1-e-3 Web 核心面组件（列表/新建/续用/时间线/prompt/cancel/审批/提问 + $events 注册）"
tags: [requirements, web, frontend, components, w1e3]
satisfies: [REQ-FR-WEB-COMPONENTS]

---

M5 Web 入口 W1-e-3（附录 v3 §12 W1-e 行；REQ-FR-WEB-COMPONENTS 五条款）：把 W2 已收口的后端面（session 19 unary + follow/control 流 + $events 桥）接到样本页（`doc/appendix-web-sample/`，组件真源）的核心交互上。交付 `web/src/api/`（RPC/流/$events 装配层）+ `web/src/state/`（应用状态）+ `web/src/components/`（React 组件）+ App.tsx 真装配，替换 W1-e-1 的占位壳。几何与令牌逐值来自样本页转写（2026-11-24 用户裁决：样本保真由本片 code-review 人工对照样本页，无机械钉测；行为面 vitest 归 `scripts/check-web.sh`，spec 场景只绑 Rust 文件面探点）。

## Constraints

- 组件 DOM 类名/几何常量逐值来自样本页转写（`doc/appendix-web-sample/index.html`+`app.js`）；不发明样本与 dsh 之外的交互语义
  <!-- lint-ack: coverage — 样本几何/令牌对齐由本片 code-review 人工对照样本页（2026-11-24 用户裁决：无机械钉测）；组件几何类名锚场景承担类名存在性断言 -->
- 不引入任何新 npm 依赖（React 18 既有；无状态库、无 markdown 渲染库；文本内容按 React 默认转义=样本 escapeHtml 等价语义渲染，markdown 富渲染不在本切片）
- `web/src/transport/**` 是 W1-e-2 已收口面，本切片只消费不得修改；发现传输缺陷走单独缺陷切片
- `$events` 是唯一 generation 源（ConnectionController.generationSource）；业务流（session.follow/control）走 mux open，流终止不驱动全局 generation 重连
- 审批/提问 waterfall 应答经 `$events/result` 三形 outcome 回传；断链时前端呈现不可用态，绝不伪造成功（fail-closed 呈现面）
- 白名单订阅表=fr-wire `FORWARDED_EVENTS` 28 条的前端投影：live/new-emit 的 emit 条目 + 2 waterfall 注册；Dead/Excluded 条目不写进订阅注册
- 不得改 `web/src/styles/`（样本 CSS 逐字节真源）、`web/package.json`、`web/vite.config.ts`、`scripts/check-web.sh`、`scripts/check.sh`
- Rust 探点只读文件，不派生 node/npm 进程（四关 nodeless 全绿既定裁定）
  <!-- lint-ack: coverage — 已收口面（transport/styles/check 脚本）由 Forbidden 边界机械约束（BoundariesVerifier 对 Allowed Changes 之外的新增改动报违规），无场景可验；W1-e-2/W1-e-1 同判例 -->
- 组件 DOM 类名/几何常量逐值来自样本页转写（`doc/appendix-web-sample/index.html`+`app.js`）；不发明样本与 dsh 之外的交互语义

## Decisions

- 模块布局：`web/src/api/`（`rpc.ts` session 六方法调用封装、`stream.ts` follow/control mux 消费、`events.ts` 白名单注册表 + waterfall 分发、`connection.ts` 三件组合装配）、`web/src/state/`（`app-store.ts` 单实例 store + `useSyncExternalStore`，无新依赖）、`web/src/components/`（Sidebar/SessionList/Composer/ChatFlow/ApprovalCard/QuestionCard/Toasts）、App.tsx 装配
- e2e 工具维持既裁 Playwright（2026-11-25 用户问询 Cypress 后确认自动化面 Playwright 更强；基线落 Phase 4 待办项、W6 九项全量，本切片不受影响）
  <!-- lint-ack: decision-coverage — e2e 属 W6 面（REQ-FR-WEB-9 条款承载），本切片无 e2e 场景可验 -->
- 时间线历史回填按 dsh 权威形状：进入会话先 `session.follow` 开流，snapshot 首帧内嵌初始历史页（header/cursor/records/hasMore/projections；dsh `SessionHistoryController.follow` 服务端 paginate 到 cursor）；`hasMore=true` 时经 `session.page({address, throughSeq: cursor, beforeSeq, turnWindow})` 向更早回溯（dsh `ui-plan/plan-resource.ts:52/68` 判例）。知识 REQ-FR-WEB-COMPONENTS-2 的「先 page 后 follow」顺序文本在 wire 上不可满足（`throughSeq` 必显式且 ≤ cursor，唯一来源是 follow snapshot）——按 PRD 1:1 口径落 dsh 形状，偏差已记录 findings 并在交付回执向用户点名
- prompt 信封逐字 dsh `SessionPromptRequest`：`requestId=randomUuid()`（客户端铸造）、`sessionId`、`mode:'queue'`、`content:[{type:'text',text}]`、`clientTimeZone=Intl.DateTimeFormat().resolvedOptions().timeZone ?? 'UTC'`；续用不发额外 resume 请求（后端 ensure_live 负责）；`session/agent-busy` 等错误码以错误行如实呈现
- 审批卡决策词逐字 dsh `ApprovalDecision = 'allowed-once' | 'rejected'`（样本页描述文案保留 fail-closed 语义注释）；应答 outcome `{kind:'result',value:{answer:<词>}}`；提问卡应答 `{kind:'result',value:{answers:[{id,selected,custom?}]}}`（`question_reply` 认领形状）；waterfall 帧的 `signal` abort 或 answerer 被替换 → 卡片呈现不可用态并结算 `rejected` 形 outcome，不伪造成功
- 两类 waterfall（`approval/request`/`user-questions/request`）经 `setWaterfallAnswerer` 单一 answerer 入口按 `delivery.event` 分发到对应卡片
- 会话行标题投影逐行 dsh `displayTitleOf`：durable title（本 build 行无）→ `cwd` basename → `sessionId` 兜底；行状态点映射 dotClass（running/completed/waiting/idle）；列表水印 SHOW_MORE 基线 5（样本 app.js 逐值）
- 断连呈现：ConnectionState 'disconnected' 时发送按钮禁用 + toast 行如实呈现；连接状态不在样本页中另有 chrome（样本为静态演示），不发明新几何
- Rust 探点文件 `crates/fr/tests/web_components_contract.rs`：读 `web/src/**` 源码断言会话面调用形状、时间线流消费形状、白名单投影表、样本几何类名锚、审批/提问 wire 形状、错误行与断连呈现、探点自身无进程派生

## Boundaries

### Allowed Changes
- web/src/api/**
- web/src/state/**
- web/src/components/**
- web/src/App.tsx
- web/src/main.tsx
- web/tests/components/**
- crates/fr/tests/web_components_contract.rs
- specs/generated/task-req-fr-web-w1e3-components.spec.md
- .planning/2026-11-22-m5-web-entry/**

### Forbidden
- 不得改动 web/src/transport/**、web/src/styles/**、web/test-fixtures/**、web/tests/transport/**、web/package.json、scripts/check-web.sh、scripts/check.sh
- 不得引入新 npm 依赖或 node 原生 API 进浏览器代码路径
- 不得在组件里伪造后端数据（空态/错误态/不可用态如实呈现）
- 不得把 node/npm 依赖引入 cargo test 路径

## Completion Criteria

Rule: api-surface — 会话面与时间线面装配（文件面探点 + vitest 行为面归 web 门）

场景: 会话面 api 模块就位
  替身: 只读文件探点（Rust 读 web/src/api/rpc.ts 断言调用信封形状，无网络 I/O）
  <!-- lint-ack: verification-metadata-suggestion — 文件面探点非外部 I/O，无替身/层级可选；W1-e-2 判例同形状 -->
  Test:
    Package: fr
    Filter: the_session_api_surface_composes_the_transport_caller
  假设 web/src/api/ 就位
  当 读源码断言
  那么 session.list/create/page/prompt/cancel/search 六调用经 RpcCaller('/api', ...) 组合；prompt 信封含 requestId/mode:'queue'/content/clientTimeZone 四字段；续用路径无独立 resume 调用

场景: 时间线流消费面就位
  替身: 只读文件探点（源码形状断言）
  Test:
    Package: fr
    Filter: the_timeline_api_consumes_the_session_stream_shapes
  假设 web/src/api/stream.ts 就位
  当 读源码断言
  那么 follow 经 mux open 消费 snapshot（header/cursor/records/hasMore/projections 五键）+ event/assistant-stream 帧；assistant 帧按 start/chunk/end 消费；hasMore 经 page({throughSeq:cursor, beforeSeq}) 回溯；control 消费 baseline/projection 帧

场景: 错误行如实呈现
  替身: 只读文件探点（Rust 读组件源码断言错误码→错误行映射路径，无网络 I/O）
  <!-- lint-ack: verification-metadata-suggestion — 文件面探点非外部 I/O -->
  Test:
    Package: fr
    Filter: error_surfaces_render_backend_failure_rows_verbatim
  假设 后端返回业务错误
  当 组件渲染错误
  那么 session/agent-busy、gateway/internal、gateway/bad-request 错误码走错误行渲染路径，不伪造成功结果

场景: 业务流终止不驱动重连
  替身: 只读文件探点（Rust 读 web/src/api/stream.ts 断言消费路径无 generation 重连，无网络 I/O）
  <!-- lint-ack: verification-metadata-suggestion — 文件面探点非外部 I/O -->
  Test:
    Package: fr
    Filter: the_timeline_api_consumes_the_session_stream_shapes
  假设 session.follow 收到 terminal/error 帧
  当 流结束
  那么 仅该会话时间线呈现终态；流消费路径无 generation 重连调用（$events 是唯一 generation 源）

场景: 断连状态驱动 chrome
  替身: 只读文件探点（呈现路径形状断言）
  Test:
    Package: fr
    Filter: connection_state_surfaces_drive_the_frame_chrome
  假设 ConnectionState 翻转
  当 状态进入 disconnected
  那么 发送按钮禁用且 toast 如实呈现；connected 恢复解除禁用

Rule: events-registry — 白名单订阅注册

场景: 白名单订阅表前端投影
  替身: 只读文件探点（Rust 读 web/src/api/events.ts 断言注册表与 fr-wire 表逐字同值，无网络 I/O）
  <!-- lint-ack: verification-metadata-suggestion — 文件面探点非外部 I/O -->
  Test:
    Package: fr
    Filter: the_forwarded_event_registry_projects_the_fr_wire_whitelist
  假设 fr-wire FORWARDED_EVENTS 28 条为真源
  当 读 web/src/api/events.ts 断言
  那么 28 条事件名逐字在表；live/new-emit 的 emit 条目走 subscribe 注册、两条 waterfall 走 answerer 注册；api-session/* 五条映射列表刷新；Dead/Excluded 条目（deepseek-account/*、cordis/*、plugin-market/changed、plugin-manager/*、settings/document-updated、schedule/changed、llm/adapters-updated、permission-presets/catalog-changed、agent-preset/selected）不在注册路径

场景: 死源不注册（负面）
  替身: 只读文件探点（负面断言）
  Test:
    Package: fr
    Filter: the_forwarded_event_registry_projects_the_fr_wire_whitelist
  假设 emit 帧携带死源事件名
  当 事件到达
  那么 订阅表无该事件名（负面断言写进探点）

场景: hasMore 经 page 向更早回溯
  替身: 只读文件探点（回溯路径形状断言）
  Test:
    Package: fr
    Filter: the_timeline_api_consumes_the_session_stream_shapes
  假设 follow snapshot 携带 hasMore=true
  当 时间线装配层回溯
  那么 调用 page({address, throughSeq: cursor, beforeSeq, turnWindow})，按 dsh follow-first 形状（snapshot 首帧内嵌初始历史页）组织时间线装配

场景: 提问卡 answers 形状
  替身: 只读文件探点（wire 形状断言）
  Test:
    Package: fr
    Filter: the_question_card_answers_shape_matches_the_wire
  假设 user-questions/request waterfall 帧到达
  当 用户作答
  那么 outcome 为 {kind:'result',value:{answers:[{id,selected,custom?}]}}；question_reply 只认领 value.answers 数组形状

Rule: sample-fidelity — 样本几何锚与审批词汇（几何/令牌保真由 code-review 人工对照样本页）

场景: 组件几何类名锚
  替身: 只读文件探点（类名锚断言）
  Test:
    Package: fr
    Filter: component_sources_carry_the_sample_geometry_anchors
  假设 web/src/components/** 就位
  当 读源码断言
  那么 样本关键类名逐值出现：sbRoot/newSession/searchInput/sessionRow/rowTitle/sessionOverflowButton/chatColumn/flowItem/userBubble/userMeta/flowItemResponse/assistantBody/qcFrame/qcCard/qcEyebrow/qcOption/inputCard/composerInput/placeholder/toBottom/toastWrap/shimmer（turnProcess 统计行与 statsPill 头部面属 turn 统计/会话统计切片，本切片无数据源不发明文案——code-review 整改记录）

场景: 会话行标题投影链
  替身: 只读文件探点（投影链形状断言）
  Test:
    Package: fr
    Filter: component_sources_carry_the_sample_geometry_anchors
  假设 后端行不带 durable title
  当 行渲染
  那么 标题链逐行 dsh displayTitleOf：cwd basename 优先、sessionId 兜底；状态点按 running/completed/waiting/idle 映射 dotClass；SHOW_MORE 基线 5

场景: 审批词汇与 outcome 三形
  替身: 只读文件探点（词汇与 wire 形状断言）
  Test:
    Package: fr
    Filter: the_approval_vocabulary_and_outcome_shapes_match_the_wire
  假设 approval/request waterfall 帧到达
  当 用户选择允许/拒绝或链路断裂
  <!-- lint-ack: bdd-implementation-detail-step — 审批卡双钮（允许/拒绝）是样本页几何真源的可观察出口，非实现细节 -->
  那么 决策词集逐字 'allowed-once'/'rejected'；应答 {kind:'result',value:{answer:<词>}} 经 $events/result 回传；断链/abort 呈现不可用态且结算 rejected 形 outcome（不伪造成功）

Rule: web-gate-live — 门实跑（check-web.sh 回执，lifecycle 外部证据）

场景: 探点不依赖 node
  替身: 只读文件探点（无进程派生）
  Test:
    Package: fr
    Filter: the_component_contract_probes_never_shell_out
  假设 nodeless 环境
  当 cargo test -p fr --test web_components_contract
  那么 全绿（探点源码无进程派生形状，只读文件）

场景: vitest 行为面全绿（check-web.sh 回执，lifecycle 外部证据）
  Test:
    Package: fr
    Filter: the_component_contract_probes_never_shell_out
  替身: web 门自身（./scripts/check-web.sh 本地实跑回执进提交说明）
  审核: human
  假设 node/npm 可用
  当 fake transport doubles 驱动组件行为钉测在 check-web.sh vitest 步运行
  那么 列表渲染/新建切换/搜索错误行、follow snapshot 回填+增量追加+assistant 流式、prompt 信封与 busy 错误行、cancel、审批三出口（allowed-once/rejected/断链）、提问 answers、白名单分发与死源忽略全部通过

## Questions

<!-- lint-ack: open-question — 无未决问题；本节按 parse 结构要求存在 -->
- [x] 已解决: 无未决问题（2026-11-25 勘察收口；page/follow 顺序偏差按 1:1 口径落 dsh 形状，见 Decisions 与 findings.md）。
