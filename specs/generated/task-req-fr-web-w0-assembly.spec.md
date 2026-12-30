spec: task
name: "M5 W0 装配骨架（web profile + 12 工件 + 装配探点）"
tags: [requirements, web, assembly, w0]
satisfies: [REQ-FR-WEB-ASSEMBLY]
---

## Intent

M5 Web 入口的第一片（附录 v3 §12 W0）：把 `fr --profile web` 的分发与 B 案 12 行装配骨架落成可装载、可断言的真装配，为 W1–W5 各功能片提供无环的分层底座。本片只交付装配面（profile 选择、bundle 行表、descriptor 声明、入口事实中转、web/领域服务缝常量、装配探点），不交付任何功能面（httpd/mux/方法面归 W1 起各切片）。装配完备性判例（2026-11-12）：接线义务没有对象引用强制，装配错误表现为运行时 None——因此本片以真实装载探点钉「两端服务可用 + 无静态环」，而非只做编译期断言。

## Decisions

- **命令形态（裁决⑥）**：`fr --profile web`（根调用 + profile 选择）；`EntryKind::Web` 加入 fr-config 的 profile 映射、`EntryKind::for_profile("web")` 命中、`bundle_name()="web"`、`profile_template_bundles("web")` 首用自动初始化。**不提供 `fr web` 子命令**——`fr web` 简写仍按 args.ts:205-208 twin 的 profile 简写展开（与 headless/tui/acp/sdk 同构），展开后不存在名为 web 的 profile 语义差异；USAGE 行更新为 `(headless, tui, acp, sdk or web)`。
- **B 案行表（附录 §9.1，逐行落 bundle）**：web bundle = headless 集去掉 `headless-entry` 行，追加 `credentials-local`（fr-web-connection 的静态注入边目标）+ 11 个领域/web 行 + 单条 `web-entry` 行（name `fr-web`，config 为 listener/runtime 键）。`web-entry` 行是宿主的入口事实中转目标（`web-startup` 服务），与 headless-entry/tui-entry 同构（`entry_row_id`/`entry_plugin_name`/`entry_service_name` 三函数加 Web 臂）。
- **fr-web 单工件三面**：`web-startup`（入口事实中转：descriptor 三 provide 之首，ADOPT_FACTS 走 Mutex 快照，headless 先例）、`webServer`、`webApp`。单行 `web-entry` 行装载 fr-web 一次，避免同名工件双行重复装载。
- **无静态环不变量（B 案装配不变式）**：fr-web descriptor **零静态 inject**；URL 行由 connection 行在 attach 完成后经 `web/runtime/ready` 事件交给 fr-web（prong 2，W6-e，PRD 19.2 条 78），fr-web 永不 require connection——实测在 entry 自身 call 帧内 require connection 会与它的 attach 帧闭成 `reentrancy_cycle`（`44 -> 21 -> 44`）；fr-web-connection descriptor 静态 inject **恰为** `credentials` 与 `builtin-tools` 两条（后者为 FR_WEB_URL shell-env contributor 注册面，PRD 19.2 条 143）；gateway 静态 inject `webServer`/`connection`/`remoteAccess`，api 静态 inject `connection`/`typertGateway`——均为附录 §9.1 行表明令的单向边，不构成环。W0 探点读四工件源文件常量断言这三条事实。
- **web/领域服务缝常量（fr-wire `services` 模块，PRD 4.4 治理）**：新增 16 个常量模块——`web_server`（"webServer"）、`web_app`（"webApp"）、`connection`（"connection"）、`typert_gateway`（"typertGateway"）、`web_api`（"webApi"）、`remote_access`（"remoteAccess"，含 ACTION_FOLLOW="remoteAccess/follow"）、`settings`、`workspace`、`workspace_files`（"workspaceFiles"）、`schedule`、`agent_presets`（"agentPresets"）、`message_feedback`（"messageFeedback"）、`session_feedback`（"sessionFeedback"）、`office_kit`（"officeKit"；2026-12-30 dsh 0.4 更名，原 `office_to_pdf`）、`plugin_inventory`（"pluginInventory"）、`plugin_manager`（"pluginManager"）。**PRD 4.4 条先增后引**（2026-11-23 本片修订）：4.4 的冻结花名册是合同真源，先落 PRD 段落并同步 `quality_scope_gates::FR_WIRE_SERVICE_NAMES`，再让 fr-wire 常量集与冻结清单双向一致（53=53）。
- **12 工件骨架形态**：每 crate 为 cdylib+rlib，`plugin_shell` 导出 `DOUGONG_PLUGIN_EXPORTS`（8 导出）、`PROVIDED_SERVICES`/`INJECTED_SERVICES` 常量、`PLUGIN_NAME`、`METHOD_DESCRIBE=0`；`dispatch` 只应答 describe（含 abiVersion）与（fr-web 特有）ADOPT_FACTS；未知方法 STATUS_FAILED + `{"error":...}` 体。每工件 `build.rs` 挂 `-Wl,--allow-multiple-definition`（workspace 既有 release-link 纪律）。每工件 `CLAUDE.md` 局部契约卡写明 provide/inject/落地面。
- **装配探点（W0 单测，`crates/fr/tests/web_entry.rs`）**：三场景——①`web_assembly_boots_real_dylibs`：真装 web profile，`require::<Invoker>` 解析 6 个 W0 钉面服务（web-startup/webServer/webApp/connection/typertGateway/webApi）全 Ok，shutdown_tree 返回 0。②`web_descriptor_graph_has_no_web_cycle`：compile_stage 的 entry==Web、12 个 web 行 id 齐、全 Dylib 源、failures 空；读 fr-web/fr-web-connection 源常量断言「fr-web 零静态 inject / connection 不注入 fr-web 服务 / connection 恰 credentials 与 builtin-tools 两条边」。③（并入①）真装后两端 fr-web↔connection 服务均可用=惰性挂接闭环可装载。**范围收口**：W0 门只钉 6 个 web 面；12 个领域服务面（settings/workspace/...）的激活与行为归 W3–W5 各自切片场景（该面激活需其 inject 链的既有行先 committed，属并发激活时序，不是装配缺陷——观察记录见 findings）。
- **artifact 前置纪律**：`require_artifacts()` 缺任一 web 工件即 fail-loud 并提示 `cargo build --workspace`（host_boot 2026-11-04 判例），不静默跳过。
- **工件搜索目录卫生（2026-11-25 deps 影子工件判例）**：宿主 resolver 与测试目录辅助构建搜索列表时，MUST 跳过 basename 为 `deps` 的段——cargo 的 `deps/` 是按 fuzz hash 索引的内部缓存，`cargo clippy --all-targets` 会在其中落以 rlib 语义编译、缺 `DOUGONG_PLUGIN_EXPORTS` 导出的同名伪 cdylib；deps/ 里的 `lib<slug>.so` 与真品不可区分且时间戳无保证，任何先命中 deps/ 的解析都在依赖 cargo 内部布局的偶然状态。安装布局（`lib/fr/*.so` 与 `fr` 同级）与 `target/debug`（真 cdylib 落点）不受影响。

## Boundaries

### Allowed Changes
- crates/fr-wire/**
- crates/fr-config/**
- crates/fr/**
- crates/fr-web/**
- crates/fr-web-connection/**
- crates/fr-web-gateway/**
- crates/fr-web-api/**
- crates/fr-remote-access/**
- crates/fr-settings/**
- crates/fr-workspace/**
- crates/fr-schedule/**
- crates/fr-agent-preset/**
- crates/fr-feedback/**
- crates/fr-office-kit/**
- crates/fr-tool-document/**
- crates/fr-skill-office/**
- crates/fr-plugin-inventory/**
- Cargo.toml
- doc/prd.md
- specs/generated/task-req-fr-web-web-m5.spec.md
- specs/generated/task-req-fr-web-w0-assembly.spec.md

### Forbidden
- 不得删除或削弱源需求条款
- 不得在 `Test:` 选择器指向真实测试前标记本品完成
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk/fr-web）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得实现 W1 起的功能面（httpd/mux/方法面）冒充 W0 完成
- 不得为让测试变绿而放宽 `quality_scope_gates` 冻结花名册（须先改 PRD 4.4）
- 不得把 node/pnpm 引入 Rust check.sh 硬依赖

## Completion Criteria

Rule: w0-assembly — web profile 真装与无环装配

Scenario: web profile 真装且两端服务可用
  Level: integration
  Test: web_assembly_boots_real_dylibs
  假设 `cargo build --workspace` 已产出 12 个 web 工件，FR_HOME 为临时目录
  当 以 `--profile web` 真装并 shutdown
  那么 web-startup/webServer/webApp/connection/typertGateway/webApi 六面 `require` 全 Ok，退出码 0

Scenario: 缺工件即 fail-loud
  Level: integration
  Test: web_assembly_boots_real_dylibs
  假设 任一 web 工件 `.so` 不在搜索目录
  当 探点前置检查时
  那么 断言失败并给出 `cargo build --workspace` 提示（不静默跳过）

Scenario: 装配行表与无静态环
  Test: web_descriptor_graph_has_no_web_cycle
  假设 web bundle 编译出 loader 文档
  当 检查行集与四工件 descriptor 常量时
  那么 entry==Web、12 个 web 行 id 齐、全 Dylib 源、failures 空；fr-web 零静态 inject、connection 不注入 fr-web 服务且恰 credentials 与 builtin-tools 两条边

Scenario: web profile 路由到 Web 入口
  Test: web_descriptor_graph_has_no_web_cycle
  假设 `EntryKind::for_profile("web")`
  当 映射时
  那么 返回 `EntryKind::Web`，bundle_name 为 `web`，entry 服务名为 `web-startup`

Scenario: 服务缝常量与 PRD 4.4 冻结花名册一致
  Test: service_seams_and_events_match_the_prd_44_roster
  假设 PRD 4.4 已增 16 个 web/领域缝名
  当 对比 fr-wire 常量集与冻结清单时
  那么 双向一致（53=53），事件名逐字存在

Rule: w0-resolver-hygiene — 工件搜索目录跳过 deps/ 影子

Scenario: deps/ 影子工件不参与解析
  Test: resolver_skips_the_deps_shadow_artifact
  Level: unit
  假设 搜索列表构建入口收到含 `<dir>/deps` 的候选目录，且 deps/ 内有同名 `lib<slug>.so`
  当 宿主 resolver 与测试目录辅助构建列表时
  那么 basename 为 `deps` 的段不入列表（解析落在 `target/debug` 真品上），列表其余顺序不变

Scenario: 非依赖目录与 FR_PLUGIN_PATH 仍按序保留
  Test: resolver_keeps_plugin_path_and_install_dirs
  Level: unit
  假设 `FR_PLUGIN_PATH` 携带两个条目且可执行文件位于安装布局（父目录非 deps）
  当 构建搜索列表时
  那么 FR_PLUGIN_PATH 条目在前、可执行目录与安装父目录随后，顺序与既有行为一致

Rule: w0-skeleton — 12 工件骨架的 descriptor 与 dispatch

Scenario: descriptor 声明 web 行形状
  Test: descriptor_declares_the_w0_row_shape
  假设 12 个骨架工件各自导出 descriptor
  当 解析时
  那么 name 为插件名、provide 为该工件服务集、inject 与附录 §9.1 行表逐字一致

Scenario: describe 回报首 provide
  Test: describe_reports_the_first_provided_service
  假设 调用 METHOD_DESCRIBE（0）
  当 dispatch 时
  那么 应答含 name/service（首 provide）/abiVersion，STATUS_OK

Scenario: 未知方法 fail-loud
  Test: unknown_methods_fail_loud
  假设 调用未声明方法号 99
  当 dispatch 时
  那么 返回 Err 且文本含 `unknown`，宿主映射 STATUS_FAILED

## Questions

None.
