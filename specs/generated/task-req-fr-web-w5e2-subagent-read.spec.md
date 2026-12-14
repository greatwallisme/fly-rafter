spec: task
name: "M5 W5-e-2 子代理读面：注册协议 view 端点根修 + session.list 子会话行 + 谱系导航与只读 composer"
satisfies: [REQ-FR-WEB-SUBAGENT]
tags: [web, entry, rpc, subagent, projections, m5]
---
## 意图

让 Web 端能看见并进入子会话：会话头在子会话上给出谱系切换器、根会话给出子级计数触发器，选中子会话后 composer 换成只读接管面。落地的同时根修一处既有缺陷——投影接管的交付边缘没有执行 dsh 的 `wire.view`，把内部 fold 状态直发浏览器（本片的 `subagentCatalog` 正踩在上面）。根修走**注册协议加 owner 侧 view 端点**（2026-11-26 用户裁决 B 案）：中央裁剪表 `fr-wire::delivery_view` 废除，九个 owner 插件各自注册并实现 view 端点，relay 逐行调用；push 载荷携带 registrant 自算的 wire 值以免构成 owner→relay→owner 实例锁环。同时把 `session.list` 对齐 dsh（列出子会话、只跳过无 cwd 的记录），补齐 `validateAddress` 的两条拒绝臂。

## 决策

- **注册协议形态**：`METHOD_REGISTER` 增可选 `view: {service, method}`；缺失 = host-only 单元（`METHOD_VIEW` 跳过该键、`serve_update` 不发布该键的变更帧——对齐 dsh `wire` absent 的 `snapshot()`/`cachedSnapshot()`/change-feed 三处跳过）。`ViewEndpoint` 与 `FoldEndpoint` 同形，`ViewCaller` trait 由宿主 `WireViewCaller` 经 require 实现。
- **共享键的 view 声明必须一致**：同 key 的两个注册方若一处声明 view、另一处不声明，注册被拒（`already registered with a view endpoint`）；缺此约束时交付形状会随激活先后来回变化。
- **view 拒绝 = 省略该行**：owner 应答缺 `value` 键等价于 dsh `wire.viewSchema.parse` 抛错，`METHOD_VIEW` 省略该行且不计入 `asOfSeq`。relay 不做 schema 复校（owner 是唯一的形状权威）。
- **push 不回调 owner**：`serve_update` 载荷新增可选 `view` 字段，由 registrant 携带自算 wire 值；relay 原样作为变更帧 `value` 发布，缺失 `view` 的 push 不发布变更帧。理由：owner → relay → owner 是跨实例环，dougong 等待图必然报 `reentrancy_cycle`（设计文档 D-V3-3 2026-10-25 修正）。dsh 在 registrant 内执行 `wire.view`，这里是同一分工，结构差异仅在「值随 push 携带而非回调」。
- **九处 owner 端点**（选择子为本 artifact 的空闲带，避开既有 band）：fr-tools-builtin 921-924（todos/goal/userQuestions/plan）、fr-subagent 921-924（subagentCatalog/subagentTiming/subagent/agentPreset）、fr-token-meter 7-9（tokenUsage/contextPressure/contextBreakdown）、fr-session-title 1707（title）、fr-permission-presets 4（permissions）、fr-working-directory 907（workingDirectory）、fr-agent-loop 20（inbox）。
- **三个 dsh 无 wire 的键不注册 view**：`turnBoundary`、`titleInput`、`sandboxMode`——此前会被直发浏览器，现在正确弃权（dsh `snapshot()` 显式跳过）。
- **`permissions` 的 view 在 owner 侧派生**：`{currentValue: domain.derive(&state.knobs, sandbox_mode)}`——derive 需要插件本地 preset 表与 `SandboxModeRead`，这正是 owner 端点存在的理由。
- **交付边缘不再裁剪**：web-api `view_rows` 与 gateway `projection_changed` 原样透传 relay 的 wire 值；`fr-wire::delivery_view` 整文件删除（无调用点即不留死代码）。二次裁剪会把已裁的 `{active,pending}` 再当 host 形裁一次，实测把 `pending` 永远压成 false。
- **`session.list` 对齐 dsh**：列出每个持久会话（含 `origin=subagent`），仅跳过无 `cwd` 的记录。子会话行携带 `origin`/`parentSessionId`；侧栏自己用 `sessionVisible` 隐藏子会话行。
- **`validateAddress` 两臂**：普通 session 地址命中子会话 → `session/agent-busy`（`subagent Sessions require their durable parent address`，reason `use subagent delivery for this child session`）；subagent 地址先校验 `parentSession` 归属，再读 `subagent` 身份投影（`null` → `subagent/catalog-diagnostic` reason `corrupt`；声明 mode 非 `unknown` 且不符 → `subagent/unauthorized`）。
- **前端几何**：谱系面新 stylesheet `web/src/styles/subagent.css`（`.sa*` 类名，取自 dsh `SubagentHeaderLineage.module.css` 的 331 行逐值转写；模块类名到语义类名 1:1，`.menu`→`.saMenu` 等）；只读 composer 复用样本既有 `.subagentComposer`/`.subagentBadge`。该表在 `main.tsx` 中排在既有切片转写表之后（跨表同名选择器由导入序决出，移动即回归）。
- **父会话离线臂不实现**：dsh 的 `subagent.parentAvailable` 是宿主 summary，fr 没有该字段；按「不猜」纪律留空，PRD 19.2 条 61 登记。

## 边界

### Allowed Changes
- crates/fr-session-projections/**
- crates/fr-wire/src/services.rs
- crates/fr-wire/src/lib.rs
- crates/fr-tools-builtin/src/**
- crates/fr-subagent/src/**
- crates/fr-token-meter/src/**
- crates/fr-session-title/src/**
- crates/fr-permission-presets/src/**
- crates/fr-working-directory/src/**
- crates/fr-agent-loop/src/**
- crates/fr-session-projection-cache/src/core.rs
- crates/fr-web-api/src/**
- crates/fr-web-gateway/src/**
- crates/fr/tests/web_components_contract.rs
- web/src/**
- web/tests/**
- doc/requirements-intake.md
- doc/prd.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w5e2-subagent-read.spec.md

### Forbidden
- 不引入 jsdom 或任何 DOM 测试依赖（W1-e-1 判据，web 门保持 node-only）
- 不让 relay 在 push 路径回调 owner（实例锁环，见决策）
- 不为 `turnBoundary`/`titleInput`/`sandboxMode` 注册 view 端点（dsh 无 wire）
- 不改 owner 的内部 fold 语义或 checkpoint 行形状（`val` 仍是 host state，dsh `ProjectionCheckpoint` 契约）
- 不在前端伪造 `parentAvailable` 或任何缺失能力的值
- 不动模型侧工具面（`subagents` 工具、`list_agents` 渲染）

## 排除范围

- dsh `subagent.parentAvailable` 的宿主 summary（fr 无该字段，PRD 19.2 条 61）
- dsh `parentAvailable` 无宿主摘要时继续不推断离线父会话；一次性与 identity 未知读面保持。
- Playwright e2e（W6）

## 完成条件

### Rule: view-protocol — 注册协议与 relay

场景: 有 view 的单元经 owner 端点裁剪（critical）
  标签: critical
  测试:
    Package: fr-session-projections
    Filter: view_delivers_the_registrant_view_not_the_fold_state
  假设 单元注册时带 `view` 端点，owner 的 view 只回 `state.totals`
  当 `METHOD_VIEW` 处理该单元的一行
  那么 交付值等于 view 的应答，host fold 的其他键不出现

场景: host-only 单元在 view 与变更帧双双跳过（critical）
  标签: critical
  测试:
    Package: fr-session-projections
    Filter: view_serves_only_version_matching_view_bearing_rows_at_the_lowest_watermark
  假设 单元注册时不带 `view`
  当 `METHOD_VIEW` 处理该单元的行
  那么 `values` 不含该键，`asOfSeq` 不计该行

场景: host-only 单元不发布变更帧
  测试:
    Package: fr-session-projections
    Filter: a_viewless_unit_publishes_no_change_frame
  假设 host-only 单元已注册且变更 sink 在场
  当 `METHOD_UPDATE` 接受一次真实变化
  那么 零条变更帧（dsh 跳过 viewless 单元的 change feed）

场景: push 携带 wire 值不回调 owner
  测试:
    Package: fr-session-projections
    Filter: a_change_frame_carries_the_viewed_value
  假设 有 view 的单元 push 载荷带 `view`
  当 `serve_update`
  那么 变更帧 value 等于 push 的 `view`

场景: view 拒绝时省略该行
  测试:
    Package: fr-session-projections
    Filter: a_declining_view_omits_the_row
  假设 owner view 应答无 `value` 键（dsh viewSchema.parse 抛错臂）
  当 `METHOD_VIEW`
  那么 `values` 为空且 `asOfSeq` 为 -1

场景: view 声明不一致的共享键被拒
  测试:
    Package: fr-session-projections
    Filter: register_refuses_a_view_declaration_mismatch
  假设 `todos` 已带 view 注册
  当 另一注册方不带 view 再注册同 key
  那么 拒绝且文本点名 `already registered with a view endpoint`；同声明再注册计为共享引用

场景: 根会话无目录证据时不渲染触发器
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_subagent_face_anchors
  假设 根会话的 `subagentCatalog` 尚无形（未加载）或为空数组
  当 渲染谱系触发器
  <!-- lint-ack: bdd-implementation-detail-step — the trigger visibility rule IS the behavior under test (dsh `visible`) -->
  那么 前者不渲染（空加载目录不是子级证据），后者按已知叶子渲染行

场景: 宿主 view 调用面
  测试:
    Package: fr-session-projections
    Filter: wire_constants_match_the_fr_wire_table
  假设 fr-wire 的 session_projections 选择子表
  当 跑等值钉测
  那么 本地选择子与 fr-wire 逐值相等

### Rule: owner-views — 九处 owner 端点

场景: subagentCatalog 物化为目录行（critical）
  标签: critical
  测试:
    Package: fr-subagent
    Filter: the_catalog_view_materializes_the_chunked_rows
  假设 父会话 fold 状态的 `head` 是两个 chunk
  当 该单元 view
  那么 交付按插入序的 `[{id,createdAt,mode,label?}]`，`head`/`inheritedEventCount` 不出现

场景: subagent 三键裁剪
  测试:
    Package: fr-subagent
    Filter: the_identity_and_timing_views_publish_only_their_fields
  假设 identity 状态带 `identity`、timing 状态带 `pendingTurnStart`/`descriptorSeen`
  当 两个 view 分别调用
  那么 identity 交付 `identity ?? null`，timing 只交付 `settledMs`/`active?`/`lastTurnCompleted?`

场景: permissions 在 owner 侧派生
  测试:
    Package: fr-permission-presets
    Filter: the_permissions_view_derives_the_preset_name
  假设 knob 命中表内某项 / 不命中
  当 view 端点
  那么 前者 `{currentValue:<name>}`，后者 `{currentValue:'custom'}`

场景: token 三键裁剪
  测试:
    Package: fr-token-meter
    Filter: the_token_views_crop_to_their_published_fields
  假设 tokenUsage/contextBreakdown/contextPressure 的 host 状态
  当 三个 view 端点
  那么 依次交付 `totals` / `breakdown` / 三字段子集（`surfaceTokens`/`claim` 不出现）

场景: plan 与 goal 的既有 crop 走 owner
  测试:
    Package: fr-tools-builtin
    Filter: the_push_views_are_the_client_crops
  假设 push 四键 cell
  当 `views()`
  那么 plan=`{active,pending}`、goal=`current`、userQuestions=`questions`、todos=列表本身

场景: 注册行携带 view 端点
  测试:
    Package: fr-tools-builtin
    Filter: register_projection_registers_foldless_units
  假设 四个 self-held 单元
  当 激活注册
  那么 每行带 `view:{service,method}` 且无 `fold`（3A push 判据不变）

### Rule: session-list — 列表与地址校验

场景: 子会话进入列表且无 cwd 行被跳过（critical）
  标签: critical
  测试:
    Package: fr-web-api
    Filter: list_answers_every_cwd_bearing_row_sorted_by_activity
  假设 persisted-list 返回普通行、子会话行、无 cwd 行
  当 `session/list`
  那么 前两行按 `updatedAt` 降序返回，子会话行带 `origin`/`parentSessionId`

场景: 普通地址命名子会话
  测试:
    Package: fr-web-api
    Filter: a_plain_address_never_names_a_subagent_child
  假设 header `origin==='subagent'` 且地址 `{kind:'session'}`
  当 `session/follow`
  那么 `session/agent-busy` + reason `use subagent delivery for this child session`

场景: subagent 地址 mode 不符被拒
  测试:
    Package: fr-web-api
    Filter: a_subagent_address_rejects_a_mode_the_descriptor_does_not_carry
  假设 身份投影 mode=continuable
  当 地址 mode=one-shot / mode=unknown
  那么 前者 `subagent/unauthorized`；后者读通

场景: 身份缺失答目录诊断
  测试:
    Package: fr-web-api
    Filter: a_subagent_address_without_a_descriptor_answers_the_catalog_diagnostic
  假设 身份投影为 `null`
  当 subagent 地址 `session/follow`
  那么 `subagent/catalog-diagnostic` reason `corrupt`

场景: 交付边缘不二次裁剪
  测试:
    Package: fr-web-api
    Filter: the_projections_read_serves_the_client_view_values
  假设 relay 已返回裁好的 wire 值
  当 `session/projections`
  那么 值原样透传（`plan` 的 `pending` 不被重算）

### Rule: frontend — 前端子代理面

场景: 目录解码与活动联接（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_web_components_contract_decodes_only_catalogue_shaped_rows
  假设 wire 行三型 / 旧的 host fold 形 / 未知 mode
  当 `catalogueOf` 与 `joinActivity`
  那么 三型解出、host fold 形与未知 mode 不解为目录、活动按运行标志联接、label 缺省回落 id

场景: 只读 composer 三臂文案
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_read_only_composer_copy
  假设 选中子会话
  当 身份 mode=one-shot / null / continuable
  那么 依次渲染 `.subagentComposer` + 三臂文案

场景: 样本锚点齐备
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_subagent_face_anchors
  假设 SubagentLineage 与 subagent.css 与 subagents.ts
  当 跑锚点钉测
  那么 谱系类名族、只读 composer 类名、四个端点名与 zh 文案全在

### Rule: activity-sidebar — 真实活动指标、递归目录与右栏 Conversation（用户批准扩展原排除面）

场景: 指标来自真实投影并冻结正确活跃耗时（critical）
  测试:
    Package: fr
    Filter: the_web_subagent_activity_derives_from_durable_projections
  假设 子会话折叠出 settledMs=60000、active.since=100000、active.through=250000 与四类 token 100/23/7/2
  当 渲染目录活动行
  那么 non-running 和 running 都冻结已提交耗时 210000ms，token 总数为 132，completed 只由 lastTurnCompleted 决定

场景: 聚合刷新不覆盖实时高水位（critical）
  测试:
    Package: fr
    Filter: the_web_subagent_activity_derives_from_durable_projections
  假设 控制流已经交付某 key 的 seq=4 实时投影
  当 session/projections 返回聚合 asOfSeq 不同的旧 snapshot
  那么 仅作 cached 补齐，不覆盖 seq=4，避免把多 key 最低水位误当逐 key 版本

场景: 右栏 durable 地址与嵌套真实 parent（critical）
  测试:
    Package: fr
    Filter: the_web_subagent_activity_derives_from_durable_projections
  假设 parent=P、child=C 的 canonical subagentchat 资源地址
  当 打开右栏发送或停止
  那么 follow、subagents/prompt 与 interruptByParent 保持 P+C 实际 parent，不猜成根会话

场景: 单一流不因 session list 刷新重复（critical）
  测试:
    Package: fr
    Filter: the_web_subagent_activity_derives_from_durable_projections
  假设 右栏子会话已有 retained follow
  当 session/list 生成同 id 新 summary 或主视图选中此子会话
  那么 只保持宿主 follow，snapshot 继承 assistant 帧，无第二 writer

- MUST 零警告零错误：`cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace` / `cargo doc` 四关全绿；web 门 `scripts/check-web.sh`（tsc + vitest + build）同判。
  <!-- lint-ack: coverage — the web gate is a build gate, not a behavior scenario -->
- MUST dsh 文本逐字：`subagent Sessions require their durable parent address`、`use subagent delivery for this child session`、`subagent does not belong to the supplied parent`、`subagent descriptor is corrupt`、`subagent mode does not match the supplied address`、`already registered with a view endpoint`。
- MUST 不在 push 路径回调 owner（实例锁环；见决策与场景「push 携带 wire 值不回调 owner」）。
- MUST 不改 checkpoint 行的 `val` 为 wire 形（host 读者依赖内部状态）。

## 问题

- [x] dsh `catalog-diagnostic` 的 `unsupported` 臂（身份 seq < inheritedEventCount）本片不实现：fr 的 `subagent` 身份投影不携带 inheritedEventCount，且该臂只在 fork 继承子会话时可区分——按「不猜」纪律留 `corrupt` 单臂并登记 PRD 19.2 条 61，不修改身份投影形状。
