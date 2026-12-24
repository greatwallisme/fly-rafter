spec: task
name: "投影激活拆分"
tags: [requirements, generated-draft, session, projections, assembly]
satisfies: [REQ-FR-SESSION-PROJECTIONS]
---

## Intent

dougong 0.9.0 lane 根修后等待图全盲区消失，正确拒绝一类真死锁环：sp 的 lane 持锁执行投影 fold 转发时调各族 fold 端点（等 family 锁），各族 fold 端点回读 sp（等 sp 锁）——互等。逐族补丁被否证（同步流 worker+等待=lasso、fire-and-forget=破契约、payload 化=病挪 orchestrator），唯一结构性终止=fold 调用永不从 sp 持锁态发起=投影面拆独立激活（2026-11-12 用户裁方案 A）。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- `session-projections` 服务缝 MUST 由独立插件激活 fr-session-projections provide（cdylib 工件；descriptor provide ["session-projections"]、inject ["session-persistence"]、listen {}；fr-wire 常量真源不动、选择子号段不变）。fr-session 退化为纯日志插件：descriptor 仅 provide `session-persistence`，跨实例 require 面为零。
- 六方法（register/state-of/update/checkpoint/hydrate/view）行为面与 wire 形状 MUST 不变（REQ-FR-SESSION-23 场景继续钉住）。注册表迁新激活后，全体注册族与读者的 require/grant（按目标服务名寻址）MUST 零改自动重定向：各族注册者的 grant("session-projections"→自身服务) 经内核按名解析落新激活（消费者 inject 已声明该缝，提交序保证新激活先 committed 后 grant 落位；presets plugin_shell grant 判例）。（2026-12-24 补遗）agent-loop 与 subagent 的纯投影 fold/view 端点改注册到独立零出站激活 fr-session-folds（provide `session-folds`，选择子 1-5/10-13/20-23；inject `session-projections` 并在 setup grant `session-projections`→`session-folds`）；两 owner 的 descriptor inject 声明 `session-folds`，避免其缺席时静默注册指向缺失服务的端点；其余注册族 grant 不变。
- 投影激活的冷读腿（STATE_OF relay 未命中与 CHECKPOINT 物化两处）MUST 经 `session-persistence` 的 persisted cold-read 读面（回复 `{log: {header, inheritedEventCount, events}}`；分页请求可带 `from`/`to`/`includeEvents` 并附 `total`，旧 `{id}` 回复保持原形；根配置单源：sp 行 root 覆盖自动生效）；投影激活不直读磁盘、不持独立词表聚合（2026-11-12 用户裁 Q1A）。
- 装配 MUST：四个入口 bundle（headless/tui/sdk/acp）在 session-persistence 行后各增投影激活行（id: session-projections，无 config）；工件进 host_boot REQUIRED_ARTIFACTS 清单；cache 插件对投影缝的 require 零改（按名解析跟随）。
- 反环验收 MUST：serial acp_delegate ≥6 连绿（挂死绝迹+reentrancy_cycle 快败绝迹）；golden 对拍复跑日志结构不变。

- 2026-11-15 用户裁 F3=C（内核 effect 化）：投影注册记录入站 `caller_activation` 为 owner；新增 `RELEASE_BY_OWNER {owner}` 作为 ABI v8 `watch` 交付目标，按引用计数递减（共享 key 仍由其它 owner 持有），最后一个引用释放时移除 key 与其 per-session cells。

- 投影 checkpoint/state-of 增量续读与尾折（2026-12-14 性能根修）：checkpoint 先取全部 fold unit 的最小未折叠水位，经 `SESSION_READ {id, from}` 只读该水位之后的事件（无 cell 或首次冷载才从 0 开始；persisted 冷读同样经共享分页 helper 以 metadata probe + `from`/`to` 分页读，超 16MiB 单页自动减半，不再按全量单回复回落）；`advance` 对已有 cell 同样从 observedSeq+1 续读。fold 端点请求在 `fromSeq` 存在时只携 `seq > fromSeq` 的事件（`seed` 已含此前状态，所有端点本就跳过 `seq <= fromSeq`），不再每次把整份会话日志（当前会话约 7MB/2000+ 事件）向每个 fold 单元重复 JSON 编码/解码 15 次。可观察状态（checkpoint rows、state-of 值、wire 方法面/字段面）保持不变；host `SESSION_READ` 本已支持 `from`/`to` 切片，不新增选择子或事件。

## Boundaries

### Allowed Changes
- crates/fr-session-projections/**
- crates/fr-session/**
- crates/fr-wire/**
- crates/fr-config/**
- crates/fr/**

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 投影服务缝由独立激活 provide
  Test: projections_relay_resolves_over_real_dylibs
  假设 装配引导完成
  当 检查两工件 descriptor 与服务解析
  那么 fr-session-projections 提供 session-projections 且 inject 含 session-persistence，fr-session 仅提供 session-persistence，全部消费者按名解析到新激活

Scenario: sp 投影方法带退役
  Test: projections_relay_resolves_over_real_dylibs
  假设 fr-session 工件收到 1000+ 号段方法（原共享投影带）
  当 按名 require session-persistence 携带该选择子
  那么 报 unknown session-persistence method 文案，投影带随拆分退役

Scenario: 注册族 grant 落新激活
  Test: projections_relay_resolves_over_real_dylibs
  假设 注册族（presets/wd/token-meter/sandbox/tools-builtin）已 grant("session-projections", 自身服务)
  当 投影激活 STATE_OF relay 调用注册族 fold 端点
  那么 调用成功且注册族代码零改

Scenario: relay 冷读走 persistence 读面
  Test: state_of_relay_routes_the_cold_read_through_the_persistence_face
  假设 投影激活持有 fold 单元且该 (session, unit) 无 cell
  当 STATE_OF relay 触发冷读
  那么 投影激活 require session-persistence 的 persisted cold-read，以回复日志驱动 fold 端点并缓存 cell

Scenario: bundle 行解析到投影工件
  Test: headless_assembly_boots_real_dylibs
  假设 四个入口 bundle 编译并引导装配
  当 解析全部插件行
  那么 session-projections 行解析到 fr-session-projections 工件并 committed，host_boot 清单含该工件

Scenario: serial 反环连绿
  Test: serial_streak_runs_acp_delegate_six_times_green
  假设 拆分后的完整装配
  当 serial 连续运行 acp_delegate e2e
  那么 ≥6 连绿且零挂死零 reentrancy_cycle 快败

Scenario: 投影注册按 owner 释放且尊重共享引用
  Test: release_by_owner_unwinds_shared_references
  假设 两个激活以同版本注册同一投影 key
  当 其中一个 owner 被释放
  那么 只递减该 owner 的引用，key 仍由另一 owner 持有；最后一个引用释放后 key 与 cells 一并移除，未知 owner 幂等 no-op


Scenario: checkpoint 从已折叠水位续读并只折新事件
  Test: checkpoint_resumes_from_the_folded_watermark_and_only_folds_new_rows
  假设 会话已有 fold 单元 cell 且之后追加了新事件
  当 再次执行 checkpoint
  那么 冷读从最小 observedSeq+1 开始，已有 cell 已覆盖日志末尾时不调 fold，新事件只以尾部行进入 fold 请求

Scenario: fold 请求只携 fromSeq 之后的行
  Test: wire_fold_caller_sends_only_rows_past_from_seq
  假设 带 seed 与 fromSeq 的 fold 调用面对一份完整冷日志
  当 WireFoldCaller 发起 fold 请求
  那么 请求 events 数组只含 seq > fromSeq 的行，种子与 fromSeq 字段保持不变

Scenario: state-of 复用覆盖 cell 并只请求尾部
  Test: state_of_reuses_the_folded_cell_and_requests_only_the_tail
  假设 同一 (session, key) 已由前一次 STATE_OF 折叠并缓存 cell
  当 再次执行 STATE_OF
  那么 第二次 SESSION_READ 携 from=observedSeq+1 的尾部起点并按页收敛，覆盖 cell 时不再调用 fold 端点

## Questions

- Source trace: doc/prd.md
- Replace pending test selectors with real test names before lifecycle verification.
