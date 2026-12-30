spec: task
name: "Phase 10 切片 1：Web workspace environments v3 wire（baseline/follow 帧 + updateEnvironment/checkResources RPC + 客户端）"
tags: [requirements, web, workspace, rpc, phase10]
satisfies: [REQ-FR-WEB-WORKSPACE, REQ-FR-WEB]
---

## Intent

实施 dsh 0.4.0-rc.1 对齐 Phase 10 切片 1 的 workspace environments v3 wire 部分：`workspace/baseline` 携带各 workspace 默认环境列表；follow 增量补齐 `environment`/`environmentRemoved` 帧并按 dsh 引入序在新建 workspace 的首个 `upsert` 前发默认环境帧；适配器暴露 0.4 的 `workspace/updateEnvironment` 与 `workspace/checkResources` 并映射 `workspace/environment-not-found` / `workspace/environment-resources-invalid`；Web 客户端类型、follow 归约与 API 同步。

## Decisions

- `fr-workspace` baseline MUST：`WorkspaceBaseline.environments` 按 `items` 顺序携带每个 workspace 默认环境的 `EnvironmentView`（缺省环境缺失即 fail-closed 报域不一致）；`METHOD_BASELINE` 回包含 `environments` 数组（键序与 dsh `WorkspaceBaseline` 一致）。
- `fr-workspace` 帧 MUST：`environment_set_resources` 写环境后发 `{"type":"environment","environment":{...}}` 帧，再为每个以该环境为默认环境的 workspace 发 `upsert` 帧；新建 workspace（create / initializeDefault / attach 自动建行 / backfill 建行 / bootstrap 建行）先发默认环境 `environment` 帧再发 `upsert`；删除 workspace 发 `remove`、`environmentRemoved {environmentId}`、`order` 帧。
- `fr-web-api` RPC MUST：`workspace/updateEnvironment` 转发 `environments.setResources`，未知环境映射 `workspace/environment-not-found`（消息 `environment "<id>" not found`，details `{environmentId}`），资源校验失败映射 `workspace/environment-resources-invalid`（details `{resources}`）；`workspace/checkResources` 转发 `environments.unavailable` 回 `{unavailable}`；两条均以 unary 全局 descriptor 注册（`environmentId`/`resources` 为请求字段）。
- Web 客户端 MUST：`WorkspaceView` 带 `defaultEnvironmentId`；`WorkspaceBaseline` 带 `environments`；`WorkspaceFollowIncrement` 增 `environment`/`environmentRemoved` 并在归约器处理；导出 `workspaceUpdateEnvironment`/`workspaceCheckResources` 与 `EnvironmentView`/`EnvironmentResource` 类型。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`。

## Boundaries

### Allowed Changes
- crates/fr-workspace/**
- crates/fr-web-api/**
- crates/fr-wire/**
- web/src/api/**
- web/src/components/WorkspaceGroups.tsx
- web/tests/components/workspace.test.ts
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase10-web-wire.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 `workspaceFiles` `WorkspaceLocation`/`search`、archive admission/stop 等后续切片混入本切片
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`

## Completion Criteria

Scenario: workspace 创建默认环境并支持 setResources/unavailable/resolveBySession
  Test:
    Package: fr-workspace
    Filter: environments_v3_create_set_resources_and_resolve_by_session
  假设 创建 workspace 后读取默认环境、修改资源列表、查询不可用目录与按 Session 解析
  当 registry 环境方法执行
  那么 默认环境含主目录，setResources 校验重复/不存在，unavailable 返回缺失项，resolveBySession 返回所属 workspace

Scenario: 环境变更发 environment/upsert/environmentRemoved 帧且 baseline 携带 environments
  Test:
    Package: fr-workspace
    Filter: environment_changes_publish_frames_and_the_baseline_carries_environments
  假设 创建 workspace、修改默认环境资源、再删除 workspace
  当 registry 写路径发布 follow 帧
  那么 创建先发 environment 再发 upsert；setResources 发 environment + 归属 workspace upsert；baseline.environments 含更新后的资源；删除发 environmentRemoved

Scenario: follow 队列在创建时按 environment→upsert→order 排帧
  Test:
    Package: fr-workspace
    Filter: the_follow_poll_drains_by_watermark_cursor
  假设 新建一个 workspace
  当 follow_poll 从游标 0 抽干
  那么 三帧依次为 environment、upsert、order，后续游标无重复

Scenario: updateEnvironment/checkResources 转发与错误码映射
  Test:
    Package: fr-web-api
    Filter: the_workspace_environment_rpcs_forward_and_map_refusals
  假设 适配器转发 updateEnvironment/checkResources，registry 分别返回成功、未知环境、非法资源列表与不可用列表
  当 workspace_dispatch 执行
  那么 成功原样回包；未知环境为 workspace/environment-not-found 且消息逐字；非法资源为 workspace/environment-resources-invalid 且 details 带请求 resources；checkResources 回 {unavailable}

Scenario: workspace 描述符表覆盖 0.4 环境行
  Test:
    Package: fr-web-api
    Filter: the_descriptor_table_covers_the_w4a_roster_rows
  假设 读取 descriptors()
  当 查找 workspace/updateEnvironment 与 workspace/checkResources
  那么 两行均存在且为 unary 全局，参数 wire 名依次为 environmentId/resources 与 resources
