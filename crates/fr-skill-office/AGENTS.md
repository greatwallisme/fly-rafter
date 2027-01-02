# fr-skill-office（crates/fr-skill-office/）

office 技能提供者：向 `skills` 服务注册内置 `office` 技能（dsh `skill-office` 1:1）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`skill-office`。
- inject：`skills`。
- listen：无。
- 配置行：`skill-office`（`asset-root`、`python-environment`；默认 `workspace-dependencies`）。

## 关键文件

- `src/plugin_shell.rs` — C-ABI 壳：descriptor、setup（解析配置、授予 `skills` 回调访问 `skill-office` 的权限、向 `skills` 注册 `dsh-office` provider、注销时清理）、dispatch（describe/providerList/providerGet）。
- `src/export.rs` — 插件导出与 provider 回调映射。
- `assets/office/SKILL.md` — 逐字取自 dsh 的 office 技能资产（编译期内嵌，可由 `asset-root` 绝对路径覆盖）。
- `src/tests.rs` — descriptor/配置校验/内嵌技能解析/列表与加载/绝对资产根与缺失技能。

## 数据流与状态机

- `skills` 服务回调本插件（已 grant）列出/读取技能定义；本插件返回 `office` 技能的名称、描述、正文与 `pythonEnvironment` 生成的 Python 环境段。
- 默认使用编译期内嵌资产；`asset-root` 为绝对路径时从磁盘读取 `office/SKILL.md`，缺失视为持久不可用。

## 失败路径与不变量

- `asset-root` 必须为绝对路径；未知 `python-environment` 值拒绝激活。
- 缺少 `skills` 回调授权时 setup 失败并报告；注销 provider 幂等。
- 生产代码禁止直接 `std::env::var`/`fs::read`（经 `fr_config::process` 与 fr-fs-util）。

## 测试与合约

- `cargo test -p fr-skill-office`。
- 合约：`specs/generated/task-req-fr-phase9-tools-c.spec.md`（REQ-FR-TOOLS / REQ-FR-CONFIG）。
