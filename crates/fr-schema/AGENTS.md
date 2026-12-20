# fr-schema（crates/fr-schema/）

插件配置 schema：一份声明同时派生校验与 JSON Schema 2020-12 投影。

## 形态与契约

- 形态：纯 rlib 支撑件（非插件）；宿主与各插件工件链接同一份声明。
- 注册表：`lookup` 按插件 slug 返回声明；宿主激活期不加载插件即可校验配置。
- 双侧校验：多数插件工件在激活期用同一 crate 再校验一次（PRD 6.3）；fr-tui 当前未依赖 fr-schema，仅装配侧校验。

## 关键文件

- `src/schema.rs` — 声明式描述树：`validate` 与 `to_json_schema` 同源。
- `src/registry.rs` — 第一方插件 config-schema 注册表入口（`lookup`/`table`/`build_table`、共享 property helper 与按域 `rows_*` 子模块）；`src/registry/rows_{agent,tools,runtime,web,misc}.rs` 按域定义行声明，`src/registry/tests*.rs` 为测试。
- `src/dump.rs` — `dump-config-schema`：对组合后的入口列表做 shape-only 校验与投影。
- `src/json_stream.rs` — `fr headless --json` 的八帧 schema 文档与校验器。

## 数据流与状态机

- 组合后的每个行配置 → `registry::lookup(slug)` → `validate` 逐键校验 → 失败行进入 compile failures 并被排除（不阻塞其余槽位）；仅必需槽位使装配失败。
- dump 路径：解析组合行 → 只按 shape 校验（不求值表达式、不挂载插件）→ 输出 JSON Schema。
- 激活路径：多数插件工件用同一 `Schema` 值复验行配置；fr-tui 例外（无 fr-schema 依赖，仅装配侧校验）。

## 失败路径与不变量

- `Schema::Union` 下钻时传播 `required`：必填键联合类型的成员不接受 `null`，与自身投影的 JSON Schema 语义一致（旧实现恒传 `false`，让 null 通过）。
- `json_stream::Decl::Integer` 用 `json_integer` 判定：JSON Schema 里 `1.0` 是整数、`1.5` 不是，必须与发布的 `"type": "integer"` 文档一致（单用 `as_i64` 会拒 `1.0`）。

- 声明是唯一真源：不得为校验与投影各写一份描述。
- 查无 schema 的插件名在 dump 中标注 `absent`，不得伪造 schema。
- 计划模式 `section` 曾经被错误钉为 fr-tools-builtin 顶层必填（幽灵必填）——此类跨 crate 假设必须有 crate 侧烘焙事实支撑。
- `json_stream` schema 是 fr 自有增补面（dsh 无对应工件），八帧形状一旦发布即兼容性契约。

## 测试与合约

- `cargo test -p fr-schema`。
- 交叉验证：`cargo test -p fr --test dump_cli`（dump 与组合路径一致）。
- 主合约：`task-req-fr-config-requirement.spec.md`（REQ-FR-CONFIG）；`json_stream` 同时受 headless 合约约束。
