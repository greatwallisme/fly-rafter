spec: task
name: "M5 W4-c terminal/jobs 面：fr-shell browser band + 适配器 + 终端页/任务菜单"
satisfies: [REQ-FR-WEB-TERMINAL]
tags: [web, entry, rpc, terminal, jobs, stream, m5]
---
## 意图

Web 右栏用户终端与 composer 任务菜单的后端与前端承载：fr-shell 增 browser 终端域（dsh terminal-controller 八 `@Remote` 的 fr 对位，PTY 内核原处复用，owner=`web:<sessionId>` 域）与 jobs 观察面（dsh job-controller 三法的 registry 投影）；fr-wire 增 terminals 4000+ band 与 jobs 1009-1013 选择子及 webApi#UPLINK；fr-web-api roster 增 terminal 六 unary + job kill 适配器与四 stream open（adapter-poll 尾型 + 多域 stream-poll 路由）；fr-web-gateway 增 adapter 流上行通道（item 帧 → webApi#uplink 锁外投递）；web bundle 挂 terminal-backend 行；前端 TerminalPage（dkStrip/termRoot 样本几何 + zh 字典）与 JobMenu（jobTrigger/jobMenu + ui-jobs zh 字典）。

## 决策

- browser 底座（用户裁决②③）：fr-shell 同 artifact 扩 4000+ band（一个导出表、artifact-unique 方法空间——jobs 1000+/shell 2000+/terminals 3000+ 判例）；BrowserTerminals 直持 LocalPtySession（不经 TerminalRegistry spawn），滚动缓冲快照=屏幕投影（PRD 19.2 登记：plain-text，无 xterm 仿真）；输入经 start_send(text, submit=false) 窄化臂；resize 走 TerminalHandle 新 registry 面 `resize`。
- 挂载开关：fr-shell rail 增 `terminal-backend` 布尔（默认 false = dsh base bundle 无终端行），web bundle fr-shell 行置 true；`BAKED_TERMINAL_BACKEND` bake 常量删除（行值即挂载判据），`ShellService::new` 增 `mount_terminal` 参数。
- 限值常量=dsh Config 默认逐字（maxTerminals 8 / maxCols 500 / maxRows 200 / scrollback 1000 / maxBufferedBytes 2MiB / maxInputBytes 64KiB）；错误码三词逐字（terminal/unavailable、terminal/control-unavailable{reason}、terminal/limit-reached{limit}）；closedIds 永拒 create；close/rename 幂等与校验文本逐字。
- retention 简化真实臂（PRD 19.2 登记）：hold=流存在即持、流断开即 close 主臂；dsh unattended 7.2h 空闲回收 + activity 观察不接（fr 无 shellActivity 观察面）；清理归 session/disposed 与显式 close。
- jobs 观察面：registry 增 lifecycle feed 表（`touch_lifecycle` 五触点=commit/progress/kill-request/settle/remove；output append 不触点——dsh rows cadence 逐字）；`lifecycle_rows` 全量 rows（camelCase 投影=web_projection，模型消费面 snake_case 不动）；`follow_open/follow_poll` 64KiB 帧预算大 chunk 整发、settle 且排干→status 终流；kill reason 逐字 'cancelled by the user'；unknown/foreign 合一 job/not-found 值形。
- 上行通道：网关 mux_frame 对 Adapter 流的 item 帧改投 `webApi#uplink`（锁外投递——attach-wait 判据；预算 262144 内入队、超限 fail 流）；适配器 deposit 到 terminal attach 队列，poll 消费（write/resize 连续序号校验、gap fail 流不杀终端、ack 帧 refusal read-only/not-running）。
- 适配器：terminal 六 unary（environment/shells 的 cwd 经适配器自有 working-directory require 读出后进载荷——fr-shell 不增 inject）；INJECTED_SERVICES +jobs+terminals+working-directory；descriptor 13 行（environment/shells/create/rename/close/attach session-scoped，list/retain/job 全行显式 sessionId）；stream open 答开帧 + adapter tail（job-list-*/job-follow-*/term-retain-*/term-attach-<uuid>）。
- stream_poll 多域路由：streamId 前缀分派 job-list→jobs#ROWS、job-follow→jobs#FOLLOW_POLL、term-retain→4005、term-attach→4007、其余→workspace#FOLLOW_POLL（legacy 无前缀形）。
- 前端：TerminalPage（样本 roster.css 终端面逐值转写新 stylesheet terminal-jobs.css；dkStrip 页签族 + termScreen 纯文本流 + termStatus 重连臂；建流=environment→create（容器推导尺寸夹限值）→attach（uplink 输入序号连续）；断流重连=list→attach 恢复快照，不重复 create）；JobMenu（jobTrigger 计数 + 进行中/已结束两节 + jobStop 二次确认 kill.confirm + 停止失败如实呈现；展开期 1s 时钟）；ui-jobs/ui-sidebar-terminal zh 字典逐字；样本页 viewArea 面板族——侧栏增终端面板行（panelRow data-panel=terminal），终端页挂 rightTerminal viewArea。
- 偏差登记四条（PRD 19.2 草条，随本片落 PRD）：(a) 屏幕=plain-text 滚动缓冲快照+文本流渲染（dsh headless xterm serialize；fr 九依赖钉死无 xterm.js）；(b) retention 流断开即 close 主臂，unattended 空闲回收不接；(c) env 注入 FR_SESSION_ID 对位 DSH_SESSION_ID（FR_ 前缀命名规则）；(d) jobs camelCase 线形=新法面投影 rename，模型工具消费面（snake_case）不动。

## 边界

### Allowed Changes
- crates/fr-shell/**
- crates/fr-wire/src/services.rs
- crates/fr-schema/src/registry.rs
- crates/fr-config/src/bundles/web/fr.patch.yml
- crates/fr-web-api/src/roster/**
- crates/fr-web-api/src/descriptors.rs
- crates/fr-web-api/src/plugin_shell.rs
- crates/fr-web-api/src/aux_rpc.rs
- crates/fr-web-gateway/src/plugin_shell.rs
- crates/fr-web-gateway/src/streams.rs
- crates/fr/tests/web_components_contract.rs
- crates/fr/tests/web_entry.rs
- web/src/**
- specs/generated/task-req-fr-web-w4c-terminal.spec.md

### Forbidden
- 不给 fr-shell 增加对 fr-web-api / fr-web-gateway 的依赖（依赖方向 PRD 4.5）
- 不实现 xterm.js / 终端仿真器（PRD 19.2 W4-c 登记的 plain-text 臂）
- 不实现 unattended 空闲回收定时器（登记偏差 b）
- 不动模型 PTY 工具面（3000+ band 语义与判据文本）
- 不改既有 JobView serde 形（模型消费面 snake_case 保持）
- 不动 forwarded_events 表（dsh 无 terminal/job 总线事件行）

## 排除范围

- xterm.js 渲染与全 ANSI 仿真
- unattended idle 回收（dsh TerminalRetention 定时臂）
- directoryPicker/subagents/feedback/sessionReference/officeKit/pluginManager 面（W5 尾批）
- Playwright e2e 面（W6）

## 完成条件

### Rule: browser-domain — browser 终端域

场景: 等值钉测绑定 fr-wire 表（critical）
  标签: critical
  测试:
    Package: fr-shell
    Filter: the_web_band_selectors_bind_the_fr_wire_table
  假设 fr-wire terminals_browser band 与 jobs 1009-1013 已声明
  当 跑 owner 侧选择子钉测
  那么 4000-4009 与 1009-1013 逐值等值绑定（一个错值即错臂）

场景: environment 限值逐字
  测试:
    Package: fr-shell
    Filter: the_web_band_refuses_unknown_methods_and_serves_environment
  假设 browser 域已装配
  当 environment 读 cwd 与限值
  那么 cwd 进载荷原样返回；maxInputBytes=65536、maxBufferedBytes=2097152、maxCols=500、maxRows=200、scrollback=1000；未知方法 4010 如实拒绝

场景: 未知终端与 close 幂等
  测试:
    Package: fr-shell
    Filter: the_web_band_refuses_a_missing_browser_terminal_before_close
  假设 无终端在册
  当 attach/rename 未知 id
  那么 terminal/unavailable 值形（OK 通道）；close 未知 id 幂等 closed:true

场景: jobs 观察面开流与 kill 值形
  测试:
    Package: fr-shell
    Filter: the_web_jobs_band_mints_feeds_and_answers_kill_values
  假设 空会话 rows feed
  当 开流读 rows 与 kill 未知 job
  那么 开流答 token+cursor、changed:false；kill 未知 → job/not-found 值形；follow poll 未知 token 如实拒绝

### Rule: web-faces — 适配器与装配

场景: terminal 八法 + job 三法描述符齐备
  测试:
    Package: fr-web-api
    Filter: interaction_table_and_dispatcher_agree_exactly
  假设 descriptor 表与 roster 分派器
  当 跑表-分派器漂移钉测
  那么 terminal 八行 + job 三行双侧精确一致（一个漂移即红）

场景: descriptor 静态 inject 三行
  测试:
    Package: fr-web-api
    Filter: the_descriptor_pins_the_static_inject_set
  假设 fr-web-api descriptor
  当 读 inject 表
  那么 含 jobs/terminals/working-directory（undeclared gate 判例——真机探点先红后绿钉住）

场景: 网关上行投递
  测试:
    Package: fr-web-gateway
    Filter: uplink_overflow_and_item_after_end_fail_without_closing
  假设 Adapter 流已开
  当 item 帧超预算或流已终
  那么 gateway/uplink-overflow / item-after-end 如实失败且不关 socket（预算判据逐字）

场景: 前端样本锚点齐备（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_terminal_page_anchors
  假设 TerminalPage 与 terminal.ts 与 terminal-jobs.css
  当 跑 web_components_contract 锚点钉测
  那么 dkStrip/dkTab 族 + termRoot/termScreen/termCursor/termStatus + zh 字典行 + 八端点名全在

场景: 任务菜单样本锚点齐备（critical）
  标签: critical
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_job_menu_anchors
  假设 JobMenu 与 jobs.ts
  当 跑 web_components_contract 锚点钉测
  那么 jobTrigger/jobMenu/jobRow 族 + ui-jobs zh 字典行 + kill 值形键全在

### Rule: mount-gate — 装配开关

场景: rail 行声明与键序
  测试:
    Package: fr-schema
    Filter: shell_config_pins_terminal_bash_group
  假设 fr-schema rail
  当 投影 fr-shell 配置组
  那么 terminal-backend 布尔默认 false 在键表中（键序钉测）

### Rule: poll-routing — adapter-poll 多域路由

场景: stream_poll 按前缀分派
  测试:
    Package: fr-web-api
    Filter: stream_poll_routes_by_prefix
  假设 四流并存（job-list/job-follow/term-attach/workspace）
  当 16ms tick poll 逐流到达 stream_poll
  那么 前缀各转发对应域读面（jobs#ROWS/jobs#FOLLOW_POLL/4007/workspace#FOLLOW_POLL）；cursor 独立互不串扰；域答 closed 时透传

场景: adapter 尾型统一
  测试:
    Package: fr-web-gateway
    Filter: an_adapter_stream_polls_incremental_frames_until_closed
  假设 Adapter 流在 StreamTable
  当 mux_poll tick 驱动
  那么 每流一次 webApi#stream-poll 增量批（帧即答、失败 fail-closed error 帧）——四 stream 全走同一 16ms 尾型

场景: uplink deposit 锁外投递
  测试:
    Package: fr-web-gateway
    Filter: mux_frame_routes_adapter_stream_items_to_the_uplink_face
  假设 term-attach 流在 StreamTable
  当 浏览器 item 帧到达 mux_frame
  那么 网关锁外 require webApi#uplink（attach-wait 判据）；deposit 失败 fail 流 error 帧；plain mux 流的 item 不走此路

## 约束

- MUST 零警告零错误：cargo fmt --check / clippy -D warnings / 全量测试全绿后才算完成（四关；web 门 typecheck+vitest+build 同判——lint 的 coverage 警告按「工程门非行为面」ack：<!-- lint-ack: coverage — the check-web gate is a build gate, not a behavior scenario -->）。
- MUST dsh 判定文本逐字：三错误码词、rename 校验文本、kill reason、closedIds 永拒、上限常量。
- MUST adapter-poll 尾型：四 stream 全部经网关 16ms tick require webApi#stream-poll（场景 adapter 尾型统一）。
- MUST 锁外投递：uplink deposit 与 attach-wait 判据同型（网关锁外 require；场景 uplink deposit 锁外投递）。
