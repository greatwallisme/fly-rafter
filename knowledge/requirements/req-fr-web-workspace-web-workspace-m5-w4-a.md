---
kind: requirement
id: REQ-FR-WEB-WORKSPACE
title: "Web workspace 工作区注册表与文件面（M5 W4-a 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, rpc, workspace, storage]
---

## Problem

Web 侧栏的 workspace 分组（工作区 CRUD/排序/归档/pin + 会话按 cwd 归组）与右栏文件页签（只读预览/目录列表/变更观察）。dsh 真源（全链）：workspace-controller（api/workspace-controller/src/{index.ts 268 行,commands.ts 252,feed.ts 196,types.ts 176}——十法 + follow stream；错误码 workspace/invalid-path|name-conflict|session-active|move-invalid|not-found、gateway/bad-request（rename 空标题/pin archived）、session/not-found 映射；follow 帧 baseline/upsert/remove/order/archived/pinned + access 过滤降级 replace）；workspace 底座（packages/workspace/workspace/src/index.ts 909——domain `workspace` v2（global state {initialized,defaultWorkspaceId?,workspaceIds,archivedSessionIds,pinnedSessionIds,pendingMutation?} + workspaces 表 {path,title,sessionIds,createdAt,updatedAt}）、realpath=唯一 canon、bootstrap 按 session 头 cwd 分组（newestAt 降序 + path localeCompare）、pendingMutation 两写恢复、enqueue 串行写链、archive 拒绝经 session-activity waterfall、stopActivity 经 session-stop parallel；entity.ts 222——mutate 单写路径（updatedAt 戳 + 候选修剪）；paths.ts 57——fullyQualifiedWorkspacePath/defaultWorkspaceTitle/realpathNormalize）；workspace-files（api/workspace-files/src/index.ts 466——workspaceFileScope lookup（header.cwd ?? sandboxPolicy.workspaceRoot）、read 行窗口（maxBytes 2MiB 页帽、NUL/非 UTF-8 拒 not-text）、readBytes（整文件帽 32MiF/字节窗口帽/baseFile 相对解析）、stat、list（workspace 内约束 maxEntries 2000 截断 + workspace 相对路径应答）、changes stream（fs/observed 过滤 + ready/change 帧；越界拒 outside-workspace、watch 不可用拒 watch-unsupported）；changes.ts 162——target 匹配（targetKey）+ stat 投影 {absolutePath,version}|{absent:true}）。fr 既有承载：fr-storage domain 面（global+table+两阶段 open）、fs 面 1001-1015 全读（METHOD_WATCH=1015 结构性拒绝「Filesystem watching is not supported by this provider.」——Q105′A 既记 watcher 未落地）、session-persistence persisted-list（header.cwd）、fr-web-api Services。缺口：workspace 域与注册表全缺、fr-schedule 式投递无 workspace 对位、web 适配器 15 端点（十 unary + follow stream + workspaceFiles 四 unary + changes stream）全缺、前端侧栏分组与文件页签未消费。

## Requirements

- [REQ-FR-WEB-WORKSPACE-1] workspace 域与注册表 MUST（dsh spec.ts/index.ts 1:1）：fr-workspace 打开 fr-storage 域 `workspace` v2（global state 五键 + 可选 defaultWorkspaceId/pendingMutation + workspaces 表）；create 经 realpath 规范化（fs#resolve）+ 目录校验（非目录拒 `workspace/invalid-path`，path 进 details）+ 同 canon 幂等返回 {workspace,created:false} + 新行 prepend 进 workspaceIds + pendingMutation 两写协议（create：marker→record→order+清理；delete：order→marker→record 删除→清理；恢复臂=启动期 marker 存在且 order 无该 id → 补 record 删除）；rename 空白标题拒 gateway/bad-request、重名拒 workspace/name-conflict {name}；delete 未知 id 幂等 false→ workspace/not-found 映射在 commands 层；insertBefore DOM-insertBefore 语义（无锚=append；锚不在 order 或 id 不在 order → workspace/not-found）；insertSessionBefore（会话/锚不在账内 → workspace/move-invalid {workspaceId,sessionId,beforeSessionId?}）；archiveSession（未知会话（live+persisted 均无）→ session/not-found {sessionId}；active 拒绝臂=dsh waterfall 在 fr 无多 provider composition，M5 owner-only 语义=无 activity provider 恒空 → 不拒（dsh「composition without providers archives freely」逐字）；stopActivity=true 同样无 provider → 无操作（dsh「providers stop that work」空集逐字）；archiving 同写清除 pin）；unarchive/unpin 幂等不写；pinSession（archived → gateway/bad-request dsh 文本逐字；未知 → session/not-found；已 pin 幂等）；全部写操作经串行写链（enqueueOperation 判例：Mutex 串行 + 每操作前 recoverPendingMutation）；timestamps ISO-8601（createdAt 建时戳死、updatedAt 每次接受写入戳）。
- [REQ-FR-WEB-WORKSPACE-2] bootstrap 与会话归组 MUST（dsh index.ts bootstrap 1:1）：初始化（initialized=false）时从 session-persistence persisted-list 的 header.cwd 分组建工作区（canonical cwd 分组、组内 newestAt 降序 + path localeCompare 排序、每组取未被账内会话建行、updatedAt/createdAt=newest header 时刻）；已初始化且表非空时重建 header 索引（候选过滤视图用）；会话归组视图=record.sessionIds 的过滤投影（cwd 缺失/解析失败/canonical ≠ workspace path/头缺失的候选不返回——missing-cwd-ENOENT 候选保留、其它 fs 失败不保留；后续 mutation 落盘修剪）；live 会话 attach 时 header cwd canonical == path 才入账（attach 幂等）。
- [REQ-FR-WEB-WORKSPACE-3] workspaceFollow stream MUST（dsh feed.ts + index.ts follow 1:1）：open 产 baseline（items=registry 顺序全量 + archivedSessionIds + pinnedSessionIds）+ 尾订阅（fr-storage `domain/changed` bus 过滤 domain=='workspace'）；帧序与判据逐字——order 表 '' put：新 id 逐个 upsert（registry 引用缺失 fail-loud 内部错误）→ order 变化发 order 帧 → archived/pinned 变化各发 archived/pinned 帧；workspaces 表 deleted → remove 帧；put → upsert（record 解码）；owner 语义下 access 过滤恒全通过（M5 无非 owner workspace 策略——filtered() 结构保留 + 钉测用 fake decider 验过滤/replace 降级路径）；stream 生命周期=adapter-poll 尾型（网关 16ms tick require webApi#METHOD_STREAM_POLL，适配器转发 fr-workspace 增量读面）。
- [REQ-FR-WEB-WORKSPACE-4] workspaceFiles 读面 MUST（dsh index.ts 1:1）：scope 解析=sessionId → header.cwd ?? working-directory 默认（无 cwd 时 sandbox root 对位=fr-working-directory defaultDirectory）；read（行窗口 1-based、offset/limit 默认 1/maxLines=5000、limit>5000 拒 gateway/bad-request、页字节帽 2MiB 超=workspace-file/too-large {path,limit}、NUL=not-text、非 UTF-8=not-text、目录/符号链接最终组件=not-regular-file {path,kind}、缺=not-found、应答 {absolutePath,version,bytes?,offset,text,lines,eof}）；readBytes（整文件帽 32MiB、窗口帽 maxBytes 2MiB、offset+length safe-integer 校验、baseFile 相对解析（空/绝对/带 scheme/含 NUL 拒 gateway/bad-request）、应答 {…,offset,data,eof}）；stat（{absolutePath,version,bytes?}）；list（非目录拒 not-directory、resolve+contains 越界拒 workspace-file/outside-workspace {path}、maxEntries 2000 截断 truncated:true、应答 path=workspace 相对路径（根=''）+entries {name,type,size?}）；字节应答 multipart 化归网关既有 attachments 通道（16 MiB 单回复上限判例——readBytes 帽 32MiB > 16MiB 需 bodyStream 游标或 16MiB 内帽裁定，合同 Decisions 定）；文件读不走 workspace 内约束（dsh「read follows the composed filesystem's read access, including paths outside the workspace」逐字——只有 list/changes 目录面受 workspace 约束）。
- [REQ-FR-WEB-WORKSPACE-5] workspaceFiles.changes stream MUST（dsh changes.ts 语义在 fr watcher 缺席下的真臂）：stream open → fs#watch(1015) 真实调用 → 结构性拒绝「Filesystem watching is not supported by this provider.」→ `workspace-file/watch-unsupported` {path} error 帧终流（dsh watch 不可用臂逐字——不是功能砍除，是 fs-local watcher 落地前的真实 refusal；watcher 底座归后续切片）；目录越界校验先行于 watch（resolve+contains → outside-workspace）；Q105′A 既记不改。
- [REQ-FR-WEB-WORKSPACE-6] 前端侧栏分组 MUST（样本页 wbRoot/projectRow/groupSection 几何）：侧栏会话列表按 workspace.follow baseline 分组渲染（projectRow=workspace 标题行、组内 sessionRow=既有列表行组件、归档会话不进组、pinned 组置顶置序——dsh pin 语义「ahead of unpinned」）；无 workspace 数据时回落扁平列表（既有行为，能力缺席不破坏既有面）；文件页签（右栏 filesPane）按 workspaceFiles.list 渲染目录树（level/item/row/rowText 类名逐值样本转写）+ workspaceFiles.read 文本预览；错误如实呈现不伪造树。

## Scenarios

Rule: REQ-FR-WEB-WORKSPACE-1 — 域与注册表

场景: create 规范化与幂等
  假设 目录 /tmp/ws-a 存在（含符号链接别名 /tmp/link-a → /tmp/ws-a）
  当 workspace.create{path:'/tmp/link-a'}
  那么 记录 path=canonical（/tmp/ws-a）；再 create{path:'/tmp/ws-a'} 答 created:false 同 workspaceId

场景: create 非目录拒绝
  假设 /tmp/file-a 是普通文件
  当 workspace.create{path:'/tmp/file-a'}
  那么 workspace/invalid-path {path}；无行写入

场景: rename 空标题与重名
  假设 已有 ws1（title=alpha）与 ws2
  当 workspace.rename{workspaceId:ws2,title:'  '} → gateway/bad-request；rename{workspaceId:ws2,title:'alpha'} → workspace/name-conflict {name:'alpha'}

场景: insertBefore 锚缺失
  假设 order=[w1,w2]，w3 不存在
  当 workspace.insertBefore{workspaceId:w1,beforeWorkspaceId:w3}
  那么 workspace/not-found {workspaceId:w3}

场景: pin archived 拒绝与 archive 清 pin
  假设 会话 s1 未归档未 pin
  当 workspace.pinSession{s1} → {pinnedSessionIds:[s1]}
  当 workspace.archiveSession{s1} → {archivedSessionIds:[s1]} 且 pinnedSessionIds=[]

场景: delete 幂等两写恢复
  假设 ws1 在册
  当 workspace.delete{workspaceId:ws1} → {deleted:true}；再 delete → workspace/not-found {workspaceId:ws1}
  当 启动时 pendingMutation={delete,id:X} 且 order 无 X
  那么 启动补 X 的 record 删除后清 marker（恢复臂）

Rule: REQ-FR-WEB-WORKSPACE-2 — bootstrap 归组

场景: 冷启动按 cwd 建组
  假设 持久层有 s1(cwd=/tmp/ws-a, t=100) 与 s2(cwd=/tmp/ws-a, t=200) 与 s3(cwd=/tmp/ws-b, t=300)
  当 fr-workspace 首次激活（initialized=false）
  那么 建 ws(/tmp/ws-b,[s3],createdAt=300) 与 ws(/tmp/ws-a,[s2,s1],createdAt=200)；order 按 newestAt 降序=[ws-b,ws-a]

场景: 候选过滤投影
  假设 ws-a 账内 [s1,s2]，s2 现存头 cwd 改为 /tmp/other
  当 registry 列出 ws-a
  那么 sessionIds=[s1]（s2 canonical 失配被过滤）；无写入发生

Rule: REQ-FR-WEB-WORKSPACE-3 — follow stream

场景: baseline 与 order 帧
  假设 注册表 [w1,w2]
  当 workspace.follow 开流
  那么 首帧 baseline{items:[w1view,w2view],archivedSessionIds:[],pinnedSessionIds:[]}
  当 workspace.insertBefore{w2, before:w1} 落盘（domain/changed order 表）
  那么 后续帧恰为 {type:'order',workspaceIds:[w2,w1]}

场景: upsert 与 remove
  假设 follow 已开（baseline 已交）
  当 workspace.create{path:'/tmp/ws-new'} 落盘
  那么 {type:'upsert',workspace:{...}}；当 delete 该 workspace 落盘 → {type:'remove',workspaceId}

场景: rename 推 upsert
  假设 follow 已开
  当 workspace.rename{w1,title:'beta'} 落盘
  那么 {type:'upsert',workspace:{workspaceId:w1,title:'beta',...}}

Rule: REQ-FR-WEB-WORKSPACE-4 — 文件面

场景: read 行窗口与页帽
  假设 文件 100 行、maxLines=5000
  当 workspaceFiles.read{scope,path,range:{offset:2,limit:3}}
  那么 {offset:2,text:'第2行\n第3行\n第4行',lines:3,eof:false,version,absolutePath}

场景: NUL 拒绝
  假设 文件含 NUL 字节
  当 workspaceFiles.read
  那么 workspace-file/not-text {path}

场景: list 越界拒绝
  假设 workspace root=/tmp/ws-a，目标 /tmp/outside
  当 workspaceFiles.list{scope,path:'/tmp/outside'}
  那么 workspace-file/outside-workspace {path}

场景: list 截断与相对路径
  假设 目录 2500 项
  当 workspaceFiles.list{scope,path:''}
  那么 entries=2000 项 truncated:true path=''

场景: readBytes 窗口
  假设 文件 100 字节
  当 workspaceFiles.readBytes{scope,path,options:{range:{offset:10,length:5}}}
  那么 {offset:10,data:<5字节>,eof:false}

Rule: REQ-FR-WEB-WORKSPACE-5 — changes 真臂

场景: watch 不可用如实终流
  假设 fs#watch 为结构性拒绝（fr fs-local watcher 未落地）
  当 workspaceFiles.changes{scope,path:'notes.md'} 开流
  那么 error 帧 workspace-file/watch-unsupported {path:'notes.md'} 且流终

场景: 越界目录先行拒绝
  假设 目标目录在 workspace 外
  当 workspaceFiles.changes{scope,path:'../outside'}
  那么 workspace-file/outside-workspace {path} error 帧（不经 watch）

Rule: REQ-FR-WEB-WORKSPACE-6 — 前端分组

场景: 侧栏按工作区分组
  假设 workspace.follow baseline items=[{title:'fly-rafter',sessionIds:[s1,s2]}]
  当 渲染侧栏
  那么 projectRow 'fly-rafter' 下组内 sessionRow s1/s2（类名 wbRoot/groupSection/projectRow/sessionRow 逐值）

场景: 能力缺席回落扁平
  假设 workspaceFollow 流 error 终
  当 渲染侧栏
  那么 扁平 sessionList 照常（session.list 数据源）；无空分组壳

场景: 文件树渲染与预览
  假设 workspaceFiles.list 返回 entries=[{name:'crates',type:'directory'},{name:'CLAUDE.md',type:'file',size:1024}]
  当 渲染文件页签
  那么 level/item/row 行渲染；点击文件行发 workspaceFiles.read 并渲染文本预览

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SESSION-STREAM
- REQ-FR-WEB-COMPONENTS
- REQ-FR-SESSION-PROJECTIONS

## Source Trace

- 拆出于 REQ-FR-WEB 附录 §8.5 roster 表 workspace/workspaceFiles 两行（2026-11-23 逐切片需求模型）；W4 用户裁决（2026-11-26）：三子片、terminal=fr-shell band、stream 尾型=adapter-poll、schedule 平移
- dsh 检出 687f282e：packages/api/workspace-controller/src/{index.ts,commands.ts,feed.ts,types.ts,default-directory.ts,default-workspace.ts}、packages/workspace/workspace/src/{index.ts,entity.ts,spec.ts,paths.ts,types.ts}、packages/api/workspace-files/src/{index.ts,changes.ts,types.ts}
- fr 既有承载：crates/fr-storage（domain 面 global/table/两阶段 open + domain/changed emit）、crates/fr-tools-builtin fs 面（1001-1015 读词表 + watch 结构性拒绝 Q105′A）、crates/fr-session（persisted-list header.cwd）、crates/fr-web-api（Services/adapter-poll 转发）、crates/fr-working-directory（defaultDirectory 对位 sandbox root）
- 偏差登记（PRD 19.2 草条，随本片落 PRD）：(a) fr fs#watch 结构性拒绝期 changes=watch-unsupported 真臂（dsh watch 可用；fs-local watcher override 落地后翻真帧）；(b) session-activity/stop provider composition 在 fr 无多 provider 水面 → archive 不拒/stop 无操作（dsh 空 provider 集逐字，非降级）；(c) M5 owner-only 下 workspace follow 的 access 过滤臂保留结构、fake decider 钉测
- confidence: high
