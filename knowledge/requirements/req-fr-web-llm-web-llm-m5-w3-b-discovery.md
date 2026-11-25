---
kind: requirement
id: REQ-FR-WEB-LLM
title: "Web llm 面（M5 W3-b 切片模型：目录+discovery 全量）"
status: accepted
liveness: auto
tags: [web, entry, rpc, llm]
---

## Problem

设置页的 llm 命名空间：`llm.listProviders`/`llm.listConfigurableProviders`/`llm.remoteDiscoverModels{settingsNs,request}`。dsh 真源：LlmRuntime 的三个 @Remote（llm/llm/src/index.ts:482/:554/:642）+ 目录注册与 discovery 都挂在适配器插件（llm-deepseek-api-key:36 单条目录；llm-pi-ai discovery.ts 363 行 HTTP 侦察：目录内 provider 答目录、LISTABLE_PROTOCOLS={anthropic-messages,openai-completions,openai-responses}、listingUrl openai 族 `{base}/models` / anthropic `{root}/v1/models?limit=1000`、MAX_RESPONSE_BYTES=4MiB content-length 预检+累计双段帽、readListing 收 data[] 或 models{} map + capacity/label 多候选链、usableProbeKey 预检、错误族 `could not reach <url>`/`<url> answered <status>`/`did not answer with JSON`/协议不可读 DISCOVERY_UNSUPPORTED/无目录 DISCOVERY_FAILED）。`LlmConfigurableProvider` wire 形（types.ts:245-277）。`llm/adapters-updated` emit（index.ts:365-391 非否决逐 listener 容错）在 fr-llm 未发射。fr 承载裁决（PRD 19.2 条 53）：fr-llm 壳加目录表 + adapters-updated 发射；fr-llm-deepseek 注册单条目录（deepseek/settingsNs=llm-primary/settingsPath=[]）与 discovery 回调（目录内答 default_models()；草稿 baseURL 走 ureq GET {base}/models——DeepSeek 是 openai-completions 族）；fr-llm-openai/anthropic 不注册目录（dsh 无对应物）。

## Requirements

- [REQ-FR-WEB-LLM-1] listProviders MUST（index.ts:482-489 对位 fr 既有 METHOD_LIST_PROVIDERS=10）：适配器直通投影 `{providers:[{id,name}]}`（注册序 dsh=registration order；fr 既有实现按 id 排序——保持 fr 既有钉测口径，登记于 spec Decisions）。
- [REQ-FR-WEB-LLM-2] listConfigurableProviders MUST（index.ts:554-557 + directory commit 语义 :495-553）：fr-wire llm 面新增 METHOD_LIST_CONFIGURABLE=13 → `{providers:[<LlmConfigurableProvider 投影>]}`；目录表在 fr-llm 壳（provider 插件 setup 经 METHOD_REGISTER_DIRECTORY=14 注册 `{providers:[...]}`，校验对齐 dsh commit：provider/displayName/settingsNs 非空、settingsPath 段非空、重复声明拒绝 INVALID_DIRECTORY/DUPLICATE_DIRECTORY 文案逐字、all-or-nothing）；`adapters-updated` 在目录变更/路由注册/注销时 emit（载荷 dsh 无参 → fr 发 `{}`，白名单 provision Dead→NewEmit，等值钉测 minted 集扩 llm/adapters-updated）。
- [REQ-FR-WEB-LLM-3] remoteDiscoverModels MUST（index.ts:642-668 + pi-ai discovery.ts 全文移植到 fr-llm-deepseek）：fr-wire llm 面 METHOD_DISCOVER_MODELS=15 `{settingsNs, request}` → `{models:[<LlmDiscoveredModel>]}`；无注册 → LlmError `no model discovery is registered for "<settingsNs>"`（NO_DISCOVERY）→ 适配器映射 `llm/model-discovery-rejected {settingsNs, baseURL?}`；request.provider 命中目录内 provider → 答 default_models()（无网络）；baseURL 草稿 → HTTP GET 侦察（LISTABLE_PROTOCOLS/anthropic 族判定/listingUrl/4MiB 双段帽/data[]+models{} 收录/capacity+label 候选链/usableProbeKey API key 合法性（fr-llm api_key.rs 既有唯一判定）/错误文案族逐字）；`api` 缺省按 dsh 默认 openai-completions；不可读协议 → DISCOVERY_UNSUPPORTED 逐字。signal 臂不移植（条 53：wire 无取消通道，ureq read window 承担超时，descriptor cancellation:false）。
- [REQ-FR-WEB-LLM-4] 适配器与描述符 MUST：descriptor 三行（listProviders{}/listConfigurableProviders{}/remoteDiscoverModels{settingsNs,request}）；fr-web-api INJECTED_SERVICES 增 `llm`；锁序 `L_fw → L_llm` 单向（fr-llm→provider face 通道边既有单向，无环）；discovery 的 HTTP I/O 在 fr-llm-deepseek 侧执行（fr-llm 只转发 discovery 调用，L_llm → L_deepseek 单向）。

## Scenarios

Rule: REQ-FR-WEB-LLM-1 — listProviders

场景: 注册路由投影
  假设 deepseek 路由已注册
  当 llm.listProviders
  那么 {providers:[{id:"deepseek-official",name:"DeepSeek"}]}

Rule: REQ-FR-WEB-LLM-2 — 目录

场景: 目录注册与列举
  假设 fr-llm-deepseek setup 注册单条目录
  当 llm.listConfigurableProviders
  那么 [{provider:"deepseek",displayName:"DeepSeek",settingsNs:"llm-primary",settingsPath:[]}]

场景: 目录变更发射
  假设 目录注册成功
  当 注册完成
  那么 llm/adapters-updated bus emit；网关自监听转发 $events

场景: 目录校验拒绝
  假设 注册载荷 displayName 空 或 provider 重复
  当 METHOD_REGISTER_DIRECTORY
  那么 INVALID_DIRECTORY / DUPLICATE_DIRECTORY 文案逐字拒绝（all-or-nothing，现目录不变）

Rule: REQ-FR-WEB-LLM-3 — discovery

场景: 目录内 provider 答目录
  假设 request.provider="deepseek"（目录内）
  当 remoteDiscoverModels{settingsNs:"llm-primary",request}
  那么 models=default_models() 投影（无网络 I/O）

场景: 草稿 baseURL 侦察
  假设 本地 HTTP mock 提供 GET /models 应答 {data:[{id:"m1",name:"M1",context_length:8192}]}
  当 remoteDiscoverModels{settingsNs:"llm-primary",request:{baseURL:<mock>,api:"openai-completions",apiKey:"sk-test"}}
  那么 {models:[{id:"m1",name:"M1",contextWindow:8192}]}

场景: 错误族逐字
  假设 mock 连接拒绝 / 应答 401 / 应答非 JSON / api 不可读 / settingsNs 无注册
  当 remoteDiscoverModels 各载荷
  那么 `llm/model-discovery-rejected` 且 message 分别 `could not reach <url>` / `<url> answered 401; check the API key` / `<url> did not answer with JSON` / pi-ai protocol 不可读逐字 / `no model discovery is registered for "..."`

场景: 4MiB 帽
  假设 mock 应答 body >4MiB（content-length 声明或累计）
  当 remoteDiscoverModels
  那么 `<url> answered with more than 4194304 bytes` DISCOVERY_FAILED

Rule: REQ-FR-WEB-LLM-4 — 描述符与装配

场景: descriptor 与聚合派发
  假设 boot 后描述符注册
  当 /api/llm/listProviders
  那么 fr-web-api 认领转发 fr-llm；/api/llm/bogus → invocation-unavailable

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SETTINGS

## Source Trace

- doc/appendix-web-v3.md §8.4/§11.3（llm 三行）/§11.8（llm/adapters-updated W3 新增 emit 裁决行）
- PRD 19.2 条 53（本批裁决：目录与 discovery 挂 fr-llm-deepseek；signal 臂不移植）
- dsh 检出 687f282e：packages/llm/llm/src/index.ts（:365-391 emitAdaptersUpdated/:482/:554/:642）+ src/types.ts（:223-311 wire 形）；packages/llm/llm-pi-ai/src/discovery.ts（363 行全文）+ src/index.ts:128-151（directoryEntries）；packages/llm/llm-deepseek-api-key/src/index.ts:36-38（单条目录）
- fr 对位：crates/fr-llm（壳/generation/api_key.rs）+ crates/fr-llm-deepseek（models.rs DEFAULT_MODELS/transport）+ crates/fr-net（UreqFetch）
- confidence: high
