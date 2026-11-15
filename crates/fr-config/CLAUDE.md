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
- `src/cond.rs` — 声明式条件子集，替代 dsh 的 `!!js` 标签（PRD 5）。
- `src/dump.rs` — 离线 dump：不启动插件，走同一条组合路径。
- `src/bundles/` — 四个入口（headless/tui/acp/sdk）的内置 `fr.patch.yml` 模板；profile 模板常量在 `src/stack.rs`。

## 数据流与状态机

- 读取顺序：入口默认 bundle（嵌入常量）→ 内置 bundles → profile 的 bundle 栈与其 patch → home patch → 命令行 overlay；同一 `id` 后者覆盖前者。
- 每个 patch 行归一化为 `{name, source, config, isolate}` 槽位；相对路径 `./`/`../` 在解析期锚定到补丁文件所在目录（词法归一，不解析符号链接）。
- `.env` 按层读取并合并，读错误跳层继续。

## 失败路径与不变量

- dougong loader 只接受整份 JSON 文档：分层/行覆盖/YAML 语义全部在 fr-config 重建，禁止把分层假设带进 loader。
- 第一方插件一律 `source.kind=dylib`；`builtin` 源在 fr 装配中从不使用。
- 未知 profile、坏 YAML、非法行名在组合期报错；工件缺失由 loader 的 failures 面暴露，不静默跳过。
- `.env` 解析方言与大小写规则逐字对齐 dsh（PRD 6.4）。

## 测试与合约

- `cargo test -p fr-config`（模块单测覆盖 stack/patch/source/env/dump）。
- dump 端到端：`cargo test -p fr --test dump_cli` 与 `fr dump-config`。
- 主合约：`task-req-fr-config-requirement.spec.md`（REQ-FR-CONFIG）。
