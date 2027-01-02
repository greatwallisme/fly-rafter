spec: task
name: "Phase 10：session-auto-resume（Host 服务 + Web recovery card）"
tags: [requirements, web, session, auto-resume, phase10]
satisfies: [REQ-FR-WEB, REQ-FR-WEB-WORKSPACE]
---

## Intent

实现 dsh 0.4.0-rc.1 `@deepseek-ai/dsh-session-auto-resume` 的对齐切片：新增可选 Host 插件 `fr-session-auto-resume`（provide `sessionAutoResume`，descriptor 静态 inject `storage-domain`/`session-projections`/`session-persistence`/`agent`/`session-title`，listen `session/event-auto-resume` 定向面），打开 `session_auto_resume` storage domain（global `settled` + `running`/`runs` 表）、注册 host-only `sessionAutoResumeTurn` 投影单元、按上次进程 settle 状态扫描 running 标记并应用 `policy`/`unsettled-policy`（resume/ask/off）、经并发受限的恢复队列恢复会话并发送 `session-auto-resume` source 的续跑 `user/message`、持久化每次运行的 resumed/failed 报告，暴露 `sessionAutoResume/watch`（整视图 adapter-poll 流）与 `sessionAutoResume/decide`（unary）；`fr-web-api` 转发该命名空间且不静态 inject（由插件 setup 向 `webApi` 授权）；Web 客户端消费 watch 流渲染右上角恢复卡片（询问选择/批量提示/进度/失败原因本地化/历史运行报告与关闭），经 decide 提交选择并支持打开会话。Web bundle 以 `disabled: true` 行挂载该插件（dsh 可选实验 bundle 口径：默认关闭）；Phase 10.4 起 Plugins 页「实验功能」开关经 `pluginManager/setPluginEnabled` 与宿主运行期 reconcile 热启用/停用（无需重启），profile/home patch 仍可持久启用。

## Decisions

- `fr-wire` MUST 新增 `services::session_auto_resume` 常量模块：`SERVICE_NAME = "sessionAutoResume"`、`METHOD_DESCRIBE = 0`、`METHOD_FOLD = 1`（投影 fold 端点）、`METHOD_WATCH_OPEN = 2`（`{}` → `{frames:[view], cursor}`）、`METHOD_WATCH_POLL = 3`（`{cursor}` → `{frames, cursor, closed}`）、`METHOD_DECIDE = 4`（`{resume, dismiss, acknowledge?}` → `{}`）。
- `fr-session-auto-resume` MUST 提供纯投影 `turnProjection`（dsh `sessionAutoResumeTurn`：`{latestTurn: none|open|interrupted|ended, title: string|null}`，`turn/start`→open，`turn/end` 的 `interrupted` 或 `aborted{reason:{kind:"disposed"}}`→interrupted，其余 `turn/end`→ended，`session/title` 保留最新标题；无变化返回同一状态），`was_interrupted()` 仅 `open`/`interrupted` 为真；续跑文本 `CONTINUATION_TEXT` 与 `UNFLUSHED_CODE = "SESSION_AUTO_RESUME_UNFLUSHED"` 逐字取自 dsh。
- 持久化 MUST：打开 storage domain `session_auto_resume` version 1、`hasGlobal:true`、表 `running`/`runs`；两阶段 open 严格校验已存记录（marker 仅允许 `title?: string` 与 `awaitingDecision?: true`；run report `{startedAt:number, items:[{sessionId, title?, status:"resumed"|"failed", error?, errorCode?}]}`），任一非法即 REFUSE 并拒绝激活；global 缺省/缺失按 `{settled:true}`；启动时先记录 `previousRun`，写 `settled:false` 失败即拒绝激活；后续所有 marker/run/settled 写经插件自有 FIFO 写线程执行，写失败只告警不中断服务；teardown 设置 stopping、停止接收新写、join 线程后关闭 domain（拒绝关闭仅告警）。
- 观察 MUST：监听定向 `session/event-auto-resume`（pump 只向该面发 `turn/start`、`turn/end`、`session/title` 的完整事件行，Phase 10.7；不回显全量 `session/event`）仅处理 `{sessionId, event}`；`turn/start` 把处于 awaiting-decision/queued 的候选移出视图、resuming 者记入 `continued`，并为该会话写 running 标记（标题取缓存或 `session-title#get`）；`turn/end` 除 `aborted+disposed` 外删除标记；`session/title` 更新标题缓存并仅在标记存在时更新标记标题（保留 `awaitingDecision`）；`header.origin == "subagent"` 的会话不写任何标记（经 `session-persistence#session-read` 查头并缓存）；数据库写线程按事件顺序串行。
- 启动扫描 MUST（不读日志，按 marker 与 `previousRun`）：`selected = settled ? policy : unsettled-policy`；对每个 `running` 标记，若该会话当前 live 且 `agent#status == "running"` 则跳过并保留标记；`awaitingDecision:true` 且 `selected=="resume"` 时按 `ask` 处理；`off` 删除标记；`ask` 生成 `awaiting-decision` 项并置标记 `awaitingDecision:true`；`resume` 生成 `queued` 项入队。
- `decide` MUST：校验 `resume`/`dismiss` 为非空字符串数组（允许空数组）、`acknowledge` 可选字符串数组，否则 `gateway/bad-request`；`acknowledge` 中已存在的历史运行从 `earlierRuns` 删除并删除 `runs` 行；`resume` 仅接受 `awaiting-decision` 项 → `queued` 入队并把标记清为 `{title?}`（清除 awaitingDecision）；`dismiss` 对 awaiting-decision 删除项与标记、对 resumed/failed 仅从本次视图移出；其它状态与非存在 id 忽略；操作后保存报告、发布视图并唤醒恢复协调线程。
- 恢复 MUST（每项）：仅处理 `queued`；置 `resuming` → 解析 Agent（live 直接使用；冷会话查持久化头：缺失 → `session/not-found` 且忘记标记无报告；`origin=="subagent"` → `session/agent-busy` 失败码；否则 `agent#resume` 携带已存 request header 路由字段，错误先按会话头 code token 判定（含 `session/writer-held` code token 映射为 `ResolveError::Coded { code: "session/writer-held" }`，不得被消息中的 not found 子串遮蔽），否则含 `not found` 映射 `session/not-found`）；解析后若 `stopping`、已记入 `continued` 或 `agent#status=="running"` 则 `skipped`（移出视图，保留标记）；直接读取并折叠该会话日志的 `turnProjection`（`turn/start`/`turn/end`/`session/title`，经 `session-persistence` live `session-read` 或 `persisted-cold-read`；不得在插件线程内经 `session-projections#state-of` 回调自身端点），判定非中断（`none`/`ended`）则 `finished`（删除标记、移出视图、无消息无报告）；`armSettle` 写入 `settled:false` 失败则 `failed`（error `the restoration start could not be stored`，标记保留）；否则以 `agent#followup` 发送 `{role:"user", id:<uuid>, content:[{type:"text", text:CONTINUATION_TEXT}], source:{kind:"session-auto-resume"}}` 并 `session-persistence#session-flush`：ack 成功 → `resumed`；ack 为 false 或调用失败 → `resumed` 且 `error = session persistence did not acknowledge the continuation message of session "<id>"`、`errorCode = SESSION_AUTO_RESUME_UNFLUSHED`，标记保留；其它带码失败（`session/agent-busy`）与无码失败 → `failed` 且（除 `session/writer-held` 外）删除标记；任何 `resumed`/`failed` 项写入本次 `runs` 报告（无终态项时删除报告）。
- 并发/计时 MUST：协调线程最多同时运行 `concurrency` 个恢复线程，完成后补位；`settleMs` 计时从启动和每次恢复开始（armSettle 重置 deadline）；到期写 `settled:true`；每次恢复开始的 armSettle 在 `settled` 已为 false 时不重复写，已为 true 时先写 false 再发送；`watch-open` 返回当前整视图与版本游标，`watch-poll` 仅当版本大于游标返回最新视图（突发合并）并以 `closed` 标记停止状态；停止时新 watch-open 拒绝、后续 poll `closed:true`、等待在途恢复线程结束。
- 激活/授权 MUST：`setup` 解析并校验配置（`policy=resume`、`unsettled-policy=ask`、`settle-ms=60000`、`concurrency=2`（≥1）、`selection-limit=10`（≥0），kebab 键）；在注册投影前 `grant("session-projections", "sessionAutoResume")`；以 10×10ms 窗口重试 `grant("webApi", "sessionAutoResume")`（`STATUS_INACTIVE` 视为 webApi 尚未提交继续重试，窗口结束仍未承诺视为缺席跳过；其它拒绝立即拒绝激活）；注册 `sessionAutoResumeTurn`（stateVersion 1、fold 指向本服务 `METHOD_FOLD`、无 view）；descriptor provide `["sessionAutoResume"]`、inject 五服务、listen `session/event-auto-resume`。
- `fr-config` MUST 在 web bundle 挂载 `- id: session-auto-resume / name: fr-session-auto-resume / disabled: true` 行；`fr-schema` MUST 声明 `fr-session-auto-resume` 配置行（五键默认与枚举，kebab 键）并再生成 `doc/catalog/config-catalog.md`。
- `fr-web-api` MUST：`AUX_NAMESPACES` 增加 `("sessionAutoResume","watch")`/`("sessionAutoResume","decide")`，descriptor 中 `watch` 为 global stream（无参）、`decide` 为 global unary（必填 `decision` any）；`session_auto_resume` 适配器校验 decision 形状后转发服务，默认成功返回 `{}`，服务/传输失败映射 `gateway/internal`（解包 `{error:{message}}`）；`watch` 流打开转发 `METHOD_WATCH_OPEN` 生成 `session-auto-resume-<uuid>` adapter-poll 尾，poll 前缀路由到 `METHOD_WATCH_POLL` 透传 `frames`/`cursor`/`closed`；`fr-web-api` 不静态 inject `sessionAutoResume`（可选插件经 grant 授权）。
- Web 客户端 MUST：新增 `api/session-auto-resume.ts`（类型、`parseAutoResumeView` 严格校验、`sessionAutoResumeDecide`、`createSessionAutoResumeApi` 的 watch/decide）并挂到 `WebClient.sessionAutoResume`；新增 `useAutoResume` 在已连接后打开 watch 流，流终止/失败置空视图并按 1s 起倍增（上限 30s）退避重开，收到帧重置退避；新增 `RecoveryCard`（经 Web locale 席位解析 dsh 八语字典、默认 zh；询问区块：默认全选、≥2 项显示全选及混合态、超过 `selectionLimit` 只提供「全部继续」/「全部不继续」、提交后控件禁用直到下一帧或失败恢复；进度区块：进度条与状态点/状态文案、完成时关闭按钮、失败/未保存原因按码本地化；历史运行区块按 `startedAt` 显示「{时间} 重启后的恢复」并各自可关闭；决策后焦点移到进度标题或面板；打开会话回调选择并切到对话）；卡片经 overlay 层渲染在右上角，`view` 为空或空项时不渲染。
- 已知偏差（记录到 task_plan）：Phase 10.7 起跨进程写占用经 `session-persistence#session-resume` 的 `session/writer-held: ` 前缀与 `classify_resume_refusal` 归类产出（物理层已有 `SessionWriteLease` flock）；事件监听已改定向 `session/event-auto-resume`（pump 新增该面）。Phase 10.4 起具备运行期装配 reconcile 与实验功能开关（`session-auto-resume` 行默认 `disabled: true`，经 Web Plugins 页开关或 pluginManager/plugin_manager 热启用/停用立即生效；profile/home patch 启用仍可持久生效）；Web 词典注册于 Web locale 席位（八语逐字取自 dsh，默认 zh，语言偏好未接 Host settings）；Host 本地折叠 turn 状态替代进程内投影物化读取（投影仍注册为 host-only 单元，恢复线程不调用 `session-projections#state-of` 以避免回折自身 fold 端点的 reentrancy）；启动扫描 marker 写同步、watch-poll 整视图合并。

## Boundaries

### Allowed Changes
- crates/fr-session-auto-resume/**
- crates/fr-wire/src/services/**
- crates/fr-web-api/src/lib.rs
- crates/fr-web-api/src/session_auto_resume.rs
- crates/fr-web-api/src/session_auto_resume/tests.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/src/plugin_shell/streams.rs
- crates/fr-web-api/src/descriptors.rs
- crates/fr-web-api/src/aux_rpc.rs
- crates/fr-web-api/src/aux_rpc/tests.rs
- crates/fr-schema/src/registry.rs
- crates/fr-schema/src/registry/rows_agent.rs
- crates/fr-config/src/bundles/web/fr.patch.yml
- crates/fr/tests/web_entry.rs
- crates/fr/tests/session_auto_resume_e2e.rs
- crates/fr/tests/quality_scope_gates.rs
- crates/fr/tests/web_components_phase10.rs
- Cargo.toml
- Cargo.lock
- doc/size-baseline.json
- web/src/api/session-auto-resume.ts
- web/src/api/connection.ts
- web/src/app/use-auto-resume.ts
- web/src/App.tsx
- web/src/app/AppView.tsx
- web/src/components/session-auto-resume/RecoveryCard.tsx
- web/src/components/session-auto-resume/RecoveryCard.module.css
- web/src/components/session-auto-resume/locales.ts
- web/tests/api/session-auto-resume.test.ts
- web/tests/components/session-auto-resume.test.ts
- doc/catalog/config-catalog.md
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase10-session-auto-resume.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 session-auto-resume 行在 shipped web bundle 中默认启用
- 不得让 `fr-web-api` 静态 inject `sessionAutoResume` 或把 `fr-session-auto-resume` 挂进其余四个 shipped bundle
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得在插件 listener 中做跨插件 `require`
- 不得使用生产 `thread::sleep`（用条件变量/超时原语）

## Completion Criteria

Scenario: 投影折叠分类最新 Turn 并保留标题
  Test:
    Package: fr-session-auto-resume
    Filter: turn_projection_classifies_interrupted_turns_and_keeps_title
  假设 事件序列覆盖 open、interrupted、disposed、completed、error、blocked、user aborted、无 turn 与 session/title 更新
  当 依次执行 turnProjection.apply 与 was_interrupted
  那么 仅 open/interrupted/disposed 被判定中断，标题保留最新值且无变化事件返回同一状态

Scenario: 续跑文本与未刷盘错误码逐字对齐 dsh
  Test:
    Package: fr-session-auto-resume
    Filter: continuation_text_and_unflushed_code_match_dsh
  假设 读取导出常量
  当 比对 dsh 文本与代码
  那么 CONTINUATION_TEXT 与 SESSION_AUTO_RESUME_UNFLUSHED 逐字一致且续跑消息 source.kind 为 session-auto-resume

Scenario: 标记跟踪轮次与标题并跳过子代理
  Test:
    Package: fr-session-auto-resume
    Filter: markers_cover_turns_and_titles_while_skipping_subagents
  假设 普通会话与 subagent 会话产生 turn/start、session/title、turn/end（disposed 与 completed）
  当 事件经写线程处理
  那么 普通会话 turn/start 写含标题标记、title 事件更新标记标题、disposed 保留标记、completed 删除标记，subagent 无任何标记且未标记会话的标题变更不写标记

Scenario: 启动扫描按上次 settle 状态应用策略
  Test:
    Package: fr-session-auto-resume
    Filter: scan_applies_policy_and_preserves_undecided_markers
  假设 running 标记含普通、等待决策（awaitingDecision）、当前 running 的 live 会话，上次 settled 为 true/false，policy/unsettled-policy 取 resume/ask/off 组合
  当 初始化核心并扫描
  那么 settled+resume 全入队、resume 对 awaitingDecision 改按 ask 并保留 awaitingDecision、unsettled 走 unsettled-policy、off 删除标记不入队、live running 会话被跳过且保留标记

Scenario: 决策按状态恢复、忽略与确认历史报告
  Test:
    Package: fr-session-auto-resume
    Filter: decisions_resume_dismiss_and_acknowledge_by_state
  假设 视图含 awaiting-decision、resumed、failed 项与历史运行报告
  当 decide 传入 resume/dismiss/acknowledge 与其它状态或不存在的 id
  那么 resume 仅把 awaiting-decision 置 queued 并入队、清除标记 awaitingDecision；dismiss 忘记 awaiting-decision 项/标记并移出终态项；acknowledge 删除对应历史报告；其余 id 被忽略

Scenario: 恢复中断会话并保存报告
  Test:
    Package: fr-session-auto-resume
    Filter: restoration_continues_an_interrupted_session_and_saves_a_report
  假设 running 标记对应一个 live open Turn 会话，settled 为 false，followup 与 flush 均成功
  当 协调线程恢复该会话
  那么 发送 role=user、source.kind=session-auto-resume、content 为 CONTINUATION_TEXT 的消息并 flush，状态变 resumed，runs 报告落盘且标记在后续 turn/end 前保留

Scenario: 陈旧完成标记被忘记且不发消息
  Test:
    Package: fr-session-auto-resume
    Filter: restoration_forgets_a_stale_completed_marker_without_a_message
  假设 标记会话日志最新 Turn 已 completed 或 user aborted
  当 协调线程恢复该会话
  那么 不调用 followup、删除标记、移出视图且不生成报告

Scenario: 被抢先输入或停止的恢复被跳过
  Test:
    Package: fr-session-auto-resume
    Filter: restoration_skips_superseded_or_stopping_sessions
  假设 恢复期间收到该会话 turn/start 或服务进入 stopping
  当 恢复线程完成解析后检查
  那么 不发 followup、移出视图、标记按原语义保留且不生成报告

Scenario: settle 写入失败记 unarmed 失败
  Test:
    Package: fr-session-auto-resume
    Filter: restoration_reports_unarmed_when_the_settle_write_fails
  假设 armSettle 的 settled:false 写入失败
  当 恢复该会话
  那么 不发 followup，项状态 failed 且 error 为 the restoration start could not be stored，标记保留

Scenario: 未确认 flush 仍记 continued 并带未保存码
  Test:
    Package: fr-session-auto-resume
    Filter: restoration_marks_an_unflushed_continuation_with_its_code
  假设 followup 成功但 flush 返回 false 或抛错
  当 恢复该会话
  那么 状态 resumed 且 error 提到会话 id、errorCode 为 SESSION_AUTO_RESUME_UNFLUSHED，标记保留

Scenario: 缺失会话被忘记且带码失败按语义清理
  Test:
    Package: fr-session-auto-resume
    Filter: restoration_forgets_missing_sessions_and_reports_coded_failures
  假设 恢复解析返回 not-found、session/agent-busy、无码失败与 session/writer-held
  当 分别恢复
  那么 not-found 删除标记移出视图无报告；带码/无码失败记录 failed 与对应 errorCode 并删除标记；writer-held 保留标记

Scenario: 恢复并发受上限约束且停止排空线程
  Test:
    Package: fr-session-auto-resume
    Filter: restoration_respects_the_concurrency_cap_and_shutdown_drains_workers
  假设 concurrency=1 且有 2 个 queued 会话，首个恢复被闸门阻塞
  当 启动恢复并随后停止服务
  那么 第二个会话在首个完成前不开始；停止时不再启动排队项且等待在途线程返回

Scenario: settle 标志启动置 false 且每次恢复重设
  Test:
    Package: fr-session-auto-resume
    Filter: settle_flag_starts_unsettled_and_rearms_on_each_restoration
  假设 启动时 settled 为 true，settleMs 到期与恢复开始交错
  当 驱动时钟/到期与 armSettle
  那么 启动先写 false；到期写 true；armed 为 true 时恢复开始先写 false 再继续；未到期不被旧截止时间触发

Scenario: 历史报告持久化、排序与确认删除
  Test:
    Package: fr-session-auto-resume
    Filter: earlier_reports_persist_sort_and_acknowledge
  假设 存储域载入多个 startedAt 不同/相同的 runs，以及新报告写入与关闭
  当 初始化视图并执行 acknowledge 与空报告删除
  那么 earlierRuns 按 startedAt 升序（同值保持载入序），无终态项时删除 run 行，acknowledge 后行被删除

Scenario: watch 视图流合并突发并在停止时关闭
  Test:
    Package: fr-session-auto-resume
    Filter: watch_snapshot_coalesces_changes_and_closes_on_stop
  假设 视图多次发布且随后停止
  当 watch-open、带旧/新游标 poll 与停止后 poll
  那么 open 返回当前整视图与游标；旧游标 poll 只返回最新一帧并推进游标；新游标 poll 空帧；停止后 closed=true 且新 open 被拒绝

Scenario: 插件壳激活装配、授权、投影注册与关闭
  Test:
    Package: fr-session-auto-resume
    Filter: plugin_shell_opens_the_domain_registers_the_projection_and_grants_web_api
  假设 脚本化宿主记录 require/grant 调用
  当 setup 执行并随后收到 fold 调用与 teardown
  那么 descriptor provide/inject/listen 正确；open→校验→commit；grant(session-projections→sessionAutoResume) 与有界重试后的 grant(webApi→sessionAutoResume) 发出；register 携带 sessionAutoResumeTurn stateVersion 1 与 fold 端点；启动写 global settled:false；fold 返回投影状态；teardown 关闭 domain

Scenario: 存储非法或启动写失败拒绝激活
  Test:
    Package: fr-session-auto-resume
    Filter: plugin_shell_refuses_activation_on_bad_marker_or_settle_write_failure
  假设 脚化宿主返回非法 marker 行，或 global 写入失败
  当 setup 执行
  那么 非法行先 REFUSE 再返回空句柄；写失败返回空句柄且 domain 被拒绝/关闭路径符合约定

Scenario: web API 适配器校验决策并转发
  Test:
    Package: fr-web-api
    Filter: session_auto_resume_adapter_validates_and_forwards_decisions
  假设 脚本化服务回复成功或错误，decision 形状合法或非法
  当 sessionAutoResume/decide 经适配器派发
  那么 descriptor 行 watch=stream/decide=unary；合法 decision 原样转发服务并返回 `{}`；缺字段/非字符串数组答 gateway/bad-request；服务错误/传输失败解包为 gateway/internal；非本命名空间返回 None

Scenario: web API watch 流打开与轮询路由
  Test:
    Package: fr-web-api
    Filter: session_auto_resume_watch_open_and_poll_route_through_the_service
  假设 脚本化宿主回复 watch-open 的 frames/cursor 与 poll 的 frames/cursor/closed
  当 webApi stream-open(sessionAutoResume/watch) 与 stream-poll(session-auto-resume-*) 执行
  那么 打开帧含整视图与 `session-auto-resume-<uuid>` adapter 尾及游标；poll 转发游标并透传 frames/cursor/closed；服务失败/缺席映射为错误回复

Scenario: 真实 web 装配在启用行后服务 sessionAutoResume 面
  Test:
    Package: fr
    Filter: web_assembly_serves_the_session_auto_resume_face_when_enabled
  假设 web profile 加补丁把 session-auto-resume 行启用并真实启动全部 cdylib
  当 经网关 RPC 调 sessionAutoResume/decide 并经 webApi stream-open/poll 打开 watch
  那么 decide 成功（非 undeclared_dependency/gateway/internal），watch 打开返回整视图与 adapter 尾且 poll 返回 closed:false

Scenario: Web 客户端 auto-resume 接线与恢复卡片契约
  Test:
    Package: fr
    Filter: the_web_components_contract_pins_the_session_auto_resume_face
  假设 读取 web 客户端源码
  当 检查命名空间调用、WebClient 装配、watch 退避重连、RecoveryCard 区块/词典/决策调用、overlay 渲染与样式
  那么 各接线存在且与 dsh 行为契约一致
