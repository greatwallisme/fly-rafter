spec: task
name: "M5 W3-a settings 面（fr-settings 引擎 + settings 适配器 + document-updated 桥）"
tags: [requirements, web, entry, rpc, settings, w3a]
satisfies: [REQ-FR-WEB-SETTINGS]
depends: [task-req-fr-web-w2a-rpc-bridge]

---

## Intent

M5 Web 入口的 W3-a 首片（附录 v3 §8.4/§11.3 rows 407-411/§12 W3）：把设置页的 `settings` 命名空间落成真实现——激活 W0 骨架 `fr-settings` 为文档引擎（settings 文档=`<FR_HOME>/fr.patch.yml`），`fr-web-api` 增 settings 适配器（五 descriptor 行 + 聚合派发认领），`settings/document-updated` 翻进转发白名单（网关自监听广播）。两层裁决内嵌：PRD 19.2 条 48（写入=文档即时落盘+revision bump+事件即时发射、行值重启生效；volatile 判定不移植；无外部编辑 watcher 臂）、条 49（openSettingsDocument=头部环境检测 fail-closed + `xdg-open` spawn 不等待）。dsh 真源：`api/settings-controller/src/index.ts`（describe :97/update :115/replace :132/mutate :151/openSettingsDocument :166/rejected :228）与 `settings/settings/src/index.ts`（SettingsForms 逐函数：mergeLayers :181/applyPathOp :81/cloneJsonShaped :139/write :295）。

## Decisions

- **命名空间模型**：fr 行=装配行（bundle+用户层组合视图），schema=fr-schema registry 按 plugin name 投影 JSON Schema（PRD 6.3 单一真源）；registry 查缺的行（fr-settings 自身、session-projections、web-api 等 absent 面）不进 describe views（dsh absent 标注语义；config-catalog 归档同状态）。dsh ns=profile entry id 同一规则在 fr 装配上的实例化。
- **写入载体**：fr.patch.yml 用户层行 config 整键替换（plugin_manager 条 30 载体判例：serde_yaml_ng parse-edit-rewrite，其他行字节保留）；新行追加走**根级 insert 组**（compose 只 mint insert 行，裸覆盖行无前序 warn-skip；insert 行 id+name 双字段，name 取 snapshot）。`update`=mergeLayers（对象递归合并/数组整体替换）；`replace` 以用户层既有为基整段替换（非 bundle 基值）；`mutate` 逐 op set/unset（数组索引臂：十进制无前导零、越界拒、叶 unset=splice；root unset=清段；中间对象创建；dsh unset-reads-base 继承臂在 fr 无载体，REQ-FR-WEB-SETTINGS-5 记录）。
- **乐观并发**：revision 进程内 BTreeMap（键=行 id，条 48 收敛——重启后行集合可能不同）；check+apply 同锁原子（Mutex 全程持锁，双写竞争一胜一负）；conflict 文案 `settings namespace "<ns>" changed since it was read (expected revision E, now A)` 与 details `{ns,expected,actual}` 逐字 dsh；省略 expectedRevision=无条件写。
- **document-updated**：写入成功后 bus emit `{ns, revision}`（enqueue-and-return；emit 失败 stderr 诊断丢弃——事件是状态一致性建议面，文档写入已 durable）；fr-wire FORWARDED_EVENTS 条目 provision Dead→NewEmit；网关 broadcast_listened_events 动态派生自白名单（翻 provision 即接线，无第二真源）；前端 `web/src/api/events.ts` LIVE_EMIT_EVENTS 增同名行（Rust 钉测与 vitest 双侧 10 行等值）。
- **openSettingsDocument（条 49）**：头部环境检测（DISPLAY/WAYLAND_DISPLAY 皆缺 → `gateway/internal` `settings document open failed: no desktop environment`，不 spawn 必败进程）→ `xdg-open <path>` spawn（stdin/stdout/stderr 全 null，不等待退出；spawn 失败 → `path open failed: ...` dsh 文案族）；成功 `{opened:true}`；不发射 document-updated（无写入）。
- **装配与静态边**：fr-settings descriptor inject=**空**（fr-config 宿主库直链——附录 §9.1 行表 "storage" 的落地形态是链接依赖而非服务注入；baked 事实 FR_HOME/FR_PROFILE 环境面，fr-storage baked_storage_root 判例）；fr-web-api INJECTED_SERVICES 增 `settings`（dougong undeclared_dependency 门：激活期 require(provider 服务) 必须在 descriptor inject 声明——真机探点逮出的缺陷，grant 不能替代）；fr-web-api descriptor 表增五行（settings describe/update/replace/mutate/openSettingsDocument，全部 unary）。**网关 exact-named-args gate 是严格键集**（W1-c schema_gate 实证：未声明键拒绝非剔除），写法行声明参数：update=[ns!,patch!,expectedRevision?]、replace=[ns!,section!,expectedRevision?]、mutate=[ns!,ops!,expectedRevision?]（值校验由引擎自担）；聚合派发链 `session → aux_rpc → settings → upload`（settings 非本组命名空间答 None，未导出 settings 方法答 invocation-unavailable）。**host 错误体解包**：dougong host require 把 callee STATUS_FAILED 包装为 `service_error` 信封（message 内嵌引擎体），适配器解包后引擎 code/details 直传浏览器；host 自身拒付（inactive_dependency 等）为顶层 `{code,class,message}` 无 error 键，不伪造引擎语义。
- **写载体保护（PRD 19.2 条 50）**：settings 文档含 `!!js` 或 `!js` 行时全部写法拒绝（settings/rejected + 手改指引，文档字节不动）——载体重编码会把表达式字面量化为本进程求值且与 boot 求值可不一致；**原子发布**：fr.patch.yml 经同目录 tmp+rename 落盘（torn file=boot fail-closed，fr-storage atomicity 判例）；**xdg-open reaping**：Child 由后台线程 wait（长活进程不积僵尸）。
- **写面 schema 校验（PRD 19.2 条 50/142，2026-12-19）**：`!!js` 文档拒绝之后、文档落盘之前，声明行按 fr-schema registry 校验 `merge_layers(row.base, next_section)`（保留稀疏 patch 语义）；违规 `settings/rejected` 携 `fr_schema::validate_plugin_config` 的 `<plugin> config: ...` 文案，文档不动、revision 不 bump、不 emit；查缺行保持 absent 不校验。
- **测试面**：引擎钉测（真 web bundle 快照 + 临时 home 落盘）：快照投影/三法写入（含二次 update 合并）/冲突逐字/幂等/键序/!!js 拒绝；适配器 scripted-Services 钉测（转发选择子/payload 逐字/结构化 refusal 直传/host 信封解包/transport→internal/命名空间隔离）；真机装配探点（describe + update 双 probe：业务应答 + 写路径 gate-crossing 与 refusal 直传）。

## Boundaries

### Allowed Changes
- crates/fr-settings/**
- crates/fr-web-api/**
- crates/fr-wire/**
- crates/fr-config/**
- crates/fr/tests/**
- crates/fr-web-gateway/**
- web/**
- doc/requirements-intake.md
- doc/prd.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w3a-settings.spec.md
- .planning/**

### Forbidden
- 不得实现 credentials/llm/agentPresets 面（归 W3-b 后续片）
- 不得引入文件 watcher 或运行期热重载（条 48；写入后行值重启生效是既裁语义）
- 不得伪造桌面打开能力（无 DISPLAY/WAYLAND_DISPLAY 时如实拒绝，不 spawn）
- 不得让 fr-settings 依赖入口 crate 或 fr-web-api（依赖方向 PRD 4.5）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽既有断言或 lint 配置

## Completion Criteria

### Rule: describe-view — 装配快照投影

场景: 空文档装配快照
  测试:
    Package: fr-settings
    Filter: the_web_bundle_snapshot_projects_every_row_in_composition_order
  假设 全新 profile（无用户层行）；web bundle 行集
  当 AssemblySnapshot::load + describe
  那么 writable=true hasDocument=true；行 id 序=装配序；web-entry 进 views（fr-web rail 有声明）；settings/session-projections/web-api 行 absent（registry 查缺不进 namespaces）

场景: 分层视图键序与幂等
  测试:
    Package: fr-settings
    Filter: describe_is_idempotent_and_views_carry_the_dsh_key_order
  假设 连续两次 describe、无写入
  当 第二次 describe
  那么 每行视图键序逐字（ns/autoGenerate/schema/value/base/user/applies/secrets/revision）；revision 恒 0 不 bump；两次结果相等

### Rule: write-forms — 写入三法

场景: update 深合并
  测试:
    Package: fr-settings
    Filter: update_merges_recursively_and_rewrites_the_document
  假设 用户层无 llm-primary 行（fr-llm-deepseek additionalProperties 开放）
  当 settings.update{ns:'llm-primary',patch:{port:3081,compression:{level:6}}}
  那么 revision=1；composed_after_write 的 value.port=3081 且 compression.level=6；文档落盘含该行

场景: replace 以用户层为基
  测试:
    Package: fr-settings
    Filter: replace_rebuilds_the_user_section_without_the_bundle_base
  假设 用户层 web-entry config={port,open-browser}（既有）
  当 settings.replace{ns:'web-entry',section:{host}}
  那么 用户层 config={host}（既有清空整段替换；bundle 基值不受影响）

场景: 二次 update 合并既有字段
  测试:
    Package: fr-settings
    Filter: update_merges_into_the_stored_section_instead_of_replacing_it
  假设 用户层 llm-primary config={port:3081,keep:'me'}（首次写已落；additionalProperties 开放）
  当 settings.update{ns:'llm-primary',patch:{port:3082}}
  那么 用户层 config={port:3082,keep:'me'}（mergeLayers(current,patch)；首次字段不丢）

场景: mutate 的 set 与数组 unset
  测试:
    Package: fr-settings
    Filter: mutate_sets_paths_creates_intermediates_and_unsets_array_items
  假设 用户层 llm-primary 行 list=['a','b']（additionalProperties 开放）
  当 set list/0='z'、unset list/0、set tls/cert-file
  那么 list=['z','b']→['b']；tls 对象中间创建

场景: 未知 ns 与请求校验
  测试:
    Package: fr-settings
    Filter: an_unknown_namespace_refuses_with_the_verbatim_text
  假设 ns='no-such-row'
  当 update/replace/mutate 各一次
  那么 settings/rejected，消息 `no configurable plugin entry "no-such-row"` 逐字

场景: mergeLayers 语义
  测试:
    Package: fr-settings
    Filter: merge_layers_recurses_objects_and_replaces_scalars_and_arrays
  假设 对象递归合并与数组整体替换双形状
  当 merge_layers
  那么 深键合并保留下层、数组整体换

场景: ops 解码拒绝
  测试:
    Package: fr-settings
    Filter: ops_decode_rejects_unknown_ops_and_non_string_paths
  假设 op='rename'、path 段非串
  当 decode_ops
  那么 settings/rejected（合法 op 解码成功）

场景: !!js 文档拒绝
  测试:
    Package: fr-settings
    Filter: a_document_with_unevaluated_js_rows_refuses_instead_of_literalizing
  假设 fr.patch.yml 含手写 !!js 表达式行
  当 任一写法
  那么 settings/rejected（unevaluated !!js 消息）；文档字节不动（表达式原样保留）

### Rule: write-schema — 写入 schema 校验（REQ-FR-WEB-SETTINGS-7）

场景: 非法值被 schema 拒绝且不落盘
  测试:
    Package: fr-settings
    Filter: a_write_violating_the_row_schema_refuses_without_touching_the_document
  假设 web-entry 行声明 fr-web schema；无用户层文档
  当 settings.update{ns:'web-entry',patch:{port:'not-a-number'}}
  那么 settings/rejected，消息含 `fr-web config: port: expected integer`；fr.patch.yml 未创建、revision 不 bump、无 document-updated

场景: 封闭 schema 的未知键拒绝
  测试:
    Package: fr-settings
    Filter: a_write_violating_the_row_schema_refuses_without_touching_the_document
  假设 同前一行 schema
  当 update 写 {bogus-key:true} 与另一路 update 写 {port:3090}
  那么 bogus-key 以 unknown key 拒绝且不落盘；port patch 成功落盘

### Rule: concurrency — 乐观并发

场景: 过期拒绝与消息逐字
  测试:
    Package: fr-settings
    Filter: a_stale_expected_revision_conflicts_with_the_verbatim_message
  假设 行 revision=1；expectedRevision=0
  当 settings.update
  那么 settings/conflict details={ns,expected:0,actual:1}、消息逐字、文档未变；expectedRevision=1 与省略各写成功

### Rule: adapter — settings 适配器

场景: describe 转发选择子
  测试:
    Package: fr-web-api
    Filter: describe_forwards_to_the_list_namespaces_selector
  假设 scripted services 应答 settings#list-namespaces
  当 settings/describe
  那么 转发 METHOD_LIST_NAMESPACES、应答成功

场景: update payload 逐字转发
  测试:
    Package: fr-web-api
    Filter: update_forwards_the_payload_verbatim
  假设 args={ns,patch}
  当 settings/update
  那么 METHOD_UPDATE 收到逐字 payload

场景: 结构化 refusal 直传与 transport 内转
  测试:
    Package: fr-web-api
    Filter: the_structured_refusal_rides_verbatim
  假设 服务答 {error:{code:'settings/conflict',message,details}}
  当 settings/replace
  那么 wire failure 携带同 code/details；服务缺席答 gateway/internal（a_transport_failure_is_gateway_internal）

场景: host 包装错误体解包
  测试:
    Package: fr-web-api
    Filter: the_host_wrapped_service_error_unwraps_to_the_inner_refusal
  假设 服务 Err 文本=dougong host service_error 信封（message 含 dylib call failed: <引擎体>）
  当 settings/update
  那么 浏览器收引擎自身 settings/rejected（code/details 直传），非 gateway/internal

场景: 命名空间隔离
  测试:
    Package: fr-web-api
    Filter: an_unexported_settings_method_refuses_and_other_namespaces_pass
  假设 settings/bogus 与 session/list
  当 聚合派发
  那么 前者 invocation-unavailable、后者不认领

场景: descriptor 表与派发器等值
  测试:
    Package: fr-web-api
    Filter: interaction_table_and_dispatcher_agree_exactly
  假设 AUX 表含 settings 五行
  当 等值比对
  那么 表↔派发臂（含 settings::METHODS）零漂移

### Rule: assembly — 装配探点与事件接线

场景: 真机 settings/describe 到达引擎
  测试:
    Package: fr
    Filter: web_assembly_registers_settings_descriptors
  假设 web profile 真装（真实 cdylib）
  当 boot 后经网关 rpc-dispatch 发 settings/describe 与 settings/update{ns:'no-such-row',patch}
  那么 五 descriptor 注册；describe 答 {writable:true,hasDocument:true,namespaces[]}；update 载荷过 exact-args gate 且引擎 settings/rejected 直传浏览器（写路径 gate-crossing）；SIGTERM 退出 0

场景: 前端事件注册表等值
  测试:
    Package: fr
    Filter: the_forwarded_event_registry_projects_the_fr_wire_whitelist
  假设 fr-wire 白名单含 settings/document-updated（NewEmit）
  当 web/src/api/events.ts 投影比对
  那么 28 名逐字、live emit 行=10（含本条）、waterfall 两行不订阅

场景: 网关监听表覆盖
  测试:
    Package: fr-web-gateway
    Filter: the_descriptor_listen_map_covers_every_broadcast_id
  假设 descriptor listen 绑 EVENT_BROADCAST_BASE 起 10 id
  当 broadcast_listened_events 派生
  那么 id↔事件名双向解析（settings/document-updated 在列）

场景: provision 翻转等值
  测试:
    Package: fr-wire
    Filter: each_forwarded_event_provision_is_one_of_the_four_kinds
  假设 白名单 28 条
  当 NewEmit 集比对
  那么 NewEmit=五 api-session+settings/document-updated；转发 emit 总数=10
