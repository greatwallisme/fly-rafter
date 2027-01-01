# fr-config（crates/fr-config/）

分层装配配置：`fr.patch.yml` 解析、补丁行组合、编译为 dougong loader 文档，以及 `.env` 分层。

## 形态与契约

- 形态：纯 rlib 支撑件（非插件）；宿主与 dump 命令共用。
- 输入：内置入口默认 bundle → 内置 bundles → profile patch → home patch → overlays，自底向上。
- 输出：整份 dougong loader JSON 文档，交给 `dougong_loader::Reconciler` 收敛。

## 关键文件

- `src/stack.rs` — 分层文件装载栈（层序、相对路径锚定、profile 校验）。
- `src/patch.rs` — 补丁行与层组合：按 `id` 覆盖、根级 `insert`，对齐 dsh `applyEntryPatches`。
- `src/source.rs` — 工件解析：行名 → dylib/wasm 路径；从不产出 loader `builtin` 源。
- `src/env.rs` — `.env` 分层解析（dsh `loadLayeredEnv` 1:1）。
- `src/cond.rs` — 声明式条件子集，替代 dsh 的 `!!js` 标签（PRD 5）；含 `ctx.headlessStartup.additionalWritableRoots` 操作数（读 `EvalContext.headless_startup`，无 facts 为 null）。
- `src/startup.rs` — `headless_startup_facts(argv)` 保守扫描 `--add-dir`（重复/附加形式、跳过其他取值选项、`--` 停止；help/非法值/未知选项不回填），供 host 在编译 headless profile 前填充 `EvalContext`。
- `src/dump.rs` — 离线 dump：不启动插件，走同一条组合路径。
- `src/bundles/` — 五个入口（headless/tui/acp/sdk/web）的内置 `fr.patch.yml` 模板、web/TUI 预设附加层（`web/presets.yml`、`tui/presets.yml`）；profile 模板常量在 `src/stack.rs`。

## 数据流与状态机

- 读取顺序：入口默认 bundle（嵌入常量）→ 内置 bundles → profile 的 bundle 栈与其 patch → home patch → 命令行 overlay；同一 `id` 后者覆盖前者。home patch 即 settings 文档用户层：稀疏行 config 递归合并到基行（`merge_user_patch_configs`），其余 patch 层仍整段覆盖 config；boot 与 dump 同路径。
- 每个 patch 行归一化为 `{name, source, config, isolate}` 槽位；相对路径 `./`/`../` 在解析期锚定到补丁文件所在目录（词法归一，不解析符号链接）。
- `.env` 按层读取并合并，读错误跳层继续。

## 失败路径与不变量

- `!!js` 子集是「解析 AST → 惰性求值」两阶段：三元只求被选中分支、`??` 在 lhs 非 null 时跳过 rhs（JS 求值序），解析器有 64 层嵌套上限（超限报普通错误，绝不栈溢出 abort）。`==` 是 JS 抽象相等（`"8080" == 8080` 为 true），`===` 才是严格相等。
- patch 行的 `disabled` 与 `config` 一样接受 `!!js`（合约 `profile_context_boolean_with_negation` 要求），非布尔结果 fail-closed。
- `.env` 层：空键丢弃（空名无法写入进程环境），name/value 含 NUL 直接拒绝（OS 会静默截断值），非法 UTF-8 按 U+FFFD 替换后继续解析（与 node `readFileSync(...,'utf8')` 同形）。
- home 路径经词法折叠 `..`，使 `FR_HOME=.../x/..` 与折叠后的路径判等（否则 home 层被读两次、代理豁免失效）。
- boot 路径必须输出 `compose` 的组合警告（未命中 id / name 不匹配），否则用户补丁静默失效；`CompileStage.compose_warnings` 供测试断言。

- dougong loader 只接受整份 JSON 文档：分层/行覆盖/YAML 语义全部在 fr-config 重建，禁止把分层假设带进 loader。
- 第一方插件一律 `source.kind=dylib`；`builtin` 源在 fr 装配中从不使用。
- 未知 profile、坏 YAML、非法行名在组合期报错；工件缺失由 loader 的 failures 面暴露，不静默跳过。
- `.env` 解析方言与大小写规则逐字对齐 dsh（PRD 6.4）。

## 环境快照（M5）

- `src/process.rs`：`install_process_snapshot()` 由入口 `fr` 在 `main` 首行调用；`var`/`var_os`/`vars` 读取快照（未安装时回退实时进程环境，供单元测试与库消费者）。
- 插件/rlib 不得直接调用 `std::env::var*`；`FR_*` 环境事实见 `doc/prd.md` §5 环境适配总表与 `fr_config::process` 快照。

## 测试与合约

- `cargo test -p fr-config`（模块单测覆盖 stack/patch/source/env/dump）。
- dump 端到端：`cargo test -p fr --test dump_cli` 与 `fr dump-config`。
- 主合约：`task-req-fr-config-requirement.spec.md`（REQ-FR-CONFIG）。
