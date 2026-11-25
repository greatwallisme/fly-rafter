---
kind: requirement
id: REQ-FR-WEB-CREDENTIALS
title: "Web credentials 面（M5 W3-b 切片模型）"
status: accepted
liveness: auto
tags: [web, entry, rpc, credentials]
---

## Problem

设置页的 credentials 命名空间：`credentials.describe(refs)`（批掩码状态）、`credentials.set(ref,value)`、`credentials.unset(ref)`。dsh 真源：`api/settings-controller/src/credentials.ts` 全文（MAX_DESCRIBE_REFS=64、credentialRefSchema `^[A-Za-z_][A-Za-z0-9_]*$`、describeRequestSchema/setRequestSchema/unsetRequestSchema、parseRequest → `gateway/bad-request` `invalid payload for <method>`、projectCredentialInfo 逐字段投影、provider 缺席 `gateway/internal`、写拒绝 `credential/rejected {ref}` message=seam 原文、details 只带 ref 不带 value）。fr 承载：fr-credentials-local 九选择子齐（describe=1/set=2/unset=3），`CredentialInfo{configured,source?,writable}` serde camelCase 已对 dsh；适配器缺口=fr-web-api 侧（语法/上限/非空校验、批投影、拒绝直传）+ descriptor inject 增 `credentials`。秘密值单向：无任何读路径返回值。

## Requirements

- [REQ-FR-WEB-CREDENTIALS-1] describe MUST（credentials.ts:82-95）：`credentials.describe{refs}` → refs 逐条经 fr-credentials `describe`（METHOD_DESCRIBE=1）→ `Record<ref, CredentialInfo>`（键=请求名，值 `{configured, source?, writable}` 逐字段投影、无额外键）；ref 不合语法（`^[A-Za-z_][A-Za-z0-9_]*$`）或 refs 缺失/非数组/超 64 → `gateway/bad-request` 消息 `invalid payload for credentials.describe`；服务不可达 → `gateway/internal`（结构化保留宿主 code/message）。
- [REQ-FR-WEB-CREDENTIALS-2] set/unset MUST（credentials.ts:99-120 + write :128-148）：`set{ref,value}` 要求 value 非空串（min(1)）、ref 合语法，经 METHOD_SET=2 落库；`unset{ref}` 经 METHOD_UNSET=3；写拒绝（seam 失败）→ `credential/rejected` details `{ref}`（无 value），message=seam 原文逐字；校验失败 → `gateway/bad-request` 逐字文案族。credentials-local 内部 CredentialRef::new 语法闸为第二道（防御性一致）。
- [REQ-FR-WEB-CREDENTIALS-3] 适配器与描述符 MUST：descriptor 三行（describe{refs[]}/set{ref,value}/unset{ref}，unary，session 不寻址——global 判定）；`credentials` 进 fr-web-api INJECTED_SERVICES（dougong undeclared 门判例）；`credentials/*` 两事件白名单 provision 已 Live（网关自监听转发既有机制，本片无事件改动）；锁序 `L_fw → L_cred` 单向（credentials-local 无 outbound require）。

## Scenarios

Rule: REQ-FR-WEB-CREDENTIALS-1 — describe 批读

场景: 批掩码状态
  假设 DEEPSEEK_API_KEY 已配置（source=file）、OTHER 未配置
  当 credentials.describe{refs:["DEEPSEEK_API_KEY","OTHER"]}
  那么 {DEEPSEEK_API_KEY:{configured:true,source:"file",writable:true}, OTHER:{configured:false,source 缺键,writable:true}}

场景: 语法与上限拒绝
  假设 refs 含 "WITH-DASH" 或 refs 长 65 或 refs 缺失
  当 credentials.describe
  那么 gateway/bad-request，消息 `invalid payload for credentials.describe`

Rule: REQ-FR-WEB-CREDENTIALS-2 — 写入与拒绝

场景: set 落库后 describe 变化
  假设 NEW_KEY 未配置
  当 credentials.set{ref:"NEW_KEY",value:"sk-1"} 后 credentials.describe{refs:["NEW_KEY"]}
  那么 set 应答 `{}`（dsh Promise<void>→null）；describe configured=true source=file

场景: 空值拒绝
  假设 value=""
  当 credentials.set{ref:"K",value:""}
  那么 gateway/bad-request（min(1) 逐字）

场景: unset 后 describe
  假设 K 已配置
  当 credentials.unset{ref:"K"} 后 describe
  那么 configured=false

Rule: REQ-FR-WEB-CREDENTIALS-3 — 描述符与装配

场景: descriptor 与聚合派发
  假设 boot 后描述符注册
  当 /api/credentials/describe 带 {args:{refs:[...]}}
  那么 fr-web-api 认领并转发；/api/credentials/bogus → invocation-unavailable

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SETTINGS

## Source Trace

- doc/appendix-web-v3.md §8.4/§11.3（credentials 三行端点源码行号）/§11.8（credentials/* 两事件 Live）
- PRD 19.2 条 52/53（本批裁决）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/settings-controller/src/credentials.ts（全文 156 行）；fr 对位 crates/fr-credentials（DTO/语法）+ crates/fr-credentials-local（九选择子壳）
- 拆出于 REQ-FR-WEB 条款 7（2026-11-23 逐切片需求模型）；credentials 部分自 REQ-FR-WEB-SETTINGS Source Trace 注记收口
- confidence: high
