---
kind: requirement
id: REQ-FR-SESSION-PROJECTIONS
title: "投影激活拆分"
status: proposed
liveness: auto
tags: [session, projections, assembly]
---

## Problem

dougong 0.9.0 lane 根修后等待图全盲区消失，正确拒绝一类真死锁环：sp 的 lane 持锁执行投影 fold 转发时调各族 fold 端点（等 family 锁），各族 fold 端点回读 sp（等 sp 锁）——互等。逐族补丁被否证（同步流 worker+等待=lasso、fire-and-forget=破契约、payload 化=病挪 orchestrator），唯一结构性终止=fold 调用永不从 sp 持锁态发起=投影面拆独立激活（2026-11-12 用户裁方案 A）。

## Requirements

- [REQ-FR-SESSION-PROJECTIONS-1] `session-projections` 服务缝 MUST 由独立插件激活 fr-session-projections provide（cdylib 工件；descriptor provide ["session-projections"]、inject ["session-persistence"]、listen {}；fr-wire 常量真源不动、选择子号段不变）。投影注册表 MUST 在**读时**推进（dsh `cellFor`/`advanceCell` 语义）全部已注册 fold 单元：`STATE_OF` 与 `CHECKPOINT` 每次读把单元 cell 推到日志水位——已覆盖即复用，未覆盖即以 seed（末 fold 状态）+ `fromSeq`（cell 水位）折尾部（缺 cell 则全量折）；注册表**不得**在 `session/event` 交付线程上推进（跨插件 `require` 某 registrant 的 fold 端点会与其事件处理器的实例锁互成决策 51 环）。cold-read 腿 MUST live-first：已附加会话经 `SESSION_READ`（内存日志），未命中回退 `PERSISTED_COLD_READ`。fr-session 退化为纯日志插件：descriptor 仅 provide `session-persistence`，跨实例 require 面为零。
- [REQ-FR-SESSION-PROJECTIONS-2] 六方法（register/state-of/update/checkpoint/hydrate/view）行为面与 wire 形状 MUST 不变（REQ-FR-SESSION-23 场景继续钉住）。注册表迁新激活后，全体注册族与读者的 require/grant（按目标服务名寻址）MUST 零改自动重定向：各族注册者的 grant("session-projections"→自身服务) 经内核按名解析落新激活（消费者 inject 已声明该缝，提交序保证新激活先 committed 后 grant 落位；presets plugin_shell grant 判例）。（2026-12-24 补遗）agent-loop 与 subagent 的纯投影 fold/view 端点改注册到独立零出站激活 fr-session-folds（provide `session-folds`，选择子 1-5/10-13/20-23；inject `session-projections` 并在 setup grant `session-projections`→`session-folds`）；两 owner 的 descriptor inject 声明 `session-folds`，避免其缺席时静默注册指向缺失服务的端点；其余注册族 grant 不变。
- [REQ-FR-SESSION-PROJECTIONS-3] 投影激活的冷读腿（STATE_OF relay 未命中与 CHECKPOINT 物化两处）MUST 经 `session-persistence` 的 persisted cold-read 读面（回复 `{log: {header, inheritedEventCount, events}}`；根配置单源：sp 行 root 覆盖自动生效）；投影激活不直读磁盘、不持独立词表聚合（2026-11-12 用户裁 Q1A）。
- [REQ-FR-SESSION-PROJECTIONS-4] 装配 MUST：四个入口 bundle（headless/tui/sdk/acp）在 session-persistence 行后各增投影激活行（id: session-projections，无 config）；工件进 host_boot REQUIRED_ARTIFACTS 清单；cache 插件对投影缝的 require 零改（按名解析跟随）。
- [REQ-FR-SESSION-PROJECTIONS-5] 反环验收 MUST：serial acp_delegate ≥6 连绿（挂死绝迹+reentrancy_cycle 快败绝迹）；golden 对拍复跑日志结构不变。

## Scenarios

Rule: REQ-FR-SESSION-PROJECTIONS-1 — 独立激活与纯日志退化

场景: 投影服务缝由独立激活 provide
  假设 装配引导完成
  当 检查两工件 descriptor 与服务解析
  那么 装配输出中 fr-session-projections 提供 session-projections 且 inject 包含 session-persistence，fr-session 仅提供 session-persistence，全部消费者按名解析到新激活

场景: sp 投影方法带退役
  假设 fr-session 工件收到 1000+ 号段方法（原共享投影带）
  当 按名 require session-persistence 携带该选择子
  那么 返回错误 unknown session-persistence method 文案，投影带随拆分退役

Rule: REQ-FR-SESSION-PROJECTIONS-2 — grant 按名重定向

场景: 注册族 grant 落新激活
  假设 注册族（presets/wd/token-meter/sandbox/tools-builtin）已 grant("session-projections", 自身服务)
  当 投影激活 STATE_OF relay 调用注册族 fold 端点
  那么 调用返回成功且注册族代码零改

Rule: REQ-FR-SESSION-PROJECTIONS-3 — 冷读腿经 sp 读面

场景: relay 冷读走 persistence 读面
  假设 投影激活持有 fold 单元且该 (session, unit) 无 cell
  当 STATE_OF relay 触发冷读
  那么 投影激活 require session-persistence 的 persisted cold-read 并返回 fold 应答，以回复日志驱动 fold 端点并缓存 cell

Rule: REQ-FR-SESSION-PROJECTIONS-4 — 装配行与工件

场景: bundle 行解析到投影工件
  假设 四个入口 bundle 编译并引导装配
  当 解析全部插件行
  那么 装配输出中 session-projections 行解析到 fr-session-projections 工件并 committed，host_boot 清单包含该工件

Rule: REQ-FR-SESSION-PROJECTIONS-5 — 反环验收

场景: serial 反环连绿
  假设 拆分后的完整装配
  当 serial 连续运行 acp_delegate e2e
  那么 e2e 输出 ≥6 连绿且零挂死零 reentrancy_cycle 快败
## Source Trace

- doc/prd.md

