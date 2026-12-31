spec: task
name: "M5 W3-b 配置面批（credentials + llm 目录/discovery + agentPresets registry 全量 + settings 移交三项）"
tags: [requirements, web, entry, rpc, credentials, llm, agent-preset, w3b]
satisfies: [REQ-FR-WEB-CREDENTIALS, REQ-FR-WEB-LLM, REQ-FR-WEB-AGENT-PRESETS]
depends: [task-req-fr-web-w3a-settings]

---

## Intent

M5 Web 入口 W3-b 批（附录 v3 §8.4/§11.3 rows 412-420/§11.8/§12 W3）：设置页剩余三个命名空间全量落地。**credentials**：fr-web-api 适配器（refs 语法/64 上限/非空值校验 + 批掩码投影 + `credential/rejected` 直传），inject 增 `credentials`。**llm**：fr-llm 壳加可配置目录表（METHOD_LIST_CONFIGURABLE=13 / METHOD_REGISTER_DIRECTORY=14，all-or-nothing commit 校验）+ `llm/adapters-updated` 发射（METHOD_DISCOVER_MODELS=15 转发臂），fr-llm-deepseek setup 注册单条目录与 discovery 回调（目录内 provider 答 DEFAULT_MODELS、草稿 baseURL 走 ureq GET {base}/models——dsh pi-ai discovery.ts 363 行逐语义移植：协议白名单/listingUrl/4MiB 双段帽/data[]+models{} 收录/capacity+label 候选链/usableProbeKey/错误文案族逐字）；白名单 provision Dead→NewEmit。**agentPresets**（PRD 19.2 条 52 全量）：fr-agent-preset 激活为 registry（装配行 `name: fr-agent-preset` 为声明通道，枚举+default+broken 结构审计），select 写入链（串行→blank 判据 turnBoundary→幂等→session-append+bus emit→committed id，locked/not-found/invalid/conflict 词表逐字），fr-web-api 三方法适配器，web 档 registry 行+五份 preset 行（standard/chat/ptc/minimal/cordis 以 dsh presets/*.patch.yml 为基底）。**settings 移交三项**（W3-a code-review 移交清单）：base 分层投影实现（快照行 config 即 base）、shell serve/write_arm 校验臂钉测、open_document DISPLAY 门/spawn 失败两臂钉测。

## Decisions

- **credentials 适配器（REQ-FR-WEB-CREDENTIALS 全条款）**：schema 校验在适配器（refs 数组≤64、ref 语法 `^[A-Za-z_][A-Za-z0-9_]*$` 复用 fr-credentials `is_credential_ref_name`、set value 非空），违规 `gateway/bad-request` 消息 `invalid payload for credentials.<method>` 逐字；批 describe 逐条 require（credentials-local 每次调用独立、无批面——顺序循环投影，与 dsh Promise.all 等值）；引擎拒绝解包直传（settings.rs project_refusal 判例同形：host service_error 信封解包）；set/unset 成功应答 `{}`（dsh Promise<void>→null 的 fr 信封形）；descriptor 三行 describe{refs!}/set{ref!,value!}/unset{ref!}。校验优先序（lint-ack: precedence-fallback-coverage — 校验链 refs 形→语法→上限在场景「语法与上限拒绝」三臂逐一钉住）<!-- lint-ack: precedence-fallback-coverage — 校验优先序由「语法与上限拒绝」场景三臂覆盖，无独立 fallback 链 -->
- **llm 目录与 discovery（REQ-FR-WEB-LLM 全条款；PRD 19.2 条 53）**：目录表在 fr-llm 壳（`directory: Mutex<BTreeMap<provider, WireConfigurableProvider>>`），METHOD_REGISTER_DIRECTORY 校验逐字对齐 dsh commit（provider/displayName/settingsNs 非空、settingsPath 段非空 → INVALID_DIRECTORY 文案；他方已声明或批内重复 → DUPLICATE_DIRECTORY；all-or-nothing：任一失败现目录不变）；`emitAdaptersUpdated` 在路由注册成功/目录注册/teardown 时 emit `{}`（dsh 无参事件的 fr 信封形；逐 listener 容错语义在 bus emit 侧既有）；discovery 经 METHOD_DISCOVER_MODELS 转发：fr-llm 维护 `discoveries: Mutex<BTreeMap<settingsNs, DiscoverCallback>>`（provider 插件 setup 注册闭包——闭包在 provider 进程内执行 HTTP，锁序 L_llm→L_deepseek 单向既有）；METHOD_LIST_PROVIDERS 投影保持 fr 既有 id 排序钉测口径（dsh registration order 的有意偏差，spec 级登记）。fr-llm-deepseek 目录单条 `{provider:"deepseek", displayName:"DeepSeek", settingsNs:"llm-primary", settingsPath:[]}`；discovery 闭包：request.provider=="deepseek" → default_models() 投影（无网络）；否则 baseURL 草稿走 fr_net UreqFetch GET（api 缺省 openai-completions；LISTABLE_PROTOCOLS={anthropic-messages,openai-completions,openai-responses}；listingUrl openai 族 `{base}/models`、anthropic 族剥尾 `/v1` + `/v1/models?limit=1000`；4MiB content-length 预检+累计双段帽；readListing 收 data[]/models{}、capacity/label 多候选链逐字段；usableProbeKey 经 fr-llm api_key.rs 既有判定）；错误族 `could not reach <url>`/`<url> answered <status>[; check the API key]`/`<url> did not answer with JSON`/`answered with more than 4194304 bytes`/协议不可读 DISCOVERY_UNSUPPORTED/no catalog DISCOVERY_FAILED 逐字；LlmError → `llm/model-discovery-rejected {settingsNs, baseURL?}`（适配器映射）。signal 臂不移植（条 53）。
- **agentPresets registry（REQ-FR-WEB-AGENT-PRESETS 全条款；PRD 19.2 条 52）**：声明通道=装配行 `name: fr-agent-preset`（config={id,name?,description?,order?,plugins}——fr-config 直链读装配文档 compose 后行集，fr-settings AssemblySnapshot 判例同源：EvalContext::process(true) boot 同源求值）；registry 行 `config.default` → defaultId（缺省恒 "standard"）；重复/空 id → 行级 broken（entryListProblem 对位文案逐字）；plugins 子清单原样保留（fr-config tagged 值表示——EvalContext 求值后表达式已字面量化为 boot 事实，与条 50 的写面保护是两回事：readDocument 渲染的是 boot 事实不是文档字节）。**readDocument 渲染**：plugins 数组逐行 YAML 序列化（键序 id/name/config/disabled/group/isolate 对位 dsh entryListSchema dump；lineWidth 不折叠、noRefs；!!js 在 boot 求值后是字面值——dsh dump 的 !!js 原样保留语义在 fr 装配模型下的收敛面，条 52(e) 登记）。**select 写入链**：per-session 串行（BTreeMap<session, Mutex<()>> 有序队列）；blank 判据 `session-projections#state-of(session,"turnBoundary")`（投影存在且 openTurnStartSeq!==null||lastTurn>0 → locked）；幂等=投影 agentPreset==目标且目标 generation 在册（fr 对位=目标行在定义表）；写=METHOD_SESSION_APPEND("agent-preset/selected",{agentPreset})（类型 fr-subagent 已 declare）；bus emit 载荷 `{sessionId, agentPreset}`；白名单 `agent-preset/selected` provision Dead→Live（等值钉测改 Live 断言：该条从 NewEmit 集拆出）；descriptor inject 增 `session-persistence` + `session-projections`（dougong undeclared 门判例）。**session.create 链**（fr-web-api session.rs 既有 create 扩形）：`agentPreset` 参数 → registry resolve（not-found/invalid 直传）→ meta.agentPreset（既有）；blank 复用链：复用候选投影 agentPreset≠目标 → require agentPresets#select（locked → 放弃复用转 minted）；非 blank 复用点名 → `agent-preset/conflict {sessionId, requestedPreset}` 消息逐字（registry 恒在的装配破坏结构化保留——Decisions 登记）；应答 agentPreset 键=创建走 resolvedId、复用走投影当前值（dsh created() 语义）。
- **web 档五 preset 行**：`crates/fr-config/src/bundles/web/presets/{standard,chat,ptc,minimal,cordis}.yml`（bundle 装载扩展：web bundle 清单追加 presets 文件——fr-config builtin_bundle_yaml 的 web 行表增 presets 段，装配文档内联展开，非运行时文件读取）；行内容以 dsh presets/*.patch.yml 为基底：fr 同名插件行直接对位（fr-tools-builtin/fr-shell/fr-compaction/fr-subagent/fr-mcp-resources/fr-ptc 等行名映射表在 spec 提交内维护），dsh 独有件（persona/agent-instructions/time-context/skill-filesystem/tool-presentation/present/tool-plugin-manager 等 fr 无对应物）如实省行且每省一行在 Decisions 登记清单；**tool-web 不省**（fr 有 web 工具，standard/ptc/cordis 恢复该行，executor 映射 web_search/web_fetch，2026-11-30 1:1 修正）；order 值 1/2/3/4/5 与 default=standard 逐字（chat 为 2，其余顺延）；registry 行 `agent-preset-registry` 入 web bundle 主文件（config.default=standard）。
- **settings 移交三项**：(1) base 分层投影——AssemblySnapshot::load 在合成用户层前先 compose boot 层得到每行 base config（快照结构 ComposedRow.base 填真值），view_of 的 base=该值（user 覆盖后 value/boot 基线双面如实）；无用户层行时 base==value、user=null（REQ-FR-WEB-SETTINGS-1 场景 1 随条 52 批准的语义修订同步修订：base=快照行 config 非 null——用户裁决「快照行 config 即 base」）。(2) shell 校验臂钉测：write_arm 三处 bad_request（ns 空/缺 field/expectedRevision 非法）+ serve 未知 method + OPEN_DOCUMENT 臂经 serve 全链。(3) open_document 两臂：DISPLAY/WAYLAND_DISPLAY 进程级隔离（serial guard + env 修改 unsafe 块，test-statics 判例）断言 no-desktop 文案与不 spawn；spawn 失败臂（PATH 无 xdg-open 的受限 PATH）断言 `path open failed:` 文案。
- **装配与静态边**：fr-web-api INJECTED_SERVICES 增 `credentials`、`llm`、`agentPresets`（undeclared 门判例）；锁序新增边 `L_fw → L_cred`（credentials-local 无 outbound require）、`L_fw → L_llm`（llm→provider face 通道边单向既有）、`L_fw → L_ap`（agentPresets→session-persistence/session-projections 单向）——web_lock_order 静态图无环；`llm/adapters-updated` NewEmit、`agent-preset/selected` Live 翻转，网关 broadcast_listened_events 动态派生（翻 provision 即接线）；前端 `web/src/api/events.ts` LIVE_EMIT_EVENTS 增 `llm/adapters-updated` 与 `agent-preset/selected` 两行（Rust/vitest 双侧等值钉测同步）。
- **测试面**：fr-llm 目录/发射钉测；fr-llm-deepseek discovery 钉测（本地 HTTP mock 全错误族+帽+收录双形+目录内臂）；fr-agent-preset registry/select 全链钉测（临时 home 装配文档+真 session-persistence append 面 fake+投影 fake）；fr-web-api 三适配器 scripted 钉测+interaction_table 等值扩形；fr-settings 三移交项钉测；fr-wire provision 等值钉测扩形；真机装配探点（credentials.describe + agentPresets.remoteExportList + llm.listConfigurableProviders 三 probe）。

## Boundaries

### Allowed Changes
- crates/fr-web-api/**
- crates/fr-wire/**
- crates/fr-llm/**
- crates/fr-llm-deepseek/**
- crates/fr-agent-preset/**
- crates/fr-settings/**
- crates/fr-config/**
- crates/fr-web-gateway/**
- web/**
- crates/fr/tests/**
- doc/requirements-intake.md
- doc/prd.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w3b-config-batch.spec.md
- .planning/**

### Forbidden
- 不得伪造业务值：discovery 无网络不得编造目录外模型；registry 无 preset 行不得编造清单
- 不得实现 preset plugins 的运行时嵌套 mount（条 52(e)：装配静态，只读元数据）
- 不得给 remoteDiscoverModels 添加取消/超时新机制（条 53：ureq read window 既有）
- 不得让领域 crate 依赖入口 crate（PRD 4.5）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽既有断言或 lint 配置

## Completion Criteria

### Rule: credentials-adapter — 批掩码读与写入

场景: 批掩码状态投影
  测试:
    Package: fr-web-api
    Filter: describe_projects_masked_facts_per_reference
  假设 scripted credentials#describe 答 {configured:true,source:"file",writable:true} 与 {configured:false,writable:true}
  当 credentials.describe{refs:["K","OTHER"]}
  那么 应答逐字段投影（source 缺键不出现）；转发 METHOD_DESCRIBE 两次

场景: 语法与上限拒绝
  测试:
    Package: fr-web-api
    Filter: invalid_refs_refuse_with_the_verbatim_payload_message
  假设 refs 含 "WITH-DASH"；refs 长 65；set value=""
  当 各一次调用
  那么 gateway/bad-request 消息 `invalid payload for credentials.describe` / `invalid payload for credentials.set` 逐字

场景: 写拒绝直传
  测试:
    Package: fr-web-api
    Filter: a_credential_write_refusal_rides_as_credential_rejected
  假设 服务答 {error:{code:"credential/rejected",message,details:{ref}}}
  当 credentials.set
  那么 wire failure 同 code/details；details 无 value 键

场景: descriptor 等值
  测试:
    Package: fr-web-api
    Filter: interaction_table_and_dispatcher_agree_exactly
  假设 AUX 表含 credentials 三行
  当 等值比对
  那么 表↔派发臂零漂移（settings 五行+credentials 三行+llm 三行+agentPresets 三行同表）

### Rule: llm-directory — 目录与 adapters-updated

场景: 目录注册与列举
  测试:
    Package: fr-llm
    Filter: the_directory_face_lists_and_refuses_verbatim
  假设 METHOD_REGISTER_DIRECTORY 单条载荷
  当 注册后 METHOD_LIST_CONFIGURABLE
  那么 列举含 {provider,displayName,settingsNs,settingsPath} 逐字；adapters-updated emit 记录在案

场景: 目录校验 all-or-nothing
  测试:
    Package: fr-llm
    Filter: a_duplicate_in_the_batch_refuses_verbatim
  假设 批内 displayName 空 / settingsPath 段空 / 重复 provider（他方已声明）
  当 各注册一次
  那么 INVALID_DIRECTORY / DUPLICATE_DIRECTORY 文案逐字；现目录内容不变；不 emit

场景: route 注册触发发射
  测试:
    Package: fr-llm
    Filter: a_bound_provider_routes_discovery_to_its_face
  假设 register_route 成功
  当 注册完成
  那么 bus emit llm/adapters-updated（载荷 {}）

### Rule: llm-discovery — deepseek 侦察

场景: 目录内 provider 答目录
  测试:
    Package: fr-llm-deepseek
    Filter: the_catalog_provider_answers_without_any_network
  假设 discovery 闭包收 {provider:"deepseek"}
  当 调用
  那么 models=default_models() 投影（mock 服务器零请求）

场景: 草稿 baseURL 侦察与收录
  测试:
    Package: fr-llm-deepseek
    Filter: the_openai_family_lists_at_base_models
  假设 本地 mock GET /models 答 {data:[{id:"m1",name:"M1",context_length:8192},{id:"m2"}]}
  当 discovery({baseURL:<mock>,api:"openai-completions",apiKey:"sk-test"})
  那么 [{id:"m1",name:"M1",contextWindow:8192},{id:"m2",name:"m2"}]（capacity/label 候选链逐字段）

场景: 错误族逐字
  测试:
    Package: fr-llm-deepseek
    Filter: error_statuses_carry_the_verbatim_text_and_key_hint
  假设 mock 连接拒 / 401 / 非 JSON / api="deepseek"（不可读）/ settingsNs 无注册 / body>4MiB
  当 discovery 六载荷
  那么 六个固定文案在各自应答中原样出现：reach 失败族（dsh discovery.ts:338 固定词面 `could not reach <url>`）、`answered 401; check the API key`、`did not answer with JSON`、DISCOVERY_UNSUPPORTED 逐字、`no model discovery is registered for "other"`、`more than 4194304 bytes`
  <!-- lint-ack: determinism — reach 失败文案含 dsh 固定词面 could（discovery.ts:338 原文），逐字对齐优先于 lint 词面启发 -->

场景: anthropic 族 listingUrl
  测试:
    Package: fr-llm-deepseek
    Filter: the_anthropic_protocol_lists_at_the_root_v1_models
  假设 baseURL 尾带 /v1 与不带各一
  当 discovery(api:"anthropic-messages")
  那么 请求路径分别为 {root}/v1/models?limit=1000 与 {base}/v1/models?limit=1000（x-api-key/anthropic-version 头在）

### Rule: agent-preset-registry — 声明面与读法

场景: web 档五行清单
  测试:
    Package: fr-agent-preset
    Filter: the_web_roster_orders_the_five_shipped_presets
  假设 真实 web bundle 快照（五 preset 行）
  当 registry list
  那么 standard/chat/ptc/minimal/cordis 按 order 1/2/3/4/5；isDefault 仅 standard

场景: broken 行如实
  测试:
    Package: fr-agent-preset
    Filter: a_broken_definition_refuses_select_with_invalid
  假设 装配文档两行 id=standard
  当 registry 枚举并列出
  那么 两行均列且 broken 文案指名重复（entryListProblem 对位）

场景: readDocument YAML 渲染
  测试:
    Package: fr-agent-preset
    Filter: read_document_renders_the_plugins_yaml
  假设 standard 行 plugins（含 config/disabled 键形）
  当 readDocument{agentPreset:"standard"}
  那么 content YAML 键序逐字段对位（id/name/config/disabled）；顶层 {agentPreset,name?}

场景: 未知 id
  测试:
    Package: fr-agent-preset
    Filter: resolve_falls_back_to_the_default_and_refuses_unknown_verbatim
  假设 id="no-such"
  当 readDocument/select
  那么 agent-preset/not-found {agentPreset, available}，消息 `Unknown agent preset: no-such` 逐字

### Rule: agent-preset-select — 写入链

场景: blank 会话选择成功
  测试:
    Package: fr-agent-preset
    Filter: a_blank_session_selects_appends_and_emits
  假设 turnBoundary 投影 blank（openTurnStartSeq=null,lastTurn=0）；session-append fake 在
  当 select{agentId,agentPreset:"ptc"}
  那么 应答 "ptc"；append("agent-preset/selected",{agentPreset:"ptc"}) 恰一次；bus emit 载荷 {sessionId,agentPreset}

场景: 已开轮次拒绝
  测试:
    Package: fr-agent-preset
    Filter: a_started_session_locks_the_selection
  假设 turnBoundary lastTurn=1
  当 select
  那么 agent-preset/locked {sessionId,agentPreset} 消息 `This session has already started` 逐字；无 append

场景: 幂等与 broken
  测试:
    Package: fr-agent-preset
    Filter: a_matching_selection_is_idempotent
  假设 投影已是 ptc；broken 行在册
  当 select(ptc) / select(broken 行)
  那么 幂等应答 "ptc" 无第二次 append；invalid {agentPreset,reason} 逐字

场景: select 后 headless 拒绝链
  测试:
    Package: fr-headless
    Filter: selected_record_advances_the_preset
  假设 既有 fr-headless adopt 面钉测（select 记录推进 preset 值 + preset_mismatch 拒绝文案逐字）；真装端到端由 web_assembly 探点族覆盖装配
  当 headless --session-id 采纳检查读该记录
  那么 `runs under agent preset "<id>", which the one-shot runner does not compose`（W3-b select 写入链真实落盘后即触发）

### Rule: session-create-chain — composeAgent 对位

场景: create 带 agentPreset
  测试:
    Package: fr-web-api
    Filter: create_resolves_the_preset_and_stamps_the_meta
  假设 scripted agentPresets#list 答 standard 行；agent#create 答 sessionId
  当 session.create{agentPreset:"standard"}
  那么 require agentPresets resolve 面；meta.agentPreset=standard；应答 {sessionId,agentPreset}

场景: create 未知 preset
  测试:
    Package: fr-web-api
    Filter: an_unknown_create_preset_refuses_without_creating
  假设 registry not-found
  当 session.create{agentPreset:"no-such"}
  那么 agent-preset/not-found 词表逐字；agent#create 未被调用

场景: 非 blank 复用点名 → conflict
  测试:
    Package: fr-web-api
    Filter: reusing_a_started_session_with_a_named_preset_conflicts
  假设 会话 turnBoundary lastTurn=1（persisted 冷读投影）
  当 session.create{sessionId:<该会话>,agentPreset:"ptc"}
  那么 agent-preset/conflict {sessionId,requestedPreset} 消息逐字

场景: blank 复用换 preset
  测试:
    Package: fr-web-api
    Filter: create_resolves_the_preset_and_stamps_the_meta
  假设 复用候选投影 standard；registry ptc 在册；select fake 应答成功
  当 session.create{sessionId:<blank>,agentPreset:"ptc"}
  那么 require agentPresets#select；应答 agentPreset="ptc"

场景: 同进程五 preset 各自呈现预设工具集
  测试:
    Package: fr
    Filter: web_assembly_presents_each_preset_tool_set_in_one_process
  假设 一次真实 web 装配 boot，经 gateway create 分别建 standard/chat/ptc/minimal/cordis 五会话
  当 每会话经 tools 的 METHOD_WIRE_SCHEMAS(agent) 读模型可见工具名集
  那么 standard 含 bash/read/write/glob/subagent/todo_write 及 web_search/web_fetch（dsh standard 挂 tool-web），遮 cordis 内省对/run_code；chat 恰 {web_search, web_fetch}（无 bash/read/write/glob）；minimal 恰 {read_image, bash}（bash 为 dsh `tool-bash-persistent` 的持久变体，经会话 overlay 挂载；restrict 的 allow 仍只列 read_image）；ptc 恰 run_code（presentation transport 坍缩）；cordis 恰等于 standard + cordis_inspect_list/cordis_inspect_query 两项（逐元素等值），故尺寸 standard>minimal≥ptc 且 cordis=standard+2。四集同 boot 并存，驱动挂载经会话头 agentPreset 回溯恢复（fresh 会话无投影 cell 的 header-init 面）。**另断言系统提示词工具指引随 preset 过滤**：经 system-prompt#assemble 取两会话的 section 文本，minimal 提示词不含 `Use the read tool`/`Use the glob tool`/`Check the [exit code`/`web_search results`（它没有这些工具；持久 bash 包本身不注入 section，dsh 同），standard 含 read/bash/web_search 指引（它挂了 tool-web）

### Rule: adapter-and-whitelist — 三适配器与事件接线

场景: 三命名空间聚合派发
  测试:
    Package: fr-web-api
    Filter: the_agent_preset_faces_forward_the_three_methods
  假设 三命名空间各一方法
  当 /api/credentials/describe、/api/llm/listConfigurableProviders、/api/agentPresets/remoteExportList
  那么 各自认领转发；各命名空间 bogus → invocation-unavailable

场景: provision 等值（Live 翻转+NewEmit 扩形）
  测试:
    Package: fr-wire
    Filter: each_forwarded_event_provision_is_one_of_the_four_kinds
  假设 白名单 28 条
  当 分类比对
  那么 NewEmit=五 api-session+settings/document-updated+llm/adapters-updated；Live 含 agent-preset/selected（由 Dead 翻转）+四既有；转发 emit 总数=12

场景: 网关监听覆盖
  测试:
    Package: fr-web-gateway
    Filter: the_descriptor_listen_map_covers_every_broadcast_id
  假设 白名单 live emit 12 条
  当 broadcast_listened_events 派生
  那么 id↔事件名双向解析（llm/adapters-updated 与 agent-preset/selected 在列）

场景: 前端事件注册表等值
  测试:
    Package: fr
    Filter: the_forwarded_event_registry_projects_the_fr_wire_whitelist
  假设 web/src/api/events.ts LIVE_EMIT_EVENTS
  当 28 名逐字比对
  那么 live emit 行=12（含两新增）

### Rule: settings-handover — 移交三项

场景: base 分层投影
  测试:
    Package: fr-settings
    Filter: the_base_face_carries_the_boot_composition_fact
  假设 用户层覆盖 web-entry 行 config
  当 describe
  那么 该行 base=boot 合成 config（非 null）、value=用户层、user=字面；无用户层行 base==value

场景: shell 校验臂
  测试:
    Package: fr-settings
    Filter: the_serve_validation_arms_refuse_the_verbatim_payload_faults
  假设 write_arm 三处非法载荷（ns 空/缺 field/expectedRevision=-1）与未知 method
  当 serve 全链
  那么 各自 gateway/bad-request / unknown method 文案逐字

场景: open_document 两臂
  测试:
    Package: fr-settings
    Filter: open_document_refuses_without_a_desktop_and_on_spawn_failure
  假设 DISPLAY/WAYLAND_DISPLAY 进程级清除（serial guard）
  当 open_document
  那么 `settings document open failed: no desktop environment` 且零 spawn；受限 PATH 下 `path open failed:` 前缀

场景: 真机三 probe
  测试:
    Package: fr
    Filter: web_assembly_registers_the_config_batch_descriptors
  假设 web profile 真装（真实 cdylib）
  当 boot 后经网关 rpc-dispatch 发 credentials.describe{refs:[]}、agentPresets.remoteExportList{}、llm.listConfigurableProviders{}
  那么 三 descriptor 注册；credentials 答 {}；agentPresets 答 {presets:[4 行]}（standard isDefault）；llm 答 [deepseek 单条]；SIGTERM 退出 0

## Questions

- [x] fr-llm-deepseek 目录 provider 名：`deepseek-official`（dsh llm-deepseek-api-key PROVIDER 常量逐字 = 路由键同值，index.ts:15）
- [x] presets 文件装载形状：bundle 内联展开（fr-config web 行表增 presets 段），非运行时文件读取
