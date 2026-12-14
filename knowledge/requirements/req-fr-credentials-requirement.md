---
kind: requirement
id: REQ-FR-CREDENTIALS
title: "凭证服务与本地存储"
status: proposed
liveness: auto
tags: [credentials, config]
---

## Problem

模型供应商的 API key 等凭证需要托管存储：用户显式保存的凭证必须一致生效，环境变量与 `.env` 保留为回落链。dsh 以 `credentials` 服务（CredentialProvider 抽象）+ `credentials-local` 插件（`$DSH_HOME/.credentials.yaml` 文件后端）承载；fr 1:1 对齐。

## Requirements

- [REQ-FR-CREDENTIALS-1] fr-credentials MUST 是独立 rlib crate：CredentialRef（POSIX 标识符）与 CredentialKey（`<scope>/<id>` 两段）grammar、全部 wire DTO（ResolvedCredential/CredentialInfo/CredentialRecord 族/CredentialRecordInfo/CredentialRecordEntry）单源；`credentials` 服务常量与 `credentials/reference-updated`+`credentials/record-updated` 事件名落 fr-wire（事件逐字；方法号 fr 自有判例）。
- [REQ-FR-CREDENTIALS-2] fr-credentials-local MUST 是 dougong 插件（provide `credentials`）：`.credentials.yaml` version:1 布局（refs=POSIX 键非空串值、records=`<scope>/<id>` 键 api-key|grant 两 tag、未知顶层键保留并警告不解）；启动读=缺席即空店、无效即拒激活；0600 权限门（启动+每次写/重载前检查，违例拒启动并给 chmod 建议）；watch 热发布（外部编辑落盘 debounce 后重载、内容不变 no-op=自写抑制、重载失败 warn 保末次快照、ready reconcile）；写路径=跨进程 flock 锁（30s 等待）+锁内读-改-写+注释保留 YAML 编辑+原子写 0600/目录 0700+提交后发事件；modifyRecord wire 面=CAS 投影 {key,expected,next}（dsh 进程内回调不可上 wire，锁内比较替换保 read-decide-replace 语义）；dispose=拒新写+排干在途+关 watcher。
- [REQ-FR-CREDENTIALS-3] resolve 解析序 MUST：托管文件 > 继承进程环境 > 项目 `.env` > home `.env`（宿主注入插件 config 的 launch-environment 冻结快照键）；空值恒缺席；describe 不泄露值。
- [REQ-FR-CREDENTIALS-4] 消费者接线 MUST：fr-llm-deepseek/openai/anthropic 的 api-key 解析经 credentials 服务 resolve（ref=api-key-env 名），服务缺席回落现状环境直读；TUI bundle 挂 fr-credentials-local 行（无 UI 命令面，refs 手工编辑 YAML）。
- [REQ-FR-CREDENTIALS-5] pre-release flat 布局迁移 MUST NOT 实现（fr 无 flat 布局文档史；PRD 19.2 登记）。

## Scenarios

Rule: REQ-FR-CREDENTIALS-1 — 缝类型与 grammar

场景: CredentialRef 与 CredentialKey grammar 逐字
  假设 fr-credentials 类型面已装载
  当 校验 CredentialRef 或解析 CredentialKey 时
  那么 非 POSIX 标识符的 ref 返回错误被拒、非 `<scope>/<id>` 两段的 key 返回错误被拒，合法值通过

场景: wire DTO 序列化逐字
  假设 credentials 服务应答一次 resolve
  当 检查应答形状时
  那么 字段名与 dsh wire 拼写逐字一致（camelCase 键、source 取值域 file|env|project-env|user-env）

Rule: REQ-FR-CREDENTIALS-2 — 文档面与启动臂

场景: version 1 文档解析全臂
  假设 `.credentials.yaml` 分别呈现合法 version 1 文档、pre-release flat 文档、未知版本、未知顶层键、错误类型条目
  当 解析时
  那么 合法文档通过且未知顶层键入 ignoredKeys、flat 文档报 pre-release 拒绝文案、未知版本报版本拒绝、错误类型逐条拒

场景: 0600 权限门
  假设 文档带组或其它读权限位
  当 启动读或写前检查时
  那么 返回错误拒绝并给 `chmod 600` 建议文案

场景: 启动读三分支
  假设 文档分别缺席、合法、无效
  当 插件启动时
  那么 缺席即空店、合法即装载、无效即返回错误拒激活

场景: watch 热发布
  假设 watch 开启且外部编辑落盘超过 debounce 窗口
  当 重载完成时
  那么 变更 ref 输出 `credentials/reference-updated`、变更 record 输出 `credentials/record-updated`、内容不变 no-op、无效文档 warn 保末次快照

场景: 写路径锁内读改写与事件
 假设 对某 ref 执行 set/unset
  当 写提交后
  那么 文档注释与未触及条目格式保留、文件 0600 目录 0700、提交后发 `credentials/reference-updated`、空值 set 被拒（用 unset）

场景: modifyRecord CAS 投影
  假设 携带 expected 与 next 调用 modifyRecord
  当 锁内比较时
  那么 current 与 expected 一致才替换并返回 next，不一致返回冲突与 current（read-decide-replace 语义跨进程保持）

场景: dispose 排干
  假设 写操作在途
  当 插件 dispose 时
  那么 新写返回错误被拒、在途操作排干结算后 dispose 返回、watcher 关闭

Rule: REQ-FR-CREDENTIALS-3 — 解析序

场景: resolve 四层解析序
  假设 同一 ref 在托管文件、进程环境、项目 .env、home .env 分层呈现
  当 resolve 时
  那么 托管文件胜出；文件缺席时进程环境胜出；依此类推；全缺席返回未配置

场景: describe 不泄露值
  假设 某 ref 已配置
  当 describe 时
  那么 返回 configured/source/writable 且不携带值

Rule: REQ-FR-CREDENTIALS-4 — 消费者接线

场景: 三 provider api-key 解析经 store
  假设 credentials 服务已装配且托管文件存有某 api-key-env 名对应值
  当 fr-llm-deepseek/openai/anthropic 解析 api-key 时
  那么 经 credentials resolve 命中托管文件值；服务缺席时回落环境直读

场景: TUI bundle 挂行与无命令面
  假设 TUI bundle 装配
  当 检查 bundle 与命令面时
  那么 装配输出中 fr-credentials-local 行在册且 TUI 无凭证相关命令

## Dependencies

- REQ-FR-CONFIG
- REQ-FR-LLM

## Source Trace

- dsh packages/credentials/credentials/src/index.ts: CredentialProvider 服务面（resolve/describe/set/unset/记录族/事件）
- dsh packages/credentials/credentials-local/src/index.ts: 文件后端全行为（文档面/权限门/watch/写路径/dispose）
- confidence: high（源码级 1:1 对齐）

## Open Questions

None.
