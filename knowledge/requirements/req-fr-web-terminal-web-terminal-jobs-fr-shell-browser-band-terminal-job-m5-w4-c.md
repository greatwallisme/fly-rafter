---
kind: requirement
id: REQ-FR-WEB-TERMINAL
title: "Web terminal/jobs 面：fr-shell browser band + terminal/job 适配器 + 终端页/任务菜单（M5 W4-c 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, rpc, terminal, jobs, stream]
---

## Problem

Web 右栏终端页（用户交互终端，非模型 PTY 工具）与 composer 任务菜单需要的后端承载。dsh 真源（全链）：terminal-controller（api/terminal-controller/src/index.ts 353——TerminalController 八 @Remote：environment{lookup:agent}→TerminalEnvironment{cwd,maxInputBytes,maxBufferedBytes,maxCols,maxRows,scrollback}（workingDirectory.get 无 fs 校验）、shells{lookup:agent}→TerminalShell[]（discoverShells：configured/default（windows→cmd.exe 否则 /bin/sh）→profile(args：cmd=[]|pwsh/powershell=['-NoLogo']|其它=['-i'])→resolveExecutable 逐候选验、kind（exe 去后缀小写）去重保首、PATH 候选 ['zsh','bash','fish','pwsh','powershell','cmd'] 默认先行）、list{sessionId}→WebTerminalInfo[]（不激活 agent，owners map 读 retained+allocations）、create{lookup:agent,request{shellPath?,id,cols,rows}}→WebTerminalInfo（id 正则 [\w-]{1,128} 否则 Invalid terminal identity；dimensions 校验 cols 2..maxCols/rows 1..maxRows 否则 Terminal dimensions exceed the configured limits；幂等 open 身份返回既有；closedIds 永拒 terminal/unavailable「Terminal was closed in this Session」；maxTerminals(8) 拒 terminal/limit-reached{limit}「Session terminal limit reached」；spawn=workingDirectory.ensure+resolveShell(或 shellPath 命中 shells)+subprocess.spawnTerminal{argv:[shell.path,...args],cwd,cols,rows,terminalType:'xterm-256color',env:DSH_SESSION_ID=agent.id,shellActivity:true,graceMs}；spawn 失败落 allocations {state:'failed',error}+cleanup）、retain{sessionId,id} stream→TerminalRetentionFrame{type:'retained'} 单帧+开放流（缺失/关闭/owner 终止拒 terminal/unavailable「Terminal is closing or unavailable」；hold 与 attach 同源 holders 集、unattended 7.2h 空闲回收+30s 观察+60s 重试）、attach{lookup:agent,id} stream 双向→TerminalFrame 序（snapshot{sequence,screen,xterm serialize,info,writable,inputWindow?}→output{sequence,data}→state{info,writable}→ack{sequence,refusal?:'read-only'|'not-running'}；上行 TerminalInput write{sequence,data}(≤maxInputBytes 否则 Terminal input exceeds the configured limit)/resize{sequence,cols,rows}(尺寸校验同 create；PTY+screen+info 同步+state 广播)；sequence 从 1 连续、gap → 「Terminal input sequence has a gap」fail 本流不杀终端；单 controller 排他输入（requireController：not-running→control-unavailable{reason:'not-running'}、非 controller→{reason:'read-only'}→ack refusal；其余错误上抛 fail 流）；followers 每流 2MiB 有界队列超限 fail「Terminal output consumer exceeded its buffer; reconnect to recover the current screen」；旧 attach 保持收输出；exit 投影 info state exited+exitCode 或 failed+error；close→terminate→drain→followers finish）、rename{lookup:agent,id,title}（trim 空/超 120 拒「Terminal title must contain 1–120 characters」，rename 落 title+state 广播）、close{lookup:agent,id}（幂等成功；closedIds.add 先行；等 pending；terminals→terminal.close/allocations→cleanup.close；失败保留重试）；BrowserTerminal（terminal.ts 238：headless xterm 屏幕+serialize 快照、followers、enqueue 串行操作链、consume 泵 output→screen.write+output 帧、exit 投影）；TerminalFollower（stream.ts 87：2MiB Deque、push/fail/finish/close、read 排干）；TerminalRetention（retention.ts 132：holders/epoch/timer、retain{type:'retained'}、invalidate、schedule、close/dispose）；shells.ts 66（resolveShell/discoverShells/profile/executableName/shellKind）；types.ts（WebTerminalId/WebTerminalInfo{id,title,shell{path,args,name},cwd,cols,rows,state:'running'|'exited'|'failed',exitCode,error?}/TerminalCreateRequest/TerminalInput/TerminalFrame/TerminalRetentionFrame/TerminalEnvironment/TerminalShell/错误码 terminal/unavailable{}|terminal/control-unavailable{reason}|terminal/limit-reached{limit}）；job-controller（api/job-controller/src/index.ts 130——JobController 三 @Remote：list{request{sessionId}} stream→JobListFrame{type:'rows',jobs:JobView[]}（rows.ts 60 streamJobRows：open 一帧全量、订阅 registry.events owners:'all' 过滤 owner===undefined||owner===sessionId、非 output 事件 wake、flushMs=100 合并窗、output append 不刷新 roster、无自然端）、follow{request{sessionId?,jobId,from?}} stream→JobFollowFrame（observe.ts：from 负/非整拒「invalid observe offset」、opened{job,from=from??output.earliest}、订阅过滤 id、removed 中途→status(removed.job) 终流、readAt(cursor) 增量、64KiB 帧预算大 chunk 整发、lossy 传播、settle 且排干→status(job) 终流正常关闭）、kill{request{sessionId,jobId}}→{outcome:'requested'|'already-finished'}（jobs.get 先行 unknown/foreign→job/not-found{sessionId,jobId}「unknown job/belongs to another session 合一渲染」；kill reason 逐字 'cancelled by the user'；模型完成通知不受影响）；types.ts（JobListRequest/JobKillRequest/JobKillValue/JobFollowRequest/JobFollowFrame）；ui-jobs locale zh（count.live「{count} 个后台任务运行中」/count.idle/list.aria 后台任务/section.live 进行中/section.settledCount 已结束 {count}/section.clear 清空/kill.stop 停止任务 {label}/kill.confirm 再次点击确认停止/kill.failed 停止失败/status.* 运行中正在停止已完成已取消已失败/duration.seconds|minutes|hours）；ui-sidebar-terminal locale zh（title/new/loading/connecting/disconnected/reconnect/readonly/control/closed/exited({code})/failed/rename/unavailable/retry/shell*/terminalLimit 等）。fr 既有承载：fr-shell LocalPtySession（terminal_session.rs：scrollback BoundedTextBuffer+ReadPage 行页+start_send 独占+Condvar+pump 线程 append；无增量 delta 队列/无屏幕快照）、TerminalRegistry（owner 键控 spawn/close/dispose、BackendSession trait pid/status/motd/read/signal/start_send/close、PendingSpawn fence、host_exit 注册）、BashTerminalBackend（spawn_session=policy fence+spawn_terminal{argv,cwd,env,rows,cols,grace}+initialize/pwsh preamble；SessionConfig rows/cols/scrollback/max_read_bytes/dispose_grace）、fr-shell jobs registry（LocalJobRegistry：list(caller)/get/read_at(偏移校验 safe-integer)/kill→'requested'|'already-finished'/wait/remove；JobView/JobChunk serde snake_case 线；SettlementAnnounce 只 emit job/settled；无 registered/progress 事件面）、fr-web-gateway（adapter-poll 全通用：Subscription::Adapter{stream_id,cursor}+adapter_claims+16ms tick require webApi#METHOD_STREAM_POLL→{frames,cursor,closed}+失败 fail-closed；uplink 帧解析 ClientFrame::Item+262144 预算已全有但 item 值丢弃不投递——$events uplink dropped 判例）、web_transport mux client open(endpoint,payload,signal,uplink?) pumpUplink 全有（前端零改动）。缺口：fr 无 browser terminal 底座（terminal 3000+ band 是模型 PTY 工具面）；terminal 八法+job 三法 web 适配器全缺；fr-web-api 硬转 workspace 的 stream_poll 需多域路由；uplink 输入通道缺；前端终端页/任务菜单全静态。

## Requirements

- [REQ-FR-WEB-TERMINAL-1] fr-shell browser 终端域 MUST（用户裁决②③：fr-shell 4000+ band；PTY 内核原处复用）：BrowserTerminal 域新模块（terminal_browser.rs）owner='web:<sessionId>' 域经既有 TerminalRegistry spawn（BackendSpawnSpec session_id=web id、name=title），BrowserTerminal 层=滚动缓冲快照（fr 对位 dsh xterm serialize：screen=ReadPage 全量文本）+ 输出增量差分队列（pump append 差分入 per-follower 有界帧队列 2MiB 超限 fail 流不杀终端）+ 单 controller 排他输入（写走 start_send 判据改造=handle.write 直写非 submit、resize=handle.resize+SessionConfig 同步+state 广播）；八法面 METHOD_ENVIRONMENT=4000{agent}→{cwd,maxInputBytes,maxBufferedBytes,maxCols,maxRows,scrollback}（cwd 经 working-directory#METHOD_GET；限值常量=dsh Config 默认逐字 maxTerminals=8/maxCols=500/maxRows=200/scrollback=1000/maxBufferedBytes=2MiB/maxInputBytes=64KiB）、METHOD_SHELLS=4001{agent}→TerminalShell[]（discoverShells 移植：候选 ['zsh','bash','fish','pwsh','powershell','cmd']+default（linux /bin/sh）→profile(args 判据逐字)→subprocess resolveExecutable 验+kind 去重保首默认先行）、METHOD_LIST=4002{sessionId}→WebTerminalInfo[]（不激活 agent；owners 表）、METHOD_CREATE=4003{agent,request{shellPath?,id,cols,rows}}→WebTerminalInfo（校验序=identity 正则→dimensions→幂等 open→closedIds 永拒→limit-reached→spawn；env 注 FR_SESSION_ID 对位 DSH_SESSION_ID=agent.id（FR_ 前缀命名规则；协议值语义同源））、METHOD_RETAIN_OPEN=4004（retain 流代持 hold）+METHOD_RETAIN_POLL=4005（{token}→{frames,closed}：open 帧 {type:'retained'}；owner 终止/终端关闭→closed）、METHOD_ATTACH_OPEN=4006{agent,id}→{streamId,open:TerminalFrame snapshot}（uplink 队列代收 TerminalInput）、METHOD_ATTACH_POLL=4007（{streamId,cursor}→{frames,cursor,closed}：output/state/ack 增量；uplink item 消费=write{sequence,data}（连续性校验 gap 拒 fail 流）→handle 写→ack 帧；resize 同理；refusal ack read-only/not-running）、METHOD_RENAME=4008{agent,id,title}（trim 1..120 校验逐字）、METHOD_CLOSE=4009{agent,id}（幂等；closedIds 永拒 create）；错误值形=dsh RemoteError 逐字（terminal/unavailable|terminal/control-unavailable{reason}|terminal/limit-reached{limit}）；进程表/独立 owner 生命周期=既有 Registry（session/disposed 清理沿用 web:<sessionId> owner）；retention 对位=简化真实臂（hold=流存在即持、无 unattended 定时回收——dsh unattendedTimeout 在 fr 对位=web 流断开即 close 主臂、7.2h 空闲回收不接备案）。
- [REQ-FR-WEB-TERMINAL-2] terminal 八法 web 适配器 MUST（dsh @Remote 逐字）：fr-web-api roster 增 terminal 命名空间（descriptor 行=environment{agentId}/shells{agentId}/list{sessionId}/create{agentId,request}/rename{agentId,id,title}/close{agentId,id} unary（environment/shells/attach/rename/close session-scoped 资源行对位 lookup:agent；list/retain 同 list 判例显式 sessionId）+retain{sessionId,id}/attach{agentId,id} stream）；八法转发 fr-shell 4000+ band（值形直传）；attach 流 open={snapshot}+Adapter tail（term-attach-<uuid>），retain 流 open={retained}+Adapter tail（term-retain-<uuid>）；terminal 面无 forwarded 事件（dsh 无 terminal 行）。
- [REQ-FR-WEB-TERMINAL-3] jobs 观察面 MUST（dsh job-controller 逐字）：fr-shell jobs band 增 METHOD_LIFECYCLE_SUBSCRIBE=1009（{sessionId?}→{token,cursor}——registry 增 lifecycle 变化队列（register/settle/remove/progress/stopping 落队、output append 不入队；flushMs 100 合并窗）；SettlementAnnounce 同型扩 announce 形）+METHOD_ROWS=1010（{sessionId,cursor}→{changed:bool,rows:JobView[]}——changed 才答全量 rows 帧）；fr-web-api job.list stream=Adapter tail（open 帧 {type:'rows',jobs}）+poll 变化驱动；METHOD_FOLLOW_OPEN=1011（{sessionId?,jobId,from?}→{token,opened:{job,from}}——from 校验 safe-integer 逐字、unknown/foreign 拒 job/not-found 值形、opened 锚=from??earliest）+METHOD_FOLLOW_POLL=1012（{token,cursor}→{frames:{type:'output',chunks,next,lossy?}|{type:'status',job},closed}——64KiB 帧预算大 chunk 整发、removed/settle 排干→status 终流 closed:true）；METHOD_KILL=1013（{sessionId,jobId}→{outcome:'requested'|'already-finished'}|job/not-found{sessionId,jobId}（reason 逐字 'cancelled by the user'））；JobView/JobChunk wire 键 camelCase 逐字（startedAt/finishedAt/outputLimitBytes/spillPaths/output{total,earliest}——fr-shell serde 投影层 rename，模型消费面不变（既有 serve_jobs 保持 snake_case，新法面单独 camelCase 值形））。
- [REQ-FR-WEB-TERMINAL-4] 网关上行通道与多域 poll 路由 MUST：fr-web-gateway StreamTable 增 per-stream uplink 队列（Subscription::Adapter 流的 ClientFrame::Item 值入队 262144 预算内超限 gateway/uplink-overflow fail 流；end/cancel 清队）；fr-web-api stream_poll 按 streamId 前缀路由（ws-follow-*→workspace#FOLLOW_POLL 既有；job-*→jobs 1009-1012；term-attach-*→terminals 4006/4007；term-retain-*→4004/4005；unknown 前缀→{} frames 空答）；uplink 投递面 METHOD_UPLINK=web_api band 新选择子（{streamId,items:[...]}→{}——网关 mux_frame 折 Item 帧时对 Adapter 流改投 webApi#UPLINK（越锁判据与 attach-wait 同型：锁外投递）→适配器转发域流队列；逐字对位 dsh uplink 语义「gateway-decoded commands」）。
- [REQ-FR-WEB-TERMINAL-5] descriptor/装配 MUST：fr-web-api INJECTED_SERVICES + jobs/terminals/working-directory 三行（undeclared gate 判例——真机探点先红后绿钉住）；fr-web-api descriptor roster 表 +13 行（terminal 六 unary+二 stream、job 三）；网关 whitelist 计数消息含 adapter-poll 尾型计数同步（若有计数钉测）。
- [REQ-FR-WEB-TERMINAL-6] 前端终端页与任务菜单消费 MUST（样本几何/令牌不偏离 roster.css）：(a) 右栏终端页 rightTerminal——dkStrip 页签（dkTab/dkTabActive/dkTabClose 关闭钮/dkStripFill/dkStripChrome/dkAddTab 新建/终端菜单钮）+termRoot（termScreen 文本流渲染=快照+增量 append+termCursor；termStatus「bash · 工作目录 <cwd>」+重连钮）+ terminal zh 字典逐字（title/new/connecting/disconnected/reconnect/readonly/control/closed/exited/failed/rename/terminalLimit）；数据流=terminal.environment（cwd+限值）→terminal.create（cols/rows 由容器尺寸推导夹取限值内）→terminal.attach mux 流（uplink=write 输入序号连续/resize）+断流重连（list→attach 恢复快照臂）+terminal.rename/dkTabClose=terminal.close；(b) composer 任务菜单 jobMenu——jobTrigger 计数钮（aria-label「后台任务运行中 N」逐字 count.live）+jobMenu popover（jobSectionHeader「进行中」/jobRow 状态点 stateDot+jobLabel+jobKind+jobStatus+jobDuration+jobStop 停止钮二次确认 kill.confirm/已结束节 section.settledCount+清空=逐 job remove 判据 absent；数据源=job.list rows 流全量替换）+ ui-jobs zh 字典逐字（list.aria/kill.stop/status.*/duration.*）。

## Scenarios

Rule: REQ-FR-WEB-TERMINAL-1 — browser 域

场景: create 幂等与 closedIds 永拒
  假设 会话 s1 的 web 域
  当 terminal.create{id:'t1',cols:80,rows:24} 两次
  那么 第二次返回同一 WebTerminalInfo（不重启进程）；terminal.close{id:'t1'} 后再 create{id:'t1'} → terminal/unavailable「Terminal was closed in this Session」

场景: limit-reached
  假设 maxTerminals=8 且 s1 已有 8 个终端
  当 terminal.create{id:'t9'}
  那么 terminal/limit-reached {limit:8}「Session terminal limit reached」

场景: identity 与 dimensions 拒绝
  当 create{id:'bad id!'} → Invalid terminal identity；create{id:'ok',cols:1,rows:24} → Terminal dimensions exceed the configured limits

场景: rename 校验
  当 rename{id,title:'  '} → 「Terminal title must contain 1–120 characters」；rename{title:121 字} 同拒；合法 title → info.title 更新且 state 帧广播

场景: 快照与增量
  假设 终端 t1 已输出 'abc\n'
  当 attach 流 open
  那么 首帧 snapshot{sequence,screen 含 'abc\n',info,writable:true}；进程续写 'def' → output{sequence, data:'def'} 帧（增量非全量）

场景: 排他输入与 ack
  假设 attach A 为 controller
  当 attach B 开流 → B 的 snapshot writable:false 且 state 帧同判
  当 A write{sequence:1,data:'ls\n'} → ack{sequence:1} 且字节达 PTY
  当 B write{sequence:1,...} → ack{sequence:1,refusal:'read-only'}
  当 A write{sequence:3,...}（跳号） → A 流 fail「Terminal input sequence has a gap」且终端不接收

场景: resize 同步
  当 attach write{sequence,cols:120,rows:40}
  那么 PTY 尺寸变 + info{cols:120,rows:40} + state 帧广播；resize{cols:1000}（>maxCols）→ ack refusal not-running 判据外：Terminal dimensions exceed the configured limits（流 fail 判据同 dsh throw）

场景: 退出投影与 close 幂等
  假设 t1 的 shell exit 3
  当 输出排干
  那么 state{info{state:'exited',exitCode:3},writable:false}；terminal.close{t1} → {}；再 close → {}（幂等）

Rule: REQ-FR-WEB-TERMINAL-2 — 适配器

场景: environment 读 cwd 与限值
  假设 s1 header cwd=/tmp/ws-a
  当 POST /api {endpoint:'terminal/environment',args:{agentId:'s1'}}
  那么 {cwd:'/tmp/ws-a',maxInputBytes:65536,maxBufferedBytes:2097152,maxCols:500,maxRows:200,scrollback:1000}

场景: shells 默认先行去重
  假设 宿主有 bash 与 zsh
  当 terminal/shells{agentId}
  那么 首元素=默认 shell（linux /bin/sh 解析）；kind 去重；args 判据（bash ['-i']）

场景: list 不激活
  假设 s1 无 live agent（冷会话）
  当 terminal/list{sessionId:'s1'}
  那么 200 {terminals:[...retained]}（空表=[]）——不触发会话激活

场景: retain 流
  假设 t1 在册
  当 open terminal/retain{sessionId:'s1',id:'t1'}
  那么 首帧 {type:'retained'}；t1 close 后流 closed:true 终

场景: attach 流快照帧与未知终端拒
  当 open terminal/attach{agentId:'s1',id:'ghost'}
  那么 error 帧 terminal/unavailable「Terminal no longer exists in this Session」

场景: unknown method 如实拒
  当 POST /api {endpoint:'terminal/paste'}
  那么 gateway/invocation-unavailable {endpoint:'terminal/paste'}

Rule: REQ-FR-WEB-TERMINAL-3 — jobs 观察面

场景: list 全量帧与变化驱动
  假设 s1 有 running j1
  当 open job/list{sessionId:'s1'}
  那么 首帧 {type:'rows',jobs:[j1 camelCase]}；j2 注册（100ms 合并窗后）→ 后续帧 jobs 全量两行；输出 append 不触发新帧

场景: follow opened 锚与增量
  假设 j1 已输出 total=100 earliest=20
  当 open job/follow{sessionId:'s1',jobId:'j1'}（无 from）
  那么 opened{job,from:20}；再 {from:50} → opened.from=50
  当 续写 'xyz' → output{chunks:[{at:100,text:'xyz'}],next:103}
  当 j1 settle completed 且排干 → status{job status:'completed'} 帧后流 closed

场景: follow 偏移与缺失拒
  当 follow{jobId:'j1',from:-1} → invalid observe offset 拒（值形）；follow{jobId:'ghost'} → job/not-found

场景: kill 词形与通知语义
  假设 j1 running 属 s1
  当 job/kill{sessionId:'s1',jobId:'j1'} → {outcome:'requested'}；j1 detail 记 'cancelled by the user'
  当 再 kill → {outcome:'already-finished'}；kill{sessionId:'s2',jobId:'j1'} → job/not-found {sessionId:'s2',jobId:'j1'}

场景: camelCase 线形
  假设 j1 outputLimitBytes=131072 startedAt=1700000000000
  当 rows 帧序列化
  那么 键逐字 startedAt/outputLimitBytes/spillPaths/output{total,earliest}（无 snake_case 混入）

Rule: REQ-FR-WEB-TERMINAL-4 — 网关上行与路由

场景: uplink item 投递到域队列
  假设 term-attach 流已开
  当 浏览器发 {type:'item',streamId,value:{type:'write',sequence:1,data:'ls\n'}}
  那么 网关折帧投 webApi#UPLINK → fr-shell attach 队列收 write → 下一 poll 出 ack 帧

场景: uplink 超预算 fail
  假设 单帧 >262144 字节
  当 item 入队
  那么 gateway/uplink-overflow fail 流（帧不下发域）

场景: poll 多域路由
  假设 三流并存 ws-follow/job-list/term-attach
  当 16ms tick poll
  那么 stream_poll 按前缀各转发对应域读面；互不串扰（cursor 独立）

Rule: REQ-FR-WEB-TERMINAL-5 — 装配

场景: inject 三行钉测
  假设 fr-web-api descriptor
  当 读 inject 表
  那么 含 jobs/terminals/working-directory；缺行时真机探点红（undeclared gate）

场景: descriptor 计数
  当 读 roster 表
  那么 terminal 八行+job 三行齐备（六 unary session-scoped 标注 list/retain 显式 sessionId）

Rule: REQ-FR-WEB-TERMINAL-6 — 前端

场景: 终端页建流与输入
  假设 选中会话 s1 右栏终端页
  当 打开终端页
  那么 environment 读 cwd/限值→create{cols,rows 容器推导}→attach 流快照渲染 termScreen；键入 'ls\n' → uplink write{sequence:1} → 回显经 output 帧
  当 点 dkAddTab → 新 create+新 attach（dkTab 页签+1）；点 dkTabClose → terminal.close 页签消失

场景: 断流重连
  假设 attach 流 error 终
  当 termStatus 显示「连接已断开。」+重连钮
  点重连 → list→attach 重新快照恢复（不重复 create 进程）

场景: 任务菜单计数与行
  假设 job.list rows=[j1 running,j2 completed]
  当 渲染 header jobTrigger
  那么 aria-label「1 个后台任务运行中」计数 1；jobMenu「进行中」节 j1（jobLabel/jobKind/jobStatus 运行中/jobDuration 计时+jobStop）；已结束节「已结束 1」j2（灰行无 stop）
  当 点 j1 jobStop 二次确认 → job/kill → 行转 stopping→已结束

场景: 停止失败如实
  假设 kill 拒（job/not-found）
  当 行内提示
  那么 「停止失败」如实呈现（行保留不假绿）

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SESSION-STREAM
- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB-WORKSPACE

## Source Trace

- 拆出于 REQ-FR-WEB 附录 §8.5 roster 表 terminal/job 两行（2026-11-23 逐切片需求模型）；W4 用户裁决（2026-11-26）：browser 终端底座=fr-shell 扩 4000+ band（PTY 内核原处复用，owner=web:<sessionId> 域）、六 stream 尾型=adapter-poll、uplink 投递=网关锁外转发 webApi#UPLINK
- dsh 检出 687f282e：packages/api/terminal-controller/src/{index.ts:118-253,terminal.ts,stream.ts,retention.ts,shells.ts,types.ts}、packages/api/job-controller/src/{index.ts:75-129,rows.ts,observe.ts,wake.ts,types.ts}、packages/subprocess/subprocess/src/{index.ts:111-162,types.ts:206-297}、packages/api/session-controller/src/agent.ts:178（lookup:agent 真源）、packages/client/ui-jobs/src/client/{JobListAction.tsx,locales.ts}、packages/client/ui-sidebar-terminal/src/client/locales.ts
- fr 既有承载：crates/fr-shell/src/{terminal_session.rs,terminal_registry.rs,terminal_bash.rs,jobs_local.rs,jobs_types.rs,service.rs,plugin_shell.rs}、crates/fr-web-api/src/{roster,plugin_shell.rs,descriptors.rs}、crates/fr-web-gateway/src/{streams.rs,mux.rs,plugin_shell.rs,frames.rs}、web/src/transport/mux.ts（uplink pump 全有）
- 偏差登记（PRD 19.2 草条，随本片落 PRD）：(a) 屏幕=plain-text 滚动缓冲快照+文本流渲染（dsh headless xterm serialize；fr 前端无 xterm.js——九依赖钉死，转义序列不作全仿真，text 面逐字透传）；(b) retention 简化真实臂=流断开即 close 主臂、unattended 7.2h 空闲回收+activity 观察不接（fr 无 shellActivity 观察面；清理归 session/disposed 与 close 面）；(c) env 注入 FR_SESSION_ID 对位 DSH_SESSION_ID（FR_ 前缀命名规则）；(d) jobs camelCase 线形=新法面投影 rename，模型工具消费面（snake_case 既有）不动
- confidence: high
