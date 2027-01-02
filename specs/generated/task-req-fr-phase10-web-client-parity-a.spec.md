spec: task
name: "Phase 10 切片 2a：Web 客户端 parity A（models Remote 命名空间 + 模型目录 badge/default + 会话列表投影元数据 + 空白会话复用 + 共享搜索过滤）"
tags: [requirements, web, models, session, phase10]
satisfies: [REQ-FR-WEB, REQ-FR-WEB-WORKSPACE]
---

## Intent

实施 dsh 0.4.0-rc.1 对齐 Phase 10 切片 2a 的 Web 客户端 parity 第一批：把模型目录与默认模型初始化迁移到 dsh 0.4 的 `models` Remote 命名空间（`models/catalog`、`models/initializeDefaultModel` 与 `models/*` 错误码），补齐模型目录的 `default` 与 listing `badge`（含 DeepSeek `/models` 徽标解析与模型选择器渲染）；让 `session/list` 携带投影摘要（`projections`）并从 `sessionListMetadata` 折叠 `blank`/`updatedAt`，Web 新建会话复用 Workspace 中可复用的空白会话；以 dsh 0.4 的共享搜索语义（标签模糊、详情子串、组内排序）取代 `rankByName`/`searchMode`。前端 TS 行为由 web 门（vitest/typecheck/build）承担，合约场景绑 Rust 侧 wire/目录/列表钉测。

## Decisions

- `fr-web-api` 命名空间 MUST：`models/catalog` 与 `models/initializeDefaultModel` 从 `session` 迁出，以 unary 全局 descriptor 注册到 `models` 命名空间；`session` 不再导出 `modelCatalog`/`initializeDefaultModel`；`initializeDefaultModel` 无模型时错误码为 `models/provider-models-unavailable`。
- `fr-web-api` 目录 MUST：`models/catalog` 回包携带 `default`（`agent-default-model#currentSelection`，服务缺席为 null）与每个模型的 `badge`（来自 `llm#listModels` 的 `WireModelSummary.badge`）。
- `fr-llm`/`fr-llm-deepseek` 徽标 MUST：`LlmModelBadge { text: LocalizedText, tone }` 进入 `LlmModelInfo`/`WireModelSummary`/`CatalogModel`；DeepSeek `/models` 解析 `client_metadata[APP_IDENTITY.product].badge`（文本可为字符串或含 `en` 的语言映射，1–12 字素、单行可见、无控制/Bidi 字符，tone 缺省/未知为 neutral）；listed catalog 把有效徽标层叠到对应模型，无效徽标不隐藏模型。
- `fr-web-api` 会话列表 MUST：`session/list` 每行携带 `projections` 摘要（live 经 `session-projections#checkpoint`+`view` 的 `sequenced` 块，cold 经 `session-projection-cache#getProjectionsFromCache` 的 `cached` 块，标题缓存回落保持）；`blank` 取自 `sessionListMetadata.blank`（缺省 false）；`updatedAt = max(createdAt, sessionListMetadata.lastPromptAt)`。
- `fr-web-api` create MUST：已存在命名会话若属子代理归属拒绝 `session/agent-busy`；已记录 cwd 与请求 cwd 不一致（或缺失）时拒绝 `session/conflict`（消息与 details 逐字 dsh）；命名 `sessionId` 仅在其未归档、属于请求 Workspace（或请求未命名 Workspace）且空白（live `turnBoundary` 未开始 / stored 日志无 `turn/start`）时复用；复用走 `agent#resume`（live 会话不重建），preset 变化经 `agentPresets#select` 应用（locked/已开始则铸造新会话并释放已恢复 Agent）；不满足放置规则时改为铸造新会话 id，不修改原会话。
- Web 客户端 MUST：模型目录经 `models/catalog` 读取并渲染模型 `badge`（触发钮名称前、菜单名称后）；新建会话按 dsh `createInWorkspace` 规则选取 Workspace 主目录下第一个未归档空白会话（请求 preset 时跳过列出其他 preset 的空白）并把 `sessionId` 传给 `session/create`；共享 `TextSearchIndex`（标签 fuzzy、详情 substring、每词必中、组内排序）取代 `rankByName` 与 `popupSelect.searchMode`；Phase 10.5 起逐字移植 dsh `util/text-search` 并以 `fuzzysort@4.0.2` 精确对齐子序列评分。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`。

## Boundaries

### Allowed Changes
- crates/fr-llm/**
- crates/fr-llm-deepseek/**
- crates/fr-web-api/**
- web/src/**
- web/tests/**
- doc/catalog/**
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase10-web-client-parity-a.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 SDK/ACP/CLI、terminal 侧栏、auxiliary-model 设置页、mcpManager watch 等后续切片混入本切片
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: models 命名空间导出 catalog 与 initializeDefaultModel 且 session 不再导出
  Test:
    Package: fr-web-api
    Filter: the_models_namespace_exports_catalog_and_default_model
  假设 读取 descriptors() 与 models 命名空间分发
  当 查找 models/catalog、models/initializeDefaultModel 与 session 旧方法
  那么 models 两行为 unary 全局；session 不再导出两方法；无模型时 initializeDefaultModel 返回 models/provider-models-unavailable

Scenario: 模型目录携带默认选择与 listing 徽标
  Test:
    Package: fr-web-api
    Filter: model_catalog_carries_default_and_listing_badges
  假设 agent-default-model 返回当前选择，llm#listModels 的模型行带 badge
  当 models/catalog 执行
  那么 default 为该选择，组内模型 badge 原样透传，routableProviders 仅含非空组

Scenario: DeepSeek listing 解析本地化徽标与 tone
  Test:
    Package: fr-llm-deepseek
    Filter: listing_parses_localized_badge_and_tone
  假设 /models 条目的 client_metadata 声明合法徽标（字符串与含 en 的映射、tone）及非法徽标
  当 parseModelListing 执行
  那么 合法徽标解码为 LocalizedText+tone，未知 tone 归 neutral，非法徽标记录为 invalid 且不隐藏条目

Scenario: listed catalog 把有效徽标层叠到对应模型
  Test:
    Package: fr-llm-deepseek
    Filter: listed_catalog_layers_badges_over_supported
  假设 listing 条目带徽标与支持目录重叠/新增模型
  当 resolve_listed_catalog 执行
  那么 对应模型带 listing 徽标，未列出模型保留无徽标，无效徽标模型仍被列出

Scenario: 会话列表携带投影摘要、blank 与 lastPromptAt 更新时间
  Test:
    Package: fr-web-api
    Filter: list_attaches_projection_hints_and_blank_metadata
  假设 live 会话投影含 sessionListMetadata{blank:true,lastPromptAt}，cold 会话缓存含 blank/lastPromptAt
  当 session/list 执行
  那么 live 行为 sequenced 摘要、cold 行为 cached 摘要；blank 与 updatedAt 从元数据折叠；缺省 blank=false

Scenario: create 只复用未归档且属于请求 Workspace 的命名空白会话
  Test:
    Package: fr-web-api
    Filter: create_ignores_an_archived_or_foreign_named_blank
  假设 命名 sessionId 已归档、不属于请求 workspace、或记录 cwd 与请求不一致
  当 session/create 执行
  那么 归档/外部会话不复用而铸造新会话；cwd 不一致答 session/conflict（消息与 details 逐字）；满足放置规则的空白会话经 agent#resume 复用而不重建
