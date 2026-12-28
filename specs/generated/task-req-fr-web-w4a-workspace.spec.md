spec: task
name: "M5 W4-a workspace 工作区注册表与文件面（域+registry+follow stream+workspaceFiles+侧栏分组）"
tags: [requirements, web, entry, rpc, workspace, storage, w4a]
satisfies: [REQ-FR-WEB-WORKSPACE]
depends: [task-req-fr-web-w2a-rpc-bridge, task-req-fr-web-w2c1-stream, task-req-fr-web-w1e3-components]

---

## Intent

M5 Web 入口 W4-a 批（附录 v3 §8.5 workspace/workspaceFiles 两行/§9.1 fr-workspace 行/§12 W4）：fr-workspace 从 W0 骨架升级为完整领域插件——workspace 域（fr-storage domain `workspace` v2：global state + workspaces 表）、注册表操作（十法语义 + realpath canon + bootstrap 归组 + pendingMutation 两写 + 串行写链）、workspaceFeed（`domain/changed` 总线 → follow 增量）；web 适配器 workspace 十 unary + follow stream + workspaceFiles 四 unary + changes stream（watch-unsupported 真臂）；前端侧栏按工作区分组 + 文件页签。

## Decisions

- **域形状（REQ-FR-WEB-WORKSPACE-1）**：fr-workspace setup 打开 fr-storage 域 `workspace` v2（METHOD_OPEN 两阶段：快照行验证（workspaces 表行严格键 {path,title,sessionIds,createdAt,updatedAt} + global state 五键形状 + pendingMutation 恢复臂）→ COMMIT/REFUSE；hasGlobal=true、tables=[workspaces]；无效行拒激活 fail-closed——dsh 构造器 throw 判例）。global state 初始 `{initialized:false,workspaceIds:[],archivedSessionIds:[],pinnedSessionIds:[]}`；行键=workspaceId（uuid v4），行值=WorkspaceRecord。
- **registry 操作**：全部写操作经 `Mutex<()>` 串行链（dsh enqueueOperation 判例）+ 每操作前 pendingMutation 恢复检查；realpath canon=fs#resolve（inject fs；dsh realpathNormalize 的 fs 对位——fs#resolve 的 display_path 即规范形）；会话存在性检查=live（agent#live 或既有 ensure_known_session 对位经 session-persistence persisted-list）。错误映射：create 非目录/解析失败 → workspace/invalid-path {path}（dsh 文本 `cannot create a Workspace at "<path>": <原因>`）；rename 空白标题 → gateway/bad-request `Workspace rename requires a non-blank title`；重名 → workspace/name-conflict {name}（dsh 文本）；delete/insertBefore 未知 → workspace/not-found {workspaceId}；insertSessionBefore 非账内 → workspace/move-invalid {workspaceId,sessionId,beforeSessionId?}；archive 未知会话 → session/not-found {sessionId}；pin archived → gateway/bad-request（dsh 文本 `cannot pin session '<id>': the session is archived`）；pin 未知 → session/not-found。archive 的 session-activity waterfall/stopActivity 在 fr 无多 provider composition → 空集语义（不拒/无操作，dsh「composition without providers archives freely」逐字）；archiving 同写清 pin（setState 单写）。
- **bootstrap 归组（REQ-FR-WEB-WORKSPACE-2）**：initialized=false 时从 session-persistence persisted-list 的 header.cwd 分组（canonical=fs#resolve 成功且为目录的 cwd 入组；missing-ENOENT 候选保留语义=组内既有成员不受影响——bootstrap 只按可解析 cwd 建**新**组）；组内 newestAt 降序 + path localeCompare；每组滤除已账会话后建行（title=最终段）；order 按 newestAt 降序落 global；落盘后 initialized=true。已初始化且表非空：global 携带一次性升级旗标 `historyBackfillDone`（缺省 false=旧库升级）时执行**同路径历史回填**（WEB-02 补救，PRD 19.2 条 155，dsh 一次性 bootstrap 语义逐字）：canonical cwd 与既有行 path 相等的未账头按 recency 序（newestAt 降序 + id tiebreak）并入该行账内（dsh bootstrap merge 臂形状逐字：historical 前置 + 既有成员保持相对位、直写 put_record 不经 mutate_record 剪枝、每改行恰一帧 upsert——sessionIds 经实体过滤投影（dsh changedWorkspaceView getter 逐字，帧与 baseline 视图恒一致）、无变化零写零帧、workspaceIds 顺序不动），成功后置旗标落盘；失败不置旗标（下次激活重试）且错误带 `workspace history backfill failed` 阶段前缀；旗标在位后合并永不再跑（detach/prune 跨重启稳定）。cwd 无行匹配的游离头保持未账（前端渲染未分组桶），**不按 cwd 自动建行**——dsh delete 语义（删除工作区后其会话进 Ungrouped）不被复活破坏。后续升级追加两个一次性旗标（PRD 19.2 条 155）：`historyAutoCreateDone` 为未账 cwd 建行（组内 newest-first、按 newest header time 重排 order；删除工作区后不复活）；`historyReconcileDone` 把 `session/created` 自动 attach 监听上线前已存在的普通会话按 canonical cwd 并入既有同路径行（不建新行；detach 跨重启稳定）。
- **候选过滤投影**：registry 列出 workspace 时 record.sessionIds 逐个校验（该会话头 cwd canonical == workspace path → 保留；头缺失/无 cwd/canonical 失配 → 滤除；dsh candidateMatches+missingSessionPaths 语义）；过滤只影响视图，不动存储；接受性写入（rename/insert 等 mutate）落盘前按同规则修剪持久行（dsh entity.mutate 逐字）。attach 面=insertSessionBefore 的身份校验读取 persist 头；create 不自动归组会话（dsh attach 语义归 session create 侧，fr session.create 的 workspaceId 参数走既有路径）。
- **workspaceFeed follow（REQ-FR-WEB-WORKSPACE-3）**：fr-workspace listen `domain/changed`（descriptor listen 表）过滤 domain=='workspace' 维护增量队列（order 表 put→新 id upsert+order/archived/pinned 变化帧；workspaces 表 put→upsert、deleted→remove）；帧形状 dsh 逐字（baseline/upsert/remove/order/archived/pinned）；baseline=open 时全量投影。传输=adapter-poll 尾型（2026-11-26 用户裁决）：fr-wire 增 webApi::METHOD_STREAM_POLL=10 + 网关 Subscription::Adapter{cursor}（网关 mux-poll 16ms tick require webApi#stream-poll {streamId,cursor} → {frames,closed}），fr-web-api 转发到 fr-workspace `METHOD_FOLLOW_POLL`（增量读面：队列 drain + exhausted 臂）；锁序 L_gw→L_fw→L_ws 单向无环。
- **workspaceFiles（REQ-FR-WEB-WORKSPACE-4）**：适配器纯转发 fs 面（inject fs 既有）——read=fs#stream_text 分块累积到页帽（NUL/非 UTF-8 → workspace-file/not-text；页字节超帽 → workspace-file/too-large {path,limit}）；readBytes=fs#read_bytes（整文件帽 32MiB>16MiB 单回复上限 → **帽裁定=maxFileBytes 收敛到 16 MiB 减 base64 膨胀余量（12 MiB 净字节=16 MiB base64 恰满）**，超帽 → workspace-file/too-large；窗口臂=fs#read_byte_range（窗口帽 maxBytes=2MiB）——bodyStream 游标机制本片不扩（/api/file 判例既有，workspaceFiles 走 RPC 信封）；dsh 32MiB 全文件帽与 fr 单回复上限冲突登记 PRD 19.2（帽收紧不是功能砍除：分页读窗口 2MiB 全量可用，整文件>12MiB 走 read 窗口分页）；stat=fs#lstat+stat 链（not-found/not-regular-file 判据链逐字）；list=inspect（lstat）→ 目录/symlink 门 → confine（resolve+contains 越界拒 outside-workspace）→ fs#list_dir（maxEntries 2000 截断）；path 解析=绝对直用、相对对 workspaceRoot（scope.workspaceRoot）；scope 解析=sessionId → persisted header cwd ?? working-directory defaultDirectory（session_cwd 判例既有）。
- **changes 真臂（REQ-FR-WEB-WORKSPACE-5）**：stream open → inspect（越界目录先行拒 outside-workspace）→ fs#watch(1015) 真实 require → 结构性拒绝 → error 帧 workspace-file/watch-unsupported {path} 终流（tail=null；dsh watch 不可用臂逐字）。
- **web 适配器（roster 模块起点）**：fr-web-api 新增 roster.rs——workspace 十法 + follow stream + workspaceFiles 四法 + changes stream；inject 增 `workspace`、`workspaceFiles`（descriptor 静态边）；AUX_NAMESPACES 增 16 行（workspace.create/initializeDefault/rename/delete/insertBefore/insertSessionBefore/archiveSession/unarchiveSession/pinSession/unpinSession/follow、workspaceFiles.read/readBytes/stat/list/changes）；session-scoped 判定=workspaceFiles 全部 + workspace 无（workspace 资源 dsh 有 register，fr-remote-access M5 无 workspace 行——global 判定 + follow 内 owner 恒过；access 过滤结构保留钉测用 fake decider）。initializeDefault：dsh 语义=空注册表+空会话历史时经目录解析建默认工作区——fr 对位=documentsDirectory 目录解析（dsh linux 臂 xdg-user-dir DOCUMENTS → <Documents>/deepseek-harness/default-workspace；品牌替换 deepseek-harness→fly-rafter 按 19.2 条 2 既裁品牌面）+ mkdir -p + createCanonical(firstUse=true, defaultWorkspaceId)；不资格时答 undefined（{workspace:null}——dsh `undefined` 的 wire null 投影）。
- **前端（REQ-FR-WEB-WORKSPACE-6）**：web/src/api 增 workspace api（follow stream 消费 + 十法）；侧栏 Sidebar 按 workspaceFollow baseline 分组（wbRoot/projectRow/groupSection 类名逐值样本转写；组内 sessionRow 复用既有行组件；归档会话不渲染、pinned 置顶）；follow 流终/错误回落扁平 sessionList（能力缺席不破坏既有面）；右栏文件页签（filesHeader/filesBody/level/item/row/rowText 类名）按 workspaceFiles.list 渲染目录树 + read 文本预览；本片交付侧栏分组与文件树消费，右栏三页签壳（terminal/changes）归 W4-c/W5。
- **测试面**：fr-workspace 域钉测（create 幂等/规范化、rename 冲突、insertBefore 锚、archive 清 pin、bootstrap 分组序、候选过滤投影、pendingMutation 恢复、feed 帧序）——scripted storage/fs seams；fr-web-api roster 钉测（scripted workspace/workspaceFiles 转发 + 错误映射 + scope 解析）；网关 adapter-poll 钉测（Subscription::Adapter 开流→poll 增量→closed 交付节奏）；真机探点一条（boot→workspace.create→follow baseline+upsert 帧）。
- **依赖增面**：fr-workspace Cargo 增 serde/uuid/fr-storage(rlib 依赖只用于类型? 否——域行经 wire JSON，不依赖 fr-storage crate)；inject fs+session-persistence+session-query? 附录行表=fs、session-query——按行表逐字：inject=["fs","session-query"]，会话存在性经 session-query#observe(1400)（persisted+live 双臂既有）；persisted-list 读走 session-query（其 corpus 已含 persisted-list 面）——避开对 session-persistence 的第二 inject 边（行表逐字优先）。

## Boundaries

### Allowed Changes
- crates/fr-workspace/**
- crates/fr-web-api/**
- crates/fr-web-gateway/**
- crates/fr-wire/**
- crates/fr/tests/**
- web/**
- doc/requirements-intake.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w4a-workspace.spec.md
- .planning/**

### Forbidden
- 不得伪造业务值：无 workspace 数据不渲染分组；文件读取失败不渲染伪内容
- 不得让 fr-workspace 依赖入口 crate（PRD 4.5）
- 不得在 changes stream 伪造 ready/change 帧（watch 不可用=真实 error 帧）
- 不得把 workspaceFiles.readBytes 帽放大到超单回复上限（12 MiB 净字节帽裁定）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽既有断言或 lint 配置

## Out of Scope

- schedule/terminal/job 面板（W4-b/W4-c）
- 右栏 changes 页签（agent 写变更流，W5 deliverables 批）
- fs-local watcher 底座（Q105′A 既记；落地后 changes 翻真帧，本片 only watch-unsupported 真臂）
- 非 owner workspace access 策略行（fr-remote-access M5 机制面既有；策略内容 W6 验收裁定）
- initializeDefault 的 osascript/powershell 双平台臂（fr 只落 linux xdg-user-dir 臂 + 配置覆盖 documentsDirectory；其它平台登记 19.2）

## Completion Criteria

### Rule: domain-registry — 域与注册表

场景: create 规范化与幂等
  测试:
    Package: fr-workspace
    Filter: create_canonicalizes_and_is_idempotent_over_one_directory
  假设 scripted fs#resolve 把 /tmp/link-a 与 /tmp/ws-a 都解析到同 canon
  当 workspace.create{path:'/tmp/link-a'} 再 create{path:'/tmp/ws-a'}
  那么 首答 created:true、行 path=canon；再答 created:false 同 workspaceId

场景: create 非目录拒绝
  测试:
    Package: fr-workspace
    Filter: create_refuses_a_non_directory_with_the_invalid_path_error
  假设 scripted fs 判 /tmp/file-a 非目录
  当 workspace.create{path:'/tmp/file-a'}
  那么 workspace/invalid-path {path:'/tmp/file-a'}；无行写入

场景: rename 空标题与重名
  测试:
    Package: fr-web-api
    Filter: the_registry_refusals_map_onto_their_codes
  假设 已有 ws1(title=alpha) 与 ws2
  当 rename{ws2,title:'  '}；再 rename{ws2,title:'alpha'}
  那么 依次 gateway/bad-request、workspace/name-conflict {name:'alpha'}

场景: insertBefore 锚缺失
  测试:
    Package: fr-workspace
    Filter: insert_before_refuses_an_unanchored_move_and_orders
  假设 order=[w1,w2]，w3 不在册
  当 insertBefore{workspaceId:w1,beforeWorkspaceId:w3}
  那么 workspace/not-found {workspaceId:w3}

场景: pin 与 archive 互斥
  测试:
    Package: fr-workspace
    Filter: pin_and_archive_are_mutually_exclusive_with_dsh_texts
  假设 会话 s1 已知（persisted-list 有行）
  当 pinSession{s1} → archiveSession{s1}
  那么 pin 答 {pinnedSessionIds:[s1]}；archive 答 {archivedSessionIds:[s1]} 且 pinnedSessionIds=[]；对已归档 s1 再 pin → gateway/bad-request dsh 文本

场景: delete 幂等与恢复臂
  测试:
    Package: fr-workspace
    Filter: delete_is_idempotent_and_pending_mutation_recovers
  假设 ws1 在册
  当 delete{ws1} → 再 delete{ws1}
  那么 {deleted:true} → workspace/not-found {workspaceId:ws1}
  当 global 带 pendingMutation={operation:'delete',workspaceId:X} 且 order 无 X 启动
  那么 X 行被补删且 marker 清除

场景: 候选过滤投影
  测试:
    Package: fr-workspace
    Filter: the_membership_view_filters_candidates_by_canonical_cwd
  假设 ws-a 账内 [s1,s2]，s2 头 cwd canonical=/tmp/other ≠ /tmp/ws-a
  当 registry 列出 ws-a
  那么 sessionIds=[s1]；存储行未被本读改写

### Rule: bootstrap — 冷启动归组

场景: 按 cwd 建组排序
  测试:
    Package: fr-workspace
    Filter: bootstrap_groups_stored_headers_by_canonical_cwd
  假设 persisted-list 有 s1(ws-a,t=100)、s2(ws-a,t=200)、s3(ws-b,t=300)
  当 首次激活（initialized=false）
  那么 建 ws-b([s3]) 与 ws-a([s2,s1])；order=[ws-b,ws-a]；createdAt 组取最新

场景: 已初始化注册表的同路径历史回填（一次性）
  测试:
    Package: fr-workspace
    Filter: backfill_merges_matching_workspaces_and_creates_stray_rows
  假设 initialized=true 且无历史旗标的注册表 ws-a{sessionIds:[]}；未账头 s1(ws-a,t=100)、s2(ws-a,t=200)、s3(other)
  当 激活 start
  那么 ws-a.sessionIds=[s2,s1]（historical recency 序前置）；s3 建新行 [s3]；order 按 newest header time；改行/新行各一帧 upsert；三个历史旗标落盘（PRD 19.2 条 155）

场景: 回填幂等与既有成员保位
  测试:
    Package: fr-workspace
    Filter: backfill_preserves_stored_members_and_stays_idle_when_nothing_changed
  假设 已初始化注册表 w1{sessionIds:[s9]}；未账头 s1(ws-a,t=100)、已账头 s9(ws-a,t=50)
  当 首次激活 → 再次激活
  那么 首次 w1.sessionIds=[s1,s9]（既有成员保持相对位）；再次激活零写入零帧

场景: 回填一次性——detach 与迟到头跨重启稳定
  测试:
    Package: fr-workspace
    Filter: backfill_runs_once_so_a_detached_member_stays_detached
  假设 升级回填已把 s1 入账且旗标在位；detach s1 后又出现匹配 cwd 的迟到头 s2
  当 再次激活
  那么 s1 保持未账、s2 不入账、零帧

场景: 回填 upsert 帧投影过滤视图
  测试:
    Package: fr-workspace
    Filter: backfill_frames_project_the_view_not_the_raw_account
  假设 w1 存储账含头已消失的 ghost；未账头 s1 匹配 cwd
  当 激活回填
  那么 存储行=[s1,ghost]（merge 逐字落盘）；upsert 帧与 baseline 视图均=[s1]

场景: 监听上线前会话一次性补账
  测试:
    Package: fr-workspace
    Filter: reconcile_attaches_pre_listener_sessions_once
  假设 已初始化注册表 w1{sessionIds:[s1]}，historyBackfillDone/historyAutoCreateDone 在位但无 historyReconcileDone；未账普通头 s2 匹配 w1 的 cwd
  当 激活 start → detach s2 → 再次激活
  那么 首次 w1.sessionIds=[s2,s1] 且 historyReconcileDone 落盘；再次激活 s2 保持未账（detach 跨重启稳定）

### Rule: follow-stream — workspace follow

场景: baseline 与 order 帧
  测试:
    Package: fr-workspace
    Filter: the_follow_produces_baseline_then_order_frames
  假设 注册表 [w1,w2]，follow 已开
  当 insertBefore{w2,before:w1} 落盘（domain/changed order 表 put）
  那么 首帧 baseline{items:[w1,w2]}；后续帧恰 {type:'order',workspaceIds:[w2,w1]}

场景: upsert 与 remove 帧
  测试:
    Package: fr-workspace
    Filter: the_follow_produces_baseline_then_order_frames
  假设 follow 已开
  当 create /tmp/ws-new 落盘 → delete 该 workspace 落盘
  那么 upsert 帧（view 全键）→ remove 帧 {workspaceId}

场景: rename 推 upsert
  测试:
    Package: fr-workspace
    Filter: the_follow_produces_baseline_then_order_frames
  假设 follow 已开
  当 rename{w1,title:'beta'} 落盘
  那么 {type:'upsert',workspace:{workspaceId:w1,title:'beta',...}}

### Rule: workspace-files — 文件面

场景: read 行窗口
  测试:
    Package: fr-web-api
    Filter: the_workspace_files_read_cuts_the_requested_line_window
  假设 scripted fs#stream_text 产 100 行文本
  当 workspaceFiles.read{scope,path,range:{offset:2,limit:3}}
  那么 {offset:2,text:'<三行\\n 连接>',lines:3,eof:false,version,absolutePath}

场景: NUL 与页帽拒绝
  测试:
    Package: fr-web-api
    Filter: the_workspace_files_read_refuses_nul_pages
  假设 scripted 文本含 NUL / 页字节超 2MiB 两臂
  当 read
  那么 依次 workspace-file/not-text {path}、workspace-file/too-large {path,limit}

场景: list 越界与截断
  测试:
    Package: fr-web-api
    Filter: the_workspace_files_list_confines_and_truncates
  假设 scripted fs#contains 判外、目录 2500 项两臂
  当 list{path:'/tmp/outside'}；list{path:''}
  那么 workspace-file/outside-workspace {path}；entries=2000 truncated:true path=''

场景: readBytes 窗口与整文件帽
  测试:
    Package: fr-web-api
    Filter: the_workspace_files_read_bytes_serves_window_and_full_file_arms
  假设 scripted fs#read_byte_range/read_bytes
  当 readBytes{range:{offset:10,length:5}}；readBytes{}（整文件超帽）
  那么 {offset:10,data:<5字节>,eof:false}；workspace-file/too-large（帽=12MiB 净字节）

### Rule: changes-real-arm — changes 真臂

场景: watch 不可用如实终流
  测试:
    Package: fr-web-api
    Filter: the_changes_stream_refuses_with_watch_unsupported
  假设 fs#watch 结构性拒绝（真实 wire 面）
  当 workspaceFiles.changes{scope,path:'notes.md'} 开流
  那么 error 帧 workspace-file/watch-unsupported {path:'notes.md'} 且流终（tail=null）

场景: 越界目录先行拒绝
  测试:
    Package: fr-web-api
    Filter: the_changes_stream_refuses_with_watch_unsupported
  假设 目标目录越界（contains 判外）
  当 changes{scope,path:'../outside'}
  那么 workspace-file/outside-workspace {path} error 帧（不经 watch）

### Rule: adapter-poll — 网关轮询尾型

场景: 开流到增量到终态交付节奏
  测试:
    Package: fr-web-gateway
    Filter: an_adapter_stream_polls_incremental_frames_until_closed
  假设 scripted webApi#stream-open 答 {frames:[baseline],tail:{kind:'adapter',streamId,cursor}} 与 stream-poll 答 {frames:[...],closed:false}→{frames:[],closed:true}
  当 open→poll→poll
  那么 首帧即达；增量帧按 poll 次序交付；closed=true 的 poll 恰交付终帧并报 closed（W2-c 合同节奏）

### Rule: sidebar-groups — 前端分组与文件树

场景: 侧栏按工作区分组
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_workspace_grouping_anchors
  假设 workspaceFollow baseline items=[{title:'fly-rafter',sessionIds:[s1,s2]}]
  当 渲染侧栏
  那么 projectRow 'fly-rafter' 下 sessionRow s1/s2；类名 wbRoot/groupSection/projectRow 逐值对齐样本

场景: 能力缺席回落扁平
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_workspace_grouping_anchors
  假设 follow 流 error 终
  当 渲染侧栏
  那么 扁平 sessionList 照常渲染；无空分组壳

场景: 文件树渲染与预览
  测试:
    Package: fr
    Filter: the_web_components_contract_pins_the_workspace_grouping_anchors
  假设 list 返回目录+文件混合 entries
  当 渲染文件页签并点击文件行
  那么 level/item/row 行渲染逐值对齐；read 预览文本落 filesBody；错误行如实

### Rule: real-assembly — 真机装配探点

场景: workspace 面真机探点
  测试:
    Package: fr
    Filter: web_assembly_serves_the_workspace_follow_shape
  假设 web profile 真装 boot（FR_DSH_SOURCE 已指）
  当 workspace.create{path:<临时目录>} 后开 follow
  那么 baseline items 含该 workspace；create 第二目录后 poll 到 upsert 帧

<!-- lint-ack: error-path — 全部 Rule 均含拒绝/失败臂（invalid-path/blank/conflict/not-found/too-large/not-text/outside-workspace/watch-unsupported/closed），异常覆盖高于 happy path -->
