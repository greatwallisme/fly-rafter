spec: task
name: "凭证服务与本地存储"
tags: [requirements, generated-draft, credentials, config]
satisfies: [REQ-FR-CREDENTIALS]
---

## Intent

模型供应商的 API key 等凭证需要托管存储：用户显式保存的凭证必须一致生效，环境变量与 `.env` 保留为回落链。dsh 以 `credentials` 服务（CredentialProvider 抽象）+ `credentials-local` 插件（`$DSH_HOME/.credentials.yaml` 文件后端）承载；fr 1:1 对齐。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- fr-credentials MUST 是独立 rlib crate：CredentialRef（POSIX 标识符）与 CredentialKey（`<scope>/<id>` 两段）grammar、全部 wire DTO（ResolvedCredential/CredentialInfo/CredentialRecord 族/CredentialRecordInfo/CredentialRecordEntry）单源；`credentials` 服务常量与 `credentials/reference-updated`+`credentials/record-updated` 事件名落 fr-wire（事件逐字；方法号 fr 自有判例）。
- fr-credentials-local MUST 是 dougong 插件（provide `credentials`）：`.credentials.yaml` version:1 布局（refs=POSIX 键非空串值、records=`<scope>/<id>` 键 api-key|grant 两 tag、未知顶层键保留并警告不解）；启动读=缺席即空店、无效即拒激活；0600 权限门（启动+每次写/重载前检查，违例拒启动并给 chmod 建议）；watch 热发布（外部编辑落盘 debounce 后重载、内容不变 no-op=自写抑制、重载失败 warn 保末次快照、ready reconcile）；写路径=跨进程 flock 锁（30s 等待）+锁内读-改-写+注释保留 YAML 编辑+原子写 0600/目录 0700+提交后发事件；modifyRecord wire 面=CAS 投影 {key,expected,next}（dsh 进程内回调不可上 wire，锁内比较替换保 read-decide-replace 语义）；dispose=拒新写+排干在途+关 watcher。
- resolve 解析序 MUST：托管文件 > 继承进程环境 > 项目 `.env` > home `.env`（宿主注入插件 config 的 launch-environment 冻结快照键）；空值恒缺席；describe 不泄露值。
- 消费者接线 MUST：fr-llm-deepseek/openai/anthropic 的 api-key 解析经 credentials 服务 resolve（ref=api-key-env 名），服务缺席回落现状环境直读；TUI bundle 挂 fr-credentials-local 行（无 UI 命令面，refs 手工编辑 YAML）。
- pre-release flat 布局迁移 MUST NOT 实现（fr 无 flat 布局文档史；PRD 19.2 登记）。

- 凭证缝形态 MUST（2026-11-14 36f 用户四裁全 a；dsh packages/credentials 两包 1:1）：fr-credentials rlib（CredentialRef/CredentialKey grammar+wire DTO 单源，dsh base 包镜像）；服务常量与事件名落 fr-wire/src/services.rs credentials 模块（方法号 fr 自有判例 RESOLVE=0/DESCRIBE=1/SET=2/UNSET=3/READ_RECORD=4/DESCRIBE_RECORD=5/LIST_RECORDS=6/MODIFY_RECORD=7/DELETE_RECORD=8；事件 `credentials/reference-updated`+`credentials/record-updated` 逐字）；fr-credentials-local cdylib 插件 provide `credentials`。
- 文档面与写路径 MUST（dsh credentials-local/src/index.ts 1:1）：yaml-edit crate 注释保留编辑（yaml npm Document 模型的 Rust 对位——依赖新增裁决记录于此）；version:1 布局；0600 权限门（启动+每次写/重载前检查，违例拒启动给 chmod 建议）；flock(2) 跨进程写锁 30s 等待（fr-session persist/lease.rs 判例复用，Q3a）；原子写 0600/目录 0700；notify crate watch（chokidar 对位，Q2a）；操作单链串行+dispose 排干（拒新写+在途排干+关 watcher）。
- modifyRecord wire 投影 MUST：dsh 进程内 mutate 回调不可上 wire → CAS 投影 {key,expected,next}（锁内比较替换，冲突返回 current——read-decide-replace 语义跨进程保持；fr 自有 wire 形记此）。
- 解析序与注入 MUST（dsh launchEnvironmentOf 1:1）：宿主组合期把 EnvSnapshot 冻结层（process/project/user）注入插件 config `launch-environment` 键（launcher 注入判例同 36e configured-agent-identities）；resolve=托管文件>继承进程>项目 .env>home .env；空值恒缺席；describe 不泄露值。
- 消费者接线 MUST（F2 裁决「解析链经 store」）：fr-llm-deepseek/openai/anthropic api-key 解析先经 credentials resolve（ref=api-key-env 名），服务缺席回落环境直读（现状不变）；TUI bundle 挂 fr-credentials-local 行；无 UI 命令面（refs 手工编辑 YAML）。
- 偏差登记 MUST：pre-release flat 布局迁移不实现（Q4a——fr 无 flat 文档史，PRD 19.2 条 54 登记）。

## Boundaries

### Allowed Changes
- crates/fr-credentials/**
- crates/fr-credentials-local/**
- crates/fr-wire/src/services.rs
- crates/fr-schema/**
- crates/fr-llm-deepseek/**
- crates/fr-llm-openai/**
- crates/fr-llm-anthropic/**
- crates/fr-config/src/bundles/tui/**
- crates/fr/**
- Cargo.toml
- Cargo.lock

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: CredentialRef 与 CredentialKey grammar 逐字
  Test:
    Filter: credential_grammar_
  假设 fr-credentials 类型面已装载
  当 校验 CredentialRef 或解析 CredentialKey 时
  那么 非 POSIX 标识符的 ref 被拒、非 `<scope>/<id>` 两段的 key 被拒，合法值通过

Scenario: wire DTO 序列化逐字
  Test:
    Filter: credential_dto_
  假设 credentials 服务应答一次 resolve
  当 检查应答形状时
  那么 字段名与 dsh wire 拼写逐字一致（camelCase 键、source 取值域 file|env|project-env|user-env）

Scenario: version 1 文档解析全臂
  Test:
    Filter: document_parse_
  假设 `.credentials.yaml` 分别呈现合法 version 1 文档、pre-release flat 文档、未知版本、未知顶层键、错误类型条目
  当 解析时
  那么 合法文档通过且未知顶层键入 ignoredKeys、flat 文档报 pre-release 拒绝文案、未知版本报版本拒绝、错误类型逐条拒

Scenario: 0600 权限门
  Test: permission_gate_rejects_group_readable_files
  假设 文档带组或其它读权限位
  当 启动读或写前检查时
  那么 拒绝并给 `chmod 600` 建议文案

Scenario: 启动读三分支
  Test: boot_read_arms_and_permission_gate
  假设 文档分别缺席、合法、无效
  当 插件启动时
  那么 缺席即空店、合法即装载、无效即拒激活

Scenario: watch 热发布
  Test: watch_hot_publishes_external_edits
  假设 watch 开启且外部编辑落盘超过 debounce 窗口
  当 重载完成时
  那么 变更 ref 发 `credentials/reference-updated`、变更 record 发 `credentials/record-updated`、内容不变 no-op、无效文档 warn 保末次快照

Scenario: 写路径锁内读改写与事件
  Test: write_path_persists_preserves_and_notifies
  假设 对某 ref 执行 set/unset
  当 写提交后
  那么 文档注释与未触及条目格式保留、文件 0600 目录 0700、提交后发 `credentials/reference-updated`、空值 set 被拒（用 unset）

Scenario: modifyRecord CAS 投影
  Test: modify_record_runs_the_cas_projection
  假设 携带 expected 与 next 调用 modifyRecord
  当 锁内比较时
  那么 current 与 expected 一致才替换并返回 next，不一致返回冲突与 current（read-decide-replace 语义跨进程保持）

Scenario: dispose 排干
  Test: dispose_refuses_new_writes
  假设 写操作在途
  当 插件 dispose 时
  那么 新写被拒、在途操作排干完成后 dispose 返回、watcher 关闭

Scenario: resolve 四层解析序
  Test: resolve_walks_the_four_layers_in_order
  假设 同一 ref 在托管文件、进程环境、项目 .env、home .env 分层呈现
  当 resolve 时
  那么 托管文件胜出；文件缺席时进程环境胜出；依此类推；全缺席返回未配置

Scenario: describe 不泄露值
  Test: describe_never_carries_a_value
  假设 某 ref 已配置
  当 describe 时
  那么 返回 configured/source/writable 且不携带值

Scenario: 三 provider api-key 解析经 store
  Test:
    Filter: credential_store_resolution_
  假设 credentials 服务已装配且托管文件存有某 api-key-env 名对应值
  当 fr-llm-deepseek/openai/anthropic 解析 api-key 时
  那么 经 credentials resolve 命中托管文件值；服务缺席时回落环境直读

Scenario: TUI bundle 挂行与无命令面
  Test:
    Filter: credential_surface_tui_
  假设 TUI bundle 装配
  当 检查 bundle 与命令面时
  那么 fr-credentials-local 行在装配中且 TUI 无凭证相关命令

## Questions

- Source trace: dsh packages/credentials/credentials/src/index.ts: CredentialProvider 服务面（resolve/describe/set/unset/记录族/事件）, dsh packages/credentials/credentials-local/src/index.ts: 文件后端全行为（文档面/权限门/watch/写路径/dispose）, confidence: high（源码级 1:1 对齐）
- Replace pending test selectors with real test names before lifecycle verification.
