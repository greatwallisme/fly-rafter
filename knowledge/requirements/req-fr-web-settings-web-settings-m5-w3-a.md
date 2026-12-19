---
kind: requirement
id: REQ-FR-WEB-SETTINGS
title: "Web settings 面（M5 W3-a 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, rpc, settings]
---

## Problem

设置页的 settings 命名空间（credentials/llm/agentPresets 归 W3-b 后续片）：`settings.describe`、写入三法 `update`/`replace`/`mutate`（`expectedRevision` 乐观并发）、`openSettingsDocument`，与 `settings/document-updated` 事件。dsh 真源：`api/settings-controller/src/index.ts`（describe :97 / update :115 / replace :132 / mutate :151 / openSettingsDocument :166 / rejected :228）、`packages/settings/settings/src/index.ts`（SettingsForms：describe :217 / update :259 / replace :267 / mutate :275 / write :295 / cloneJsonShaped :139 / mergeLayers :181 / applyPathOp :81）、`types.ts`（SettingsNamespaceView / SettingsPathOpView / SettingsDescribeValue）。fr 承载=新建 `fr-settings` cdylib（W0 骨架激活），settings 文档=`<FR_HOME>/fr.patch.yml`（附录 §8.4 既裁）；两层裁决（PRD 19.2 条 48/49，2026-11-25 用户）：写入=文档即时落盘+revision bump+事件即时发射、**行值重启生效**（fr 无 watcher/热重载，条 43 判例）；`openSettingsDocument`=物化+`xdg-open`（无桌面层，头部环境检测 fail-closed）。与 dsh 的两点结构性对位偏差（条 48 收敛面，spec Decisions 点名）：volatile 判定不移植（重启生效使其失去可观察后果）；外部编辑 watcher 臂不存在（documentPath/revision 读**装配期事实**——boot 时解析的合并后 config + 用户层字面，写入以 boot 事实为基）。

## Requirements

- [REQ-FR-WEB-SETTINGS-1] describe MUST（dsh describe :97 + SettingsForms.describe :217 + namespaceView 投影）：无参 → `{writable:true, hasDocument:true, namespaces:[<view>...]}`；view=行级投影 `{ns:<装配行 id>, autoGenerate:true, schema:<fr-schema JSON Schema 投影>, value:<合并后 config（条 48 即时事实）>, base:<bundle/根层贡献，缺省 null>, user:<用户层字面 config，缺省 null>, applies:'live', secrets:[], revision:<单调计数>}`；键序逐字（ns/autoGenerate/schema/value/base/user/applies/secrets/revision）；空 config 行 `value:null`。fr 对位注记（spec Decisions 全文）：dsh ns=profile entry id（cordis Config schema 所有者）；fr 行=装配行（bundle+用户层组合），全部装配行有 schema（PRD 6.3）；行 schema 查缺 → 行不进 namespaces（dsh absent 标注语义）。
- [REQ-FR-WEB-SETTINGS-2] 写入三法 MUST（dsh update/replace/mutate → write :295）：`settings.update{ns,patch,expectedRevision?}` → 用户层行 config 与 patch 做 mergeLayers（对象递归合并、其余整体替换、undefined=跳过）；`settings.replace{ns,section,expectedRevision?}` → `mergeLayers(base_user, section)`（base_user=用户层既有 config，非 bundle 基值）；`settings.mutate{ns,ops,expectedRevision?}` → 逐 op set/unset 路径编辑（set 创中间对象；unset 对数组索引=删除元素、对路径=删键，与 dsh applyPathOp 同形；mutate set/unset 以用户层既有值为基——dsh unset 先读 base 回填继承值的继承臂在 fr 无载体，见 REQ-FR-WEB-SETTINGS-5）；全部写入经 cloneJsonShaped 全量校验（仅 JSON 数据：对象/数组/字符串/有限数/布尔/null；非有限数/循环引用/非纯对象根 → `settings/rejected`）。写入持久化到 `<FR_HOME>/fr.patch.yml` 用户层行（无行则追加、有行则只改其 config 键、其他行字节保留按 serde_yaml_ng 全文重写），成功应答**完整 redacted 命名空间视图**（dsh `settings-controller` 的 `namespaceView` 形：`{ns, autoGenerate, schema, value, base, user, applies, secrets, revision}`，含 bump 后的新 revision 与秘密剥离；2026-11-27 W6-d 用户裁决「修后端对齐 dsh」——此前 fr 只回 `{value}`，dsh 前端靠该 view 折入 describe 镜像做 revision 围栏；无 fr-schema 声明的行答 `schema: null` 而仍如实回 view，`describe` 的 absent 过滤不变）；bump revision + 发射事件（REQ-FR-WEB-SETTINGS-3）。行值重启生效（条 48）。`ns` 空/非串 → `gateway/bad-request`；`expectedRevision` 非整数或负 → `gateway/bad-request`；未知 ns → `settings/rejected`（`no configurable plugin entry "<ns>"` 文案逐字）。
- [REQ-FR-WEB-SETTINGS-3] revision 与 document-updated MUST（dsh SettingsForms.revisions + emit）：每行 revision 单调计数（进程内 BTreeMap，键=装配行 id），变更持久化（按 id 键（条 48 收敛——重启后行集合可能不同），外部编辑不可见（无 watcher）；describe 幂等（同状态重复读不 bump）；写入（update/replace/mutate）成功后 bump + emit `settings/document-updated` 载荷 `{ns, revision}`（bus emit；网关白名单条目自动广播）；write 后 describe 幂等不重复发射。
- [REQ-FR-WEB-SETTINGS-4] 乐观并发 MUST（dsh write :295 冲突臂 + SettingsConflictError）：带 `expectedRevision` 的写入在变更应用前校验（check+apply 同锁原子——双写竞争一胜一负）；`expectedRevision ≠ 当前` → `settings/conflict` `{ns, expected:<提交值>, actual:<当前值>}`（消息 `settings namespace "<ns>" changed since it was read (expected revision E, now A)` 逐字）；省略 expectedRevision → 无条件写。
- [REQ-FR-WEB-SETTINGS-5] openSettingsDocument MUST（dsh :166 + 条 49 裁决）：无参 → 物化（fr.patch.yml 路径已存在即为物化完成）→ 头部环境检测（`DISPLAY`/`WAYLAND_DISPLAY` 皆缺 → `gateway/internal` `settings document open failed: no desktop environment`，不 spawn）→ `xdg-open <path>` spawn（不等待退出）；成功 → `{opened:true}`；xdg-open spawn 失败 → `gateway/internal` `path open failed: ...`（dsh 文案族逐字）；`settings/document-updated` **不**发射（无写入）。
- [REQ-FR-WEB-SETTINGS-6] 适配器与白名单 MUST：`fr-web-api` descriptor 表增五行（settings describe/update/replace/mutate/openSettingsDocument，全部 unary、无参数描述（dsh 无参方法 descriptor parameters=[]）——update/replace/mutate 的 ns/patch/section/ops/expectedRevision 载荷自校验（zod `ns.min(1)` 对位）；`settings` 非本组命名空间答 None（聚合派发既有序不变）；`fr-wire` forwarded_events 表 `settings/document-updated` provision Dead→NewEmit（四关钉测 `each_forwarded_event_provision_is_one_of_the_four_kinds` 的 NewEmit↔api-session/ 前缀等值断言随本片扩形：NewEmit 集 = 五条 api-session + 本条）；网关 broadcast_listened_events 动态派生（翻 provision 即接线，无第二真源）；静态 inject 集（fr-web-api 与 fr-settings）不变（fr-config 宿主库直链 + 装配期事实环境面，非服务）。
- [REQ-FR-WEB-SETTINGS-7] 写入 schema 校验 MUST（PRD 19.2 条 50/142，2026-12-19）：声明行（fr-schema lookup 命中 `row.name`）的 `write` 在 `!!js` 文档拒绝检查之后、文档落盘之前校验有效表单值 `merge_layers(row.base, next_section)`（`row.base`=boot 层组合基值；`next_section`=本次变更后的用户段；保留稀疏 patch 语义）；违规 → `settings/rejected`，message 为 `fr_schema::validate_plugin_config` 文案（`<plugin> config: <path>: <message>` 或根级 `<plugin> config: <message>`），details `{ns}`；文档不动、revision 不 bump、document-updated 不发射；无声明行（schema 查缺）保持 absent 不校验；`!!js` 文档校验优先于 schema 校验。

## Scenarios

Rule: REQ-FR-WEB-SETTINGS-1 — describe

场景: 空文档装配快照
  假设 全新 profile（无用户层行）；web bundle 20 行
  当 settings.describe
  那么 writable=true hasDocument=true；namespaces 一行一装配行（id 序=装配序）；每行 schema=fr-schema 投影、value=合并 config、base=null、user=null、revision=0、secrets=[]、applies='live'

场景: 用户层行的分层投影
  假设 用户层有一行 id=web-entry config={port:3080}
  当 settings.describe
  那么 该行 user={port:3080}、value=合并后 config、base=非用户层贡献、其余行 user=null

场景: 无 schema 行的缺席
  假设 装配快照含一行 schema 注册表查缺（第三方工件同形）
  当 settings.describe
  那么 该行不进 namespaces（其余行照常）

Rule: REQ-FR-WEB-SETTINGS-2 — 写入三法

场景: update 深合并与整体替换
  假设 用户层无 llm-primary 行
  当 settings.update{ns:'llm-primary',patch:{port:3081,compression:{level:6}}}
  那么 用户层 config={port:3081,compression:{level:6}}（对象递归合并；fr-llm-deepseek schema additionalProperties 开放）；应答为完整命名空间视图（value=合并后、revision=新值、secrets=剥离清单）；文档重写且其他行字节保留

场景: 写应答携带完整视图与秘密剥离
  假设 llm-primary 行有 fr-schema 声明（fr-llm-deepseek additionalProperties 开放）；patch 含 api-key 字面量
  当 settings.update{ns:'llm-primary',patch:{provider:'deepseek-official',reasoning-effort:'max','api-key':'sk-x'}}
  那么 应答键序 ns/autoGenerate/schema/value/base/user/applies/secrets/revision；revision=1；值不含 sk-x 而 secrets 含 {path:['api-key'],set:true}；schema 为对象

场景: 无声明行的写应答
  假设 assembly 含一行无 fr-schema 声明（如 settings 行）
  当 settings.update{ns:'settings',patch:{note:'x'}}
  那么 应答 schema=null 且 value.note='x'、revision=1；describe 仍不含该行

场景: replace 以用户层为基
  假设 用户层 web-entry config={port:3080,openBrowser...}（既有）；bundle 基值不同
  当 settings.replace{ns:'web-entry',section:{host:'127.0.0.1'}}
  那么 用户层 config={host:'127.0.0.1'}（用户层既有清空后整段替换；bundle 基值不受影响）

场景: mutate 的 set 与数组 unset
  假设 用户层 llm-primary 行 config={list:['a','b']}（fr-llm-deepseek additionalProperties 开放）
  当 settings.mutate{ns:'llm-primary',ops:[{op:'set',path:['list','0'],value:'z'}]} 与 settings.mutate{ns:'llm-primary',ops:[{op:'unset',path:['list','0']}]}
  那么 set 后 list=['z','b']；unset 后 list=['b']；set 创中间对象（{a:{b:1}}）

场景: cloneJsonShaped 拒绝
  假设 patch 含字符串 "1e999" 解析为非有限数（wire JSON 解析 Infinity 由 fr-web 载体拒绝；本门=防御）
  当 update
  那么 settings/rejected（不落盘、不 bump、不 emit）

场景: 未知 ns
  假设 ns='no-such-row'
  当 update/replace/mutate
  那么 settings/rejected，消息 `no configurable plugin entry "no-such-row"`（逐字）

场景: 请求校验
  假设 ns=''；expectedRevision=1.5；expectedRevision=-1
  当 三法各带上述载荷
  那么 gateway/bad-request

Rule: REQ-FR-WEB-SETTINGS-3 — revision 与 document-updated

场景: 写入 bump 与事件载荷
  假设 行 revision=0
  当 settings.update 成功
  那么 revision=1；document-updated 载荷 {ns, revision:1}

场景: describe 幂等
  假设 连续两次 describe、无写入
  当 第二次 describe
  那么 revision 不变（0→0）；无 document-updated 发射

Rule: REQ-FR-WEB-SETTINGS-4 — 乐观并发

场景: 过期拒绝与消息逐字
  假设 行 revision=1；调用方带 expectedRevision=0
  当 settings.update
  那么 settings/conflict details={ns,expected:0,actual:1}；消息 `settings namespace "..." changed since it was read (expected revision 0, now 1)` 逐字；文档未变

场景: 匹配与省略
  假设 行 revision=1；调用方带 expectedRevision=1；另一调用省略 expectedRevision
  当 各写入一次
  那么 都成功；revision 2；文档重写

Rule: REQ-FR-WEB-SETTINGS-5 — openSettingsDocument

场景: 成功打开
  假设 DISPLAY 有值；fr.patch.yml 路径存在
  当 settings.openSettingsDocument
  那么 xdg-open 被 spawn（不等待）；应答 {opened:true}；无 document-updated

场景: 无桌面环境拒绝
  假设 DISPLAY 与 WAYLAND_DISPLAY 皆缺
  当 settings.openSettingsDocument
  那么 gateway/internal `settings document open failed: no desktop environment`；无 spawn

Rule: REQ-FR-WEB-SETTINGS-6 — 适配器与白名单

场景: descriptor 行与聚合派发
  假设 boot 后 descriptor 注册
  当 gateway describe 表含 settings 五方法（unary、parameters=[]）；/api/settings/list 不认领（聚合派发序）
  那么 settings/describe 由 fr-web-api 应答（转发 fr-settings）；settings/bogus → invocation-unavailable（settings 命名空间内未导出）

场景: document-updated 广播接线
  假设 fr-settings 写入后 bus emit document-updated
  当 网关自监听
  那么 $events 收到 {event:'settings/document-updated', args:[{ns,revision}]}

Rule: REQ-FR-WEB-SETTINGS-7 — 写入 schema 校验

场景: 非法值被 schema 拒绝且不落盘
  假设 web-entry 行声明 fr-web schema；无用户层文档
  当 settings.update{ns:'web-entry',patch:{port:'not-a-number'}}
  那么 settings/rejected，消息含 `fr-web config: port: expected integer`；fr.patch.yml 未创建、revision 不 bump、无 document-updated

场景: 封闭 schema 的未知键拒绝而合法稀疏 patch 通过
  假设 同前一行 schema
  当 update 写 {bogus-key:true} 与另一路 update 写 {port:3090}
  那么 前者以 unknown key `bogus-key` 拒绝且不落盘；后者成功落盘

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §8.4/§9.1（fr-settings 行）/§11.3（端点源码行号）/§11.8（事件白名单）/§12 W3
- PRD 19.2 条 48（写入重启生效）/条 49（xdg-open 打开器）——2026-11-25 用户裁决
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/settings-controller/src/{index,types,credentials}.ts、packages/settings/settings/src/{index,types,redact,schema}.ts
- 拆出于 REQ-FR-WEB 条款 7（2026-11-23 逐切片需求模型）；credentials/llm/agentPresets 归 W3-b 后续片
- confidence: high（dsh 源码逐函数锚定；fr 承载面=fr-config 宿主库直链+装配期事实注入，W0 骨架激活）
