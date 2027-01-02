# fr-settings（crates/fr-settings/）

settings 服务：装配行的设置面（W3-a 已交付，附录 v3 §8.4/§9.1 + PRD 19.2 条 48/49）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：settings。
- inject：无（fr-config 宿主库直链；附录行表的 "storage" 落地 = 链接 fr-config 而非服务注入）。
- listen：无。

## 关键文件

- `src/document.rs` — 文档引擎：AssemblySnapshot（按 `FR_PROFILE` 选入口 bundle + 其 extras + profile bundle 层合成，无 profile 时回落 web bundle，最后叠加 fr.patch.yml 用户层）、SettingsEngine（describe 视图 / 写入三法 / 乐观并发 / revision 计数）、merge_layers/apply_path_op/clone_json_shaped（dsh SettingsForms 逐函数对位）。
- `src/plugin_shell.rs` — dylib 壳：五方法分派、结构化错误体（`{error:{code,message,details}}`）、`settings/document-updated` emit、`settings/applied` emit（主行写入后携带新合成行配置 `{ns,name,value}`，fr 内部运行期配置缝，不转发 Web）、`openSettingsDocument`（DISPLAY/WAYLAND_DISPLAY 头部检测 fail-closed + `xdg-open` spawn 不等待）。
- `src/tests.rs` — REQ-FR-WEB-SETTINGS 场景钉测（快照投影/写入三法/冲突逐字文案/describe 幂等/键序钉测）。

## 数据流与状态机

- 读：describe → 快照合成行 × fr-schema registry 投影 JSON Schema；user 层 = fr.patch.yml 行 config（合成基行配对读取——单独 compose 用户层恒空，compose 只对 insert 行造新行）。
- 写：update/replace/mutate → 冲突校验（revision 锁内 check+apply 原子）→ `!!js` 文档保护 → 声明行 schema 校验（`merge_layers(row.base, next_section)`，违规 `settings/rejected` 且不落盘/bump/emit）→ 用户层行 config 整键替换（新行走根级 insert 组——compose 只 mint insert 行；组内行必须 id+name 双字段，name 取 snapshot.name_of）→ serde_yaml_ng 全文重写 → revision bump + bus emit `{ns, revision}`。
- 行值默认重启生效（条 48：fr 无 watcher/HMR）；revision 与事件进程内即时。行的**主行**（`compile_to_loader_doc` 取的首个同名行，fiber 实际配置）写入后额外发射 `settings/applied`，volatile 字段消费方据此热应用（`fr-worktree.retain-on-archive`、`fr-mcp-manager.servers`），其余字段仍待重启。
- `autoGenerate` 逐行取自 fr-schema registry 的 `auto_generate(plugin)`：`fr-auxiliary-model` / `fr-auxiliary-model-slot` 报 `false`（dsh `settings.configure({auto:false})` 的自定义页语义），其余行 `true`。

## 失败路径与不变量

- 未知方法 fail-loud；`settings/rejected` / `settings/conflict` / `gateway/bad-request` 结构化文档（code/message/details 逐字 dsh 文案）。
- 快照解析失败降级 empty（stderr 诊断）；写入面对 degraded 快照如实拒绝。
- fr-schema registry 查缺的行（fr-settings 自身、W3-W5 领域服务）不进 describe views（dsh absent 语义）。

## 测试与合约

- `cargo test -p fr-settings`（10 钉测）；合约：REQ-FR-WEB-SETTINGS（specs/generated/task-req-fr-web-w3a-settings.spec.md）。
- 消费方：fr-web-api `settings::dispatch`（五 descriptor 行 + 聚合派发认领 + interaction_table 等值钉测扩形）。
