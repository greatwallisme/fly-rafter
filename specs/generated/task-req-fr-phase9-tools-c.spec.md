spec: task
name: "Phase 9 切片 3a：office-kit / tool-document / skill-office（dsh 0.4 Office 子系统）"
tags: [requirements, tools, office, config, web, phase9]
satisfies: [REQ-FR-TOOLS, REQ-FR-CONFIG, REQ-FR-WEB]
---

## Intent

实施 dsh 0.4.0-rc.1 对齐 Phase 9 切片 3a：以 `office-kit` 取代旧 `office-to-pdf`（服务 `officeToPdf`→`officeKit`、配置行 `office-to-pdf`→`office-kit`），新增 `tool-document`（技能激活的三个 `document_*` 条件工具，旧 `office_*` 请求头声明可恢复）与 `skill-office`（内置 office 技能提供者 + `pythonEnvironment`），并同步 `fr-wire` 服务常量、`fr-schema` 配置行、web/sdk/tui bundle 与 Web 客户端/roster。

## Decisions

- `office-kit` MUST：provide `officeKit`，inject `fs`，监听 `session/disposed`；方法 0..9（describe/convert/renderImages/convertTo/recalculate/discoverRuntime/openDocument/render/generation/outputDirectory）；配置键逐字 kebab-case 对齐 dsh Config（含默认值与校验）；默认输出目录 `<FR_HOME>/office-kit/outputs`。
- `office-kit` 队列与输出 MUST：有界准入（并发/排队/读者/源字节/后台并发）、源版本与内容摘要缓存（别名与缓存容量）、前台优先与后台上限、dispose 取消在途任务；每 Session 私有输出目录（0700/0600）、保留期回收与启动清扫、有界读取 PDF/PNG。
- `office-kit` Poppler MUST：经本地短进程直接执行 `pdfinfo`/`pdftoppm`（不经 shell），PDF 走 stdin、PNG 走 stdout，超时/取消/读取错误即杀进程并等待；页数取最后一行 `Pages:`；PNG 拼接切分与字节/像素/尺寸上限校验。
- `office-kit` LibreOffice 缺席 MUST：`convert`/`convertTo`/`recalculate`/`openDocument` 返回结构化 `unavailable`（不伪造结果）；未知方法 fail-loud；`on_event` 回显输入负载。
- `tool-document` MUST：provide `document-tools`，inject `tools`/`fs`/`working-directory`/`agent`/`attachments`/`llm`/`subagents`/`officeKit`/`session-persistence`，监听 `tools/result`/`session/event`/`agent/created`；三个工具 `document_render`/`document_convert`/`document_recalculate` 仅在技能加载（`activation-skills`）或请求头工具声明（含旧 `office_*` 名称）后以源 `tool-document` 注册；参数/格式校验返回 `INVALID_ARGS` 与 dsh 文案；render 保存附件并返回图像内容，convert/recalculate 保存临时文件并返回路径/内容；`present_call` 卡片与 schema/描述逐字对齐 dsh catalog。
- `tool-document` 失败 MUST：Office 失败码映射到 `OFFICE_*` 错误码与提示；源版本变化报 `source-changed`；缺模型路由/非图像模型/非 Agent 步骤分别按 dsh 报 `TOOL_CONTEXT_UNAVAILABLE`/`MODEL_DOES_NOT_SUPPORT_IMAGES`。
- `skill-office` MUST：provide `skill-office`，inject `skills`，setup 授予 `skills` 回调访问 `skill-office` 的权限并注册 `dsh-office` provider；配置 `asset-root`（绝对路径）与 `python-environment`（`workspace-dependencies`/`user`，默认前者）；内置 `office` 技能资产逐字取自 dsh，加载时追加 Python 环境段；缺失技能视为持久失败（空目录）而非临时错误。
- `fr-tools` Agent 工具集 MUST：`set_agent_tools` 按 `(agent, source)` 隔离存储；可见工具为各源并集；wire `set-agent-tools` 接受可选 `source`（默认 `default`）；清空单一源不影响其他源。
- 装配与配置 MUST：`fr-wire` 冻结服务名 `officeKit`/`document-tools`/`skill-office`；`fr-schema` 行 `fr-office-kit`/`fr-tool-document`/`fr-skill-office`；web/sdk/tui bundle 挂载三行（web `python-environment: user`）；`fr-agent-preset` 受管工具集含三个 `document_*` 并映射 `tool-document`；Web roster 使用 `officeKit/render` 与 `officeKit/generation`。
- 偏差 MUST 记录在 `.planning/2026-12-28-dsh-0-4-parity-implementation/task_plan.md`。

## Boundaries

### Allowed Changes
- crates/fr-office-kit/**
- crates/fr-tool-document/**
- crates/fr-skill-office/**
- crates/fr-tools/**
- crates/fr-tools-builtin/**
- crates/fr-wire/**
- crates/fr-schema/**
- crates/fr-config/**
- crates/fr-agent-preset/**
- crates/fr-web-api/**
- crates/fr/**
- web/src/api/office.ts
- web/tests/**
- Cargo.toml
- Cargo.lock
- doc/prd.md
- doc/catalog/**
- doc/size-baseline.json
- crates/*/AGENTS.md
- specs/generated/task-req-fr-phase9-tools-c.spec.md

### Forbidden
- Do not weaken or remove the source requirement clauses.
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得新增跨 crate 直接依赖、`#[path]` 模块、`parts/`/编号文件、深层 tests 目录或新的内联 `#[cfg(test)] mod`
- 不得把 slice 3b/3c 项（workspace environments v3/session-environment/exec-host/change_host/list_host）提前混入本切片

## Completion Criteria

Scenario: office-kit 配置默认值与边界校验
  Test:
    Package: fr-office-kit
    Filter: config_defaults_match_the_dsh_defaults_and_validate_limits
  假设 使用空配置与越界/非法配置
  当 resolve_config
  那么 默认值对齐 dsh，越界与非法类型按 dsh 文案拒绝

Scenario: office-kit 队列缓存别名并检测源变更
  Test:
    Package: fr-office-kit
    Filter: queue_caches_aliases_and_detects_changed_sources
  假设 同一源连续读取、源版本变化、超过 maxInputBytes、dispose 后读取
  当 Queue::read
  那么 命中缓存只转换一次，源变化/超限/dispose 按结构化错误拒绝

Scenario: office-kit 输出存储保存保留释放
  Test:
    Package: fr-office-kit
    Filter: output_store_saves_retains_and_releases_files
  假设 保存输出、超过保留字节淘汰、release 与 dispose
  当 OutputStore 操作
  那么 目录/文件权限私有、预算内淘汰、释放后文件不存在

Scenario: office-kit Poppler 页数与 PNG 切分
  Test:
    Package: fr-office-kit
    Filter: poppler_page_count_uses_the_last_pages_line
  假设 pdfinfo 输出含多行 Pages
  当 parse_page_count
  那么 取最后一行并拒绝缺失

Scenario: office-kit PNG 拼接切分与上限
  Test:
    Package: fr-office-kit
    Filter: png_splitter_splits_concatenated_images_and_enforces_its_cap
  假设 两个 PNG 拼接流与超限流
  当 PngSplitter::push
  那么 切出两张图像，超限报 `output-too-large`

Scenario: office-kit dispatch 元数据与结构化错误
  Test:
    Package: fr-office-kit
    Filter: dispatch_serves_metadata_and_structured_errors
  假设 调用 describe/convert/openDocument/generation/outputDirectory 与未知方法
  当 dispatch
  那么 元数据正确、LibreOffice 缺席返回 unavailable 信封、未知方法报错

Scenario: office-kit Poppler 短进程渲染
  Test:
    Package: fr-office-kit
    Filter: poppler_renders_pdf_pages_through_short_lived_processes
  假设 假 pdfinfo/pdftoppm 脚本输出页数与 PNG
  当 render_pdf
  那么 按页返回 PNG 与尺寸，进程参数与 stdin 正确

Scenario: office-kit Poppler 超时与非法输出
  Test:
    Package: fr-office-kit
    Filter: poppler_reports_timeouts_and_invalid_output
  假设 假 Poppler 超时、退出 1、非法 PNG 或页数不符
  当 render_pdf
  那么 分别返回 timeout/invalid-document/invalid-output

Scenario: office-kit 输出读取校验
  Test:
    Package: fr-office-kit
    Filter: output_readers_validate_pdf_png_and_size_limits
  假设 读取 PDF/PNG 与超限/损坏文件
  当 read_output/read_pdf/read_png
  那么 合法文件返回内容，非法或超限拒绝

Scenario: document 参数与格式族校验
  Test:
    Package: fr-tool-document
    Filter: formats_validate_arguments_and_families
  假设 三个工具的输入扩展名、参数组合、dpi/sheet/range 归属
  当 参数与格式校验
  那么 合法组合通过，非法组合报 `INVALID_ARGS` 与 dsh 文案

Scenario: document_render 保存附件并返回内容
  Test:
    Package: fr-tool-document
    Filter: render_returns_attachment_references_and_content
  假设 officeKit 返回 PNG，附件服务保存引用
  当 execute_render
  那么 返回附件引用、页面信息与模型内容块

Scenario: document_render 失败码与提示
  Test:
    Package: fr-tool-document
    Filter: render_failures_map_to_the_dsh_codes_and_hints
  假设 office 失败、缺路由、文本模型、非 Agent 步骤
  当 execute_render
  那么 映射 `OFFICE_*` 错误码与提示，缺上下文/图像不支持按 dsh 报错

Scenario: document_convert 保存临时文件并报告
  Test:
    Package: fr-tool-document
    Filter: convert_saves_the_output_under_the_root_owner_and_reports_the_file
  假设 转换成功且工作区为本地，或远端工作区
  当 execute_convert
  那么 本地返回临时文件路径/格式/字节/页数，远端拒绝

Scenario: document_recalculate 返回操作与内容
  Test:
    Package: fr-tool-document
    Filter: recalculate_reports_its_operation_and_content
  假设 工作簿重算成功
  当 execute_recalculate
  那么 返回 `recalculate` 操作、格式与复制提示

Scenario: document present_call 卡片对齐 dsh
  Test:
    Package: fr-tool-document
    Filter: present_call_matches_the_dsh_cards
  假设 三个工具的参数
  当 present_call
  那么 卡片标题、kind 与 locations 与 dsh 一致

Scenario: document 技能加载与请求头激活
  Test:
    Package: fr-tool-document
    Filter: activation_follows_skill_loads_and_request_headers
  假设 技能加载结果、旧 office_* 请求头与 agent/created
  当 activation 处理
  那么 以 `tool-document` 源注册三个工具并恢复声明

Scenario: document 描述与 schema 对齐 dsh catalog
  Test:
    Package: fr-tool-document
    Filter: tool_descriptions_and_schemas_match_the_dsh_catalog
  假设 三个工具描述/参数/输出 schema
  当 读取 schema 常量
  那么 与 dsh catalog 逐字一致

Scenario: skill-office 描述符与配置校验
  Test:
    Package: fr-skill-office
    Filter: descriptor_provides_the_callback_face_and_injects_skills
  假设 descriptor 与相对 asset-root/未知 python-environment
  当 读取 descriptor 与 resolve_config
  那么 provide/inject 正确，非法配置拒绝

Scenario: skill-office 内嵌技能解析与加载
  Test:
    Package: fr-skill-office
    Filter: provider_lists_and_loads_the_office_skill_with_the_environment_section
  假设 默认内嵌资产与 python-environment=user
  当 provider list/load
  那么 列出 office 候选，加载正文含 Python 环境段

Scenario: skill-office 绝对资产根与缺失技能持久失败
  Test:
    Package: fr-skill-office
    Filter: provider_reads_an_absolute_asset_root_and_treats_a_missing_skill_as_persistent
  假设 asset-root 指向磁盘技能，随后删除 SKILL.md
  当 provider list/load
  那么 返回 resourceBase 与磁盘正文，删除后目录为空而非临时错误

Scenario: Agent 工具集按源隔离
  Test:
    Package: fr-tools
    Filter: agent_tool_registry_sets_are_scoped_by_source
  假设 两个源分别注册同一 Agent 的工具集
  当 set_agent_tools 与可见性查询
  那么 可见工具为并集，清空单一源不影响另一源

Scenario: Web 装配与 roster 使用 officeKit
  Test:
    Package: fr
    Filter: web_e2e_specs_cover_the_acceptance_surface
  假设 web e2e 规格覆盖 roster 端点
  当 读取验收面
  那么 包含 `officeKit/generation` 与相关 roster 端点

Scenario: Web 装配启动真实 office 工件
  Test:
    Package: fr
    Filter: web_assembly_boots_real_dylibs
  假设 cargo build --workspace 已产出全部 web 工件
  当 真装 web profile
  那么 officeKit 等 roster 域服务可用且退出码 0
