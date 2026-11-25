spec: task
name: "M5 W3-c plan/goal 面板与导出（投影客户端视图形状 + activation 事件生产者 + planChip/GoalBar/导出接线）"
tags: [requirements, web, entry, rpc, projection, goal, plan, w3c]
satisfies: [REQ-FR-WEB-PLAN-GOAL]
depends: [task-req-fr-web-w2e-interaction, task-req-fr-web-w1d-api]

---

## Intent

M5 Web 入口 W3-c 批（附录 v3 §8.4 row 7/§10/§12 W3）：composer 区两块面板与导出入口全量落地。**投影客户端视图形状（根修）**：fr 四键投影 push 值改为 dsh wire.view 客户端视图形（plan 裁剪 `{active,pending}`、goal=`state.current`、todos/userQuestions=全量既有），宿主 fold 状态不跨 wire。**goal/activation-changed 生产者**：fr-tools-builtin 激活机在 activation 实际变化点发布事件（复制的 emit vtable，llm/adapters-updated 判例），载荷 `{sessionId, goal?:{id,revision,activation}}`。**前端三面**：planChip（投影值源 + `pending ? !active : active` 判据 + `/plan off` 退出）、GoalBar（goals.get/edit/pause/resume/clear CAS + activation 订阅徽标 + 样本几何）、导出按钮（`/api/session.export` ZIP 下载 + 失败如实）。

## Decisions

- **投影 wire view 形状（REQ-FR-WEB-PLAN-GOAL-1）**：`fr-tools-builtin` ProjectionCells::states() 改产客户端视图——`todos`=状态全量（dsh `view: state => state`，TodoItem[]|null 既有形不变）、`goal`=`state.current`（GoalProjection|null，`{goal,roundsStarted,createdAt,updatedAt}` 键序既有 to_value；不再包 GoalProjectionState 三键）、`plan`=`crate::plan_mode::wire_view(&self.plan)`（`{active,pending}` 两键）、`userQuestions`=`state.questions`（既有）。push 值即 `session.projections`（state-of/checkpoint→web api view 面）与 control baseline/替换帧的共同源，一处改三面受益。checkpoint 持久行（`ver/seq/val`）的 `val` 同步变为视图形——fr-session-projections 对 val 内容不敏感（透传），hydrate 种子链的 GoalProjectionState::from_value 消费方（seed-pull）必须同步改视图形解析：goal 水合臂改从 `val`（=GoalProjection|null）重建 GoalProjectionState{current:val, seen:[], failure:null}——seen/failure 是宿主重建态，水合后由后续事件 fold 重建，丢 seenGoalIds 只影响 goal id 复用拒绝窗口（accept 面行为不变；spec Decisions 登记）。
- **activation 事件生产者（REQ-FR-WEB-PLAN-GOAL-2）**：fr-tools-builtin BuiltinState 增复制的 emit vtable（`dougong_abi::HostExports` setup 复制，llm ShellState.emit 判例同形）；发布点=goal_service 激活机两臂——commit 应用臂（`runtime.activation = activation` 且值变化）与 pending 清除臂（dsh setActivation 对位：投影 stateOf 'goal' 读 current，无 current/投影失败则省略 goal 键）；载荷 `{sessionId, goal:{id,revision,activation}}`（goal 键缺省=省略，dsh 展开语义）；未变化不发布。goal_service 无 emit 边→事件经 goal_service 返回激活边到 plugin_shell serve_goal 层发布（服务层无 vtable、壳层有——层次判例：emit 面住在 shell）。dsh 的进程内 `ctx.emit` 在 fr=bus emit，网关 broadcast_listened_events 动态派生已达 `$events`（无需新接线）。credentials/record-updated 与 credentials/reference-updated 两个 Live 白名单条目本片不接生产者（归 credentials 面切片，白名单分类不动——网关监听无生产者即无广播，无害）。
- **plan chip（REQ-FR-WEB-PLAN-GOAL-3）**：web/src/state 增 per-session 投影值仓库（projection-store 语义的 React 化：`sequenced` 行高 seq 胜、`cached` 行让位、baseline 丢弃 cached 再播种；useSyncExternalStore 绑定既有 app-store 形）；值源三路——follow snapshot `projections.values` 播种（cached）、follow 事件帧不产投影、control baseline（cached，逐会话）与替换帧（sequenced，`{sessionId,key,value,seq}`）；显隐判据 `pending ? !active : active`，undefined 不渲染；退出经 `commands.execute{agentId,line:'/plan off',submittedAttachments:[]}`（W2-e 适配器既有），失败呈现错误文本（toast 既有面）不伪造成功；几何逐值样本转写（planChipWrap/planChip/planChipGlyph planRest+planExit 双 svg/计划 文案）。
- **goal bar（REQ-FR-WEB-PLAN-GOAL-4）**：GoalBar 组件挂 composer 上方（样本 goalDock 几何）；goal 值源=goal 投影客户端视图（GoalProjection|null；undefined=未播种不渲染、null=无目标不渲染、phase='complete' 不渲染）；初始读 `goals.get{agentId}`（activation 事实）；CAS ref=投影 current `{id,revision}`；编辑 inline 表单（draft 空禁提交；goal id 变化重置编辑态——dsh clearedGoalId/edit-reset 判例）；按钮显隐=dsh GoalBar 判据（active+armed=暂停、paused 或 active+disarmed=续跑、编辑/清除恒显）；pendingRef 防同帧双 CAS；错误行 `{code,message}` 文本如实；activation 徽标=goals.get 播种 + `$events` 的 `goal/activation-changed` 订阅（按 sessionId 过滤；无 goal 键=清空）；几何逐值样本转写（goalDock/goalBar/goalGlyph/goalLabel/goalObjective/goalActions/goalIconBtn；中文文案 进行中的目标/暂停目标/编辑目标/清除目标）。
- **导出接线（REQ-FR-WEB-PLAN-GOAL-5）**：web/src/api 增 exportDownload helper（`fetch('/api/session.export?sessionId=...', {credentials:'include'})` → 401/403/404/500 呈现错误文本；ok=blob URL 触发下载，文件名走 Content-Disposition fallback `session-<id>.zip`）；入口=会话列表行操作区（样本无独立几何——dsh web apps/web 亦为菜单项，形状按 Sidebar 既有行操作样式扩展，code-review 对照样本行操作区）；HEAD 探测臂不做独立 UI（浏览器下载自然处理，路由 HEAD 语义由 W1-d 钉测既有）。
- **事件注册**：web/src/api/events.ts LIVE_EMIT_EVENTS 增 `goal/activation-changed`（Rust 白名单 12 条 forwarded emit 断言同步——该条 Live 既有，前端订阅面从 12 到 13）；goal 面板订阅经既有 registry 分发（COMPONENTS-4 判例）。
- **测试面**：fr-tools-builtin 投影视图钉测（states() 四键形状逐键断言）+ activation emit 两臂钉测（变化发布/未变化不发布/无 goal 省键，scripted emit vtable 捕获）；fr-tools-builtin 水合臂同步钉测；fr-web-api projections 读面视图形断言（scripted：checkpoint rows val=视图形透传）；web/src/state projection-store vitest（seq 胜负/cached 让位/baseline 播种）+ GoalBar/planChip 渲染钉测（renderToStaticMarkup 判例）+ 导出 helper fetch mock 钉测；crates/fr/tests/web_components_contract.rs 扩形（planChip/goalDock 类名锚 + goal/activation-changed 订阅注册断言）；真机探点一条（boot→plan 键投影视图形）。

## Boundaries

### Allowed Changes
- crates/fr-tools-builtin/**
- crates/fr-web-api/**
- crates/fr-wire/**
- web/**
- crates/fr/tests/**
- doc/requirements-intake.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w3c-plan-goal.spec.md
- .planning/**

### Forbidden
- 不得伪造业务值：无投影值不渲染 chip/bar；导出失败不落下载
- 不得把宿主 fold 状态（PlanUnitState/GoalProjectionState）推给浏览器
- 不得实现 credentials 两事件的 emit 生产者（归 credentials 面切片）
- 不得让领域 crate 依赖入口 crate（PRD 4.5）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽既有断言或 lint 配置

## Out of Scope

- credentials/record-updated 与 credentials/reference-updated 生产者（credentials 面切片）
- workspace/schedule/terminal/job 面板（W4）
- export 的 HEAD 独立 UI 臂与进度条（浏览器下载语义）
- plan 面板历史文档阅读器（PlanCard 打开侧栏预览——样本 planCard 归 W5 尾批）

## Completion Criteria

### Rule: projection-wire-view — 投影客户端视图形状

场景: 推送值保持宿主 fold 形
  测试:
    Package: fr-tools-builtin
    Filter: the_push_values_are_the_host_fold_states
  假设 plan fold 状态 active=true、wanted=Some(false)；goal fold 含 seenGoalIds
  当 ProjectionCells::states() 产各键值
  那么 plan 键=宿主 fold 四键；goal 键含 current 与 seenGoalIds（宿主读者活着）

场景: 交付边缘客户端视图裁剪
  测试:
    Package: fr-wire
    Filter: the_plan_crop_carries_exactly_active_and_pending
  假设 宿主 fold 形 {active,wanted,running,activeAtLastHeader}
  当 fr_wire::delivery_view::client_view_of("plan", value)
  那么 值恰为 {"active":true,"pending":true} 两键；goal 键裁剪到 current；todos/userQuestions 透传

场景: 水合臂恢复宿主 fold
  测试:
    Package: fr-tools-builtin
    Filter: alternating_sessions_do_not_reseed_the_whole_log
  假设 checkpoint 行 val=宿主 fold 形（dsh structuredClone 契约）
  当 水合臂重建 ProjectionCells
  那么 fold 状态全量恢复（seen ledger 与 plan bookkeeping 不失）

### Rule: activation-producer — activation 事件生产者

场景: 暂停目标发布激活边
  测试:
    Package: fr-tools-builtin
    Filter: the_activation_edge_publishes_on_actual_changes_only
  假设 scripted host 捕获 emit；会话有 armed active goal
  当 serve_goal METHOD_PAUSE 成功（activation 翻 disarmed）
  那么 捕获 goal/activation-changed 载荷 {sessionId, goal:{id,revision,activation:"disarmed"}}

场景: 激活未变不发布
  测试:
    Package: fr-tools-builtin
    Filter: the_activation_edge_publishes_on_actual_changes_only
  假设 scripted host 捕获 emit；会话有 armed active goal
  当 serve_goal METHOD_EDIT 成功（不改 activation）
  那么 捕获集中无 goal/activation-changed

场景: 清除目标省略 goal 键
  测试:
    Package: fr-tools-builtin
    Filter: clearing_the_goal_publishes_the_session_only_payload
  假设 scripted host 捕获 emit；会话有 goal 且 activation=disarmed
  当 serve_goal METHOD_CLEAR 成功
  那么 捕获载荷恰为 {sessionId}（无 goal 键）

场景: web api 投影读面交付边缘裁剪
  测试:
    Package: fr-web-api
    Filter: the_projections_read_serves_the_client_view_values
  假设 scripted session-projections#checkpoint 答 rows{plan:{ver,seq,val:{宿主 fold 四键}}}
  当 session.projections{sessionId}
  那么 应答 values.plan 恰为 {active,pending} 两键（交付边缘裁剪，不重组其它键）

### Rule: plan-chip — plan chip 前端

场景: 投影仓库高 seq 胜
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_plan_chip_anchors
  假设 vitest projection-store：cached 种 {active:true} seq 无；sequenced 帧 {active:false} seq=5；再 cached 块到达
  当 读 plan 值
  那么 sequenced 胜 cached；迟到的 cached 不回退 sequenced（vitest 断言，Rust 探点钉文件面与类名锚）

场景: chip 显隐与退出命令
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_plan_chip_anchors
  假设 样本几何转写完成
  当 渲染 active=true 会话的 composer 区
  那么 planChip 存在且类名/双 svg 结构逐值对齐样本；undefined 值不渲染 planChipWrap

场景: 退出失败如实呈现
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_plan_chip_anchors
  假设 commands.execute 拒绝（错误文本）
  当 点击 planChip
  那么 toast 呈现错误文本；chip 值不伪造翻转（vitest 行为面）

### Rule: goal-bar — goal bar 前端

场景: 渲染与按钮显隐判据
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_goal_bar_anchors
  假设 样本几何转写完成
  当 渲染 phase=active/armed、phase=paused、phase=complete 三会话 goal bar
  那么 armed 显暂停钮、paused 显续跑钮、complete 不渲染条；类名 goalDock/goalBar/goalObjective 逐值对齐样本

场景: 编辑走 CAS 且 id 变化重置
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_goal_bar_anchors
  假设 goal bar 编辑态打开
  当 goals.edit 成功后 goal.id 变化
  那么 编辑态重置（vitest 行为面；Rust 探点钉编辑面接线存在）

场景: activation 事件实时刷新
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_goal_bar_anchors
  假设 goal bar 已挂载
  当 goal/activation-changed {sessionId:<本会话>, goal:{...,activation:'disarmed'}} 分发
  那么 徽标更新；非本会话事件不触碰（vitest 行为面）

### Rule: export-wiring — 导出接线

场景: 导出下载与失败如实
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_export_wiring
  假设 vitest fetch mock：ok=ZIP 字节 / 404 错误体 两臂
  当 点击导出
  那么 ok 臂触发 blob 下载（credentials:'include' 断言）；404 臂呈现错误文本不落下载（Rust 探点钉 helper 文件面）

场景: 事件订阅注册扩形
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_goal_activation_subscription
  假设 events.ts LIVE_EMIT_EVENTS 扩形完成
  当 白名单等值断言运行
  那么 前端订阅集含 goal/activation-changed；Rust/vitest 两侧行数一致（13）

### Rule: real-assembly — 真机装配探点

场景: plan 投影视图形真机探点
  测试:
    Package: fr
    Filter: web_assembly_serves_the_plan_client_view_shape
  假设 web profile 真装 boot（FR_DSH_SOURCE 已指）
  当 对新建会话写 plan/mode 后读 session.projections
  那么 values.plan 恰为 {active,pending} 两键

<!-- lint-ack: error-path — 全部场景均含失败/拒绝臂（退出失败/错误呈现/CAS 失败/404 臂），异常覆盖高于 happy path -->
