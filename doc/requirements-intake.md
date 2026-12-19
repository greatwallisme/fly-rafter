# Fly Rafter 候选需求块（KLL 导入前草稿）

| 项 | 值 |
|---|---|
| 来源 | doc/prd.md v1.0（2026-10-21 定稿） |
| 状态 | 已确认（2026-10-21，用户裁决 1A 2B）：20 块导入 KLL；REQ-FR-WEB 延后至 M5 详案附录定稿后补导入（草稿存 doc/requirements-deferred-web.md） |
| 用途 | `agent-spec requirements import --from doc/requirements-intake.md --out knowledge/requirements` 的唯一输入 |
| 图例 | 置信度记录于各块 Source Trace 条目；依赖为 REQ 块 id；场景用中文 DSL（解析器双语支持） |

<!-- agent-spec:requirement id=REQ-FR-CONFIG title="装配与配置系统" tags=config,assembly source=doc/prd.md -->
## Problem

dsh 依赖 cordis 原生分层补丁能力装配插件；dougong loader 只接受整份 JSON 文档，无分层、行覆盖、YAML 概念。fly-rafter 必须在 fr 层重建分层装配语义，同时保持 dougong reconcile 的幂等收敛与失败不阻塞语义。

## Requirements

- [REQ-FR-CONFIG-1] fr-config MUST 解析 fr.patch.yml 有序分层装配（自底向上：入口默认 bundle → profile bundle 栈 → profile patch → 家目录 patch → `--patch` 命令行补丁），合并语义 MUST 对齐 dsh `applyEntryPatches`（2026-10-22 Q1/Q2 裁决，vendor/include/src/index.ts:57-127）：行内 id/name 为匹配器，其余键**逐键覆盖**（config 整键替换不深合并；只携 disabled 的覆盖行仅翻转 disabled）；覆盖行未命中 id 或 name 不匹配 → 警告跳过（不致命、不进 failures）；行序 = 首次插入序；`insert` 行 MUST 向装配根插入新行（fr 不做 group 嵌套），后续层 MUST 能覆盖先前层插入的行。装载文件布局 MUST（2026-10-22 Q1/Q2/Q3 裁决，对齐 dsh app-boot profile.ts / profile-context.ts / index.ts）：profile = `<FR_HOME>/profiles/<name>/`，名字校验拒绝空名、含 `/` 或 `\`、`.`、`..`、`node_modules`；清单 `profile.yml` 的 `bundles:` 仅引用宿主内置命名 bundle，未知名 → skipped 警告非致命；profile patch = `<profile>/fr.patch.yml`（可选，缺文件 = 空层）；家目录 patch = `<FR_HOME>/fr.patch.yml`（可选，缺文件 = 空层）；`--patch` 为必需文件、缺文件报错终止；任何 patch 解析错误 fail-closed；已知入口名的 profile 首次使用自动初始化（清单 + 空白 patch 模板，绝不覆盖既有文件；fr 模板 bundles 为空列表——入口默认 bundle 恒在层 1，不重复挂载），未知名报错。patch 装载诊断文案 MUST 逐字对齐 dsh parsePatchList 族（2026-10-24 Q52A 裁决，app-boot index.ts:520-590 实证）：读失败 `fr: failed to read patches <path>: <原因>`（--patch 层 `fr: failed to read overlay <path>: <原因>`）、解析失败 `fr: failed to parse <label> <path>: <原因>`、非序列文档 `fr: <label> <path> must be a top-level YAML array of loader patch entries`、非映射行 `fr: <label> entry <N> in <path> must be a mapping (a loader patch entry)`（N 1-based；label：可选/家目录层与内嵌 bundle 资产 patches、--patch 层 overlay）；错误变体裸输出（Io/Profile/PatchParse 无 fr 包装前缀）；`--from-default-profile` 未伴随 profile 时 MUST fail-closed 拒绝装载（2026-10-24 Q51A 裁决：`--from-default-profile requires --profile`，dsh resolveBoot 在 CLI 层先行拒绝故 dsh 无此库态，文案为 fr 自有面）。清单与 profile 名诊断文案 MUST 逐字对齐 dsh（2026-10-24 Q53A 裁决，app-boot profile.ts:617/622/173/798 实证）：读失败 `fr: failed to read profile manifest <path>: <原因>`、非对象 `fr: profile manifest <path> must hold a JSON object`、非法名 `fr: invalid profile name "<name>"`（JSON.stringify 引号形）、未知 profile `fr: profile "<name>" does not exist`；:798 尾部补救命令后缀不移植（fr M1 无 plugin 命令，PRD 19.2 条 19）；清单解析错误文案系引擎自有（dsh V8 SyntaxError / fr YAML 解析器文案），同为裸抛结构不可字节对齐（同条）。
- [REQ-FR-CONFIG-2] fr-config MUST 将展开后的装配编译为 dougong loader JSON 文档（source.kind 仅 dylib/wasm：行 name 经产物解析规则映射——字面路径，或 `FR_PLUGIN_PATH` 各目录与安装库目录 `<prefix>/lib/fr/` 下按 slug（`-`→`_`）先查 `lib<slug>.so`（dylib）再查 `<slug>.wasm`（wasm），先命中定形态，未命中进入 failures；config 对象、isolate），经 `Reconciler::replace + apply` 幂等收敛；编译产物 MUST 为 dougong `Config::parse` 可接受的合法文档，且 MUST NOT 出现 builtin source。insert 行 name 为 `./`/`../` 开头的相对路径 MUST 在装载期锚定到所在补丁文件目录转绝对（2026-10-22 Q6 裁决，对齐 dsh anchorInsertedPluginNames index.ts:550-561，词法归一不做符号链接解析）；覆盖行 name 为匹配器 MUST NOT 锚定；无 `./`/`../` 前缀的含分隔符 name 保持字面路径。
- [REQ-FR-CONFIG-3] fr 的 config schema 以 fr-schema 声明式描述树为单一真源（2026-10-22 Q7 裁决，等价 dsh schemastery 校验+投影双重角色）：每插件 schema 为 fr-schema 描述符（受限子集，M1 面 = string/number/integer/boolean/object/array/dict；meta 注解仅 default 与 description；子集外声明不可构造——fail-closed），同一声明派生 `validate` 与 `to_json_schema`（JSON Schema 2020-12 关键词面，对齐 dsh ConfigJsonSchemaObject）。fr-config MUST 在装配期按插件 slug 查 fr-schema 注册表对每行 config 校验：查无 schema MUST 跳过该行校验（2026-10-22 Q9 裁决，对齐 dsh absent 标注；第三方字面路径工件宿主侧本无其 schema，不构成装载障碍）；有 schema 且单行校验失败进入 `Report::failures`，MUST NOT 阻塞其余槽位。插件工件 MUST 在激活体顶部以 fr-schema 链接副本对 config 再校验（双侧校验），激活期校验失败按插件装载失败 fail-closed。
- [REQ-FR-CONFIG-4] patch 行内条件表达式（`!!js` 标记或 `!!js ` 前缀字符串）MUST 限于受限声明式子集（2026-10-22 Q3A 勘误扩充）：`env.NAME ?? 默认值` 链、相等比较（`==`/`===`）、`platform === 'linux'|'macos'|'windows'` 与平台三元、裸 env 值读取、字面量、`profile-context` 布尔（dsh `ctx.get('profileContext')` 的 fr 等价物：入口/profile 上下文存在性，支持 `!` 取反）；MUST NOT 支持任意 JS 求值；子集外表达式（如 `getBuiltinModule` 类）MUST 求值失败 fail-closed（patch 文档整体拒绝，启动终止——对齐 dsh 用户层 patch 错误抛出语义）。
- [REQ-FR-CONFIG-5] fr MUST 提供 `fr dump-config` 与 `fr dump-config-schema`，内容由真实装配生成（文档即生成物）。`fr dump-config` MUST 输出合成装配树 YAML 文本、逐字节同型对齐 dsh `--dump-config`（2026-10-22 Q18-Q20 裁决，apps/cli/src/dump-config.ts + app-boot index.ts:635- 实证）：`# == <源文件>[, patched by <层>…]` 分隔注释按连续同源行分组；`!!js` 表达式逐字打印不求值；快照算法 = 层前缀各做单次 applyEntryPatches 同参展平（分层调用会让 group config 替换的子行被后续层命中，boot 不会）；整篇可再 parse 且等于同参启动挂载结果；层序 = bundle 层（label=包名）→ profile patch（label=路径，存在才入）→ 家目录 patch → `--patch` overlays（label=绝对路径）；错误三连 `fr: failed to read config` / `fr: failed to parse config` / `fr: config <path> must be a top-level YAML array of entries`。`fr dump-config-schema` MUST 输出 ConfigSchemaDump 等价物：`$schema` 2020-12 + `x-fr` 扩展键（Q18A，对齐 dsh `x-cordis`：{profile, complete, entries, diagnostics, patchSchema:'#/$defs/patchList'}）+ entry 五态 schema/partial/absent/unsupported/error + diagnostics 逐条 stderr（`fr: <level>: [<path>] <message>`（无 path 时 `fr: <level>: <message>`））+ complete 为假时退出码 1。三 dump 态互斥且拒收 app 位置参数；`--default-only`（Q19A，对齐 dsh `--dump-default-config`）为恢复诊断：仅 bundle 层、不读不解析 profile patch 与家目录 patch（坏 patch 文件亦可 dump）、不接受 `--patch`。`from-default-profile`（Q20A，对齐 dsh `--from-default-profile`）= 以出厂模板**替换**自定义 profile 后装载（区别于首用初始化绝不覆盖），dump 与 boot 共用；CLI 已随宿主切片落地（2026-10-23 Q30B）：子命令形态 `fr dump-config` / `fr dump-config-schema`；dsh 三旗标互斥在子命令形态结构性成立（文案不移植）；子命令自首个无法识别参数起整体视为 app 内参拒收（`error: config dumps take no app arguments, got <逐参数 JSON 串列>`，含 `-h`）；参数校验错误族逐字：`error: --profile <name> is required` / `error: --profile needs a name` / `error: select a profile only once` / `error: --patch needs a path` / `error: --from-default-profile needs a name`；`--default-only` 与 `--patch` 同给报 `error: --default-only prints the bundle layers and takes no --patch`；dump-config-schema stdout 恰单份 JSON 加换行、diagnostics 逐条 stderr、complete 假退出码 1；dump-config 致命错误（错误三连）以单行 stderr 诊断与退出码 1 终止；根调用 `-V/--version` 版本退出码 0、`-h/--help` 用法退出码 0、其余根调用用法错误退出码 1（fr 自有 launcher 面，M1 宿主全量时扩展入口模式）。
- [REQ-FR-CONFIG-6] fr MUST 提供关键默认值：默认模型 provider `deepseek-official`、model `deepseek-flash`；`FR_PERMISSION_MODE ?? workspace-write`（workspace root = 进程启动 cwd）；非 danger-full-access 时审批策略 `'ask'`；会话存储 `<FR_HOME>/sessions`、storages `<FR_HOME>/storages`；bash `timeout-ms` 60000；重复工具提醒阈值 [3, 5, 8]；`sample-over-cap-glob-results: false`；`allow-parallel-in-progress: true`。（会话标题默认族不冻结：会话标题生成面为 PRD 19.1 排除项，fr 不实现，2026-11-04 用户裁决 6A/决策 47。）
- [REQ-FR-CONFIG-7] fr 宿主二进制 MUST 仅含装配器、事件泵、入口分发三件事：事件泵驱动 tokio runtime，把入口信号（headless 任务 / TUI 按键 / ACP·SDK 协议帧）转发到对应入口插件监听器；按子命令装配对应入口 profile（headless/tui/acp/sdk/web）；宿主对 agent 循环零感知。FR_HOME 默认 `~/.fly-rafter`，家目录结构与 dsh `~/.dsh/` 同构（sessions/storages/profiles）。
- [REQ-FR-CONFIG-8] 插件仅 dylib 与 wasm 两形态（2026-10-22 用户裁决，废除 builtin），MUST 共用 dougong 五步契约（声明 → 激活 → 服务 → 监听 → 释放，跨边界经 descriptor + C-ABI 导出表表达）：全部第一方插件 MUST 为 C-ABI dylib 工件（cdylib、内核家族仅依赖 dougong-abi、代码镜像进程内永不卸载，换版本即重启进程）；wasm 组件（wasm32-wasip2）仅为第三方沙箱扩展（零能力 WASI：wasip2 guest 必然声明 wasi:io 导入而宿主挂载零能力 WasiCtx 的惰性定义，能力面为零、导入声明不为零；fuel/epoch/内存帽；经 WIT world `dougong:kernel/host` 交互；零能力 WASI 无网络与文件系统，第一方组件 MUST NOT 以 wasm 承载）。fr-config MUST 按信任边界校验每行：第一方插件名 MUST 解析为 dylib source（解析命中 wasm 产物即为违规），wasm 仅当产物为第三方 `.wasm`；违规行进入 failures；loader builtin 表 MUST NOT 出现在 fr 装配产物中。
- [REQ-FR-CONFIG-9] 第三方工具插件 MUST 经 Invoker 通道接入：跨边界契约 = 事件名 + JSON 载荷 schema + 方法号常量表（descriptor 声明 + 能力自检）；isolate 列 MUST 承载 realm（会话级装配在会话 realm 内放置同名插件，域内 provide 不外泄、注入先域内后回退全局默认）；`internal/update` waterfall 仅作热更新预留扩展点，本期 MUST NOT 暴露。

- [REQ-FR-CONFIG-10] 默认装配树 MUST 与 dsh base cordis.patch.yml 插件 id 集合同型（品牌映射后），并冻结 PRD 6.4 未记载默认值：agent-instructions maxBytes 65536、projection-cache 200 事件 5000ms、web searchProvider deepseek-official 与 fetchProvider http、repeat argumentsPreviewChars 500、tools 默认 native、storage-domain backend json（dsh cordis.patch.yml 各行）。
- [REQ-FR-CONFIG-11] 启动失败策略 MUST（对齐 dsh required-id 审计 [app-boot index.ts:944-961,1092-1114]）：仅 bootstrap 入口 Include 与必需插件 id 集（fr 对应 agent-loop 与当前子命令入口插件）激活失败时以 StartupError 拒启动（错误列出失败与等待清单）；其余插件失败一律单条警告、兄弟继续；注入服务缺失 → 插件 fiber 置 pending 容忍（其 id 属必需集则致命）；导入失败记录错误后不留实例、不中止装配；patch 未知 id 警告跳过永不致命；覆盖行语义 MUST 为按键覆盖（2026-10-22 Q1 勘误，对齐 dsh applyEntryPatches），patch 行内仅其余键作用于该行自身。
- [REQ-FR-CONFIG-12] patch 行内 env 缺省表达式 MUST 以受限子集（CONFIG-4）表达 dsh !!js 形态的对应语义：`env.FR_PERMISSION_MODE ?? workspace-write` 与 `danger-full-access` 的相等比较求值结果 MUST 与 dsh `process.env.DSH_PERMISSION_MODE ?? 'workspace-write'` 逐值一致（dsh cordis.patch.yml:246,262）。
- [REQ-FR-CONFIG-13] .env 分层 MUST（2026-10-22 用户裁决纳入，Q11A/Q12A/Q13A/Q14A 定稿；bootstrap 49 名全表以 PRD 6.4 为真源）：fr-config 启动期解析环境 = 继承进程 env > 项目 `.env`（自 cwd）> 家目录 `.env`（`<FR_HOME>/.env`）；两文件 MUST 先全部解析校验、后统一应用（任一层 bootstrap 违例则两文件均不应用）；`cwd == FR_HOME` 时家目录层 MUST NOT 重复读取；`.env` 中已设名 MUST NOT 覆盖更高层已存在的值（应用序 project → user，逐名仅在更高层未设时 materialize 进程 env）；bootstrap 专名在任何 `.env` 层拒绝（大小写不敏感）：49 个精确名 = dsh BOOTSTRAP_NAMES（app-boot index.ts:136-157）逐字（DEEPSEEK_BASE_URL 与 DEEPSEEK_SEARCH_BASE_URL 保留原名）+ 四前缀 FR_ / XDG_ / DYLD_ / BASH_FUNC_（DSH_ 品牌映射）；家目录层例外仅 HTTP_PROXY / HTTPS_PROXY / ALL_PROXY / NO_PROXY 四键（项目层设代理名仍拒绝）；bootstrap 违例 MUST 终止启动（fail-closed）；`.env` 读错误非 ENOENT = stderr 一行警告 + 该层按空层跳过（非致命）；ENOENT = 静默空层；机制为双轨 = materialize 进程 env（unsafe set_var 启动期单线程）+ 返回不可变环境快照（层序 process > project-env > user-env 的 get / get_from 逐名来源查询，消费方后续里程碑接线）；`.env` 解析语法 MUST 对齐 Node util.parseEnv 方言（自实现，以 Node 官方源码为钉测蓝本）；home 解析 = 显式 configured > `$FR_HOME`（trim 后空白视为未设）> `~/.fly-rafter`（~ 前缀展开后归一）；dsh 单层 loadEnv 变体仅测试夹具使用，fr 不实现（负向钉）
- [REQ-FR-CONFIG-14] `!!js` 方言解析与 dump 输出 MUST 结构感知（2026-10-22 Q25B 裁决）：字符串值内容中形如 `key: !!js v` 的文本（块标量、引号多行标量、普通多行标量）MUST 逐字装载，不翻转为单叹号、不作为表达式求值；识别值位（行首 `key: ` 或 `- ` 前缀后）的 `!!js` 照旧归一为表达式求值；识别位之外的结构值位（flow 式、异形键）MUST fail-closed 拒绝且错误含 `outside a recognized value position` 文案；`dump-config` 输出中字符串内容行形如 `key: !js v` MUST 保持单叹号逐字、真实 `!!js` 标签行照常打印 `!!js`，整篇再 parse 等于同参挂载结果（dump == boot 对任意字符串成立）
## Scenarios

Rule: REQ-FR-CONFIG-1 — 分层装配与按键覆盖

场景: 覆盖行仅翻转 disabled
  假设 覆盖行仅携带 id 与 disabled:true 且未携 config 或 name
  当 合并到已存在的同名 id 行时
  那么 输出中仅该行 disabled 变为 true，name 与 config 保持不变

场景: 覆盖行整键替换 config
  假设 覆盖行携带新 config 对象
  当 合并到已存在 id 行时
  那么 输出该行 config 整体替换为新对象（不深合并，旧键不保留）

场景: 覆盖行未命中 id 警告跳过
  假设 覆盖行的 id 在装配中不存在
  当 合并时
  那么 输出单条警告并跳过该行，不进 failures、不致命

场景: 覆盖行 name 不匹配警告跳过
  假设 覆盖行 id 命中但 name 与既有行不同
  当 合并时
  那么 输出单条警告并跳过该行，不致命

场景: 装配层次自底向上展开
  假设 入口默认、profile、家目录 patch 与 --patch 各定义了同一 id
  当 展开装配时
  那么 按入口默认 → profile → 家目录 patch → --patch 顺序覆盖，最终值来自最后一层

场景: insert 行向根插入并保持首插序
  假设 某 bundle 层以 insert 行插入两个新 id
  当 合并完成后
  那么 输出中新行按插入序追加于行列表尾，后续层可按 id 覆盖这些插入行

场景: profile 清单 bundle 栈按清单序叠加
  假设 profile.yml 的 bundles 列表为 [a, b] 且两者均为内置命名 bundle
  当 装载该 profile 时
  那么 bundle 层按清单序（先列者先应用）叠加于入口默认 bundle 之后、profile patch 之前

场景: profile 清单未知名 skipped 警告非致命
  假设 profile.yml bundles 引用了不存在的 bundle 名
  当 装载该 profile 时
  那么 输出中该名进入 skipped 列表并附原因，其余 bundle 照常装载，不致命

场景: profile 名校验拒绝非法名
  假设 profile 名为空、含 / 或 \、等于 . 或 ..、或为 node_modules
  当 解析 profile 引用时
  那么 拒绝并报错，不产生文件系统副作用，文案逐字 `fr: invalid profile name "<name>"`（对齐 dsh profile.ts:173，JSON.stringify 引号形）

场景: profile 模板首用自动初始化
  假设 FR_HOME/profiles/headless 目录不存在
  当 首次以 profile 名 headless 装载时
  那么 自动创建目录、profile.yml（bundles 为空列表）与空白 fr.patch.yml 模板，绝不覆盖既有文件

场景: 未知 profile 名报错
  假设 profile 名无内置模板且对应目录不存在
  当 装载该 profile 时
  那么 报错指明 profile 不存在并终止启动，文案逐字 `fr: profile "<name>" does not exist`（dsh profile.ts:798 前段；补救命令后缀不移植，PRD 19.2 条 19）

场景: profile 清单读失败与非对象文案逐字对齐
  假设 profile 清单文件不可读（如为目录）或解析结果非映射
  当 装载该 profile 时
  那么 分别以单行错误终止启动：`fr: failed to read profile manifest <path>: <原因>`、`fr: profile manifest <path> must hold a JSON object`（对齐 dsh readProfileManifest profile.ts:617/622）

场景: 可选 patch 缺文件为空层
  假设 profile patch 与家目录 patch 文件均不存在
  当 装载时
  那么 两处均按空层处理并返回空结果，不报错

场景: --patch 缺文件报错
  假设 --patch 给出的路径不存在
  当 装载 overlays 时
  那么 返回错误并终止启动

场景: patch 解析错误 fail-closed
  假设 任一层 patch 文件存在解析错误（行 schema 违例或子集外表达式）
  当 装载时
  那么 返回错误并终止启动，不产生部分装配产物

场景: 可选 patch 读失败文案逐字对齐
  假设 profile patch 或家目录 patch 路径存在但不可读（如为目录）
  当 装载时
  那么 以单行错误终止启动：`fr: failed to read patches <path>: <原因>`（对齐 dsh loadOptionalPatches index.ts:526）

场景: --patch 读失败文案逐字对齐
  假设 --patch 给出的路径不可读或不存在
  当 装载 overlays 时
  那么 以单行错误终止启动：`fr: failed to read overlay <path>: <原因>`（对齐 dsh loadOverlayPatches index.ts:545）

场景: patch 文档形态错误文案逐字对齐
  假设 patch 文档为非序列、YAML 语法错误或含非映射行
  当 装载时
  那么 分别以单行错误终止启动：`fr: <label> <path> must be a top-level YAML array of loader patch entries`、`fr: failed to parse <label> <path>: <原因>`、`fr: <label> entry <N> in <path> must be a mapping (a loader patch entry)`（label 按层 patches/overlay，对齐 dsh parsePatchList index.ts:582-589）

场景: from-default-profile 缺 profile 拒绝装载
  假设 装载调用给出 from-default-profile 模板但未选 profile
  当 装载时
  那么 fail-closed 拒绝：`--from-default-profile requires --profile`（2026-10-24 Q51A 裁决；dsh resolveBoot 在 CLI 层先拒，库层同拒为 fr 自有面）

Rule: REQ-FR-CONFIG-2 — 编译为 loader 文档

场景: 编译产物为合法 loader 文档
  假设 一次完整装配展开完成
  当 编译并执行 Reconciler::replace 加 apply 时
  那么 编译产物输出通过 dougong Config::parse，每行含 source/config/isolate

场景: insert 行相对路径锚定到补丁文件目录
  假设 某补丁文件以 insert 行插入 name 为 ./ext/libfoo.so 与 ../sib/bar.wasm 的插件
  当 装载该补丁层时
  那么 两个 name 锚定为该补丁文件目录下的绝对路径（../ 逐级上折），后续编译按字面路径解析

场景: 覆盖行 name 与无前缀相对 name 不锚定
  假设 覆盖行 name 为 ./matcher 或 insert 行 name 为 plugins/foo.so（无 ./ ../ 前缀）
  当 装载该补丁层时
  那么 输出两处 name 保持原样（匹配器不锚定；无前缀含分隔符 name 保持字面路径）

Rule: REQ-FR-CONFIG-3 — schema 校验不阻塞

场景: 单行 config 校验失败不阻塞其余槽位
  假设 某插件行的 config 违反其 ConfigSchema
  当 执行装配收敛时
  那么 输出中该行进入 failures，其余插件照常装载

场景: 查无 schema 的行跳过校验
  假设 某行插件名在 fr-schema 注册表中无声明（如第三方字面路径工件）
  当 执行装配收敛时
  那么 输出中该行 config 不校验、照常装载，不进 failures（dsh absent 语义）

场景: 同一声明派生校验与 JSON Schema 投影
  假设 fr-schema 描述符声明了候选枚举 string 字段与嵌套对象结构
  当 分别执行 validate 与 to_json_schema 时
  那么 两者出自同一声明：validate 返回错误拒绝枚举外与结构违例值，投影输出 2020-12 关键词面 JSON Schema

场景: 激活期链接副本再校验 fail-closed
  假设 插件工件激活体收到违反其 schema 的 config
  当 激活体顶部以 fr-schema 链接副本再校验时
  那么 校验失败返回错误并按插件装载失败 fail-closed，服务不激活

Rule: REQ-FR-CONFIG-4 — 受限条件子集

场景: 超出受限子集的条件表达式 fail-closed
  假设 patch 行使用任意 JS 表达式（如 getBuiltinModule 路径解析类）
  当 解析 fr.patch.yml 求值该表达式时
  那么 求值失败返回错误进 failures 并按启动失败策略处理

场景: env 默认链与相等比较逐值求值
  假设 patch 行含 env.FR_PERMISSION_MODE ?? workspace-write 与 danger-full-access 相等比较
  当 分别在 FR_PERMISSION_MODE 设为 danger-full-access、其他值与未设置下求值时
  那么 求值结果输出与 dsh 同名 env 表达式（含缺省回退）逐值一致

场景: 裸 env 值读取作为配置值
  假设 patch 行 config 值为裸 env.FR_TOOLS_MODE 表达式
  当 求值时
  那么 返回值为 env 存在时的字符串值，不存在时为 null

场景: profile-context 布尔门控
  假设 patch 行 disabled 为 profile-context 取反布尔（dsh !ctx.get('profileContext') 的 fr 等价物）
  当 分别在有与无入口 profile 上下文时求值
  那么 输出中有上下文时 disabled=false，无上下文时 disabled=true

场景: 平台三元按字面语义求值
  假设 patch 行含 linux 平台三元
  当 在不同平台断言下求值时
  那么 按平台真值选择分支，返回选中的分支值，无 JS 求值器介入

Rule: REQ-FR-CONFIG-5 — dump 命令即生成物

场景: dump 命令输出来自真实装配
  当 运行 fr dump-config 与 fr dump-config-schema 时
  那么 分别输出合成后插件树与全部插件 config schema

场景: dump 输出注释分层逐字同型
  假设 bundle、profile patch、家目录 patch 与 --patch 多层修改同一行并插入新行
  当 运行 fr dump-config 时
  那么 输出 YAML 文本中 # == 源文件[, patched by 层…] 分隔注释按连续同源行分组，!!js 表达式逐字未求值，整篇可再 parse 且等于同参启动挂载结果

场景: default-only 恢复诊断不读不解析用户层
  假设 profile 的 fr.patch.yml 含语法损坏内容且以 --default-only 调用
  当 运行 fr dump-config 时
  那么 仅输出 bundle 层，损坏文件未读未解析且不报错

场景: default-only 不接受 --patch
  假设 --default-only 与 --patch 同时给出
  当 解析调用时
  那么 返回错误终止

场景: x-fr 扩展键与 entry 五态
  假设 运行 fr dump-config-schema
  当 检查输出文档时
  那么 $schema 为 2020-12，含 x-fr 的 profile/complete/entries/diagnostics/patchSchema 五键，entry status 为五态之一

场景: complete 为假退出码 1
  假设 装配存在 error 态 entry
  当 运行 fr dump-config-schema 时
  那么 diagnostics 输出含该条且进程退出码为 1

场景: 注册表命中投影 configN
  假设 装配行 name 命中 fr-schema 注册表
  当 运行 fr dump-config-schema 时
  那么 该 entry status 为 schema 且 configRef 指向 $defs/configN，其 $defs 内容与同一声明的 to_json_schema 投影一致，且投影为 dsh 全脸（非必需位 type 并 'null'、必需位附加 not:{type:'null'}、根与嵌套值位 anyOf loaderExpression 包裹）

场景: 同名异 schema 投影分裂告警
  假设 同一插件名的两行经 schema_of 命中不同声明
  当 运行 fr dump-config-schema 时
  那么 输出 config0/config1 按发现序分裂，ambiguity 警告入 diagnostics，complete 为假

场景: 查无 schema 标注 absent
  假设 装配行 name 未命中 fr-schema 注册表
  当 运行 fr dump-config-schema 时
  那么 该 entry status 为 absent 且 configRef 为 #/$defs/unknownConfig

场景: from-default-profile 以出厂模板替换
  假设 自定义 profile 已存在且携带 from-default-profile 指向 headless
  当 数据面装载该 profile 时
  那么 出厂模板替换既有 profile 内容后装载（非首用初始化的绝不覆盖语义）

场景: dump 拒收 app 位置参数与未知旗标
  假设 dump 子命令调用携带位置参数或未知旗标（含 -h）
  当 解析参数时
  那么 stderr 输出 error: config dumps take no app arguments, got <逐参数 JSON 串列>，退出码 1，stdout 无输出

场景: dump 参数校验错误族
  假设 dump 子命令分别缺 --profile、--profile 为空值、--profile 重复、--patch 空值或 --from-default-profile 空值
  当 解析参数时
  那么 依次输出 error: --profile <name> is required、error: --profile needs a name、error: select a profile only once、error: --patch needs a path、error: --from-default-profile needs a name，均以退出码 1 终止

场景: dump-config-schema 流面分流
  假设 运行 fr dump-config-schema 且装配完整
  当 输出时
  那么 stdout 恰为单份 JSON 文档加一个换行，diagnostics 逐条 stderr（fr: <level>: [<path>] <message>，无 path 时无方括号段），退出码 0

场景: dump 致命错误单行诊断退出码 1
  假设 --patch 指向无法读取或无法解析的文件
  当 运行 fr dump-config 时
  那么 stderr 输出含对应错误三连文案的单行诊断，退出码 1，stdout 无输出

场景: dump 之外的根调用面
  假设 fr 以 -V/--version、-h/--help、无子命令或未知子命令调用
  当 解析根调用时
  那么 -V/--version 输出版本号退出码 0，-h/--help 输出用法退出码 0，其余以用法错误行退出码 1 拒绝

Rule: REQ-FR-CONFIG-6 — 关键默认值

场景: 未配置时关键默认值生效
  假设 全默认配置启动
  当 读取解析后的配置时
  那么 返回 provider 为 deepseek-official、model 为 deepseek-flash、权限模式为工作区写模式、bash timeout-ms 为 60000

场景: FR_PERMISSION_MODE 覆盖默认权限模式
  假设 FR_PERMISSION_MODE 为 read-only
  当 解析权限模式时
  那么 生效并返回 read-only 而非默认工作区写模式

Rule: REQ-FR-CONFIG-7 — 宿主三件事

场景: 宿主按子命令装配对应入口 profile
  假设 调用 fr headless
  当 装配时
  那么 装配 headless 入口 profile，宿主二进制不含 agent 循环实现

场景: 事件泵转发入口信号
  假设 headless 任务、TUI 按键或 ACP/SDK 协议帧到达
  当 事件泵运转时
  那么 信号被转发并出现在对应入口插件的监听器

Rule: REQ-FR-CONFIG-8 — 两形态与信任校验

场景: 第一方名解析为 wasm 被拒
  假设 patch 行 name 为 fr-session 且解析命中 <slug>.wasm 产物
  当 fr-config 信任边界校验时
  那么 输出中该行进入 failures 且不装载

场景: dylib 镜像永不卸载
  假设 已加载一个第三方 dylib 插件
  当 变更其补丁行并 reconcile 时
  那么 代码镜像保持驻留不卸载（文件句柄保持），换版本要求重启进程

场景: 第一方 dylib 工件缺失启动失败
  假设 patch 行 name 为 fr-session 且解析路径不存在对应 .so
  当 装配收敛时
  那么 输出中该行进入 failures 并按启动失败策略处理，其余槽不受影响

场景: 装配产物不含 builtin source
  假设 默认 headless 装配展开完成
  当 检查编译产物全部 source.kind 时
  那么 编译产物输出全部为 dylib，无任何 builtin 条目

Rule: REQ-FR-CONFIG-9 — Invoker 接入与 realm

场景: 会话 realm 域内解析不外泄
  假设 会话 realm 内放置了同名插件
  当 会话内 require 该服务时
  那么 选路返回域内实现，域内 provide 不外泄到全局默认

场景: 插件经 Invoker 通道接入
  当 插件（第一方 dylib 或第三方 wasm）跨边界提供服务时
  那么 经事件名加 JSON 载荷 schema 加方法号常量表的 Invoker 契约接入，调用返回约定应答，且 descriptor 声明与能力自检通过

Rule: REQ-FR-CONFIG-1 — profile 机制

场景: profile 选择与缩写
  假设 定义了名为 work 的 profile
  当 分别以 --profile work 与位置参数缩写 fr work 启动时
  两种方式装配出相同 profile bundle 栈

Rule: REQ-FR-CONFIG-6 — 默认值全表

场景: 全表默认值逐项生效
  假设 全默认配置启动
  当 逐项读取会话存储路径、重复工具提醒阈值、glob 与 todo 配置时
  那么 输出全部与 PRD 6.4 表一致

场景: dump-config 插件树与 dsh base patch 同型
  假设 默认装配导出 fr dump-config
  当 与 dsh packages/bundle/base/cordis.patch.yml 展开的插件树同型比对时
  那么 输出插件名集合与默认配置逐行同型（品牌键除外）

Rule: REQ-FR-CONFIG-1 — disabled 行语义

场景: disabled 行使插件不装载
  假设 后行将某 id 行置 disabled 为 true
  当 收敛时
  那么 该插件不装载且编译产物输出不含该行实例

Rule: REQ-FR-CONFIG-2 — dylib 与 wasm source 装载

场景: dylib 与 wasm source 行装载
  假设 装配分别包含第一方 dylib 行与第三方 wasm 行
  当 收敛时
  那么 两种 source 按各自形态装载，输出能力边界检查结果

Rule: REQ-FR-CONFIG-2 — isolate 变更与幂等

场景: isolate 变更触发 retire 加重插
  假设 某行的 isolate 列发生变化
  当 reconcile 时
  那么 输出中该插件先 retire 再重插，其余行不受影响

场景: 重复收敛产出 unchanged
  假设 同一文档连续两次收敛
  当 第二次收敛时
  那么 Report 输出仅含 unchanged，无 insert/update/retire

Rule: REQ-FR-CONFIG-10 — 默认装配树同型

场景: 装配树名单 diff
  假设 以默认装配导出 dump-config
  当 与冻结的 M1 默认装配名单比对时
  那么 id 集合输出一致且未记载默认值逐项命中；与 dsh base 全量集合的差集按 PRD 19.2 条 45 逐条登记

Rule: REQ-FR-CONFIG-6 — 默认值全表枚举（枚举生成）

场景: 默认值 provider
  假设 全默认配置启动
  当 读取 provider 时
那么 解析返回值 deepseek-official

场景: 默认值 model
  假设 全默认配置启动
  当 读取 model 时
那么 解析返回值 deepseek-flash

场景: 默认值 permission-mode
  假设 全默认配置启动
  当 读取 permission-mode 时
那么 解析返回默认权限模式值（PRD 6.4）

场景: 默认值 approval-policy
  假设 全默认配置启动
  当 读取 approval-policy 时
那么 解析返回值 ask

场景: 默认值 bash timeout-ms
  假设 全默认配置启动
  当 读取 bash timeout-ms 时
那么 解析返回值 60000

场景: 默认值 repeat-thresholds
  假设 全默认配置启动
  当 读取 repeat-thresholds 时
那么 解析返回值 [3,5,8]

场景: 默认值 argumentsPreviewChars
  假设 全默认配置启动
  当 读取 argumentsPreviewChars 时
那么 解析返回值 500

场景: 默认值 sample-over-cap-glob-results
  假设 全默认配置启动
  当 读取 sample-over-cap-glob-results 时
那么 解析返回值 false

场景: 默认值 allow-parallel-in-progress
  假设 全默认配置启动
  当 读取 allow-parallel-in-progress 时
那么 解析返回值 true

场景: 默认值 pruner threshold
  假设 全默认配置启动
  当 读取 pruner threshold 时
那么 解析返回值 8192

场景: 默认值 pruner head
  假设 全默认配置启动
  当 读取 pruner head 时
那么 解析返回值 4096

场景: 默认值 pruner tail
  假设 全默认配置启动
  当 读取 pruner tail 时
那么 解析返回值 1024

场景: 默认值 spill max-inline-tokens
  假设 全默认配置启动
  当 读取 spill max-inline-tokens 时
那么 解析返回值 12500

场景: 默认值 agent-instructions maxBytes
  假设 全默认配置启动
  当 读取 agent-instructions maxBytes 时
那么 解析返回值 65536

场景: 默认值 projection-cache
  假设 全默认配置启动
  当 读取 projection-cache 时
那么 解析返回值 200 事件 5000ms

场景: 默认值 web searchProvider
  假设 全默认配置启动
  当 读取 web searchProvider 时
那么 解析返回值 deepseek-official

场景: 默认值 web fetchProvider
  假设 全默认配置启动
  当 读取 web fetchProvider 时
那么 解析返回值 http

场景: 默认值 tool-web searchTimeoutMs
  假设 全默认配置启动
  当 读取 tool-web searchTimeoutMs 时
那么 解析返回值 60000

场景: 默认值 tools 默认 mode
  假设 全默认配置启动
  当 读取 tools 默认 mode 时
那么 解析返回值 native

场景: 默认值 storage-domain backend
  假设 全默认配置启动
  当 读取 storage-domain backend 时
那么 解析返回值 json

场景: 默认值 PTC execution-mode
  假设 全默认配置启动
  当 读取 PTC execution-mode 时
那么 解析返回值 per-call

场景: 默认值 PTC timeoutMs
  假设 全默认配置启动
  当 读取 PTC timeoutMs 时
那么 解析返回值 120000

场景: 默认值 PTC maxTimeoutMs
  假设 全默认配置启动
  当 读取 PTC maxTimeoutMs 时
那么 解析返回值 600000

场景: 默认值 PTC maxOutputBytes
  假设 全默认配置启动
  当 读取 PTC maxOutputBytes 时
那么 解析返回值 64MiB

场景: 默认值 PTC maxOldGenerationSizeMb
  假设 全默认配置启动
  当 读取 PTC maxOldGenerationSizeMb 时
那么 解析返回值 512

场景: 默认值 PTC maxMessageBytes
  假设 全默认配置启动
  当 读取 PTC maxMessageBytes 时
那么 解析返回值 128MiB

场景: 默认值 PTC maxPendingCalls
  假设 全默认配置启动
  当 读取 PTC maxPendingCalls 时
那么 解析返回值 128

场景: 默认值 PTC graceMs
  假设 全默认配置启动
  当 读取 PTC graceMs 时
那么 解析返回值 3000

场景: 默认值 max-parallel-sub-calls
  假设 全默认配置启动
  当 读取 max-parallel-sub-calls 时
那么 解析返回值 10

场景: 默认值 maxParallelToolCalls
  假设 全默认配置启动
  当 读取 maxParallelToolCalls 时
那么 解析返回值 10

场景: 默认值 ACP session-list-page-size
  假设 全默认配置启动
  当 读取 ACP session-list-page-size 时
那么 解析返回值 100

场景: 默认值 retry maxRetries
  假设 全默认配置启动
  当 读取 retry maxRetries 时
那么 解析返回值 5

场景: 默认值 retry backoff initial
  假设 全默认配置启动
  当 读取 retry backoff initial 时
那么 解析返回值 500ms

场景: 默认值 retry backoff max
  假设 全默认配置启动
  当 读取 retry backoff max 时
那么 解析返回值 10000ms

Rule: REQ-FR-CONFIG-6 — 插件 config 目录枚举（catalog 生成）

场景: config dsh-agent-loop maxParallelToolCalls 默认
  假设 插件 dsh-agent-loop 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxParallelToolCalls:Volatile<number>:-（省略用内置 DEFAULT 10）] 的默认值按目录行实现

场景: config dsh-agent-loop maxParallelToolCalls 约束
  假设 插件 dsh-agent-loop 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxParallelToolCalls:Volatile<number>:-（省略用内置 DEFAULT 10）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-agent-loop agents 默认
  假设 插件 dsh-agent-loop 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [agents:启动时创建/恢复的 agents] 的默认值按目录行实现

场景: config dsh-agent-loop agents 约束
  假设 插件 dsh-agent-loop 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [agents:启动时创建/恢复的 agents] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-agent-instructions projectRootMarkers 默认
  假设 插件 dsh-agent-instructions 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [projectRootMarkers:string[]（.git 等）] 的默认值按目录行实现

场景: config dsh-agent-instructions projectRootMarkers 约束
  假设 插件 dsh-agent-instructions 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [projectRootMarkers:string[]（.git 等）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-agent-instructions maxBytes 默认
  假设 插件 dsh-agent-instructions 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxBytes:number（非正/非有限禁用加载）] 的默认值按目录行实现

场景: config dsh-agent-instructions maxBytes 约束
  假设 插件 dsh-agent-instructions 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxBytes:number（非正/非有限禁用加载）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-agent-instructions maxSourceBytes 默认
  假设 插件 dsh-agent-instructions 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxSourceBytes:number（单文件上限超限忽略）] 的默认值按目录行实现

场景: config dsh-agent-instructions maxSourceBytes 约束
  假设 插件 dsh-agent-instructions 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxSourceBytes:number（单文件上限超限忽略）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-agent-tool-presentation / dsh-tools mode 默认
  假设 插件 dsh-agent-tool-presentation / dsh-tools 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [mode:'native'|'ptc':tools 默认 native；ptc 需 ctx.ptcRuntime 且语言有 SDK renderer 否则组装失败] 的默认值按目录行实现

场景: config dsh-agent-tool-presentation / dsh-tools mode 约束
  假设 插件 dsh-agent-tool-presentation / dsh-tools 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [mode:'native'|'ptc':tools 默认 native；ptc 需 ctx.ptcRuntime 且语言有 SDK renderer 否则组装失败] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-agent-tool-presentation / dsh-tools maxParallelSubCalls 默认
  假设 插件 dsh-agent-tool-presentation / dsh-tools 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxParallelSubCalls:10（正整数，1=串行）] 的默认值按目录行实现

场景: config dsh-agent-tool-presentation / dsh-tools maxParallelSubCalls 约束
  假设 插件 dsh-agent-tool-presentation / dsh-tools 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxParallelSubCalls:10（正整数，1=串行）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-attachment-local dshHome 默认
  假设 插件 dsh-attachment-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [dshHome:-($DSH_HOME→~/.dsh)] 的默认值按目录行实现

场景: config dsh-attachment-local dshHome 约束
  假设 插件 dsh-attachment-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [dshHome:-($DSH_HOME→~/.dsh)] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-attachment-local maxImageBytes 默认
  假设 插件 dsh-attachment-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxImageBytes:20MiB] 的默认值按目录行实现

场景: config dsh-attachment-local maxImageBytes 约束
  假设 插件 dsh-attachment-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxImageBytes:20MiB] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-attachment-local maxImagesPerMessage 默认
  假设 插件 dsh-attachment-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxImagesPerMessage:20] 的默认值按目录行实现

场景: config dsh-attachment-local maxImagesPerMessage 约束
  假设 插件 dsh-attachment-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxImagesPerMessage:20] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-attachment-local maxMessageImageBytes 默认
  假设 插件 dsh-attachment-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxMessageImageBytes:200MiB] 的默认值按目录行实现

场景: config dsh-attachment-local maxMessageImageBytes 约束
  假设 插件 dsh-attachment-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxMessageImageBytes:200MiB] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-attachment-local maxImagePixels 默认
  假设 插件 dsh-attachment-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxImagePixels:64000000] 的默认值按目录行实现

场景: config dsh-attachment-local maxImagePixels 约束
  假设 插件 dsh-attachment-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxImagePixels:64000000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-attachment-local maxImageDimension 默认
  假设 插件 dsh-attachment-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxImageDimension:8192px] 的默认值按目录行实现

场景: config dsh-attachment-local maxImageDimension 约束
  假设 插件 dsh-attachment-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxImageDimension:8192px] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-bash-local（执行器默认值真源） cwd 默认
  假设 插件 dsh-bash-local（执行器默认值真源） 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [cwd:Volatile:process.cwd()] 的默认值按目录行实现

场景: config dsh-bash-local（执行器默认值真源） cwd 约束
  假设 插件 dsh-bash-local（执行器默认值真源） 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [cwd:Volatile:process.cwd()] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-bash-local（执行器默认值真源） timeoutMs 默认
  假设 插件 dsh-bash-local（执行器默认值真源） 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [timeoutMs:Volatile:120000] 的默认值按目录行实现

场景: config dsh-bash-local（执行器默认值真源） timeoutMs 约束
  假设 插件 dsh-bash-local（执行器默认值真源） 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [timeoutMs:Volatile:120000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-bash-local（执行器默认值真源） maxTimeoutMs 默认
  假设 插件 dsh-bash-local（执行器默认值真源） 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxTimeoutMs:Volatile:600000] 的默认值按目录行实现

场景: config dsh-bash-local（执行器默认值真源） maxTimeoutMs 约束
  假设 插件 dsh-bash-local（执行器默认值真源） 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxTimeoutMs:Volatile:600000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-bash-local（执行器默认值真源） maxOutputBytes 默认
  假设 插件 dsh-bash-local（执行器默认值真源） 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxOutputBytes:Volatile:64000（溢出落临时文件）] 的默认值按目录行实现

场景: config dsh-bash-local（执行器默认值真源） maxOutputBytes 约束
  假设 插件 dsh-bash-local（执行器默认值真源） 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxOutputBytes:Volatile:64000（溢出落临时文件）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-compaction-basic auto 默认
  假设 插件 dsh-compaction-basic 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [auto:true] 的默认值按目录行实现

场景: config dsh-compaction-basic auto 约束
  假设 插件 dsh-compaction-basic 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [auto:true] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-compaction-basic thresholdRatio 默认
  假设 插件 dsh-compaction-basic 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [thresholdRatio:0.8] 的默认值按目录行实现

场景: config dsh-compaction-basic thresholdRatio 约束
  假设 插件 dsh-compaction-basic 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [thresholdRatio:0.8] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-compaction-basic headroomTokens 默认
  假设 插件 dsh-compaction-basic 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [headroomTokens:65536] 的默认值按目录行实现

场景: config dsh-compaction-basic headroomTokens 约束
  假设 插件 dsh-compaction-basic 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [headroomTokens:65536] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-compaction-basic retainRatio 默认
  假设 插件 dsh-compaction-basic 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [retainRatio:0.16（与 retainTokens 互斥）] 的默认值按目录行实现

场景: config dsh-compaction-basic retainRatio 约束
  假设 插件 dsh-compaction-basic 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [retainRatio:0.16（与 retainTokens 互斥）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-compaction-basic compactionRetries 默认
  假设 插件 dsh-compaction-basic 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [compactionRetries:1] 的默认值按目录行实现

场景: config dsh-compaction-basic compactionRetries 约束
  假设 插件 dsh-compaction-basic 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [compactionRetries:1] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-compaction-basic maxOverflowRetries 默认
  假设 插件 dsh-compaction-basic 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxOverflowRetries:1（0 禁恢复）] 的默认值按目录行实现

场景: config dsh-compaction-basic maxOverflowRetries 约束
  假设 插件 dsh-compaction-basic 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxOverflowRetries:1（0 禁恢复）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-compaction-tool-result-pruner thresholdChars 默认
  假设 插件 dsh-compaction-tool-result-pruner 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [thresholdChars:8192（Unicode 码点）] 的默认值按目录行实现

场景: config dsh-compaction-tool-result-pruner thresholdChars 约束
  假设 插件 dsh-compaction-tool-result-pruner 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [thresholdChars:8192（Unicode 码点）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-compaction-tool-result-pruner headChars 默认
  假设 插件 dsh-compaction-tool-result-pruner 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [headChars:4096] 的默认值按目录行实现

场景: config dsh-compaction-tool-result-pruner headChars 约束
  假设 插件 dsh-compaction-tool-result-pruner 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [headChars:4096] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-compaction-tool-result-pruner tailChars 默认
  假设 插件 dsh-compaction-tool-result-pruner 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [tailChars:1024] 的默认值按目录行实现

场景: config dsh-compaction-tool-result-pruner tailChars 约束
  假设 插件 dsh-compaction-tool-result-pruner 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [tailChars:1024] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-credentials-local watch 默认
  假设 插件 dsh-credentials-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [watch:true] 的默认值按目录行实现

场景: config dsh-credentials-local watch 约束
  假设 插件 dsh-credentials-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [watch:true] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-credentials-local debounceMs 默认
  假设 插件 dsh-credentials-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [debounceMs:100] 的默认值按目录行实现

场景: config dsh-credentials-local debounceMs 约束
  假设 插件 dsh-credentials-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [debounceMs:100] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-headless task 默认
  假设 插件 dsh-headless 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [task:-（省略来自 stdin）] 的默认值按目录行实现

场景: config dsh-headless task 约束
  假设 插件 dsh-headless 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [task:-（省略来自 stdin）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-headless sessionId 默认
  假设 插件 dsh-headless 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [sessionId:-（无存储会话则失败）] 的默认值按目录行实现

场景: config dsh-headless sessionId 约束
  假设 插件 dsh-headless 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [sessionId:-（无存储会话则失败）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-headless json 默认
  假设 插件 dsh-headless 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [json:false] 的默认值按目录行实现

场景: config dsh-headless json 约束
  假设 插件 dsh-headless 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [json:false] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-jobs-local maxConcurrentJobsPerOwner 默认
  假设 插件 dsh-jobs-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxConcurrentJobsPerOwner:10] 的默认值按目录行实现

场景: config dsh-jobs-local maxConcurrentJobsPerOwner 约束
  假设 插件 dsh-jobs-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxConcurrentJobsPerOwner:10] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-jobs-local retainBytes 默认
  假设 插件 dsh-jobs-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [retainBytes:262144] 的默认值按目录行实现

场景: config dsh-jobs-local retainBytes 约束
  假设 插件 dsh-jobs-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [retainBytes:262144] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-jobs-local settledRetainBytes 默认
  假设 插件 dsh-jobs-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [settledRetainBytes:16384] 的默认值按目录行实现

场景: config dsh-jobs-local settledRetainBytes 约束
  假设 插件 dsh-jobs-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [settledRetainBytes:16384] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-jobs-local pumpPollMs 默认
  假设 插件 dsh-jobs-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [pumpPollMs:150] 的默认值按目录行实现

场景: config dsh-jobs-local pumpPollMs 约束
  假设 插件 dsh-jobs-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [pumpPollMs:150] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-llm-deepseek-api-key apiKeyEnv 默认
  假设 插件 dsh-llm-deepseek-api-key 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [apiKeyEnv:Volatile:'DEEPSEEK_API_KEY'（每请求解析）] 的默认值按目录行实现

场景: config dsh-llm-deepseek-api-key apiKeyEnv 约束
  假设 插件 dsh-llm-deepseek-api-key 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [apiKeyEnv:Volatile:'DEEPSEEK_API_KEY'（每请求解析）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-llm-pi-ai providers 默认
  假设 插件 dsh-llm-pi-ai 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [providers:Volatile:Record（空=休眠）；per-provider apiKeyEnv/api/baseURL/models/compat/defaultContextWindow:262144/defaultMaxTokens:32768/defaultInput:['text']/headers/retryPolicy（normal 5 次）等] 的默认值按目录行实现

场景: config dsh-llm-pi-ai providers 约束
  假设 插件 dsh-llm-pi-ai 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [providers:Volatile:Record（空=休眠）；per-provider apiKeyEnv/api/baseURL/models/compat/defaultContextWindow:262144/defaultMaxTokens:32768/defaultInput:['text']/headers/retryPolicy（normal 5 次）等] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-lsp-stdio servers 默认
  假设 插件 dsh-lsp-stdio 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [servers:Record 非空] 的默认值按目录行实现

场景: config dsh-lsp-stdio servers 约束
  假设 插件 dsh-lsp-stdio 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [servers:Record 非空] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-mcp-client（stdio 与 streamable-http 两变体） serverName 默认
  假设 插件 dsh-mcp-client（stdio 与 streamable-http 两变体） 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [serverName:-（[A-Za-z0-9_-]{1,32} 且唯一，工具名 mcp__<server>__<raw>）] 的默认值按目录行实现

场景: config dsh-mcp-client（stdio 与 streamable-http 两变体） serverName 约束
  假设 插件 dsh-mcp-client（stdio 与 streamable-http 两变体） 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [serverName:-（[A-Za-z0-9_-]{1,32} 且唯一，工具名 mcp__<server>__<raw>）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-mcp-client（stdio 与 streamable-http 两变体） maxInstructionBytes 默认
  假设 插件 dsh-mcp-client（stdio 与 streamable-http 两变体） 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxInstructionBytes:32768] 的默认值按目录行实现

场景: config dsh-mcp-client（stdio 与 streamable-http 两变体） maxInstructionBytes 约束
  假设 插件 dsh-mcp-client（stdio 与 streamable-http 两变体） 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxInstructionBytes:32768] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-permission-presets presets 默认
  假设 插件 dsh-permission-presets 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [presets] 的默认值按目录行实现

场景: config dsh-permission-presets presets 约束
  假设 插件 dsh-permission-presets 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [presets] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-permission-presets defaultPreset 默认
  假设 插件 dsh-permission-presets 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [defaultPreset:Volatile] 的默认值按目录行实现

场景: config dsh-permission-presets defaultPreset 约束
  假设 插件 dsh-permission-presets 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [defaultPreset:Volatile] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-plan-mode section 默认
  假设 插件 dsh-plan-mode 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [section:string（plan 活动期渲染 plan:policy 段）] 的默认值按目录行实现

场景: config dsh-plan-mode section 约束
  假设 插件 dsh-plan-mode 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [section:string（plan 活动期渲染 plan:policy 段）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-ptc-runtime-node launch 默认
  假设 插件 dsh-ptc-runtime-node 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [launch:node-script|embedded] 的默认值按目录行实现

场景: config dsh-ptc-runtime-node launch 约束
  假设 插件 dsh-ptc-runtime-node 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [launch:node-script|embedded] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-ptc-runtime-node executionMode 默认
  假设 插件 dsh-ptc-runtime-node 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [executionMode:'per-call'|'persistent-in-memory' 默认 per-call] 的默认值按目录行实现

场景: config dsh-ptc-runtime-node executionMode 约束
  假设 插件 dsh-ptc-runtime-node 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [executionMode:'per-call'|'persistent-in-memory' 默认 per-call] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-repeat-tool-reminder thresholds 默认
  假设 插件 dsh-repeat-tool-reminder 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [thresholds:[3,5,8]] 的默认值按目录行实现

场景: config dsh-repeat-tool-reminder thresholds 约束
  假设 插件 dsh-repeat-tool-reminder 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [thresholds:[3,5,8]] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-repeat-tool-reminder argumentsPreviewChars 默认
  假设 插件 dsh-repeat-tool-reminder 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [argumentsPreviewChars:500] 的默认值按目录行实现

场景: config dsh-repeat-tool-reminder argumentsPreviewChars 约束
  假设 插件 dsh-repeat-tool-reminder 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [argumentsPreviewChars:500] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-sandbox-policy mode 默认
  假设 插件 dsh-sandbox-policy 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [mode:'read-only'（会话起始模式，DSH_PERMISSION_MODE/FR 覆盖）] 的默认值按目录行实现

场景: config dsh-sandbox-policy mode 约束
  假设 插件 dsh-sandbox-policy 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [mode:'read-only'（会话起始模式，DSH_PERMISSION_MODE/FR 覆盖）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-sandbox-policy workspaceRoot 默认
  假设 插件 dsh-sandbox-policy 已注册
  当 读取解析后配置时
那么 解析返回的工作目录配置行默认值按目录行实现（根取进程 cwd）

场景: config dsh-sandbox-policy workspaceRoot 约束
  假设 插件 dsh-sandbox-policy 已注册
  当 校验与生效时
那么 校验失败时返回错误，工作目录配置行的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-schedule deliveryHistoryDays 默认
  假设 插件 dsh-schedule 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [deliveryHistoryDays:30] 的默认值按目录行实现

场景: config dsh-schedule deliveryHistoryDays 约束
  假设 插件 dsh-schedule 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [deliveryHistoryDays:30] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-schedule deliveryHistoryRecords 默认
  假设 插件 dsh-schedule 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [deliveryHistoryRecords:200] 的默认值按目录行实现

场景: config dsh-schedule deliveryHistoryRecords 约束
  假设 插件 dsh-schedule 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [deliveryHistoryRecords:200] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-sdk-jsonrpc-server maxTokensAsSuccess 默认
  假设 插件 dsh-sdk-jsonrpc-server 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxTokensAsSuccess:-（默认 false）] 的默认值按目录行实现

场景: config dsh-sdk-jsonrpc-server maxTokensAsSuccess 约束
  假设 插件 dsh-sdk-jsonrpc-server 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxTokensAsSuccess:-（默认 false）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-session-persistence-jsonl root 默认
  假设 插件 dsh-session-persistence-jsonl 已注册
  当 读取解析后配置时
  那么 解析返回的配置行 [root] 的默认值按目录行实现

场景: config dsh-session-persistence-jsonl root 约束
  假设 插件 dsh-session-persistence-jsonl 已注册
  当 校验与生效时
  那么 校验失败时返回错误，配置行 [root] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-session-persistence-jsonl listConcurrency 默认
  假设 插件 dsh-session-persistence-jsonl 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [listConcurrency:3] 的默认值按目录行实现

场景: config dsh-session-persistence-jsonl listConcurrency 约束
  假设 插件 dsh-session-persistence-jsonl 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [listConcurrency:3] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-session-query-sqlite journalMode 默认
  假设 插件 dsh-session-query-sqlite 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [journalMode:'wal'] 的默认值按目录行实现

场景: config dsh-session-query-sqlite journalMode 约束
  假设 插件 dsh-session-query-sqlite 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [journalMode:'wal'] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-session-query-sqlite defaultLimit 默认
  假设 插件 dsh-session-query-sqlite 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [defaultLimit:20] 的默认值按目录行实现

场景: config dsh-session-query-sqlite defaultLimit 约束
  假设 插件 dsh-session-query-sqlite 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [defaultLimit:20] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-session-query-sqlite maxLimit 默认
  假设 插件 dsh-session-query-sqlite 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxLimit:100] 的默认值按目录行实现

场景: config dsh-session-query-sqlite maxLimit 约束
  假设 插件 dsh-session-query-sqlite 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxLimit:100] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-session-query-sqlite snippetChars 默认
  假设 插件 dsh-session-query-sqlite 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [snippetChars:240] 的默认值按目录行实现

场景: config dsh-session-query-sqlite snippetChars 约束
  假设 插件 dsh-session-query-sqlite 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [snippetChars:240] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-session-query-sqlite persistedReadConcurrency 默认
  假设 插件 dsh-session-query-sqlite 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [persistedReadConcurrency:4] 的默认值按目录行实现

场景: config dsh-session-query-sqlite persistedReadConcurrency 约束
  假设 插件 dsh-session-query-sqlite 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [persistedReadConcurrency:4] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-session-query-sqlite preparedSessionCacheSize 默认
  假设 插件 dsh-session-query-sqlite 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [preparedSessionCacheSize:5] 的默认值按目录行实现

场景: config dsh-session-query-sqlite preparedSessionCacheSize 约束
  假设 插件 dsh-session-query-sqlite 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [preparedSessionCacheSize:5] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-skill-filesystem providerName 默认
  假设 插件 dsh-skill-filesystem 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [providerName:'filesystem'] 的默认值按目录行实现

场景: config dsh-skill-filesystem providerName 约束
  假设 插件 dsh-skill-filesystem 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [providerName:'filesystem'] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-spill-local cleanupPeriodDays 默认
  假设 插件 dsh-spill-local 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [cleanupPeriodDays:30（0 禁清理）] 的默认值按目录行实现

场景: config dsh-spill-local cleanupPeriodDays 约束
  假设 插件 dsh-spill-local 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [cleanupPeriodDays:30（0 禁清理）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-spill-policy maxInlineTokens 默认
  假设 插件 dsh-spill-policy 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxInlineTokens:-（省略禁保留）] 的默认值按目录行实现

场景: config dsh-spill-policy maxInlineTokens 约束
  假设 插件 dsh-spill-policy 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxInlineTokens:-（省略禁保留）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-subagent maxActiveSubagents 默认
  假设 插件 dsh-subagent 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxActiveSubagents:Volatile:8] 的默认值按目录行实现

场景: config dsh-subagent maxActiveSubagents 约束
  假设 插件 dsh-subagent 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxActiveSubagents:Volatile:8] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-subagent maxDepth 默认
  假设 插件 dsh-subagent 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxDepth:Volatile:1] 的默认值按目录行实现

场景: config dsh-subagent maxDepth 约束
  假设 插件 dsh-subagent 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxDepth:Volatile:1] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-subagent-acp providerName 默认
  假设 插件 dsh-subagent-acp 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [providerName:'acp'] 的默认值按目录行实现

场景: config dsh-subagent-acp providerName 约束
  假设 插件 dsh-subagent-acp 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [providerName:'acp'] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-system-prompt includeHarnessIdentity 默认
  假设 插件 dsh-system-prompt 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [includeHarnessIdentity:true] 的默认值按目录行实现

场景: config dsh-system-prompt includeHarnessIdentity 约束
  假设 插件 dsh-system-prompt 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [includeHarnessIdentity:true] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-system-prompt includeRuntimeContext 默认
  假设 插件 dsh-system-prompt 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [includeRuntimeContext:true] 的默认值按目录行实现

场景: config dsh-system-prompt includeRuntimeContext 约束
  假设 插件 dsh-system-prompt 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [includeRuntimeContext:true] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-terminal-bash backendType 默认
  假设 插件 dsh-terminal-bash 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [backendType:'shell'] 的默认值按目录行实现

场景: config dsh-terminal-bash backendType 约束
  假设 插件 dsh-terminal-bash 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [backendType:'shell'] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-terminal-bash shellDialect 默认
  假设 插件 dsh-terminal-bash 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [shellDialect:'bash'] 的默认值按目录行实现

场景: config dsh-terminal-bash shellDialect 约束
  假设 插件 dsh-terminal-bash 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [shellDialect:'bash'] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-time-context refreshIntervalMs 默认
  假设 插件 dsh-time-context 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [refreshIntervalMs:600000（0=每合格 step 注入）] 的默认值按目录行实现

场景: config dsh-time-context refreshIntervalMs 约束
  假设 插件 dsh-time-context 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [refreshIntervalMs:600000（0=每合格 step 注入）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-ask-user mode 默认
  假设 插件 dsh-tool-ask-user 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [mode:'legacy'|'timed'（默认阻塞 legacy）] 的默认值按目录行实现

场景: config dsh-tool-ask-user mode 约束
  假设 插件 dsh-tool-ask-user 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [mode:'legacy'|'timed'（默认阻塞 legacy）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-ask-user timeout 默认
  假设 插件 dsh-tool-ask-user 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [timeout:120s] 的默认值按目录行实现

场景: config dsh-tool-ask-user timeout 约束
  假设 插件 dsh-tool-ask-user 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [timeout:120s] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-bash / dsh-tool-pwsh enableRunInBackground 默认
  假设 插件 dsh-tool-bash / dsh-tool-pwsh 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [enableRunInBackground:true] 的默认值按目录行实现

场景: config dsh-tool-bash / dsh-tool-pwsh enableRunInBackground 约束
  假设 插件 dsh-tool-bash / dsh-tool-pwsh 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [enableRunInBackground:true] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-bash / dsh-tool-pwsh promoteOnTimeout 默认
  假设 插件 dsh-tool-bash / dsh-tool-pwsh 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [promoteOnTimeout:true（超时转后台 job 不杀；仅后台可用时生效）] 的默认值按目录行实现

场景: config dsh-tool-bash / dsh-tool-pwsh promoteOnTimeout 约束
  假设 插件 dsh-tool-bash / dsh-tool-pwsh 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [promoteOnTimeout:true（超时转后台 job 不杀；仅后台可用时生效）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent backendType 默认
  假设 插件 dsh-tool-bash-persistent / dsh-tool-pwsh-persistent 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [backendType:'shell'] 的默认值按目录行实现

场景: config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent backendType 约束
  假设 插件 dsh-tool-bash-persistent / dsh-tool-pwsh-persistent 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [backendType:'shell'] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent timeoutMs 默认
  假设 插件 dsh-tool-bash-persistent / dsh-tool-pwsh-persistent 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [timeoutMs:300000] 的默认值按目录行实现

场景: config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent timeoutMs 约束
  假设 插件 dsh-tool-bash-persistent / dsh-tool-pwsh-persistent 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [timeoutMs:300000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent maxOutputChars 默认
  假设 插件 dsh-tool-bash-persistent / dsh-tool-pwsh-persistent 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxOutputChars:16000] 的默认值按目录行实现

场景: config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent maxOutputChars 约束
  假设 插件 dsh-tool-bash-persistent / dsh-tool-pwsh-persistent 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxOutputChars:16000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-fs-search sampleOverCapGlobResults 默认
  假设 插件 dsh-tool-fs-search 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [sampleOverCapGlobResults:必填] 的默认值按目录行实现

场景: config dsh-tool-fs-search sampleOverCapGlobResults 约束
  假设 插件 dsh-tool-fs-search 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [sampleOverCapGlobResults:必填] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-jobs waitTimeoutMs 默认
  假设 插件 dsh-tool-jobs 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [waitTimeoutMs:30s] 的默认值按目录行实现

场景: config dsh-tool-jobs waitTimeoutMs 约束
  假设 插件 dsh-tool-jobs 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [waitTimeoutMs:30s] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-jobs maxWaitTimeoutMs 默认
  假设 插件 dsh-tool-jobs 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxWaitTimeoutMs:10min] 的默认值按目录行实现

场景: config dsh-tool-jobs maxWaitTimeoutMs 约束
  假设 插件 dsh-tool-jobs 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxWaitTimeoutMs:10min] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-jobs completionDelivery 默认
  假设 插件 dsh-tool-jobs 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [completionDelivery:'wakeup'] 的默认值按目录行实现

场景: config dsh-tool-jobs completionDelivery 约束
  假设 插件 dsh-tool-jobs 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [completionDelivery:'wakeup'] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-lsp maxLocations 默认
  假设 插件 dsh-tool-lsp 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxLocations:100] 的默认值按目录行实现

场景: config dsh-tool-lsp maxLocations 约束
  假设 插件 dsh-tool-lsp 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxLocations:100] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-lsp maxResultChars 默认
  假设 插件 dsh-tool-lsp 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxResultChars:16000] 的默认值按目录行实现

场景: config dsh-tool-lsp maxResultChars 约束
  假设 插件 dsh-tool-lsp 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxResultChars:16000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-lsp timeoutMs 默认
  假设 插件 dsh-tool-lsp 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [timeoutMs:60000] 的默认值按目录行实现

场景: config dsh-tool-lsp timeoutMs 约束
  假设 插件 dsh-tool-lsp 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [timeoutMs:60000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-session-query maxSearchResults 默认
  假设 插件 dsh-tool-session-query 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxSearchResults:100] 的默认值按目录行实现

场景: config dsh-tool-session-query maxSearchResults 约束
  假设 插件 dsh-tool-session-query 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxSearchResults:100] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-session-query searchTimeoutMs 默认
  假设 插件 dsh-tool-session-query 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [searchTimeoutMs:30000] 的默认值按目录行实现

场景: config dsh-tool-session-query searchTimeoutMs 约束
  假设 插件 dsh-tool-session-query 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [searchTimeoutMs:30000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-str-replace-editor maxOutputChars 默认
  假设 插件 dsh-tool-str-replace-editor 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [maxOutputChars:16000] 的默认值按目录行实现

场景: config dsh-tool-str-replace-editor maxOutputChars 约束
  假设 插件 dsh-tool-str-replace-editor 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [maxOutputChars:16000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-subagent provider 默认
  假设 插件 dsh-tool-subagent 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [provider:必填] 的默认值按目录行实现

场景: config dsh-tool-subagent provider 约束
  假设 插件 dsh-tool-subagent 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [provider:必填] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-subagent toolName 默认
  假设 插件 dsh-tool-subagent 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [toolName:'subagent'（实例名互异）] 的默认值按目录行实现

场景: config dsh-tool-subagent toolName 约束
  假设 插件 dsh-tool-subagent 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [toolName:'subagent'（实例名互异）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-terminal enableRunInBackground 默认
  假设 插件 dsh-tool-terminal 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [enableRunInBackground:true] 的默认值按目录行实现

场景: config dsh-tool-terminal enableRunInBackground 约束
  假设 插件 dsh-tool-terminal 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [enableRunInBackground:true] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-todo allowParallelInProgress 默认
  假设 插件 dsh-tool-todo 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [allowParallelInProgress:必填部署选择（true=多 in_progress；false=恰一且多标拒绝）] 的默认值按目录行实现

场景: config dsh-tool-todo allowParallelInProgress 约束
  假设 插件 dsh-tool-todo 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [allowParallelInProgress:必填部署选择（true=多 in_progress；false=恰一且多标拒绝）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-web search 默认
  假设 插件 dsh-tool-web 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [search:true] 的默认值按目录行实现

场景: config dsh-tool-web search 约束
  假设 插件 dsh-tool-web 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [search:true] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-web fetch 默认
  假设 插件 dsh-tool-web 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [fetch:true] 的默认值按目录行实现

场景: config dsh-tool-web fetch 约束
  假设 插件 dsh-tool-web 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [fetch:true] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-web fetchTimeoutMs 默认
  假设 插件 dsh-tool-web 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [fetchTimeoutMs:30000] 的默认值按目录行实现

场景: config dsh-tool-web fetchTimeoutMs 约束
  假设 插件 dsh-tool-web 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [fetchTimeoutMs:30000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-web searchTimeoutMs 默认
  假设 插件 dsh-tool-web 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [searchTimeoutMs:30000] 的默认值按目录行实现

场景: config dsh-tool-web searchTimeoutMs 约束
  假设 插件 dsh-tool-web 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [searchTimeoutMs:30000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-tool-web fetchMaxOutputChars 默认
  假设 插件 dsh-tool-web 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [fetchMaxOutputChars:200000] 的默认值按目录行实现

场景: config dsh-tool-web fetchMaxOutputChars 约束
  假设 插件 dsh-tool-web 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [fetchMaxOutputChars:200000] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-web-deepseek-api / dsh-web-fetch-http count 默认
  假设 插件 dsh-web-deepseek-api / dsh-web-fetch-http 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [count:10（1..50）] 的默认值按目录行实现

场景: config dsh-web-deepseek-api / dsh-web-fetch-http count 约束
  假设 插件 dsh-web-deepseek-api / dsh-web-fetch-http 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [count:10（1..50）] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

场景: config dsh-web-deepseek-api / dsh-web-fetch-http sendOriginalQuestion 默认
  假设 插件 dsh-web-deepseek-api / dsh-web-fetch-http 已注册
  当 读取解析后配置时
那么 解析返回的配置行 [sendOriginalQuestion:true] 的默认值按目录行实现

场景: config dsh-web-deepseek-api / dsh-web-fetch-http sendOriginalQuestion 约束
  假设 插件 dsh-web-deepseek-api / dsh-web-fetch-http 已注册
  当 校验与生效时
那么 校验失败时返回错误，配置行 [sendOriginalQuestion:true] 的类型与约束生效；自有键 kebab-case 转换、wire 键保持原拼写

Rule: REQ-FR-CONFIG-11 — 启动失败策略

场景: 必需 id 失败拒启动与其余继续
  假设 agent-loop 激活失败、另一非必需工具插件同时失败
  当 启动结算时
  那么 以 StartupError 拒启动并列出失败与等待清单（含 agent-loop），而非必需者仅单条警告

场景: 缺注入服务 pending
  假设 某可选插件声明的注入服务未由任何插件提供
  当 装载时
  那么 输出中该插件 fiber 置 pending 容忍不中止装配；同情形发生在必需 id 上则致命

场景: 整行替换非键级合并
  假设 后层补丁行与前层同 id 但仅给出部分 config 键
  当 展开装配时
  那么 输出中该行整体以后层版本生效，前层同 id 行的其余 config 键不参与合并

场景: env 缺省表达式映射
  假设 FR_PERMISSION_MODE 分别设置与未设置
  当 求值受限子集的 env 缺省表达式时
  那么 结果输出与 dsh 同名 env 表达式（含缺省回退）逐值一致

Rule: REQ-FR-CONFIG-13 — .env 分层

场景: 三层优先序
  假设 同名变量同时出现在进程环境、项目 .env 与家目录 .env
  当 fr-config 启动解析时
  那么 解析输出进程 env 值胜出，其次项目 .env，最后家目录 .env

场景: 已设名不被覆盖
  假设 某变量已由进程环境设定且项目 .env 试图赋不同值
  当 解析 .env 时
  那么 项目 .env 的值被忽略、不替换既有值（输出保持进程值）

场景: bootstrap 专名拒绝与代理例外
  假设 项目 .env 试图设 FR_SESSIONS_ROOT 与 PATH，家目录 .env 试图设 HTTPS_PROXY
  当 解析各层时
  那么 前两者在任何 .env 层均返回错误拒绝（FR_ 前缀与 bootstrap 专名）；家目录层的 HTTPS_PROXY 依例外接受，项目层设代理四键仍返回错误拒绝
场景: 任一层违例两文件均不应用
  假设 项目 .env 含合法变量，家目录 .env 含 FR_ 前缀违例名
  当 启动解析分层环境时
  那么 启动终止并返回错误，且项目 .env 的合法值也不应用

场景: 读错误非 ENOENT 警告跳层
  假设 某 .env 路径存在但不可读（如为目录）
  当 解析该层时
  那么 stderr 输出一行警告，该层按空层跳过，启动继续

场景: 专名检查大小写不敏感
  假设 项目 .env 以小写 path= 设置变量
  当 bootstrap 校验时
  那么 该行返回错误拒绝，启动终止

场景: cwd 即家目录时家层不读
  假设 进程 cwd 与 FR_HOME 解析为同一路径
  当 启动解析分层环境时
  那么 家目录层不读取，仅项目层生效一次并输出结果

场景: materialize 与环境快照双轨
  假设 项目 .env 设未被进程环境定义的变量 X
  当 分层解析完成后
  那么 进程 env 可读到 X，且返回的快照按 process > project-env > user-env 层序提供逐名来源查询

场景: env 解析方言对齐 Node util.parseEnv
  假设 .env 含 # 注释行、单引号与双引号值、双引号内转义与跨行多行值
  当 解析该文件时
  那么 各形态结果输出与 Node util.parseEnv 方言逐值一致（键值去包裹、转义展开、多行保留）

Rule: REQ-FR-CONFIG-14 — `!!js` 结构感知保真

场景: 块标量字符串含 tag 形文本逐字装载
  测试: block_scalar_tag_shaped_text_mounts_verbatim
  假设 patch 行 config 含块标量字符串，其内容行形如 key: !!js v
  当 解析该 patch 文档时
  那么 读取返回的字符串值逐字为该文本内容，不翻转不求值

场景: 引号多行标量含 tag 形文本逐字装载
  测试: quoted_multiline_tag_shaped_text_mounts_verbatim
  假设 patch 行 config 含引号多行标量，其内容行形如 key: !!js v
  当 解析该 patch 文档时
  那么 读取返回的字符串值逐字为该文本内容，不翻转不求值

场景: 识别位外结构值位 fail-closed（flow 式）
  测试: flow_style_js_tag_is_rejected_fail_closed
  假设 !!js 出现在 flow 式映射值位
  当 解析 patch 文档时
  那么 整个文档被拒绝，错误含 outside a recognized value position 文案

场景: 异形键结构值位真实标签 fail-closed
  测试: exotic_structural_key_js_tag_fails_closed
  假设 异形键（含 `.` 等非常规字符的键）的结构值位携带真实 `!!js` 标签
  当 解析 patch 文档时
  那么 整个文档被拒绝，错误含 outside a recognized value position 文案

场景: dump 内容行单叹号 js 逐字且整篇再 parse 等于挂载
  测试: dump_content_js_shaped_lines_survive_round_trip
  假设 某行字符串值内容含形如 key: !js v 的行，且同树另有真实 !!js 表达式
  当 render_dump 输出时
  那么 内容行保持单叹号逐字，表达式行打印 !!js，输出经结构感知解析等于合成树

## Dependencies

None.

## Source Trace

- doc/prd.md#6.1: 装配 = 有序 bundle 栈；按键覆盖合并语义与装载文件布局（2026-10-22 Q1-Q5 勘误后）
- doc/prd.md#6.2: 编译产物为 dougong loader 文档；"分层、行覆盖、YAML 在 dougong 中一概不存在——它们全部是 fr-config 的职责"
- doc/prd.md#6.3: schema 真源为 fr-schema 声明式描述树（单一源派生 validate 与 to_json_schema；装配期查无 schema 跳过、失败进 failures 不阻塞；双侧校验）；fr dump-config / dump-config-schema
- doc/prd.md#6.4: 关键默认值表
- confidence: high（PRD 第 6 节字段级规格，dougong 事实已一手核实）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）
- dsh app-boot 装载栈（2026-10-22 Q1-Q5 裁决依据）：profile.ts:37-103,169-195,740-806；profile-context.ts:63-85；index.ts:520-593
- dsh .env 分层（2026-10-22 Q11-Q14 裁决依据）：app-boot src/index.ts:114-259（loadLayeredEnv:238-259 / readEnvLayer:193-225 / BOOTSTRAP_NAMES:136-157 / BOOTSTRAP_PREFIXES:160 / HOME_LAYER_PROXY_NAMES:169）；util/launch-environment/src/index.ts:16-137（快照 get/getFrom 信任序与 ctx 槽）；util/home-paths/src/index.ts:76-121（resolveRoot / resolveDshHome）
- doc/prd.md#19.1: 会话标题生成面排除（2026-11-04 用户裁决 6A，决策 47）——REQ-FR-CONFIG-6/CONFIG-10 标题默认句与 5 个标题默认值场景随排除撤除

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-CREDENTIALS title="凭证服务与本地存储" tags=credentials,config source=doc/prd.md -->
## Problem

模型供应商的 API key 等凭证需要托管存储：用户显式保存的凭证必须一致生效，环境变量与 `.env` 保留为回落链。dsh 以 `credentials` 服务（CredentialProvider 抽象）+ `credentials-local` 插件（`$DSH_HOME/.credentials.yaml` 文件后端）承载；fr 1:1 对齐。

## Requirements

- [REQ-FR-CREDENTIALS-1] fr-credentials MUST 是独立 rlib crate：CredentialRef（POSIX 标识符）与 CredentialKey（`<scope>/<id>` 两段）grammar、全部 wire DTO（ResolvedCredential/CredentialInfo/CredentialRecord 族/CredentialRecordInfo/CredentialRecordEntry）单源；`credentials` 服务常量与 `credentials/reference-updated`+`credentials/record-updated` 事件名落 fr-wire（事件逐字；方法号 fr 自有判例）。
- [REQ-FR-CREDENTIALS-2] fr-credentials-local MUST 是 dougong 插件（provide `credentials`）：`.credentials.yaml` version:1 布局（refs=POSIX 键非空串值、records=`<scope>/<id>` 键 api-key|grant 两 tag、未知顶层键保留并警告不解）；启动读=缺席即空店、无效即拒激活；0600 权限门（启动+每次写/重载前检查，违例拒启动并给 chmod 建议）；watch 热发布（外部编辑落盘 debounce 后重载、内容不变 no-op=自写抑制、重载失败 warn 保末次快照、ready reconcile）；写路径=跨进程 flock 锁（30s 等待）+锁内读-改-写+注释保留 YAML 编辑+原子写 0600/目录 0700+提交后发事件；modifyRecord wire 面=CAS 投影 {key,expected,next}（dsh 进程内回调不可上 wire，锁内比较替换保 read-decide-replace 语义）；dispose=拒新写+排干在途+关 watcher。
- [REQ-FR-CREDENTIALS-3] resolve 解析序 MUST：托管文件 > 继承进程环境 > 项目 `.env` > home `.env`（宿主注入插件 config 的 launch-environment 冻结快照键）；空值恒缺席；describe 不泄露值。
- [REQ-FR-CREDENTIALS-4] 消费者接线 MUST：fr-llm-deepseek/openai/anthropic 的 api-key 解析经 credentials 服务 resolve（ref=api-key-env 名），服务缺席回落现状环境直读；TUI bundle 挂 fr-credentials-local 行（无 UI 命令面，refs 手工编辑 YAML）。
- [REQ-FR-CREDENTIALS-5] pre-release flat 布局迁移 MUST NOT 实现（fr 无 flat 布局文档史；PRD 19.2 登记）。

## Scenarios

Rule: REQ-FR-CREDENTIALS-1 — 缝类型与 grammar

场景: CredentialRef 与 CredentialKey grammar 逐字
  假设 fr-credentials 类型面已装载
  当 校验 CredentialRef 或解析 CredentialKey 时
  那么 非 POSIX 标识符的 ref 返回错误被拒、非 `<scope>/<id>` 两段的 key 返回错误被拒，合法值通过

场景: wire DTO 序列化逐字
  假设 credentials 服务应答一次 resolve
  当 检查应答形状时
  那么 字段名与 dsh wire 拼写逐字一致（camelCase 键、source 取值域 file|env|project-env|user-env）

Rule: REQ-FR-CREDENTIALS-2 — 文档面与启动臂

场景: version 1 文档解析全臂
  假设 `.credentials.yaml` 分别呈现合法 version 1 文档、pre-release flat 文档、未知版本、未知顶层键、错误类型条目
  当 解析时
  那么 合法文档通过且未知顶层键入 ignoredKeys、flat 文档报 pre-release 拒绝文案、未知版本报版本拒绝、错误类型逐条拒

场景: 0600 权限门
  假设 文档带组或其它读权限位
  当 启动读或写前检查时
  那么 返回错误拒绝并给 `chmod 600` 建议文案

场景: 启动读三分支
  假设 文档分别缺席、合法、无效
  当 插件启动时
  那么 缺席即空店、合法即装载、无效即返回错误拒激活

场景: watch 热发布
  假设 watch 开启且外部编辑落盘超过 debounce 窗口
  当 重载完成时
  那么 变更 ref 输出 `credentials/reference-updated`、变更 record 输出 `credentials/record-updated`、内容不变 no-op、无效文档 warn 保末次快照

场景: 写路径锁内读改写与事件
 假设 对某 ref 执行 set/unset
  当 写提交后
  那么 文档注释与未触及条目格式保留、文件 0600 目录 0700、提交后发 `credentials/reference-updated`、空值 set 被拒（用 unset）

场景: modifyRecord CAS 投影
  假设 携带 expected 与 next 调用 modifyRecord
  当 锁内比较时
  那么 current 与 expected 一致才替换并返回 next，不一致返回冲突与 current（read-decide-replace 语义跨进程保持）

场景: dispose 排干
  假设 写操作在途
  当 插件 dispose 时
  那么 新写返回错误被拒、在途操作排干结算后 dispose 返回、watcher 关闭

Rule: REQ-FR-CREDENTIALS-3 — 解析序

场景: resolve 四层解析序
  假设 同一 ref 在托管文件、进程环境、项目 .env、home .env 分层呈现
  当 resolve 时
  那么 托管文件胜出；文件缺席时进程环境胜出；依此类推；全缺席返回未配置

场景: describe 不泄露值
  假设 某 ref 已配置
  当 describe 时
  那么 返回 configured/source/writable 且不携带值

Rule: REQ-FR-CREDENTIALS-4 — 消费者接线

场景: 三 provider api-key 解析经 store
  假设 credentials 服务已装配且托管文件存有某 api-key-env 名对应值
  当 fr-llm-deepseek/openai/anthropic 解析 api-key 时
  那么 经 credentials resolve 命中托管文件值；服务缺席时回落环境直读

场景: TUI bundle 挂行与无命令面
  假设 TUI bundle 装配
  当 检查 bundle 与命令面时
  那么 装配输出中 fr-credentials-local 行在册且 TUI 无凭证相关命令

## Dependencies

- REQ-FR-CONFIG
- REQ-FR-LLM

## Source Trace

- dsh packages/credentials/credentials/src/index.ts: CredentialProvider 服务面（resolve/describe/set/unset/记录族/事件）
- dsh packages/credentials/credentials-local/src/index.ts: 文件后端全行为（文档面/权限门/watch/写路径/dispose）
- confidence: high（源码级 1:1 对齐）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-SESSION title="会话系统（v4）" tags=session,persistence source=doc/prd.md -->
## Problem

dsh 的“协议即会话日志”原则要求：模型可见即已记录，每次 LLM 请求必须能从会话日志确定性重建。fly-rafter 需要完整的 v4 会话格式：追加式 JSONL+zstd、surface/replace-op、deriveMessages、fork、abort 补偿，字段与 dsh 逐字一致。

## Requirements

- [REQ-FR-SESSION-1] fr-session MUST 实现全部 durable SessionEvent 类型与字段，与 dsh `packages/core/session/src/types.ts` 判别联合逐字一致；公共字段 type/seq/time/data/ignorable?/surfaceOp?/sourceEventSeqs?；request/header 携带 EpochHeader（config + tools + adapterDefaults，reason: initial/resume/change/series，startsSeries?: true）；turn/end reason MUST 为七变体：completed / aborted{reason: user|parent|hook{reason}|disposed} / error{LlmFailure} / max-tokens / blocked / interrupted（crash 孤儿 turn 由 resume 追加关闭，loop 永不 live 发出）/ forked（仅 fork seed 携带）（2026-10-23 勘误 E1）；user/message 的 data MUST 为 UserMessage 直载（无 {turn,step,message} 包裹，其余四类 surface 事件均 {turn,step,…} 包裹，勘误 E2）。
- [REQ-FR-SESSION-2] fr-session MUST 只实现会话格式 v4；文件为 `session.v4.jsonl`（可选 zstd 压缩 `session.v4.jsonl.zstd`）；世代命名，永不改名或删除已发布文件；读到非 v4 文件 MUST 报明确错误；写路径 = 编码 → 校验 → 独占发布后继文件。
- [REQ-FR-SESSION-3] fr-session MUST 支持 surface 与 replace-op：压缩经 `{op:'replace', startSeq, endSeq}` 重写表面，新内容引用 sourceEventSeqs，旧内容永久留存于日志。
- [REQ-FR-SESSION-4] fr-session MUST 实现 deriveMessages：每次请求前从日志按 request/header 世代 + 表面 + 工具增删 developer/message 重建消息数组并冻结；`tool/ptc-dispatch*` 一律忽略；同输入两次重建 MUST 逐字节一致。
- [REQ-FR-SESSION-5] fr-session MUST 实现 session/fork：以 sourceEventSeqs 前缀派生新会话；fork 会话与子代理会话 MUST NOT 被 `--session-id`/`session/resume` 采纳。
- [REQ-FR-SESSION-6] abort 时 MUST 为未派发的工具调用补合成错误 `tool/result`，保证重放合法。
- [REQ-FR-SESSION-7] 重建时遇到未知必需事件 MUST 拒绝重建（ignorable: true 语义照搬 dsh）。
- [REQ-FR-SESSION-8] SessionHeader 逻辑头 MUST 为 version/id/createdAt/cwd?/parentSession?/isSeeded/origin/delegationDepth?/agentPreset?（cwd、parentSession、origin、delegationDepth、agentPreset 可选；delegationDepth 缺省即 0；origin 值只允许 'subagent'）；磁盘头 MUST 恰含六必需键 type/version/id/createdAt/isSeeded/delegationDepth；MUST NOT 定义或接受 seedLength 字段（dsh session/src/types.ts:95-131、session-persistence-jsonl/src/format.ts:84-96）。
- [REQ-FR-SESSION-9] 消息角色 System/Developer/User/Assistant/ToolResult MUST 均带 MessageSource 判别；ContentBlock MUST 为全集：text、reasoning、image、file、tool-call、tool-addition、tool-removal。
- [REQ-FR-SESSION-10] system prompt MUST 以 system/message 节点流存在于表面，支持 in-history 增量追加与 first-node 归一化两条路由；空渲染 MUST 清空活跃尾部 system 节点且 head 节点以 replace 落为空文本节点（head 亦占节点，dsh agent-loop/src/runtime-context.ts:104-110）。

- [REQ-FR-SESSION-11] 编码与发布不变量 MUST：种子信封仅六键、seq 从 0 连续；首发 wx 0600 fsync 后 link+unlink 独占发布（禁 rename）并逐级目录 fsync；append 失败 truncate 回滚；zstd 撕裂尾恢复完整记录；文件名世代与头 version 不一致报错（dsh session-persistence-jsonl/src/index.ts:1282-1461）。
- [REQ-FR-SESSION-12] surface 约束 MUST：仅 system/developer/user/assistant message 与 tool/result 五类入表面；replace 区间为表面节点双闭区间且必须早于当前 seq；sourceEventSeqs 非空、无重复、全部更小、必须覆盖全部被遮蔽节点、assistant 禁带；tool/result 替换只许改 content；node-0 只许 system/message 单节点重写（dsh surface.ts:50-56,290-507）。
- [REQ-FR-SESSION-13] abort 两级补偿 MUST：调度器跳过 = ABORTED_BEFORE_DISPATCH（AbortError）；步级恢复 = TOOL_NOT_STARTED / TOOL_OUTCOME_UNKNOWN（精确文案）；恢复 seq 从 last.seq+1 连续、time 复用最后真实事件（dsh repair.ts:15-197、tool-calls.ts:250-260）。
- [REQ-FR-SESSION-14] sourceEventSeqs 落盘 MUST 为折叠编码（连续 run 长度 3 以上折叠为 [start,end]），解码校验严格递增（dsh seq-ranges.ts:18-67）。
- [REQ-FR-SESSION-15] deriveMessages 投影 MUST：contentGeneration 变化时从该节点起整表重建，纯尾增长走增量投影；空 assistant（无内容块仅承载 max-tokens usage）MUST 投影为 null（dsh session/src/index.ts:984-1005、agent-loop/src/agent.ts:686-694）。
- [REQ-FR-SESSION-16] request/header canonical MUST：canonicalHeader 的 tools 为空时整体省略；tool schema 以 JSON.stringify 形态做顺序敏感比较；工具增删仅当 baseline 存在且名字集合有差才追加 developer/message，headerSeq 仅 additions>0 时携带（dsh agent-loop/src/agent.ts:635-665、request-header.ts:21-52）。
- [REQ-FR-SESSION-17] 继承切点 MUST 为最后一个 tagged session/end-seed 所在 seq：isSeeded 头必须携带继承事件数（cut），非 isSeeded 头 cut 必须为 0（dsh session-persistence-jsonl/src/format.ts:117-127）。
- [REQ-FR-SESSION-18] 事件词表 MUST 以激活期声明聚合（2026-10-23 Q34A）：fr-session 内核类型静态 + 各插件激活期声明其拥有的持久事件类型名，fr-session 聚合为读路径已知集（语义同 dsh KNOWN_SESSION_EVENT_TYPES，known-event-types.ts:22-85）；重复声明同类型 MUST 报装配错误（fail-closed）；descriptor 自由 JSON 扩展键 MUST NOT 作为声明通道（dougong 宿主 trait 不回透 descriptor）。
- [REQ-FR-SESSION-19] plugin 记录通道 MUST（2026-10-23 Q33A）：fr-session 提供 append-record 服务入口——ignorable:true 强制、类型名 `plugin:` 小写段语法校验（语法同 dsh types.ts:525）、data 丢失无损 JSON 校验；读回 API 等价 dsh pluginRecordOf；M1 无调用方，调用方约束入合约 Boundaries。
- [REQ-FR-SESSION-20] tools 投影 MUST（2026-10-23 Q36A 补遗，dsh tool-history.ts）：request/header 进 headers 表，reason==='series' 或 startsSeries 或同名工具定义变更（JSON.stringify 比较）即重置基线；developer/message 的 tool-addition 经 headerSeq 解析定义追加进 updates；快照 = {tools: 基线, updates: [{messageId, additions}]}；active≠available 时 legacy 回退 updates: []。
- [REQ-FR-SESSION-21] 写侧坐标正数 MUST（2026-10-24 裁决 B 案，19.2 条 17）：system/message 与 developer/message 的写侧 admission 对 turn 或 step 为 0 即拒（文案 `session event <type> turn must be positive` / `session event <type> step must be positive` 四条），镜像存储侧 positivity 门（dsh assertV4SystemMessageFields / assertV4DeveloperData developer 分支的读侧族）；turn/step 编号自 1 起；turn 链单调性不入写侧（读侧专属不变量）。
- [REQ-FR-SESSION-22] 写侧 system/message 保护头 MUST（2026-10-24 裁决 B 案，19.2 条 18）：surface 非空且保护头缺席时的 system/message 写入即拒，文案与存储侧逐字一致（`system/message requires a protected first surface head`）；空 surface 首插 system/message 建立保护头，单节点 system/message 重写转移保护头——写侧折叠状态与读侧 fold_surface 语义逐点一致，seed 重放同受检。
- [REQ-FR-SESSION-23] 投影缓存 MUST（2026-11-09 用户裁「新开功能切片」，dsh session-projection-cache 1:1）：fr-session-projections 激活的投影注册表按 (sessionId, key) 持有单元状态与 observedSeq（2026-11-12 用户裁方案 A 拆激活：投影面独立插件 fr-session-projections，环族清剿——fold 调用永不从 sp 持锁态发起；结构面见 REQ-FR-SESSION-PROJECTIONS）；fr-session-projection-cache 插件在 storage-domain 的 `session_projcache` 域（v7、表 `sessions`、per-record 布局）持久化每会话 checkpoint `{identity, rows: {key: {ver, seq, val}}}`；三个 mandatory 写点 = `session/created`、`turn/end`、`session/disposed`，其余事件按 `write-every-events`/`write-interval-ms`（默认 bundle 200/5000，kebab 键）节流；写失败 fail-soft（警告后自愈，不损事件路径）；读路径按身份（formatVersion/createdAt/cwd/isSeeded/inheritedEventCount）与 ver 匹配接受记录，不匹配即丢并回落全量冷读；coldSnapshot 从 checkpoint 水位补尾事件并回写；hydratePrepared 播种并在 malformed 时回退全量；cachedSnapshot/cachedPredecessorTitle 提供零 I/O listing 视图；缓存永不作为权威，不得产生错误值。
- [REQ-FR-SESSION-24] 会话标题生成面 MUST（2026-11-10 用户裁「session-title,session-title-llm 要实现」+批 2 定稿，dsh packages/session/{session-title,session-title-llm,session-title-first-prompt-llm} 1:1）：三 crate 布局=fr-session-title（服务插件，provide `session-title` 缝：get/rename/refresh/register 四法 seam 级全量、单槽 provider 注册、title/titleInput 两投影注册、session/event 监听与并发账 revision/pending/active、teardown drain）+ fr-session-title-llm（纯库：辅助标题 LLM 执行策略——route 解析（显式对→logged route→报错）、字节上限在 log/dispatch 之前抛、先 append `session/title-llm-request` 后流式、purpose=session-title、deadline 组合、迟到成功拒绝、finish 分类）+ fr-session-title-first-prompt-llm（provider 插件：automatic=first-prompt，五行系统提示逐字（脚本抽取）、target-words/target-cjk-characters 与五共享键全必填、EMPHASIS_WRAPPER 解析、只收 finish=stop、reasoning effort 取 efforts[0] 地板）；事件两 kind `session/title`+`session/title-llm-request` 经词表 declare 激活（v4 校验器已预留，fr-session 零改动）；config 三键 fallback-max-words/fallback-max-bytes/max-title-bytes 全必填+跨字段 fallback-max-bytes≤max-title-bytes 激活期再校验；装配=base/headless/tui 双行启用（session-title 5/40/80 + session-title-llm 挂 first-prompt provider 5/10/4096/4096/60000 含 dsh 注释行），sdk/acp 双行 disabled:true（dsh sdk-app/acp-app 同型）；触发=path 1 单路（合格用户消息→pending 调度+异步保底 fallback；provider 启动=request/header 晚于消息且 route 匹配；fork 不触发；user 钉住）；dsh onMainRequest（llm/stream 全局前置观测）不移植（其唯一实载面=all-prompts 中途修订，fr all-prompts 延后同 dsh 实验态口径）；服务四法不新增入口 rename wire 面（fr 无 session-controller/gateway，web M5 延后）；golden 对拍升级含标题行（22e fixture 重生成）。
## Scenarios

Rule: REQ-FR-SESSION-1 — v4 事件全集与 EpochHeader

场景: v4 会话写入与读取回环
  假设 一个含 turn/step/消息/工具事件的会话被持久化为 session.v4.jsonl
  当 读取该文件重建会话时
  那么 重放输出全部事件逐条还原，无丢失与变形

场景: request/header reason 枚举
  假设 同一会话经历新建、续用、配置变化与请求序列中段
  当 各情形生成 request/header 时
  那么 返回的 reason 分别为 initial、resume、change、series

场景: crash 孤儿 turn 的 interrupted 关闭
  假设 一份持久化日志的尾 turn 只有 turn/start 而无 turn/end（进程崩溃）
  当 resume 重建该会话时
  那么 日志中出现追加的合成 step/end（若 step 开）与 turn/end{kind: interrupted}，seq 连续、time 复用最后真实事件，且 loop 永不 live 发出 interrupted

场景: fork seed 的 forked 关闭
  假设 fork 边界落在源会话的开放 turn 内
  当 构造 fork seed 时
  那么 子会话日志中出现切点的 tagged session/end-seed，开放 turn 以 turn/end{kind: forked} 关闭，合成 tool/result 文案取 forked CLOSER_TEXT

场景: user/message 直载形态
  假设 一条 user/message 与一条 developer/message 事件落盘
  当 读取两事件的 data 字段时
  那么 日志输出中 user/message 的 data 即 UserMessage 本体（无 {turn,step,message} 包裹），developer/message 的 data 为 {turn,step,message,headerSeq?}

Rule: REQ-FR-SESSION-2 — v4 文件与写路径

场景: 非 v4 文件被拒绝
  假设 存在一个 version 不等于 4 的会话文件
  当 尝试加载时
  那么 返回明确错误且不产生任何写入

场景: zstd 压缩回环
  假设 启用 zstd 压缩
  当 写出并重新加载 session.v4.jsonl.zstd 时
  那么 输出事件序列逐条一致

场景: 写路径校验失败不发布后继文件
  假设 写路径中编码或校验失败
  当 走写路径时
  那么 不产生后继文件且已发布文件保持不变

Rule: REQ-FR-SESSION-3 — surface 与 replace-op

场景: replace-op 后源事件永久留存
  假设 压缩以 op 为 replace、startSeq 与 endSeq 界定的区间结算
  当 重放读取该区间时
  那么 输出区间内原事件全部留存，表面显示引用 sourceEventSeqs 的新内容

Rule: REQ-FR-SESSION-4 — deriveMessages 确定性

场景: deriveMessages 两次重建逐字节一致
  假设 同一份会话日志
  当 两次执行 deriveMessages 时
  那么 冻结请求输出逐字节一致

场景: ptc-dispatch 子调用不进请求
  假设 日志含 tool/ptc-dispatch-start 与 tool/ptc-dispatch 事件
  当 deriveMessages 重建时
  那么 重建结果输出不含任何子调用消息

Rule: REQ-FR-SESSION-5 — fork 与续用拒绝

场景: fork 会话拒绝被续用
  假设 存在一个由 session/fork 派生的会话
  当 以 --session-id 采纳该会话时
  那么 拒绝并报明确错误

Rule: REQ-FR-SESSION-6 — abort 补偿

场景: abort 补合成 tool/result
  假设 流中断时存在未派发的工具调用
  当 abort 结算时
  那么 每个未派发调用补一条合成错误 tool/result，重放合法

Rule: REQ-FR-SESSION-7 — 未知必需事件拒绝

场景: 未知必需事件拒绝重建
  假设 日志被注入一个非 ignorable 的未知 type 事件
  当 重建时
  那么 拒绝并报明确错误

Rule: REQ-FR-SESSION-8 — SessionHeader 字段

场景: SessionHeader 逻辑九字段与磁盘六必需键
  假设 新建一个会话
  当 写出 v4 文件时
  那么 首行头恰含六必需键 type/version/id/createdAt/isSeeded/delegationDepth，逻辑头九字段齐备且 origin 仅接受 'subagent'

场景: 携带 seedLength 的头被拒绝
  假设 一个 v4 头含未知字段 seedLength
  当 加载或重建时
  那么 拒绝并报明确错误

Rule: REQ-FR-SESSION-9 — 角色与 ContentBlock

场景: 五角色与七种 ContentBlock 往返无损
  假设 会话含 System/Developer/User/Assistant/ToolResult 五种角色与 text/reasoning/image/file/tool-call/tool-addition/tool-removal 七种 block
  当 写出并重载时
  那么 输出角色判别与 block 类型逐条还原

Rule: REQ-FR-SESSION-10 — system surface 路由

场景: in-history 增量追加
  假设 同一请求世代内提示词增量变化
  当 提交 surface 时
  那么 请求输出以 in-history 增量追加节点，不重写既有节点

场景: 世代更替走 first-node 归一化
  假设 请求世代更替
  当 提交 surface 时
  那么 请求输出中 system 节点按 first-node 归一化路由重写首节点

场景: 空渲染清空活跃尾部
  假设 system prompt 渲染结果为空
  当 提交 surface 时
  那么 请求输出中活跃尾部 system 节点被清空且 head 节点以 replace 落为空文本节点

Rule: REQ-FR-SESSION-1 — 扩展事件与 end-seed 回环

场景: 扩展事件与 end-seed 参与回环
  假设 会话含 approval 扩展事件、tool/ptc 扩展事件与 session/end-seed
  当 写出并重载时
  那么 重放输出全部事件逐条还原

Rule: REQ-FR-SESSION-11 — 编码与发布不变量

场景: 独占发布与回滚
  假设 新会话首发与一次 append 失败
  当 观察发布路径时
  那么 首发走临时文件加 link 独占发布且逐级目录 fsync，append 失败时文件 truncate 回滚无半行

场景: 文件名世代与头版本不一致报错
  假设 磁盘文件名为 v4 但头内 version 为 5
  当 加载时
  那么 返回错误并拒绝

Rule: REQ-FR-SESSION-12 — surface 硬约束

场景: 非法 replace 被拒
  假设 replace 的 sourceEventSeqs 遗漏某个被遮蔽节点或 assistant 消息携带它
  当 提交时
  那么 校验失败返回错误并拒绝落盘

场景: tool/result 替换越权
  假设 对某 tool/result 的 replace 同时改动 content 以外字段
  当 提交时
  那么 返回错误拒绝

Rule: REQ-FR-SESSION-13 — 两级补偿精确形态

场景: 两级补偿错误码与文案
  假设 一次 abort 同时产生调度器跳过与步级未启动调用
  当 恢复落盘时
  那么 前者为 ABORTED_BEFORE_DISPATCH 加 AbortError，后者为 TOOL_NOT_STARTED 或 TOOL_OUTCOME_UNKNOWN 精确文案，seq 连续且 time 复用最后真实事件

Rule: REQ-FR-SESSION-14 — 序列折叠编码

场景: 折叠编码回环
  假设 sourceEventSeqs 含长度 3 以上的连续段
  当 落盘并读回时
  那么 磁盘文件为折叠区间而内存还原为展开序列

Rule: REQ-FR-SESSION-1 — 事件全集枚举（枚举生成）

场景: 事件 turn/start 触发
  假设 会话运行中满足条件：开启 turn 时
  当 结算时
那么 会话日志中出现 turn/start 事件且字段与 dsh types.ts 逐字一致

场景: 事件 turn/start 表面归属
  假设 事件 turn/start 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 turn/start 回环
  假设 含 turn/start 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 turn/end 触发
  假设 会话运行中满足条件：turn 结束时携带 reason 枚举
  当 结算时
那么 会话日志中出现 turn/end 事件且字段与 dsh types.ts 逐字一致

场景: 事件 turn/end 表面归属
  假设 事件 turn/end 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 turn/end 回环
  假设 含 turn/end 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 step/start 触发
  假设 会话运行中满足条件：step 开启时
  当 结算时
那么 会话日志中出现 step/start 事件且字段与 dsh types.ts 逐字一致

场景: 事件 step/start 表面归属
  假设 事件 step/start 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 step/start 回环
  假设 含 step/start 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 step/end 触发
  假设 会话运行中满足条件：step 收尾时
  当 结算时
那么 会话日志中出现 step/end 事件且字段与 dsh types.ts 逐字一致

场景: 事件 step/end 表面归属
  假设 事件 step/end 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 step/end 回环
  假设 含 step/end 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 user/message 触发
  假设 会话运行中满足条件：用户输入提交时
  当 结算时
那么 会话日志中出现 user/message 事件且字段与 dsh types.ts 逐字一致

场景: 事件 user/message 表面归属
  假设 事件 user/message 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 user/message 回环
  假设 含 user/message 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 developer/message 触发
  假设 会话运行中满足条件：工具增删声明时
  当 结算时
那么 会话日志中出现 developer/message 事件且字段与 dsh types.ts 逐字一致

场景: 事件 developer/message 表面归属
  假设 事件 developer/message 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 developer/message 回环
  假设 含 developer/message 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 system/message 触发
  假设 会话运行中满足条件：系统提示词入表面时
  当 结算时
那么 会话日志中出现 system/message 事件且字段与 dsh types.ts 逐字一致

场景: 事件 system/message 表面归属
  假设 事件 system/message 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 system/message 回环
  假设 含 system/message 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 assistant/message 触发
  假设 会话运行中满足条件：成功结算时内嵌完整 stream
  当 结算时
那么 会话日志中出现 assistant/message 事件且字段与 dsh types.ts 逐字一致

场景: 事件 assistant/message 表面归属
  假设 事件 assistant/message 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 assistant/message 回环
  假设 含 assistant/message 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 assistant/attempt 触发
  假设 会话运行中满足条件：失败尝试时且不进模型历史
  当 结算时
那么 会话日志中出现 assistant/attempt 事件且字段与 dsh types.ts 逐字一致

场景: 事件 assistant/attempt 表面归属
  假设 事件 assistant/attempt 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 assistant/attempt 回环
  假设 含 assistant/attempt 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 tool/call 触发
  假设 会话运行中满足条件：派发前追加且参数原始未解析
  当 结算时
那么 会话日志中出现 tool/call 事件且字段与 dsh types.ts 逐字一致

场景: 事件 tool/call 表面归属
  假设 事件 tool/call 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 tool/call 回环
  假设 含 tool/call 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 tool/result 触发
  假设 会话运行中满足条件：finalize 后按模型序提交且 cite callSeq
  当 结算时
那么 会话日志中出现 tool/result 事件且字段与 dsh types.ts 逐字一致

场景: 事件 tool/result 表面归属
  假设 事件 tool/result 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 tool/result 回环
  假设 含 tool/result 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 request/header 触发
  假设 会话运行中满足条件：世代判定满足时
  当 结算时
那么 会话日志中出现 request/header 事件且字段与 dsh types.ts 逐字一致

场景: 事件 request/header 表面归属
  假设 事件 request/header 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 request/header 回环
  假设 含 request/header 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 request/context 触发
  假设 会话运行中满足条件：四字段变化时
  当 结算时
那么 会话日志中出现 request/context 事件且字段与 dsh types.ts 逐字一致

场景: 事件 request/context 表面归属
  假设 事件 request/context 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 request/context 回环
  假设 含 request/context 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 session/end-seed 触发
  假设 会话运行中满足条件：继承标记时
  当 结算时
那么 会话日志中出现 session/end-seed 事件且字段与 dsh types.ts 逐字一致

场景: 事件 session/end-seed 表面归属
  假设 事件 session/end-seed 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 session/end-seed 回环
  假设 含 session/end-seed 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 approval/policy 触发
  假设 会话运行中满足条件：策略切换时且 log-only
  当 结算时
那么 会话日志中出现 approval/policy 事件且字段与 dsh types.ts 逐字一致

场景: 事件 approval/policy 表面归属
  假设 事件 approval/policy 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 approval/policy 回环
  假设 含 approval/policy 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 approval/asked 触发
  假设 会话运行中满足条件：ask 发起时与 decided 配对
  当 结算时
那么 会话日志中出现 approval/asked 事件且字段与 dsh types.ts 逐字一致

场景: 事件 approval/asked 表面归属
  假设 事件 approval/asked 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 approval/asked 回环
  假设 含 approval/asked 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 approval/decided 触发
  假设 会话运行中满足条件：应答结算时
  当 结算时
那么 会话日志中出现 approval/decided 事件且字段与 dsh types.ts 逐字一致

场景: 事件 approval/decided 表面归属
  假设 事件 approval/decided 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 approval/decided 回环
  假设 含 approval/decided 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 tool/ptc-dispatch-start 触发
  假设 会话运行中满足条件：子调用获得槽位时
  当 结算时
那么 会话日志中出现 tool/ptc-dispatch-start 事件且字段与 dsh types.ts 逐字一致

场景: 事件 tool/ptc-dispatch-start 表面归属
  假设 事件 tool/ptc-dispatch-start 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 tool/ptc-dispatch-start 回环
  假设 含 tool/ptc-dispatch-start 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

场景: 事件 tool/ptc-dispatch 触发
  假设 会话运行中满足条件：子调用结算时配对
  当 结算时
那么 会话日志中出现 tool/ptc-dispatch 事件且字段与 dsh types.ts 逐字一致

场景: 事件 tool/ptc-dispatch 表面归属
  假设 事件 tool/ptc-dispatch 落盘
  当 重放分类时
那么 判定结果输出为 入表面 或 log-only

场景: 事件 tool/ptc-dispatch 回环
  假设 含 tool/ptc-dispatch 的会话持久化
  当 写出并重载时
那么 重放输出事件逐字节还原

Rule: REQ-FR-SESSION-15 — 投影细则

场景: contentGeneration 变化触发整表重建
  假设 某表面节点的 contentGeneration 发生变化
  当 deriveMessages 重建时
  那么 投影输出从该节点起整表重建而非尾增量投影

场景: 表面尾增长走增量投影
  假设 仅在日志尾部追加了新表面节点
  当 deriveMessages 重建时
  那么 投影输出复用上次结果仅增量追加新节点

场景: 空 assistant 投影为 null
  假设 某 assistant 消息无内容块仅承载 max-tokens usage
  当 deriveMessages 投影时
  那么 投影输出该 assistant 为 null

Rule: REQ-FR-SESSION-16 — canonical header 细则

场景: canonicalHeader 空 tools 省略
  假设 世代内工具集合为空
  当 生成 canonicalHeader 时
  那么 请求输出中 tools 字段整体省略

场景: tool schema 比较顺序敏感
  假设 两个同名工具的 schema JSON 键序不同
  当 headerEquals 比较时
  那么 判定返回不相等且 reason 升级为 change

场景: 工具增删 developer 声明门控
  假设 工具集合相对 baseline 的名字集合无差异
  当 结算新请求世代时
  那么 日志中不出现 developer/message 且 headerSeq 不携带；有名字集合差且 baseline 存在时日志中出现 developer/message，headerSeq 仅 additions>0 时携带

Rule: REQ-FR-SESSION-11 — 撕裂与世代发布

场景: zstd 撕裂尾恢复
  假设 session.v4.jsonl.zstd 尾部记录被截断
  当 加载时
  那么 文件读取丢弃不完整尾记录、完整记录全部还原且会话可继续追加

场景: 后继世代 EEXIST 逐字节比对
  假设 发布后继世代时目标文件名已存在
  当 link 返回已存在时
  那么 与已有文件逐字节比对：一致则采纳，不一致则报错拒绝

Rule: REQ-FR-SESSION-12 — node-0 保护

场景: node-0 重写白名单
  假设 对 node-0 的 replace 携带非 system/message 类型的单节点
  当 提交时
  那么 返回错误拒绝；仅 system/message 单节点重写被接受

Rule: REQ-FR-SESSION-17 — end-seed 切点

场景: 继承切点取最后一个 tagged end-seed
  假设 会话含多个 session/end-seed 事件
  当 计算继承切点时
  那么 返回切点为最后一个 tagged session/end-seed 所在 seq 且 isSeeded 头携带该继承事件数

Rule: REQ-FR-SESSION-18 — 激活期声明事件词表

场景: 激活期声明聚合为读路径已知集
  假设 fr-approval 在激活期声明 approval/asked、approval/decided、approval/policy
  当 fr-session 聚合词表并读取含这些类型的日志时
  那么 输出全部类型按已知事件逐条重建，与内核静态类型并集一致

场景: 重复声明同类型装配失败
  假设 两个插件在各自激活期声明了同一持久事件类型名
  当 装配进行到第二个声明时
  那么 报装配错误终止启动（fail-closed），词表不含冲突类型

Rule: REQ-FR-SESSION-19 — plugin 记录通道

场景: plugin 记录写入读取回环
  假设 插件经 append-record 入口写入类型 plugin:example/state 的记录
  当 读取该日志重建会话时
  那么 记录以 ignorable:true 保留跳过、不进模型表面，读回 API 返回原样 data

场景: 非 plugin: 语法类型拒绝
  假设 append-record 收到类型名 example/state（无 plugin: 前缀）
  当 通道校验该类型名时
  那么 返回错误拒绝写入且日志不变（fail-closed）

Rule: REQ-FR-SESSION-20 — tools 投影

场景: series 重置基线弃 prefix reuse
  假设 会话先落 baseline header 与若干 tool-addition updates，随后落 reason 为 series 的 header 且某同名工具定义已变更
  当 tools 投影消费该 header 时
  那么 输出基线重置为该 header 的 tools、updates 清空、declared 表重建

场景: tool-addition 经 headerSeq 解析进 updates
  假设 developer/message 携带 tool-addition 且 headerSeq 指向既有 request/header
  当 tools 投影消费该事件时
  那么 输出 additions 从该 header 解析定义并追加进 updates，快照为 {tools: 基线, updates}

Rule: REQ-FR-SESSION-21 — 写侧坐标正数

场景: system/message turn 0 写侧即拒
  假设 活会话将追加 data.turn 为 0 的 system/message
  当 append 提交该事件时
  那么 写侧返回错误（session event system/message turn must be positive），事件不入日志

场景: developer/message step 0 写侧即拒
  假设 活会话将追加 data.step 为 0 的 developer/message
  当 append 提交该事件时
  那么 写侧返回错误（session event developer/message step must be positive），事件不入日志

场景: 正坐标 step 消息照常接受
  假设 活会话将追加 turn 与 step 均为正的 system/message 与 developer/message
  当 append 依次提交这些事件时
  那么 写侧接受并在日志中出现折叠结果

Rule: REQ-FR-SESSION-22 — 写侧保护头

场景: 非保护头上的 system/message 写侧即拒
  假设 活会话 surface 首节点为 user/message（保护头缺席）且 surface 非空
  当 append 提交 system/message 时
  那么 写侧返回错误（system/message requires a protected first surface head），事件不入日志

场景: 空 surface 首插 system/message 建保护头
  假设 活会话 surface 为空
  当 append 提交 system/message 时
  那么 写侧接受且输出中该节点成为保护头

场景: 保护头经单节点重写转移
  假设 保护头在位且新 system/message 以 replace 恰好只覆盖保护头节点
  当 append 提交该替换时
  那么 写侧接受且输出中保护头转移为新节点

Rule: REQ-FR-SESSION-23 — 投影缓存持久化

场景: turn/end 写 checkpoint
  假设 活会话已注册投影单元并提交 turn/end
  当 缓存收到该事件时
  那么 立即持久化该会话全部已注册单元 checkpoint 为文件行，行含 ver/seq/val

场景: 创建与销毁写 checkpoint
  假设 会话创建与销毁两个 mandatory 点到达
  当 缓存处理这些事件时
  那么 创建时写入 seed 派生切点，销毁时写入最终切点

场景: 事件数阈值触发写
  假设 自上次写入后累计事件数达到 write-every-events
  当 下一事件到达时
  那么 文件侧触发一次 durable checkpoint 写

场景: 时间间隔触发写
  假设 自首次脏事件后达到 write-interval-ms 且未达数量阈值
  当 定时器到期时
  那么 文件侧触发一次 durable checkpoint 写

场景: 写失败 fail-soft 自愈
  假设 一次 durable 写返回失败
  当 该写失败被报告时
  那么 只输出警告，事件路径不受影响，下一次写成功

场景: 身份不匹配丢弃记录
  假设 存储记录的 formatVersion/createdAt/cwd/isSeeded/inheritedEventCount 与当前会话不一致
  当 读取该记录时
  那么 文件读取时该记录被丢弃并按无缓存冷读

场景: 状态版本不匹配丢弃记录
  假设 记录行的 ver 与当前注册单元 stateVersion 不一致
  当 读取该行时
  那么 文件读取时该行被丢弃，单元全量重折

场景: 冷读从 checkpoint 补尾并回写
  假设 冷读会话时存在身份匹配的 checkpoint
  当 执行 coldSnapshot 时
  那么 只对 checkpoint 水位之后的事件应用折叠，并把刷新后的 checkpoint 回写文件

场景: hydration 播种与回退
  假设 已准备会话持有身份匹配的 checkpoint
  当 hydratePrepared 播种该记录时
  那么 返回该记录状态；记录 malformed 时回退全量日志折叠

场景: listing 最低水位视图
  假设 记录的多个单元行水位不同且部分行版本不匹配
  当 读取 listing 视图时
  那么 只返回版本匹配的 wire 行，asOfSeq 取所服务行的最低水位

场景: 跨会话 checkpoint 隔离
  假设 两个会话各自注册同一投影键并产生不同状态
  当 分别 checkpoint 与读取时
  那么 两会话的记录与状态输出互不串扰

Rule: REQ-FR-SESSION-24 — 会话标题生成面

场景: 首条合格消息触发 fallback 标题
  假设 会话收到首条 source.kind=user 且归一化非空的文本消息
  当 服务收到该 user/message 事件且尚无标题时
  那么 日志中出现异步保底导出的 fallback 标题（首 N 词再截字节帽）与 session/title（source=fallback，messageSeqs=[首条 seq]）

场景: 归一化剥离控制序列并截断
  假设 标题文本含 OSC/CSI/ESC/C0C1/方向控制字符
  当 服务归一化该文本时
  那么 标题输出剥离全部控制序列、折叠空白为单空格、UTF-8 码点安全截断到 max-title-bytes 并 trimEnd

场景: fallback 词数与字节双帽
  假设 首条消息文本超过 fallbackMaxWords 或 fallbackMaxBytes
  当 服务导出 fallback 时
  那么 标题输出先取前 fallback-max-words 个空白词再截 fallback-max-bytes 字节，两帽取更严者

场景: rename 钉住标题
  假设 会话已有自动标题或尚无标题
  当 调 rename 写入合法文本时
  那么 日志中出现 supersede 在途自动生成与 source=user 的 session/title（messageSeqs=[]），此后自动生成停止调度

场景: rename 空归一化拒绝
  假设 rename 收到归一化为空的输入（纯控制字符/空白）
  当 校验该输入时
  那么 拒绝并返回标题无效错误（SessionTitleInvalidError 语义）

场景: refresh 解钉
  假设 有 standing user 钉且 refresh 到达
  当 无 provider 时 refresh
  那么 标题输出同步重导 fallback 覆盖用户钉；有 provider 时 supersede 后按 logged route 启动一次生成

场景: provider 启动双门
  假设 pending 在册
  当 request/header 事件晚于该消息且 route 与主请求一致时
  那么 启动 provider 生成并在日志中出现生成请求；header 不晚于消息的事件序不启动

场景: fork 不触发
  假设 会话由 fork 创建（parentSession 存在）
  当 首条合格用户消息到达时
  那么 不调度 provider 生成，仅输出 fallback 标题

场景: supersession 中止在途生成
  假设 provider 生成在途且新合格消息到达（或 rename/refresh 竞入）
  当 服务 supersede 时
  那么 在途工作被中止（revision++），陈旧结果的四重校验（注册/revision/活跃槽/会话身份）返回错误拒绝提交

场景: provider 单槽注册
  假设 已有一个 provider 在册且未开始 disposal
  当 第二个 provider 尝试注册时
  那么 拒绝并报已注册错误；首个 disposal 开始后允许新注册，closing provider 的迟到结果永不提交

场景: provider 结果校验拒绝畸形
  假设 provider 返回畸形结果（title 非串/空、messageSeqs 空/无序/越快照）
  当 服务校验该结果时
  那么 返回错误拒绝提交并保持既有标题不变

场景: 持久化往返 fold 最新胜
  假设 会话日志含多个 session/title 事件
  当 折叠该日志时
  那么 返回最新事件快照（title/messageSeqs/source/eventSeq/updatedAt）

场景: titleInput 有界聚合
  假设 会话累计大量合格用户消息
  当 折叠 titleInput 投影时
  那么 状态输出保持 {first, count, lastSeq} 有界聚合，不随日志长度增长

场景: 字节上限在日志与派发之前抛
  假设 provider 准备的输入超过 max-input-bytes
  当 执行标题 LLM 请求时
  那么 在 append 日志与派发之前即返回错误拒绝

场景: route 解析三级
  假设 配置了显式 provider/model 对
  当 解析 route 时
  那么 显式对优先；未配对时用 logged route；两者皆无返回错误

场景: provider/model 成对校验
  假设 配置只给 provider 或只给 model
  当 激活期校验该配置时
  那么 返回错误拒绝（provider and model must be supplied together）

场景: timeoutMs 上限
  假设 timeoutMs 超过 MAX_TIMER_DELAY_MS
  当 激活期校验该配置时
  那么 返回错误拒绝（must not exceed 2^31-1）

场景: 先记录后派发
  假设 标题 LLM 请求通过输入帽检查
  当 执行时
  那么 先在日志中 append session/title-llm-request（失败时输出的记录也存留）再流式

场景: 迟到成功拒绝
  假设 流期间或完成后 deadline/abort 触发
  当 迟到的成功结算到达时
  那么 仍按取消返回错误拒绝，不提交

场景: finish 分类
  假设 流正常结算
  当 分类 finish 时
  那么 stop/tool-calls/max-tokens 返回给 provider 解释；error/aborted 抛原消息与码

场景: first-prompt 解析七案
  假设 模型输出含首非空行/星号整行强调/内部强调/多行
  当 provider 解析输出时
  那么 标题输出取首非空行；整行星号包裹剥离（inner 含 marker 则保留原行）；纯 reasoning 流与工具块返回错误拒绝

场景: first-prompt 只收 stop
  假设 模型以 tool-calls 或 max-tokens 结束
  当 provider 解释响应时
  那么 返回错误拒绝（逐字文案 'title output must contain text only'/'title output reached maxOutputTokens'）

场景: first-prompt 系统提示逐字
  假设 first-prompt provider 构造标题请求
  当 生成系统提示时
  那么 五行提示逐字等于 dsh 源（含 targetWords/targetCjkCharacters 插值），由脚本从 dsh 源文件抽取生成常量

场景: 装配默认双行启用
  假设 headless/tui 入口装载默认 bundle
  当 列举装配行时
  那么 装配输出中 session-title 行（5/40/80）与 session-title-llm 行（挂 first-prompt，5/10/4096/4096/60000）在册且启用

场景: sdk/acp 标题行禁用
  假设 sdk/acp 入口装载默认 bundle
  当 列举装配行时
  那么 装配输出中 session-title-llm 行在册但 disabled:true，session-title 服务行保留启用（dsh sdk-app/acp-app 同型：两入口 patch 只禁 LLM 行，fallback 标题仍可用；本勘误 2026-11-11 经用户裁决，对勘真源 packages/bundle/{sdk-app,acp-app}/cordis.patch.yml:8-9）

场景: 跨字段校验拒绝
  假设 fallback-max-bytes > max-title-bytes
  当 激活期再校验该行时
  那么 返回错误拒绝（must not exceed maxTitleBytes）

场景: golden 对拍含标题行
  假设 22e golden fixture 已重生成（含标题行）
  当 headless 全流程对拍时
  那么 fr 会话日志输出与冻结 golden 结构 diff 为空（含 session/title 与 session/title-llm-request 两行）

## Dependencies

None.

## Source Trace

- doc/prd.md#7.1: SessionEvent 判别联合，字段与 dsh types.ts 逐字一致；durable 事件全集表
- dsh packages/core/session/src/known-event-types.ts:22-85: 64 类型词表目录（构建期生成）；REQ-FR-SESSION-18 激活期声明为其 fr 运行期等价（Q34A）
- dsh packages/core/session/src/tool-history.ts: tools 投影全实现（REQ-FR-SESSION-20 真源，Q36A）
- dsh packages/core/session/src/surface.ts: live fold 的保护头不对称即 REQ-FR-SESSION-22 偏差的 dsh 侧事实（2026-10-24 裁决 B）
- dsh core/session 校验层 assertV4SystemMessageFields / assertV4DeveloperData positivity 族: REQ-FR-SESSION-21 的镜像范围真源（2026-10-24 裁决 B）
- dsh packages/core/session/src/types.ts:202-233/310-331: turn/end 七变体与 user/message 直载（E1/E2 勘误证据）
- dsh packages/core/session/src/index.ts:492-512: appendPluginRecord/pluginRecordOf（REQ-FR-SESSION-19 真源，Q33A）
- doc/prd.md#7.2: 只实现 v4；世代命名，永不改名/删除已发布文件；读到非 v4 报明确错误
- doc/prd.md#7.3: surface 与 replace-op；旧内容永久留在日志
- doc/prd.md#7.4: deriveMessages 冻结请求必须可逐字节重现——对照测试锚点
- doc/prd.md#7.5: fork 与子代理会话不可被续用
- doc/prd.md#7.6: abort 补合成 tool/result
- dsh packages/session/session-title/{src,tests}: 服务/归一化/types 全实现（REQ-FR-SESSION-24 真源，决策 50）
- dsh packages/session/session-title-llm/src/index.ts: 辅助 LLM 执行策略全实现（REQ-FR-SESSION-24 真源）
- dsh packages/session/session-title-first-prompt-llm/src/index.ts: first-prompt provider 全实现（REQ-FR-SESSION-24 真源）
- dsh packages/bundle/base/cordis.patch.yml:60-77: 装配双行真源（5/40/80 + 5/10/4096/4096/60000 含注释）
- dsh packages/bundle/{sdk-app,acp-app}/cordis.patch.yml:8-9: disabled:true 覆盖行真源
- doc/prd.md#19.1: 会话标题生成面排除行已随 2026-11-10 决策 50 删除（原 2026-11-04 用户裁决 6A 撤销）；「会话标题生成」Rule 场景随决策 50 回归并按 dsh 三包深读全量重建（27 场景）
- confidence: high（PRD 第 7 节字段级规格）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-SESSION-PROJECTIONS title="投影激活拆分" tags=session,projections,assembly source=doc/prd.md -->
## Problem

dougong 0.9.0 lane 根修后等待图全盲区消失，正确拒绝一类真死锁环：sp 的 lane 持锁执行投影 fold 转发时调各族 fold 端点（等 family 锁），各族 fold 端点回读 sp（等 sp 锁）——互等。逐族补丁被否证（同步流 worker+等待=lasso、fire-and-forget=破契约、payload 化=病挪 orchestrator），唯一结构性终止=fold 调用永不从 sp 持锁态发起=投影面拆独立激活（2026-11-12 用户裁方案 A）。

## Requirements

- [REQ-FR-SESSION-PROJECTIONS-1] `session-projections` 服务缝 MUST 由独立插件激活 fr-session-projections provide（cdylib 工件；descriptor provide ["session-projections"]、inject ["session-persistence"]、listen {}；fr-wire 常量真源不动、选择子号段不变）。投影注册表 MUST 在**读时**推进（dsh `cellFor`/`advanceCell` 语义）全部已注册 fold 单元：`STATE_OF` 与 `CHECKPOINT` 每次读把单元 cell 推到日志水位——已覆盖即复用，未覆盖即以 seed（末 fold 状态）+ `fromSeq`（cell 水位）折尾部（缺 cell 则全量折）；注册表**不得**在 `session/event` 交付线程上推进（跨插件 `require` 某 registrant 的 fold 端点会与其事件处理器的实例锁互成决策 51 环）。cold-read 腿 MUST live-first：已附加会话经 `SESSION_READ`（内存日志），未命中回退 `PERSISTED_COLD_READ`。fr-session 退化为纯日志插件：descriptor 仅 provide `session-persistence`，跨实例 require 面为零。
- [REQ-FR-SESSION-PROJECTIONS-2] 六方法（register/state-of/update/checkpoint/hydrate/view）行为面与 wire 形状 MUST 不变（REQ-FR-SESSION-23 场景继续钉住）。注册表迁新激活后，全体注册族与读者的 require/grant（按目标服务名寻址）MUST 零改自动重定向：各族注册者的 grant("session-projections"→自身服务) 经内核按名解析落新激活（消费者 inject 已声明该缝，提交序保证新激活先 committed 后 grant 落位；presets plugin_shell grant 判例）。
- [REQ-FR-SESSION-PROJECTIONS-3] 投影激活的冷读腿（STATE_OF relay 未命中与 CHECKPOINT 物化两处）MUST 经 `session-persistence` 的 persisted cold-read 读面（回复 `{log: {header, inheritedEventCount, events}}`；根配置单源：sp 行 root 覆盖自动生效）；投影激活不直读磁盘、不持独立词表聚合（2026-11-12 用户裁 Q1A）。
- [REQ-FR-SESSION-PROJECTIONS-4] 装配 MUST：四个入口 bundle（headless/tui/sdk/acp）在 session-persistence 行后各增投影激活行（id: session-projections，无 config）；工件进 host_boot REQUIRED_ARTIFACTS 清单；cache 插件对投影缝的 require 零改（按名解析跟随）。
- [REQ-FR-SESSION-PROJECTIONS-5] 反环验收 MUST：serial acp_delegate ≥6 连绿（挂死绝迹+reentrancy_cycle 快败绝迹）；golden 对拍复跑日志结构不变。

## Scenarios

Rule: REQ-FR-SESSION-PROJECTIONS-1 — 独立激活与纯日志退化

场景: 投影服务缝由独立激活 provide
  假设 装配引导完成
  当 检查两工件 descriptor 与服务解析
  那么 装配输出中 fr-session-projections 提供 session-projections 且 inject 包含 session-persistence，fr-session 仅提供 session-persistence，全部消费者按名解析到新激活

场景: sp 投影方法带退役
  假设 fr-session 工件收到 1000+ 号段方法（原共享投影带）
  当 按名 require session-persistence 携带该选择子
  那么 返回错误 unknown session-persistence method 文案，投影带随拆分退役

Rule: REQ-FR-SESSION-PROJECTIONS-2 — grant 按名重定向

场景: 注册族 grant 落新激活
  假设 注册族（presets/wd/token-meter/sandbox/tools-builtin/subagent）已 grant("session-projections", 自身服务)
  当 投影激活 STATE_OF relay 调用注册族 fold 端点
  那么 调用返回成功且注册族代码零改

Rule: REQ-FR-SESSION-PROJECTIONS-3 — 冷读腿经 sp 读面

场景: relay 冷读走 persistence 读面
  假设 投影激活持有 fold 单元且该 (session, unit) 无 cell
  当 STATE_OF relay 触发冷读
  那么 投影激活 require session-persistence 的 persisted cold-read 并返回 fold 应答，以回复日志驱动 fold 端点并缓存 cell

Rule: REQ-FR-SESSION-PROJECTIONS-4 — 装配行与工件

场景: bundle 行解析到投影工件
  假设 四个入口 bundle 编译并引导装配
  当 解析全部插件行
  那么 装配输出中 session-projections 行解析到 fr-session-projections 工件并 committed，host_boot 清单包含该工件

Rule: REQ-FR-SESSION-PROJECTIONS-5 — 反环验收

场景: serial 反环连绿
  假设 拆分后的完整装配
  当 serial 连续运行 acp_delegate e2e
  那么 e2e 输出 ≥6 连绿且零挂死零 reentrancy_cycle 快败

<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-AGENT-LOOP title="Agent 主循环插件" tags=agent-loop,core source=doc/prd.md -->
## Problem

fly-rafter 是字面全插件系统：agent 主循环不是宿主内置，而是 dougong 插件。宿主对循环零感知，循环与基础设施只经服务缝与事件解耦。

## Requirements

- [REQ-FR-AGENT-LOOP-1] fr-agent-loop MUST 是 dougong 插件：inject llm/tools/system-prompt/session-persistence，provide `agent` 服务（send/steer/inject/followup 入 inbox）；每会话一个循环 fiber，置于该会话 realm。
- [REQ-FR-AGENT-LOOP-2] 控制流 MUST 对齐 PRD 8.2 七步：输入入 inbox → turn()（append turn/start）→ preStep（inbox.claim → system-prompt.assemble → agent/pre-step waterfall → 拒绝或空输入直接收尾 turn）→ step（agent/request waterfall 提出 LlmCallConfig → llm.prepare_call → system prompt 提交 surface → append user/message → 按需 request/header、developer/message、request/context → deriveMessages 冻结请求 → 发起流）→ 流结算（error/aborted 时 append assistant/attempt + agent/request-error waterfall 决定重试或抛错；正常 append assistant/message；finish.kind == 'max-tokens' 粘滞结束 step）→ 工具执行（按 executionMode 分组）→ 收尾（step/end → agent/turn-stopping serial → turn/end；队列有 pending 开新 turn；llm.prepare_call 在无适配器时容忍中间件路由）。
- [REQ-FR-AGENT-LOOP-3] 每次请求 MUST 从会话日志 deriveMessages 投影并冻结，不经内存数组直传。
- [REQ-FR-AGENT-LOOP-4] step 抛错时 MUST 补齐缺失 tool/result（7.6 语义）；适配器级重试策略由 provider 插件经 provider_retry_policy 声明。
- [REQ-FR-AGENT-LOOP-5] 会话内热路径（agent/assistant-stream chunk）MUST 使用批量事件分发；分发开销基准测试 MUST 纳入 M1 验收。

- [REQ-FR-AGENT-LOOP-6] request/header 发布判定 MUST：首条 initial/resume；此后仅 canonical header 变化才 change（tool schema 用 JSON.stringify 顺序敏感比较）、仅序列边界才 series；工具增删 developer/message 仅 baseline 存在且名字集合有差，headerSeq 仅 additions 大于 0 时携带（dsh agent.ts:635-665、request-header.ts:21-52）。
- [REQ-FR-AGENT-LOOP-7] 缓存友好路由 MUST：capable 模型同世代提示词增量 in-history 追加；runtime-context 以 user 消息快照追加、完整当前值跟随保留历史之后（清空文案逐字 'Current runtime context: none. Earlier runtime-context snapshots no longer apply.'）；runtime-context 快照每个变更恰好 admitted 一次，重试 MUST NOT 重复注入；组装确定性保证 prompt 前缀逐字节稳定（dsh runtime-context.ts:14-16,96-119、agent.ts:425-440）。
- [REQ-FR-AGENT-LOOP-8] inbox 语义 MUST：claim 一次性取走全部 next-step、next-turn 至多 1 条；splice 规范化、message id 跨队列唯一、每次变更加 agent/inbox/spliced（dsh inbox.ts:109-114,198-243）。
- [REQ-FR-AGENT-LOOP-9] 长任务维持 MUST：每 turn 换新 AbortController 使旧信号闩失效；max-tokens 粘滞不得被 completed 降级；turn-stopping 仅 turnEnds 已设且 nextStep 空时派发；NO_ADAPTER 容忍中间件路由；缺 provider/model 配置 MUST 直接报错（dsh agent.ts:154-161,319-397,573-610）。
- [REQ-FR-AGENT-LOOP-10] attempt 结算 MUST 三分支：流 aborted 且中断内容非空白 → assistant/message 且 interrupted:true；error/aborted → assistant/attempt 并交 agent/request-error waterfall 裁决重试或抛错；正常 → assistant/message；user/message 仅 firstAttempt 落盘，重试 MUST NOT 重复注入（dsh agent.ts:425-441,464-545）。
- [REQ-FR-AGENT-LOOP-11] turn/step 状态机 MUST：相位 idle/maintenance/running；pre-step reject 置 turnEnds={blocked}；step0 无可领取输入 → turn reason completed 且不发起模型调用；turnEnds 已设后的空步静默收尾（dsh agent.ts:154-161,298-397）。
- [REQ-FR-AGENT-LOOP-12] agents 配置启动 MUST：fr-agent-loop config 增 `agents` 行（默认 []；entry 唯 `id` 必填，可选 `session-id`/`provider`/`model`/`reasoning-effort`/`max-tokens`/`cwd`/`resume-session-id`，自有键 kebab-case、wire 键原拼写）；启动三臂——无 `resume-session-id` 时按 `session-id` 或生成 `${id}-session-${uuid}` 直建，有 `session-id` 时先恢复、仅持久化 NotFound 回落同 id 直建（其余错误响亮失败），有 `resume-session-id` 时恢复该持久会话；装载期校验逐字拒绝互斥（`agent "${id}": sessionId and resumeSessionId are mutually exclusive`）与重复身份（`agents "${firstId}" and "${id}" use duplicate exact session identity "${exactIdentity}"`），校验先于一切启动；启动失败包容=警告+`agent-loop/config-start-failed` 事件 {sessionId,error}（插件处置后抑制）；exact 身份启动前等待同 id 旧生命周期 drain（agent/disposed+session/disposed）；launcher 身份键（宿主注入）按 config id 覆盖两身份键、未命中条目不动（dsh agent-loop/src/index.ts:226-466）。
## Scenarios

Rule: REQ-FR-AGENT-LOOP-1 — 循环插件形态与 agent 服务

场景: agent 服务四入口入 inbox
  假设 会话循环运行中
  当 调用 agent 服务的 send、steer、inject 或 followup 时
  那么 inbox 中出现该输入并唤醒 driver

场景: 每会话循环 fiber 置于会话 realm
  假设 新会话启动
  当 循环 fiber 创建时
  那么 fiber 创建于该会话 realm，循环实现仅存在于 fr-agent-loop dylib 工件，宿主代码不含循环实现

Rule: REQ-FR-AGENT-LOOP-2 — 七步控制流

场景: 完整 turn 无工具调用
  假设 headless 任务提交后模型返回纯文本
  当 turn 结束时
  那么 会话日志包含 turn/start、step/start、user/message、assistant/message、step/end、turn/end 且 reason 为 completed

场景: 含工具调用的 turn
  假设 模型请求调用 bash 工具
  当 工具结果回填后继续下一 step
  那么 会话日志包含模型序的 tool/call 与 tool/result，且无更多 tool-call 时 turn 为 completed

场景: max-tokens 粘滞结束
  假设 流结算 finish kind 为 max-tokens
  当 结算完成时
  那么 step 粘滞结束且输出 turn reason 为 max-tokens

场景: steer 输入排队开新 turn
  当 turn 进行中调用 steer 时
  那么 输入入 inbox，当前 turn 收尾后开启下一 turn，日志中出现新 turn/start

Rule: REQ-FR-AGENT-LOOP-3 — 请求从日志冻结投影

场景: 冻结请求拒绝内存改动
  假设 deriveMessages 已产出冻结请求
  当 尝试在内存中修改请求内容时
  那么 修改返回错误被拒绝，请求仍与日志投影一致

Rule: REQ-FR-AGENT-LOOP-4 — 失败恢复

场景: step 抛错补齐缺失 tool/result
  假设 step 抛错时存在未结算的工具调用
  当 失败恢复运行时
  那么 日志中出现补齐的 tool/result 且重放合法

场景: provider 重试策略生效
  假设 provider 插件声明了 provider_retry_policy
  当 流错误发生时
  那么 按策略重试并返回错误，超限后向循环抛错

Rule: REQ-FR-AGENT-LOOP-5 — 热路径批量分发

场景: assistant-stream 批量分发基准
  假设 会话内 assistant-stream chunk 高频到达
  当 运行 M1 验收的分发开销基准时
  那么 chunk 经批量分发送达监听者并输出基准数字且基准达标

Rule: REQ-FR-AGENT-LOOP-2 — preStep 与收尾分支

场景: pre-step 拒绝或空输入收尾 turn
  假设 agent/pre-step waterfall 拒绝输入或 inbox 无可领取输入
  当 preStep 结算时
  那么 不发起请求，turn 直接收尾并输出 append turn/end

场景: turn 收尾前派发 turn-stopping
  假设 turn 即将正常结束
  当 收尾时
  那么 先以 serial 语义派发 agent/turn-stopping，再输出 append turn/end

Rule: REQ-FR-AGENT-LOOP-3 — 无适配器容忍

场景: 无适配器时中间件路由容忍
  假设 agent/request waterfall 提出的配置无绑定适配器
  当 调用 prepare_call 时
  那么 容忍中间件路由并返回成功，由后续件决定行为

Rule: REQ-FR-AGENT-LOOP-2 — inbox claim 顺序

场景: 多输入按入队顺序 claim
  假设 inbox 中排队多个输入
  当 preStep claim 时
  那么 inbox 输出按入队顺序消费

场景: incapable 模型走归一化路由
  假设 当前模型不支持提示词缓存增量
  当 提交 system prompt surface 时
  那么 请求输出走归一化路由整段重写首节点

Rule: REQ-FR-AGENT-LOOP-6 — header 发布判定

场景: header reason 判定
  假设 会话经历新建、工具集变更、仅序列推进三种情形
  当 发布 request/header 时
  那么 返回的 reason 分别为 initial、change、series；工具 schema 仅顺序不同的相等比较按顺序敏感判定

Rule: REQ-FR-AGENT-LOOP-7 — 缓存友好路由

场景: 策略变化不打破前缀
  假设 会话中途审批策略变化
  当 构造下一请求时
  那么 请求输出历史前缀逐字节不变，新 runtime-context 快照追加在保留历史之后

Rule: REQ-FR-AGENT-LOOP-8 — inbox 语义

场景: claim 队列语义
  假设 inbox 中有两条 next-step 与一条 next-turn 输入
  当 preStep claim 时
  那么 next-step 全部取走、next-turn 至多取一条，且变更在日志中出现 inbox/spliced 事件

Rule: REQ-FR-AGENT-LOOP-9 — 跨 turn 信号隔离

场景: 新 turn 旧信号失效
  假设 上一 turn 的 AbortController 已触发
  当 开启新 turn 时
  那么 换新 controller，旧信号上的闩不再影响新 turn（输出以新信号为准）

Rule: REQ-FR-AGENT-LOOP-10 — attempt 结算分支

场景: 中断保留部分内容
  假设 流 aborted 时已积累非空白文本与 reasoning 内容
  当 结算该 attempt 时
  那么 日志中出现 assistant/message 且 interrupted:true，中断内容进入历史

场景: 重试不重复 user/message
  假设 首次 attempt 失败进入重试
  当 第二次 attempt 发起请求时
  那么 日志中 user/message 仅出现 firstAttempt 的一条，未重复注入

场景: 错误 attempt 走 waterfall 裁决
  假设 流以 error 结束
  当 结算时
  那么 日志中出现 assistant/attempt 并交 agent/request-error waterfall 裁决，默认不重试则抛错

Rule: REQ-FR-AGENT-LOOP-11 — 状态机精确行为

场景: step0 空输入不花模型调用
  假设 turn 开启后 preStep 无可领取输入
  当 step0 结算时
  那么 返回的 turn reason 为 completed 且未发起任何模型请求

场景: pre-step reject 置 blocked
  假设 agent/pre-step waterfall 以 reject 裁决
  当 结算时
  那么 输出中 turnEnds 置为 blocked 并收尾 turn

场景: 维护相位不接受新步
  假设 循环处于 maintenance 相位
  当 请求发起新 step 时
  那么 该请求不被执行且返回错误，循环仅在恢复 running 后继续

Rule: REQ-FR-AGENT-LOOP-7 — runtime-context 准入一次

场景: runtime-context 恰好 admitted 一次
  假设 某步因流错误重试
  当 重试请求组装时
  那么 本步已注入的 runtime-context 快照不重复出现

Rule: REQ-FR-AGENT-LOOP-12 — agents 配置启动

场景: 配置 agent 无 session-id 直建新会话
  假设 fr-agent-loop 已装配且 agents 行含一条无 session-id 的 entry
  当 插件启动完成
  那么 以 `${id}-session-${uuid}` 形态的新 id 创建 agent 并发布，entry 的 provider/model/reasoning-effort/max-tokens 作为 AgentOptions 生效

场景: exact session-id 优先恢复已有会话
  假设 agents 行 entry 带 session-id 且持久层已有该会话
  当 插件启动完成
  那么 返回恢复该会话而非新建

场景: exact session-id NotFound 回落同 id 直建
  假设 agents 行 entry 带 session-id 且持久层无该会话
  当 插件启动完成
  那么 以该 session-id 直建新会话并输出新会话 id

场景: exact session-id 恢复遇非 NotFound 错误响亮包容
  假设 agents 行 entry 带 session-id 且持久层打开报非 NotFound 错误
  当 启动臂结算时
  那么 不做直建回落，日志中出现 `agent-loop/config-start-failed` 事件且进程不崩溃

场景: resume-session-id 臂恢复持久会话
  假设 agents 行 entry 带 resume-session-id 且持久层有该会话
  当 插件启动完成
  那么 返回恢复该持久会话

场景: resume-session-id 缺失会话包容为失败事件
  假设 agents 行 entry 带 resume-session-id 且持久层无该会话
  当 启动臂结算时
  那么 日志中出现 `agent-loop/config-start-failed` 事件，无 agent 且进程不崩溃

场景: 装载期互斥与重复身份逐字拒绝
  假设 agents 行某 entry 同时带 session-id 与 resume-session-id，或两条 entry 使用相同 exact 身份
  当 配置校验时
  那么 分别以 `agent "${id}": sessionId and resumeSessionId are mutually exclusive` 与 `agents "${firstId}" and "${id}" use duplicate exact session identity "${exactIdentity}"` 返回错误拒绝，且无任何 agent 启动

场景: 启动失败事件随插件处置抑制
  假设 配置 agent 启动失败且随后插件 teardown
  当 teardown 后迟到的启动失败结算时
  那么 日志中不再出现 `agent-loop/config-start-failed` 事件

场景: exact 身份 drain-wait 后启动
  假设 同 id 旧生命周期仍占用 registry 未释放
  当 配置启动臂到达该 exact 身份
  那么 等待日志中出现 agent/disposed 或 session/disposed 后继续恢复或直建

场景: launcher 身份键按 config id 覆盖
  假设 宿主注入 configured-agent-identities 键
  当 插件启动应用 launcher 身份时
  那么 输出中被命名 entry 的 session-id 与 resume-session-id 两键被整体替换，未命中 entry 保持原样

场景: 启动线程随插件 teardown 汇合
  假设 配置 agent 启动线程仍在运行
  当 插件 teardown 执行时
  那么 teardown 返回前 join 启动线程，无孤儿线程存活

## Dependencies

- REQ-FR-SESSION
- REQ-FR-LLM
- REQ-FR-TOOLS

## Source Trace

- doc/prd.md#8.1: agent 主循环本身是插件；provide agent 服务（send/steer/inject/followup 入 inbox）
- doc/prd.md#8.2: 控制流与 dsh agent-loop/src/agent.ts 逐步对齐（七步）
- doc/prd.md#8.3: 失败恢复；provider_retry_policy
- confidence: high（PRD 第 8 节流程级规格）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-TOOLS title="工具系统与调度" tags=tools,pipeline source=doc/prd.md -->
## Problem

工具调用是 agent 执行能力的核心。fly-rafter 需要与 dsh `tools.execute` 逐项对齐的注册、schema、管线与调度语义。

## Requirements

- [REQ-FR-TOOLS-1] ToolRegistry MUST 支持 register（名称、JSON Schema、executionMode（exclusive/parallel）、presentation 元数据、说明 section order 1000-3000）；MCP 工具以 raw JSON Schema 动态注册。
- [REQ-FR-TOOLS-2] 执行管线 MUST 按序：createExecution（参数 JSON 快照/冻结）→ tools/pre-execute waterfall（allow / deny / {kind:'ask'} 交 ApprovalService）→ guards（单调串，防重复调用风暴）→ tools/execute waterfall → 工具体 → tools/post-execute → append tool/call（模型序）+ tool/result（模型序提交）；guards 仅 pre-execute allow 时求值、跨 waterfall 单调不放宽（无 allow 回退）；guard 拒绝的调用仍 MUST 过 tools/post-execute；post-execute block → isError 结果附 feedback 文本、value/content 双替换抛 TypeError；finalize 冻结执行记录后才提交 tool/result（dsh tools/src/index.ts:1153-1162,724-732,1501-1547,1789-1828,1677-1722）。
- [REQ-FR-TOOLS-3] 调度 MUST：exclusive 调用为单调用屏障（组=该调用本身）；parallel 有界滚动池上限=agentLoop.config.maxParallelToolCalls 默认 10；批次启动前 lazy 重分类（注册表变更可产生新屏障，并行组在首个非 parallel 调用处断开）；concludeTurn 仅成功结果终结 turn、错误结果 turn 继续；abort 为未开始调用补合成错误结果（dsh agent-loop/src/tool-calls.ts:85-105,200-213、tools/src/index.ts:593）。
- [REQ-FR-TOOLS-4] schema 类型推断与呈现元模型 MUST 对齐 dsh schema.ts / presentation.ts。

- [REQ-FR-TOOLS-5] schema 子集白名单 MUST（type/oneOf/properties/required/additionalProperties/items/enum/const 加注释词，其余键拒绝）；object 类的 additionalProperties MUST 显式 boolean（缺省或非布尔拒绝）；推断规则（dsh TS 类型层，2026-10-29 Q-B 勘误：const 优先于 enum 优先于宽类型、integer 归 number、oneOf 并集、深度 16 上限回退 JsonValue 均为 dsh 编译期类型推断 InferValueAt 非运行时行为；fr 运行时等值=author 子集校验+迭代编译，无递归且不设运行时深度上限）；isConcurrencySafe 仅严格 true 才 parallel（否则 fail-closed exclusive）（dsh schema.ts:97-166,153-170,367-369、json-schema.ts:6-10）。
- [REQ-FR-TOOLS-6] 执行态只读探针 MUST（fr 增设面，2026-11-14 36g Q2c）：`tools` 面暴露只读 `abort-state` 方法（`{token}` → `{aborted, timeoutCode?}`），供跨插件 wire-body 工具在等待切片间轮询调用方中止与超时状态（ABI v8 harness 的 fr 载体；dsh 侧为进程内 `exec.signal`）；方法号 20（0-19 已占用）；未知 token 答 aborted=false；不得改变执行/取消既有语义。
## Scenarios

Rule: REQ-FR-TOOLS-1 — 注册与 schema

场景: 工具注册元数据齐备
  当 注册任一内置工具时
  那么 注册表输出名称、JSON Schema、executionMode、presentation 元数据与说明 section order 全部登记

Rule: REQ-FR-TOOLS-2 — 执行管线

场景: 管线事件顺序
  当 任一工具执行时
  那么 调用顺序输出为 createExecution、pre-execute、guards、execute、post-execute、tool/call 加 tool/result

场景: pre-execute deny 短路执行
  假设 tools/pre-execute waterfall 返回 deny
  当 该调用进入管线时
  那么 不执行工具体，直接产出错误 tool/result

Rule: REQ-FR-TOOLS-3 — 调度

场景: exclusive 串行屏障
  假设 模型一次请求多个 exclusive 工具调用
  当 执行时
  那么 按模型序逐个执行并输出结果，无并发重叠

场景: parallel 有界滚动池
  假设 模型一次请求多个 parallel 工具调用
  当 执行时
  那么 并发数不超过有界池上限并输出，全部结算后才结算 step

场景: concludeTurn 调用终结 turn
  假设 模型请求 concludeTurn 类调用
  当 其 tool/result 提交后
  那么 输出 turn 终结且不再开启下一 step

Rule: REQ-FR-TOOLS-4 — schema 推断对齐

场景: schema 类型推断与 dsh 一致
  当 对相同参数对象运行类型推断时
  那么 推断产出输出与 dsh schema.ts 的结果一致

Rule: REQ-FR-TOOLS-2 — guards 防重复风暴

场景: 重复调用达阈值触发守卫
  假设 同一工具被重复调用达到提醒阈值
  当 守卫链结算时
  那么 按阈值档位注入提醒（阈值输出取自默认 [3, 5, 8]）

Rule: REQ-FR-TOOLS-3 — 混合调度组屏障

场景: exclusive 与 parallel 混合分组屏障
  假设 模型一次请求依次含 parallel 组、exclusive 组、parallel 组
  当 分组调度时
  那么 输出组间按模型序串行推进，exclusive 组内串行、parallel 组内有界并发

Rule: REQ-FR-TOOLS-1 — presentation 元模型

场景: presentation 推断与 dsh 一致
  当 对相同工具运行呈现元数据推断时
  那么 渲染结果输出与 dsh presentation.ts 一致

Rule: REQ-FR-TOOLS-2 — 参数快照冻结

场景: 执行中参数快照不可变
  假设 createExecution 已冻结参数快照
  当 执行期间原始参数对象被修改时
  那么 工具体看到的仍为快照值（输出不变）

Rule: REQ-FR-TOOLS-5 — schema 白名单与推断

场景: 超集键拒绝与深嵌套编译
  假设 工具 schema 含白名单外键、另一工具含 16 层以上嵌套
  当 注册时
  那么 超集键注册返回错误失败；深嵌套 schema 迭代编译输出无递归、不设运行时深度上限（栈安全，2026-10-29 Q-B 勘误：原「回退 JsonValue」系 dsh TS 类型层推断非运行时行为）

场景: additionalProperties 非显式布尔拒绝
  假设 object 类 schema 的 additionalProperties 缺省或为非布尔值
  当 注册时
  那么 返回错误拒绝；仅显式 true/false 被接受

Rule: REQ-FR-TOOLS-2 — guards 求值与 post-execute 结算

场景: guards 仅 allow 时求值且单调
  假设 pre-execute 裁决为 deny 或 ask
  当 该调用进入守卫阶段时
  那么 guards 不求值并输出 allow；allow 路径上守卫状态跨 waterfall 单调，不允许已触发档位回退

场景: guard 拒绝仍过 post-execute
  假设 guards 拒绝了某调用
  当 结算管线时
  那么 该调用仍经过 tools/post-execute 后返回拒绝结果

场景: post-execute block 双替换抛 TypeError
  假设 tools/post-execute 裁决同时替换 value 与 content
  当 结算时
  那么 抛 TypeError；单字段 block 替换产生 isError 结果并附 feedback 文本

Rule: REQ-FR-TOOLS-3 — 池上限与惰性重分类

场景: parallel 池上限默认 10
  假设 一批 parallel 调用超过 10 个且配置未覆盖 maxParallelToolCalls
  当 调度时
  那么 同时在飞不超过 10，结算即输出递补结果

场景: 注册表变更触发惰性重分类
  假设 并行组执行中某未启动调用的 executionMode 被注册表更新为 exclusive
  当 填池扫描到该调用时
  那么 输出并行组在此处断开，该调用按新屏障语义执行

场景: concludeTurn 错误结果不终结 turn
  假设 concludeTurn 类调用产出错误结果
  当 其 tool/result 提交后
  那么 输出 turn 不终结且继续下一 step；仅成功结果终结 turn

Rule: REQ-FR-TOOLS-6 — 执行态探针

场景: 执行态只读探针
  假设 一次执行携带调用方信号
  当 以 token 查询 abort-state 时
  那么 探针返回未中止时 aborted=false；中止后返回 aborted=true 且超时来源携 timeoutCode；未知 token 返回 aborted=false（与取消方法的无操作语义一致）

## Dependencies

- REQ-FR-SESSION
- REQ-FR-CONFIG

## Source Trace

- doc/prd.md#9.1: 注册与 schema；MCP 工具 raw JSON Schema 动态注册
- doc/prd.md#9.2: 执行管线伪码
- doc/prd.md#9.3: 调度（exclusive/parallel、concludeTurn、abort 补偿）
- confidence: high（PRD 第 9 节）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-PTC title="run_code / PTC" tags=ptc,tools source=doc/prd.md -->
## Problem

run_code 是程序化工具调用（PTC）入口：TypeScript async 函数体（仅可擦除语法），由全新 Node 子进程以原生 strip-only 模式执行，全链路 1:1 对齐 dsh PTC 运行时。

## Requirements

- [REQ-FR-PTC-1] fr-ptc MUST 以全新 Node 子进程执行 TypeScript（strip-only 类型擦除：程序包成 async function __dsh_program__ 后经 stripTypeScriptTypes，再以 AsyncFunction('use strict') 求值）；会话状态不可读；文件系统访问 MUST 按沙箱策略执行（非禁止）；进程在沙箱策略执行世界中启动；沙箱 seam 不表达网络限制（如实承袭 dsh 事实）；语言 flavor 仅 TypeScript（对齐 TYPESCRIPT_FUNCTION_FLAVOR 文本）（dsh ptc-runtime-node/src/index.ts:30,48,200-203、bootstrap.ts:404-411）。
- [REQ-FR-PTC-2] wire 帧协议 MUST 对齐 dsh channel.ts/json-wire.ts/protocol.ts 的帧上限、有界写队列、流式 stdout、崩溃分类；实现于 fr-ptc（tokio + 子进程）。
- [REQ-FR-PTC-3] 失败分类全集 `exception | timeout | abort | worker-exit | invalid-output | output-limit | protocol | sandbox-unavailable`，全部 fail-closed；触发条件 MUST 精确：exception=strip 抛或程序抛；timeout=wall 计时器；abort=取消信号且非超时；worker-exit=先行退出/输出流失败/清理失败；invalid-output=最终值非 lossless JSON；output-limit=LogBuffer 预算/admit 溢出/ledger 超限重写；protocol=非法帧/坏 log/坏 call id（须严格递增）/未声明绑定/pending 双上限（128 个与 128MiB）；sandbox-unavailable=SandboxUnavailableError 或 runner spawn 规则（dsh ptc-runtime-node/src/index.ts:200-339、bootstrap.ts:47-96,176-182、output-ledger.ts:24-65）。
- [REQ-FR-PTC-4] 能力面：工具以全局 async 函数注入（`await tools.name(args)`），参数/返回值必须 lossless JSON；`console` 为保留 log 槽，输出计入共享字节预算，超限报 output-limit；`timeout-ms` 预算超时归类 'timeout'。
- [REQ-FR-PTC-5] 绑定名校验：可移植标识符，拒绝保留字与 `console` 槽；dunder 仅在 error 成员位拒绝（RESERVED_ERROR_MEMBERS），绑定 global 不拒 dunder；`__proto__` MUST NOT 拒绝——按普通 own key 注入（宿主 null-prototype 对象 defineProperty，child 同）（dsh bindings.ts:7-53、tools/src/ptc.ts:686-694、ptc-runtime-node/src/bootstrap.ts:313-358）。
- [REQ-FR-PTC-6] 声明生成：从当前注册工具 schema 生成 TS 绑定声明文本，经系统提示词 TOOLS_SDK section（order 5000）下发模型；工具按 name 字典序、键非裸标识符 JSON 引号、JSDoc 折叠转义 `*/`、additionalProperties!==false 追加 Record 重载、敌意 schema 降级 unknown；run_code 为 registry 保留传输（mode: ptc），不参与可过滤能力层（dsh tools/src/ts-types.ts:18-38,169-171,240-247）。
- [REQ-FR-PTC-7] 子调度：回流完整管线（含审批升级 approveEscalation），append `tool/ptc-dispatch-start` 与 `tool/ptc-dispatch`（parentCallId/subCallId 配对）；`max-parallel-sub-calls` 默认 10、submission-ordered；沙箱策略切换中止在跑程序。
- [REQ-FR-PTC-8] `execution-mode: persistent-in-memory`（opt-in）：每 state owner 一个受限持久 REPL 进程、单并发、换沙箱策略 MUST 先 release 旧进程再新建（dsh ptc-runtime-node/src/persistent.ts:69,125,334-356）。
- [REQ-FR-PTC-9] node 缺失时该工具调用 fail-closed 报错，系统其余部分零影响；Python 后端不在范围。

- [REQ-FR-PTC-10] 子调用协议 MUST：子调用 id 形如 parent 加 ptc 加序号且严格递增；pending 双上限（128 个与 128MiB）；dispatch-start 于真正获得槽位时追加；dispatch-log waterfall 听众抛错 contained 回退不传播；logWork 超过子并发上限应用背压排队；abort 时排队未启动者 abandon 不记日志（dsh ptc.ts:447-532,613-620,662、tools/src/index.ts:1331-1341）。
- [REQ-FR-PTC-11] 审批升级 MUST：permissions 与 justification 成对非空；同模式免审、升级须严格更宽（目标仅 workspace-write 与 danger-full-access）；rejected、cancelled、unavailable 一律抛错（dsh escalation.ts:41-63,165-217）。
- [REQ-FR-PTC-12] mode:ptc 下模型直接工具调用（非经 run_code 程序）MUST 在策略管线前坍缩终结：UNKNOWN_TOOL 加路由文本，绕过 pre-execute 与 guards（dsh tools/src/index.ts:1461-1482）。
- [REQ-FR-PTC-13] PTC 运行时默认值 MUST：execution-mode 'per-call'、timeoutMs 120000、maxTimeoutMs 600000、maxOutputBytes 67108864（64MiB）、maxOldGenerationSizeMb 512、maxMessageBytes 134217728（128MiB）、maxPendingCalls 128、graceMs 3000（dsh ptc-runtime-node/src/config.ts:31-44）。
## Scenarios

Rule: REQ-FR-PTC-1 — node 子进程 strip-only 执行

场景: run_code happy path
  假设 模型提交合法 TS 程序调用两个工具
  当 子进程执行完成时
  那么 返回结果为 lossless JSON，日志含 tool/ptc-dispatch-start 与 tool/ptc-dispatch

场景: 不可擦除语法 fail-closed 拒绝
  假设 程序含 strip-only 模式不可擦除的语法
  当 子进程装载程序时
  那么 fail-closed 返回错误且不执行程序

Rule: REQ-FR-PTC-2 — wire 帧协议

场景: 超帧上限归类 protocol
  假设 一帧超过协议帧上限
  当 帧解析时
  那么 该调用返回 protocol 失败分类结算结果

场景: 大输出触发有界写队列背压
  假设 子进程 stdout 大量输出
  当 写队列达到上限时
  那么 应用背压并返回容量状态，不无界缓冲

Rule: REQ-FR-PTC-3 — 失败分类全集

场景: 程序超时归类 timeout
  假设 程序超过 timeout-ms 预算
  当 预算耗尽时
  那么 返回的失败分类为 timeout

场景: 子进程异常退出归类 worker-exit
  假设 子进程非正常退出
  当 结算时
  那么 返回的失败分类为 worker-exit

Rule: REQ-FR-PTC-4 — 能力面与预算

场景: console 输出超预算归类 output-limit
  假设 程序 console 输出超过共享字节预算
  当 结算时
  那么 返回的失败分类为 output-limit

场景: 非 lossless JSON 值被拒
  假设 工具参数或返回值不可 lossless JSON 化
  当 程序调用该工具时
  那么 该子调用返回错误

Rule: REQ-FR-PTC-5 — 绑定名校验

场景: 保留名绑定被拒
  假设 程序声明绑定名 console、__proto__、dunder 或保留字
  当 绑定名校验时
  那么 返回错误拒绝该程序

Rule: REQ-FR-PTC-6 — 声明生成

场景: TOOLS_SDK 声明覆盖全部工具
  假设 registry 已注册全部内置工具
  当 生成 TS 绑定声明文本时
  那么 声明输出覆盖全部注册工具 schema 且经 order 5000 的 TOOLS_SDK section 下发

Rule: REQ-FR-PTC-7 — 子调度

场景: 子调度回流完整管线并触发审批
  假设 程序内子调用命中需审批操作
  当 子调度回流管线时
  那么 走同一审批 seam，未应答则 fail-closed 返回错误

场景: 子调用并发上限 submission-ordered
  假设 程序发起 11 个子调用且上限为 10
  当 并发提交时
  那么 第 11 个排队，前一个结算后返回放行状态

场景: 沙箱策略切换中止在跑程序
  假设 程序运行中权限模式切换
  当 切换结算时
  那么 在跑程序被中止并输出中止状态

Rule: REQ-FR-PTC-8 — 持久 REPL

场景: persistent-in-memory 状态跨调用保留
  假设 execution-mode 为 persistent-in-memory 且同 state owner 连续两次调用
  当 第二次调用访问第一次的变量时
  那么 状态保留可见并输出查询结果

Rule: REQ-FR-PTC-9 — node 缺失 fail-closed

场景: node 缺失仅该工具报错
  假设 运行环境无 node
  当 调用 run_code 时
  那么 该调用报明确错误，系统其余部分零影响

Rule: REQ-FR-PTC-6 — run_code 保留传输

场景: run_code 不参与可过滤能力层
  假设 配置了工具过滤能力
  当 应用过滤时
  那么 注册表输出中 run_code 仍注册（mode 为 ptc 的保留传输），不可被过滤移除

Rule: REQ-FR-PTC-2 — 流式 stdout

场景: 程序 stdout 流式回传
  假设 程序持续输出 stdout
  当 程序未结束时
  那么 输出已流式回传宿主，不等待进程结束

Rule: REQ-FR-PTC-10 — 子调用协议

场景: 子调用 id 与 pending 上限
  假设 程序并发提交超过 pending 双上限
  当 host 结算时
  那么 超限返回 protocol 失败，id 非严格递增亦然

Rule: REQ-FR-PTC-11 — 审批升级

场景: 升级路径判定
  假设 程序分别请求同模式、更宽模式与非目标模式升级
  当 approveEscalation 结算时
  那么 同模式免审、合法宽模式走审批、非法目标直接返回错误

Rule: REQ-FR-PTC-3 — 失败分类精确触发（枚举生成）

场景: 失败分类 exception 归类
  假设 程序抛出异常或 strip 阶段抛出
  当 结算时
  那么 失败分类精确为 exception 且 fail-closed 返回

场景: 失败分类 timeout 归类
  假设 程序运行越过 wall 计时器预算
  当 结算时
  那么 失败分类精确为 timeout 且 fail-closed 返回

场景: 失败分类 abort 归类
  假设 收到取消信号且并非超时路径
  当 结算时
  那么 失败分类精确为 abort 且 fail-closed 返回

场景: 失败分类 worker-exit 归类
  假设 子进程先行退出、或输出流失败、或清理阶段失败
  当 结算时
  那么 失败分类精确为 worker-exit 且 fail-closed 返回

场景: 失败分类 invalid-output 归类
  假设 程序最终值非 lossless JSON
  当 结算时
  那么 失败分类精确为 invalid-output 且 fail-closed 返回

场景: 失败分类 output-limit 归类
  假设 LogBuffer 预算耗尽、或 admit 溢出、或 ledger 超限重写
  当 结算时
  那么 失败分类精确为 output-limit 且 fail-closed 返回

场景: 失败分类 protocol 归类
  假设 出现非法帧、坏 log、非严格递增 call id、未声明绑定或 pending 双上限
  当 结算时
  那么 失败分类精确为 protocol 且 fail-closed 返回

场景: 失败分类 sandbox-unavailable 归类
  假设 SandboxUnavailableError 或 runner spawn 规则命中
  当 结算时
  那么 失败分类精确为 sandbox-unavailable 且 fail-closed 返回

Rule: REQ-FR-PTC-5 — 绑定名与注入细则

场景: __proto__ 绑定按 own key 注入
  假设 程序声明名为 __proto__ 的绑定
  当 宿主构建绑定对象时
  那么 不拒绝并输出注入结果，经 null-prototype 对象 defineProperty 以普通 own key 注入

场景: error 成员位 dunder 拒绝
  假设 程序在 error 成员位声明 dunder 名绑定
  当 绑定名校验时
  那么 以 RESERVED_ERROR_MEMBERS 拒绝；同名出现在绑定 global 位则放行

Rule: REQ-FR-PTC-1 — 执行形态

场景: 程序包装与严格求值
  假设 模型提交合法 TS 程序
  当 装载执行时
  那么 程序输出包成 async function __dsh_program__ 经 stripTypeScriptTypes 后以 AsyncFunction('use strict') 求值

场景: 程序 fs 访问按沙箱策略
  假设 程序内子调用触发文件系统访问
  当 沙箱策略结算该访问时
  那么 按策略允许或返回错误拒绝，不因 PTC 路径一律禁止

Rule: REQ-FR-PTC-13 — 运行时默认值

场景: PTC 默认值全表
  假设 部署未覆盖 ptc-runtime-node 配置
  当 读取生效配置时
  那么 配置输出 execution-mode 'per-call'、timeoutMs 120000、maxTimeoutMs 600000、maxOutputBytes 67108864、maxOldGenerationSizeMb 512、maxMessageBytes 134217728、maxPendingCalls 128、graceMs 3000

Rule: REQ-FR-PTC-6 — 声明生成细则

场景: 声明文本规范化
  假设 registry 含名称字典序交错、键含非裸标识符、JSDoc 含闭合序列的工具
  当 生成 TS 声明时
  那么 声明输出工具按 name 字典序、非裸键 JSON 引号、JSDoc 转义闭合序列、additionalProperties!==false 追加 Record 重载、敌意 schema 降级 unknown

Rule: REQ-FR-PTC-8 — 释放与单并发

场景: 换策略须先 release
  假设 persistent-in-memory 进程存活且请求切换沙箱策略
  当 策略切换结算时
  那么 先 release 旧进程再新建；进程存活期间同 owner 第二并发请求返回错误被拒

Rule: REQ-FR-PTC-10 — dispatch-log 与背压

场景: dispatch-log 听众抛错 contained
  假设 dispatch-log waterfall 某听众抛错
  当 结算时
  那么 错误 contained 回退，不传播给程序或宿主

Rule: REQ-FR-PTC-12 — 坍缩调用

场景: model-direct 调用在管线前坍缩
  假设 mode:ptc 下模型直接提交 run_code 以外的工具调用
  当 结算时
  那么 在策略管线前以 UNKNOWN_TOOL 加路由文本返回错误终结，绕过 pre-execute 与 guards

## Dependencies

- REQ-FR-TOOLS
- REQ-FR-APPROVAL
- REQ-FR-SANDBOX

## Source Trace

- doc/prd.md#9.4: run_code/PTC 完整规格（wire、能力面、失败分类、子调度、persistent-in-memory、node 缺失）
- confidence: high（PRD 9.4 字段级规格）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-PROMPT title="系统提示词组装" tags=prompt,system-prompt source=doc/prd.md -->
## Problem

提示词文本是 1:1 对齐的核心面。fly-rafter 需要有序 section/context 注册、{{var}} 插值与逐字文本保真；文本必须脚本抽取生成、禁止手抄。

## Requirements

- [REQ-FR-PROMPT-1] fr-system-prompt MUST 提供有序 PromptSection / Context 注册 + `{{var}}` 插值 + `tool-order`（对齐 dsh toolOrder）。
- [REQ-FR-PROMPT-2] SECTION_ORDERS MUST 以 dsh system-prompt/src/index.ts:131-165 为权威、CONTEXT_ORDERS 以 :170-179 为权威（勘误注记：CONTEXT_ORDERS 曾误记 :149，行号实为 :170、数值不变）；HARNESS_IDENTITY: -1000、TOOLS_SDK: 5000、STRUCTURED_OUTPUT: 9900；WORKING_DIRECTORY: 100、SANDBOX_POLICY: 110、APPROVAL_POLICY: 115。
- [REQ-FR-PROMPT-3] 身份句 MUST 为 `You are an AI agent powered by Fly Rafter.`；`include-harness-identity` 默认 true；`persona-prefix` 默认 `''`；除身份句外全部 section 文本逐字取自 dsh。
- [REQ-FR-PROMPT-4] AGENTS.md 注入 MUST 非 system section：渲染为 user 消息包裹 system-reminder 帧（首行 "Instructions from: <path>"）；变更/删除以 Updated/removed 语义再注入；fs 工具触碰嵌套指令文件触发再投影；候选 AGENTS.md/CLAUDE.md 加 local 变体、projectRoot 自 cwd 向上找 .git 标记、maxSourceBytes 1MiB 超限跳过、maxBytes 二分截断恰好适配、同组去重；各工具说明 section 由工具插件注册（order 1000-3000）（dsh context/agent-instructions/src/render.ts:255-272,315-321、config.ts,files.ts、index.ts:4-5）。
- [REQ-FR-PROMPT-5] 提示词常量 MUST 由脚本从 dsh 源文件抽取生成，禁止手抄。

- [REQ-FR-PROMPT-6] 组装确定性 MUST：同 order 按 name code-unit 序、重名抛错、scoped 遮蔽 global；complete section 至多一个、waterfall 后恢复唯一 prompt section、refreshContext 只重跑 context 节；toolOrder 保留标记 unlisted-tools 恰好出现一次、未列工具字典序插入 rest 位；变量名限小写首字母加数字下划线、畸形或未注册抛错并指明 section、interpolate:false 保留字面（dsh system-prompt/src/index.ts:196-239,248-250,290-377,582-602,653-656）。
- [REQ-FR-PROMPT-7] SECTION_ORDERS 全表 32 项数值 MUST 逐字为：HARNESS_IDENTITY -1000、DEPLOYMENT_PERSONA_PREFIX 0、PLAN_POLICY 500、TEAM_POLICY 600、PTC_ONLY 800、FILE_REFERENCE 900、TOOL_BASH 1000、TOOL_PWSH 1010、TOOL_READ 1100、TOOL_WRITE 1200、TOOL_EDIT 1300、TOOL_GLOB 1400、TOOL_GREP 1500、TOOL_JOBS 1600、TOOL_PTY 1700、TOOL_WEB_SEARCH 2000、TOOL_WEB_FETCH 2100、TOOL_LSP 2200、TOOL_SESSION_QUERY 2300、TOOL_GOAL 2400、TOOL_WORKFLOW 2600、TOOL_RALPH 2700、TOOL_SUBAGENT 2800、TOOL_REPORT 2900、TOOL_COMPUTER_USE 3000、MCP_SERVERS 3100、TOOLS_SDK 5000、DELIVERABLE_FILE_REFERENCES 9000、STRUCTURED_OUTPUT 9900、HARNESS_SOURCE 10000、WEB_SURFACE 10100、DEPLOYMENT_PERSONA_SUFFIX 10200；CONTEXT_ORDERS 7 项：WORKING_DIRECTORY 100、SANDBOX_POLICY 110、APPROVAL_POLICY 115、SUBAGENT_DELEGATION 120、TEAM_IDENTITY 125、HARNESS_SOURCE 200、WEB_SURFACE 210（dsh system-prompt/src/index.ts:131-165,170-179）。
## Scenarios

Rule: REQ-FR-PROMPT-1 — section 注册与插值

场景: 变量插值与 tool-order 重排
  假设 section 文本含占位变量且注册工具集变化
  当 组装提示词时
  那么 输出占位变量替换为运行时值，工具说明 section 按当前工具集与 tool-order 重排

Rule: REQ-FR-PROMPT-2 — orders 权威

场景: section 全序与 dsh 源一致
  当 组装默认装配提示词时
  那么 section 顺序符合 SECTION_ORDERS 与 CONTEXT_ORDERS（HARNESS_IDENTITY 最前、TOOLS_SDK 位于 5000），全集与 dsh 源文件一致

Rule: REQ-FR-PROMPT-3 — 身份句与开关

场景: 身份句默认渲染
  假设 include-harness-identity 保持默认 true
  当 组装提示词时
  那么 section 序列包含 You are an AI agent powered by Fly Rafter.

场景: 身份句可关闭与前缀
  假设 include-harness-identity 为 false 且 persona-prefix 非空
  当 组装提示词时
  那么 无身份句 section，前缀文本按序出现在原身份句位置

Rule: REQ-FR-PROMPT-4 — AGENTS.md 注入

场景: 项目指令进入 agent-instructions
  假设 工作目录存在 AGENTS.md
  当 组装提示词时
  那么 其内容输出进入 agent-instructions section

Rule: REQ-FR-PROMPT-5 — 脚本抽取禁手抄

场景: 提示词常量与 dsh 源逐字一致
  当 以抽取脚本生成提示词常量并与 dsh 源文件比对时
  那么 输出除身份句外逐字一致

Rule: REQ-FR-PROMPT-3 — 计划模式文案

场景: plan-mode 文案与 base patch 逐字
  假设 计划模式启用
  当 组装计划模式 section 时
  那么 输出文案与 dsh base patch 的 plan-mode 行逐字一致

Rule: REQ-FR-PROMPT-4 — 无 AGENTS.md 负向

场景: 无 AGENTS.md 不产生空 section
  假设 工作目录无 AGENTS.md
  当 组装提示词时
  那么 输出中不存在空的 agent-instructions section

Rule: REQ-FR-PROMPT-2 — working-directory context

场景: working-directory context 跟随 cwd
  假设 会话工作目录变更
  当 组装 runtime-context 时
  那么 输出 WORKING_DIRECTORY context 反映新 cwd

Rule: REQ-FR-PROMPT-6 — 组装确定性

场景: 同序工具名排序与未列工具
  假设 两个 section 同 order、工具集含 toolOrder 未列出项
  当 组装时
  那么 输出同 order 按 name 码元序排列，未列工具按字典序插入 unlisted 标记位

Rule: REQ-FR-PROMPT-2 — SECTION_ORDERS 全表（枚举生成）

场景: section HARNESS_IDENTITY 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 HARNESS_IDENTITY 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section DEPLOYMENT_PERSONA_PREFIX 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 DEPLOYMENT_PERSONA_PREFIX 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section PLAN_POLICY 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 PLAN_POLICY 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TEAM_POLICY 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TEAM_POLICY 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section PTC_ONLY 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 PTC_ONLY 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section FILE_REFERENCE 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 FILE_REFERENCE 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_BASH 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_BASH 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_PWSH 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_PWSH 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_READ 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_READ 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_WRITE 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_WRITE 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_EDIT 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_EDIT 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_GLOB 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_GLOB 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_GREP 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_GREP 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_JOBS 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_JOBS 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_PTY 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_PTY 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_WEB_SEARCH 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_WEB_SEARCH 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_WEB_FETCH 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_WEB_FETCH 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_LSP 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_LSP 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_SESSION_QUERY 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_SESSION_QUERY 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_GOAL 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_GOAL 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_WORKFLOW 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_WORKFLOW 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_RALPH 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_RALPH 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_SUBAGENT 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_SUBAGENT 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_REPORT 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_REPORT 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOL_COMPUTER_USE 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOL_COMPUTER_USE 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section MCP_SERVERS 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 MCP_SERVERS 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section TOOLS_SDK 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 TOOLS_SDK 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section DELIVERABLE_FILE_REFERENCES 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 DELIVERABLE_FILE_REFERENCES 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section STRUCTURED_OUTPUT 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 STRUCTURED_OUTPUT 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section HARNESS_SOURCE 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 HARNESS_SOURCE 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section WEB_SURFACE 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 WEB_SURFACE 时
那么 序值输出与 dsh index.ts:131 全表一致

场景: section DEPLOYMENT_PERSONA_SUFFIX 序值
  假设 读取 SECTION_ORDERS 常量表
  当 查 DEPLOYMENT_PERSONA_SUFFIX 时
  那么 序值输出与 REQ-FR-PROMPT-7 全表逐字一致

Rule: REQ-FR-PROMPT-4 — AGENTS.md 注入形态

场景: 注入为 user 消息 system-reminder 帧
  假设 工作目录存在 AGENTS.md
  当 组装提示词时
  那么 输出内容渲染为 user 消息、包裹 system-reminder 帧、首行 "Instructions from: <path>"，而非 system section

场景: 变更与删除再注入
  假设 会话中 AGENTS.md 被修改或删除
  当 fs 工具触碰该嵌套指令文件后组装时
  那么 以 Updated/removed 语义再注入并输出更新，且触发再投影

场景: 尺寸门控与去重
  假设 指令文件超 maxSourceBytes 1MiB 或同组重复
  当 加载候选 AGENTS.md/CLAUDE.md 与 local 变体时
  那么 超限整文件跳过、maxBytes 二分截断恰好适配、同组去重、projectRoot 自 cwd 向上找 .git 标记

Rule: REQ-FR-PROMPT-6 — section 唯一性与字面保留

场景: complete section 唯一
  假设 多个提供者竞逐 complete section
  当 waterfall 结算时
  那么 生效并输出至多一个 prompt section；refreshContext 仅重跑 context 节

场景: interpolate false 保留字面
  假设 section 声明 interpolate:false 且文本含 {{var}}
  当 组装时
  那么 输出 {{var}} 按字面保留不替换

## Dependencies

- REQ-FR-TOOLS

## Source Trace

- doc/prd.md#10: 提示词组装全部要点；SECTION_ORDERS 与 CONTEXT_ORDERS 全集以 dsh 源文件 :131/:149 为权威
- doc/prd.md#22: 提示词全部以脚本从 dsh 源文件抽取生成常量，禁止手抄
- confidence: high（PRD 第 10 节）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-APPROVAL title="权限审批服务" tags=approval,permissions source=doc/prd.md -->
## Problem

审批链是安全基线：无应答者、沙箱不可用、依赖未声明一律拒绝，绝不静默放行（fail-closed）。契约细节以 dsh user-approval 源码为权威（PRD 已一手核实行号）。

## Requirements

- [REQ-FR-APPROVAL-1] ApprovalPolicy MUST 为 'ask' | 'never'；effectivePolicy MUST 为 override??config??'ask' 优先级链；`never` 在 dispatch 前由审批服务自身判 rejected（防 listener 绕过），answerer 不被派发；asked/decided 审计对仍完整产生（2026-10-29 Q-C 勘误：dsh request() 无条件 append 审计对、never 判在 decide 内——dsh user-approval/src/index.ts:224-233,270-275）。
- [REQ-FR-APPROVAL-2] request() MUST 处于 open turn 内；审计对 approval/asked 与 approval/decided 必须 turn-enclosed。
- [REQ-FR-APPROVAL-3] 应答链（UI answerer）缺席或失败 MUST fail-closed 'unavailable'；越权返回值一律归一化为 'unavailable'（dsh user-approval/src/index.ts:55 结果词表 ['allowed-once','rejected','cancelled','unavailable']、:283-291 兜底与归一化）；唯一授予值 'allowed-once'，无持久 allow-list。
- [REQ-FR-APPROVAL-4] 策略 MUST 持久化为 approval/policy 事件（log-only 不进 transcript、最后一条生效）；setPolicy 同值 no-op；切换时注入 user 消息，文案逐字 `The approval policy changed from "x" to "y" (changed by the user).`（x/y 为实际策略值）；竞速取消先到者胜出（2026-10-29 Q-E 裁决：审批应答链同步结算、AbortSignal 不跨 dylib wire，M1 竞速载体=工具管线 worker-vs-abort，先到 abort 的调用以取消性合成错误结果结算、后到结果弃置；dsh user-approval/src/index.ts:115-119 各处为 dsh 侧 signal 竞速形态）。
- [REQ-FR-APPROVAL-5] 集成：tools/pre-execute waterfall 返回 {kind:'ask'} 交 ApprovalService serviceAsk；沙箱升级（如 bash 的 sandbox_permissions）走同一 seam。

## Scenarios

Rule: REQ-FR-APPROVAL-1 — 策略语义

场景: never 策略自动拒绝
  假设 策略为 never
  当 任一工具请求审批时
  那么 自动返回 rejected（decided=rejected）且不派发 answerer；asked/decided 审计对仍完整产生

场景: 权限模式映射策略
  假设 权限模式为 danger-full-access
  当 解析审批策略时
  那么 返回策略为 never；其余非 danger 模式下默认 ask

Rule: REQ-FR-APPROVAL-2 — turn 封闭

场景: open turn 之外请求被拒
  假设 当前无 open turn
  当 调用 request() 时
  那么 请求返回错误被拒，不产生 approval/asked 事件

Rule: REQ-FR-APPROVAL-3 — fail-closed 与归一化

场景: 无 answerer fail-closed
  假设 headless 形态无 UI answerer
  当 工具请求审批时
  那么 输出结果为 unavailable，模型收到拒绝结果

场景: 词表外返回值归一化
  假设 answerer 返回结果词表之外的值
  当 审批结算时
  那么 归一化为 unavailable

场景: allowed-once 一次性授予
  假设 answerer 应答 allowed-once
  当 审批结算时
  那么 该次返回放行且不产生任何持久 allow-list

Rule: REQ-FR-APPROVAL-4 — 策略持久化与通知

场景: 策略切换落事件并通知模型
  假设 用户把策略切换为 never
  当 切换结算时
  那么 日志中出现 append approval/policy 事件（最后一条生效）且向模型注入 user-message 通知

Rule: REQ-FR-APPROVAL-5 — 统一审批 seam

场景: bash 沙箱升级走同一 seam
  假设 bash 调用携带 sandbox_permissions 升级
  当 pre-execute 返回 ask 时
  那么 走 ApprovalService 同一 seam 结算并返回 decided

Rule: REQ-FR-APPROVAL-3 — rejected 与 cancelled 结算

场景: rejected 与 cancelled 正常结算
  假设 answerer 分别应答 rejected 与 cancelled
  当 结算时
  那么 按词表原值结算，不归一化为 unavailable，不产生放行

Rule: REQ-FR-APPROVAL-2 — asked/decided 配对

场景: 正常 ask 产生 asked 与 decided 配对
  假设 open turn 内工具触发 ask 且获得应答
  当 结算时
  那么 审计输出依次产生 approval/asked 与 approval/decided 且二者均在 turn 内

Rule: REQ-FR-APPROVAL-2 — 请求 id 新鲜性

场景: 审批请求 id 每次新鲜
  假设 同一会话连续两次 ask
  当 生成 ApprovalRequestId 时
  那么 每次返回全新 randomUUID 且不复用

Rule: REQ-FR-APPROVAL-4 — 策略切换细则

场景: 同值切换 no-op
  假设 当前策略已是 never
  当 setPolicy 再设 never 时
  那么 no-op：输出无事件、不注入通知

场景: 切换文案逐字
  假设 策略从 ask 切到 never
  当 注入通知时
  那么 输出的 user 消息文本恰为 The approval policy changed from "ask" to "never" (changed by the user).

场景: 竞速取消由工具管线承载
  假设 工具调用等待审批或执行中同时发生调用方 abort 与完成
  当 竞速结算时
  那么 先到者胜出；先到 abort 的调用以取消性合成错误结果结算，后到的结算结果弃置

场景: effectivePolicy 优先级链
  假设 同时存在 override 与 config 值
  当 解析生效策略时
  那么 解析返回 override 优先于 config 优先于默认 ask

## Dependencies

- REQ-FR-SESSION

## Source Trace

- doc/prd.md#11.1: ApprovalService 契约；fail-closed 行号 :55/:62/:139/:283-291 已一手核实
- confidence: high

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-SANDBOX title="沙箱策略" tags=sandbox,security source=doc/prd.md -->
## Problem

沙箱是工具执行的安全边界。fly-rafter 需要与 dsh sandbox-policy 对齐的三预设策略与 fail-closed 执行体链。

## Requirements

- [REQ-FR-SANDBOX-1] 三预设 read-only | workspace-write | danger-full-access；默认两层并存：插件 schema 缺省 read-only（fail-safe），装配层覆盖为 `FR_PERMISSION_MODE ?? workspace-write`（对齐 dsh cordis.patch.yml:246 的 !!js 表达式）；审批策略联动公式 `mode === 'danger-full-access' ? 'never' : 'ask'`；workspace root = 进程启动 cwd（无会话 cwd 时的 fallback root 由配置提供）。
- [REQ-FR-SANDBOX-2] 每次请求 MUST 把解析后的策略文本写入 runtime-context 快照（完整当前值跟随保留历史之后，保缓存安全）；文本模板 MUST 逐字：read-only 为 `Current FR file policy: read-only. Any available operation enforced by the FR file sandbox cannot modify files in the standing mode. Do not refuse a required modification from this policy alone: try an available tool normally and follow any denial and escalation guidance it returns.`；workspace-write 为 `Current FR file policy: workspace-write. Any available operation enforced by the FR file sandbox may modify files under the session workspace: ${JSON.stringify(policy.workspaceRoot)}. Some platform temporary areas may also be writable.`（dsh sandbox-policy/src/index.ts:44-47）。
- [REQ-FR-SANDBOX-3] 执行体后端链 MUST：Linux bubblewrap → Landlock，macOS Seatbelt，Windows ACL restricted-token；不可用即 fail-closed（`sandbox-unavailable`）。
- [REQ-FR-SANDBOX-4] 文件系统 fence 与观察策略 MUST 对齐 dsh fs-sandbox / fs-observation-policy。

## Scenarios

Rule: REQ-FR-SANDBOX-1 — 三预设与覆盖

场景: 默认 workspace-write 与 root
  假设 未设置 FR_PERMISSION_MODE
  当 解析权限模式时
  那么 输出生效工作区写模式且工作区 root 为进程启动 cwd

场景: read-only 与 danger-full-access 预设
  假设 FR_PERMISSION_MODE 分别为 read-only 与 danger-full-access
  当 解析时
  那么 沙箱模式对应生效并输出，且审批按公式 mode === 'danger-full-access' ? 'never' : 'ask' 联动

场景: 两层默认并存
  假设 未设置 FR_PERMISSION_MODE 且读取插件 schema 缺省
  当 分别取插件缺省与装配生效值时
  那么 输出中插件 schema 缺省 read-only、装配层生效工作区写模式，两层并存均须复现

Rule: REQ-FR-SANDBOX-2 — 策略文本快照

场景: 解析后策略文本进入 runtime-context
  假设 任意请求准备就绪
  当 构造 runtime-context 快照时
  那么 解析后的策略文本写入快照文件，且完整当前值跟随保留历史之后

Rule: REQ-FR-SANDBOX-3 — 执行体后端链

场景: bubblewrap 缺失降级 Landlock
  假设 Linux 上 bubblewrap 不可用而 Landlock 可用
  当 工具需要沙箱执行时
  那么 降级 Landlock 执行且不报 sandbox-unavailable

场景: 后端全缺失 fail-closed
  假设 Linux 上 bubblewrap 与 Landlock 均不可用
  当 工具需要沙箱执行时
  那么 报 sandbox-unavailable，不静默放行

Rule: REQ-FR-SANDBOX-4 — 文件系统 fence

场景: workspace 外写入被拒
  假设 workspace-write 模式
  当 工具尝试写 workspace 外路径时
  那么 被文件系统 fence 拒绝，边界语义对齐 dsh fs-sandbox

Rule: REQ-FR-SANDBOX-3 — 平台后端选择

场景: 按平台解析执行体后端
  假设 分别在 linux、macos、windows 目标声明下解析
  当 选择沙箱执行体时
  那么 选路返回依次命中 bubblewrap/Landlock、Seatbelt、ACL restricted-token 链

Rule: REQ-FR-SANDBOX-4 — fence 边界语义细节

场景: fence 边界语义与 dsh 对齐
  假设 temp 根位于 workspace 内、或 workspace 与候选路径互为包含
  当 判定边界时
  那么 工作区内 temp 根返回错误拒绝（不因在工作区内而放行）、双向包含合并能力、缺失路径按拼写比较；观察状态策略（dsh fs-observation-policy）属 fs 工具域，随工具切片验证（2026-10-29 Q-F 裁决）

## Dependencies

- REQ-FR-CONFIG

## Source Trace

- doc/prd.md#11.2: 三预设表、FR_PERMISSION_MODE 覆盖、执行体后端链、fail-closed
- confidence: high

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-COMPACTION title="上下文管理与压缩" tags=compaction,context source=doc/prd.md -->
## Problem

长会话超出模型上下文窗口。fly-rafter 需要与 dsh compaction / compaction-basic 对齐的压缩契约：summarizer 提示词逐字、剪枝、图片卸载与 spill 溢出存储，经 surface replace-op 落地。

## Requirements

- [REQ-FR-COMPACTION-1] 压缩契约与默认后端 MUST 对齐 dsh compaction / compaction-basic；summarizer 提示词常量 COMPACTION_INSTRUCTION MUST 逐字引用 dsh summarizer.ts:32-147（9 个固定 ## 节名与合并非复制既有 <compacted-summary> 规则在内）。
- [REQ-FR-COMPACTION-2] 触发数学 MUST：thresholdTokens = floor(min(contextWindow × 0.8, messageBudget − 65536))；messageBudget = contextWindow − reservedCompletionTokens；reserved = routed requestHeader maxTokens ?? adapter defaultMaxTokens ?? 0；缺上下文窗 → 警告一次后跳过；自动触发挂 agent/pre-step，仅 measured totalTokens ≥ thresholdTokens 时触发且剪枝后复查；pre-step 压缩失败警告 `step compaction failed: <msg>; continuing the turn` 后继续 turn。
- [REQ-FR-COMPACTION-3] 摘要请求 MUST：消息组成为（表面节点 0 为 system/message 时的 system head）+ 影子区消息按表面序 + 会话工具（自 request header）+ 恰一条 user 消息全文为 COMPACTION_INSTRUCTION；摘要目标 = 配置 summarizationProvider/Model 对 > 最新 routed request header > agent options，全无报错 "no provider/model available for summarization: ..."；provider/model 必须成对设置；调用 maxTokens = config.maxTokens（默认 headroomTokens 65536）。
- [REQ-FR-COMPACTION-4] 摘要 fail-closed MUST：finish error/aborted → LlmError；max-tokens → 错误码 'MAX_TOKENS' 文案 "summarization truncated at the token cap (incomplete checkpoint)"；image 输出拒绝 UNSUPPORTED_CONTENT；空文本 → "summarization produced no text summary content"。
- [REQ-FR-COMPACTION-5] 替换消息 MUST 为 CHECKPOINT_PREAMBLE（"This is an automatically generated checkpoint condensing an earlier span..."）+ `<compacted-summary>` 包裹摘要 + 收尾标记；收缩门：框架后估算 MUST 小于影子区 tokens 否则 "summary is not smaller than the shadowed content (N estimated framed tokens >= M)"；摘要错误经 waterfall 'compaction/summary-error'（recover 默认 false）裁决，重试时重备输入。
- [REQ-FR-COMPACTION-6] 保留 MUST：retainRatio 0.16 → retainTokens = floor(messageBudget × 0.16)；retainRatio ≥ thresholdRatio 拒绝装载；resolved retainTokens ≥ thresholdTokens 拒绝装载；选区永不含 node-0 的 system/message（firstIdx=1）、自尾累积至 retainTokens、边界回退到 toolPairingBalancedBefore 使 assistant tool-call/result 对不拆分、无可压缩返回 null。
- [REQ-FR-COMPACTION-7] 溢出恢复 MUST：agent/request-error 码 CONTEXT_WINDOW_EXCEEDED → 剪枝 + retainTokens 0 强制压缩，成功 {kind:'retry'}；计数器在 idle 与每 assistant/message 重置；耗尽透传原错误；表面已收缩后压缩失败仍重试；自动压缩仍超限报 "compaction still above threshold after N compaction attempts (X estimated tokens >= threshold Y)"。
- [REQ-FR-COMPACTION-8] 压缩 MUST 以持久括弧落地：compaction/start … compaction/summary + replace-surface user/message … compaction/end；失败 close 留可检测未配对 start；摘要结算后 MUST 全表面稳定性复查。
- [REQ-FR-COMPACTION-9] 工具结果剪枝 MUST：仅触 tool/result 表面事件；度量=文本块 Unicode 码点（非文本块计 0）；total > 8192 才剪；移除段 = [4096, total−1024) 码点区间；标记仅在首个相交块插入一次，文本逐字 `\n\n[... tool result middle pruned ...]\n\n`；非文本块保序；替换结果须更小且 ≤ threshold；每次替换 append compaction/prune 影子事件 + surfaceOp replace 的 tool/result（sourceEventSeqs=[seq]）；配置校验 head+marker+tail ≤ threshold。
- [REQ-FR-COMPACTION-10] spill MUST：max-inline-tokens 12500（省略=禁用）；挂 tools/post-execute 的 accepted 结果（跳过 exec.name==='read' 与纯文本 PTC 子调用）并限界 PTC dispatch 日志；定价=文本估算 + 每图模型 adapter 图像定价；超限全文落盘（图片渲染为 `[Image: <readonlyPath>; <mediaType>; <w>x<h>. Use read_image to view it.]`）；模型面替换 = 保留头 + `\n\n[...]\n\n` + 保留尾 + footer `(Omitted N bytes.[ Omitted M images.] Full formatted result stored at: <locator>. <retrievalHint>)`；预算预留最坏 notice 后头尾对半、图片不可分、surrogate 安全切片；任一步失败警告 `spill-policy: ...; keeping the inline content` 保留内联；存储布局 `<root>/session-<sha256(sessionId) 前 12hex>/<12hex 随机>-<encodedName>`、文件 0600 目录 0700、缺省 root=OS temp 下 mkdtemp `dsh-spill-XXXXXX`；启动清扫删 mtime 超清理期（默认 30 天、0 禁用）并剪空目录。
- [REQ-FR-COMPACTION-11] /compact MUST：仅空闲 agent（busy → "manual compaction requires an idle agent with no waking queued work"）；选区 retainTokens 0；成功 → `Compacted N history items (~M tokens).`；无可压缩 → 'No compactable history yet.'；取消 → "Compaction cancelled."；错误码 busy/cancelled/changed/summary/commit/persistence 各有固定文案；落地前 ctx.sessions.flush 确保持久。
- [REQ-FR-COMPACTION-12] 图片卸载恢复 MUST（dsh compaction-image-offload 1:1）：agent/request-error 码 IMAGE_OFFLOAD_REQUIRED 且 failure.offloadImages 已定义且未中止 → 按 failed 请求输入序扫 user/message|tool/result 表面事件，深度优先图序（含已卸载与嵌套）选最旧未卸载 occurrence，append 持久 `image/offload` 决策事件 `{targets:[{seq,imageIndexes}]}`（索引严格递增、每 seq 至多一 target），返回 {kind:'retry'}（持久表面修复：不耗重试预算、不记 retry 事件）；无可卸载或中止 → next()。compaction/summary-error waterfall：LlmError 同码同位 → 对 sourceEventSeqs 同法卸载 → recover=true；非该码/未定义/不可卸载 → next()（默认 false）。image/offload 投影 MUST fail-closed：data 单键 targets 非空数组、target 恰 {seq,imageIndexes}、索引严格递增非负安全整数、seq 为当前表面节点、源为 user/message|tool/result、无重复 seq、选中 occurrence 未卸载且存在——违者报错；合法 targets 将选中图置 offloaded:true，消息身份与节点不变；后续请求对已卸载 occurrence 发送占位文本（PRD 19.2 条 14 的 message projection 机制随本消费方补加）。

## Scenarios

Rule: REQ-FR-COMPACTION-1 — 契约与 summarizer 提示词

场景: summarizer 提示词逐字一致
  当 以脚本抽取 summarizer 提示词常量时
  那么 输出与 dsh summarizer.ts:32-147 逐字一致，含 9 个固定 ## 节名与合并非复制规则

场景: 摘要请求消息组成
  假设 压缩启动且表面节点 0 为 system/message
  当 构造摘要请求时
  那么 消息包含 system head、影子区消息按表面序、会话工具与恰一条全文为指令的 user 消息

Rule: REQ-FR-COMPACTION-2 — 触发数学

场景: 阈值计算与触发
  假设 上下文窗 200000、routed maxTokens 8192
  当 计算 thresholdTokens 时
  那么 返回取 floor(min(200000×0.8, (200000−8192)−65536)) 且 measured totalTokens 达阈值即在 pre-step 触发

场景: 缺上下文窗跳过
  假设 adapter 未声明上下文窗
  当 解析目标压力时
  那么 输出警告一次后跳过该 provider/model，不报错中断

场景: 剪枝后复查
  假设 触发时先执行工具结果剪枝
  当 剪枝结算后
  那么 复查输出 totalTokens，已低于阈值则不再压缩

Rule: REQ-FR-COMPACTION-3 — 摘要目标与参数

场景: 目标三级回退
  假设 依次配置摘要对、缺省摘要对两种部署
  当 选摘要目标时
  那么 配置对优先于最新 routed header 再优先于 agent options，缺配对拒绝装载，全无报 no provider/model available for summarization

Rule: REQ-FR-COMPACTION-4 — fail-closed

场景: max-tokens 截断拒绝
  假设 摘要流以 max-tokens 结束
  当 结算时
  那么 错误码 MAX_TOKENS 文案 summarization truncated at the token cap (incomplete checkpoint)

场景: 空文本拒绝
  假设 摘要流成功但零文本
  当 结算时
  那么 返回错误 summarization produced no text summary content

Rule: REQ-FR-COMPACTION-5 — 替换与收缩门

场景: 替换消息形状
  假设 摘要文本就绪
  当 构造替换 user 消息时
  那么 输出为 CHECKPOINT_PREAMBLE 加 <compacted-summary> 包裹与收尾标记

场景: 收缩门拒绝
  假设 框架后估算不小于影子区 tokens
  当 结算替换时
  那么 返回错误拒绝（summary is not smaller than the shadowed content (N estimated framed tokens >= M)）

场景: summary-error waterfall 默认不恢复
  假设 摘要调用失败
  当 compaction/summary-error waterfall 裁决时
  那么 返回 recover 默认 false；重试时重备输入

Rule: REQ-FR-COMPACTION-6 — 保留与选区

场景: 保留边界与配平回退
  假设 尾部累积越过 retainTokens 且下一节点是半个 tool 对
  当 选区结算时
  那么 边界输出回退到配平位置使 assistant tool-call/result 对不拆分，且永不含 node-0

场景: 非法保留配置拒绝装载
  假设 retainRatio ≥ thresholdRatio 或 resolved retainTokens ≥ thresholdTokens
  当 插件装载时
  那么 拒绝并报明确错误

Rule: REQ-FR-COMPACTION-7 — 溢出恢复

场景: 上下文超限恢复重试
  假设 请求失败码 CONTEXT_WINDOW_EXCEEDED
  当 恢复结算时
  那么 剪枝并以 retainTokens 0 强制压缩，成功返回 retry 且计数器随后续 assistant/message 重置

场景: 恢复耗尽透传
  假设 恢复重试次数耗尽仍失败
  当 结算时
  那么 透传原始请求错误

Rule: REQ-FR-COMPACTION-8 — 持久括弧

场景: 括弧事件序列
  假设 一次压缩成功
  当 检查日志时
  那么 日志输出包含 compaction/start 与 compaction/summary、replace-surface 与 compaction/end 的完整序列，失败 close 留可检测未配对 start

场景: 全表面稳定性复查
  假设 摘要结算时表面已被并发修改
  当 复查时
  那么 输出检出变化并按稳定性规则处理（放弃或重试）

Rule: REQ-FR-COMPACTION-9 — 剪枝细则

场景: 剪枝度量与标记
  假设 某工具结果含 10000 码点文本与非文本块
  当 剪枝结算时
  那么 输出仅按文本码点计总量，超 8192 才剪，移除 [4096, total−1024) 段，标记一次逐字 \n\n[... tool result middle pruned ...]\n\n，非文本块保序

场景: 剪枝落盘形态
  假设 一次剪枝生效
  当 检查日志时
  那么 日志中出现 append compaction/prune 影子事件与 surfaceOp replace 的 tool/result 且 sourceEventSeqs 恰含原 seq

Rule: REQ-FR-COMPACTION-10 — spill

场景: spill 替换形状与 footer
  假设 某工具结果估算超 12500 tokens
  当 spill 结算时
  那么 全文落盘为文件、内联替换为头加 [...] 加尾加逐字 footer (Omitted N bytes.[ Omitted M images.] Full formatted result stored at: <locator>. <retrievalHint>)，read 工具与纯文本 PTC 子调用豁免

场景: spill 存储与清扫
  假设 多会话产生 spill 文件且存在超 30 天旧文件
  当 启动清扫运行时
  那么 删除超期文件并剪空目录，路径为 session-<sha256 前 12hex> 布局、文件 0600 目录 0700

场景: spill 失败保留内联
  假设 spill 落盘或替换任一步失败
  当 结算时
  那么 输出警告 spill-policy: ...; keeping the inline content 并保留内联原文

Rule: REQ-FR-COMPACTION-12 — 图片卸载恢复

场景: 溢出卸载恢复重试
  假设 provider 以 IMAGE_OFFLOAD_REQUIRED 拒绝且 failure.offloadImages 为 2
  当 request-error 恢复结算时
  那么 记录 image/offload 决策选中保留面最旧的 2 个未卸载输入图并返回 retry，不耗重试预算不记 retry 事件；无可卸载则透传 next()

场景: 摘要失败卸载恢复臂
  假设 摘要调用失败码为 IMAGE_OFFLOAD_REQUIRED
  当 compaction/summary-error waterfall 裁决时
  那么 影子区按序卸载最旧未卸载输入图返回 recover=true；非该码默认 false

场景: 卸载投影 fail-closed
  假设 image/offload 事件 targets 含重复 seq 或越界索引或重复卸载
  当 投影重放时
  那么 返回错误拒绝；合法 targets 将选中图置 offloaded:true 且消息身份与节点不变

Rule: REQ-FR-COMPACTION-11 — 手动压缩

场景: /compact 空闲限定与文案
  假设 agent 忙碌时执行 /compact
  当 结算时
  那么 返回错误 manual compaction requires an idle agent with no waking queued work；空闲成功时回 Compacted N history items (~M tokens).，无历史回 No compactable history yet.

## Dependencies

- REQ-FR-SESSION
- REQ-FR-LLM

## Source Trace

- doc/prd.md#12: 契约与默认后端对齐 compaction/compaction-basic；summarizer.ts:33 逐字；剪枝参数；图片卸载；spill max-inline-tokens 12500；/compact 触发
- confidence: high

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-LLM title="模型接入层与三 provider" tags=llm,provider source=doc/prd.md -->
## Problem

模型接入是 harness 的动力源。fly-rafter 需要统一的 LlmAdapter seam 与流协议（StreamChunk 七种），第一天交付三个 provider 插件，且不带任何 dsh 私有 wire 扩展。

## Requirements

- [REQ-FR-LLM-1] LlmAdapter trait MUST（Rust 方法名按 PRD 5.1 用 snake_case）：唯一必须实现 `stream(options) -> StreamChunk 流`；另有 provider_info / resolve_model / prepare_call / list_models / provider_retry_policy / image_request_pricing / image_request_target（dsh 源码勘误：PRD 曾漏 imageRequestTarget [llm/src/index.ts:248-250]）；prepare_call 支持代际绑定防竞态。
- [REQ-FR-LLM-2] GenerateOptions MUST 为 Rust 结构体（snake_case 字段）：provider/model/messages/tools/tool_history/temperature/max_tokens/stop/signal/session_id/purpose（`compaction` | `session-title`）。
- [REQ-FR-LLM-3] StreamChunk MUST 为七种：block-start / text-delta / reasoning-delta / tool-call-delta / block-end / usage / finish（finish 携带重放信封）；block 索引关联交错 delta；tool arguments 保持原始 JSON 字符串直到 tool/call 事件 unparsed 存储；usage MUST 在 terminal finish 之前。
- [REQ-FR-LLM-4] 三个 provider 插件 MUST 第一天交付：fr-llm-deepseek（默认，Anthropic Messages 协议，base-url `https://api.deepseek.com/anthropic`，头 `anthropic-version: 2023-06-01`，含 Files API 与图片，SSE 解析，不带任何 dsh 私有 wire 扩展——无 dsh_session_log / dsh_plugin_packages / x-deepseek-harness-*）；fr-llm-openai（OpenAI-compatible，base-url/model/key 全可配）；fr-llm-anthropic（Anthropic 官方端点）。
- [REQ-FR-LLM-5] 鉴权经环境变量/配置；headless 与 SDK 形态 MUST NOT 挂交互式凭证库（对齐 dsh headless 禁用 credentials 的做法）。

- [REQ-FR-LLM-6] 装配结算 MUST：已 close 索引上的 delta 忽略、重复 close 忽略、无 finish 默认 stop、缺 id 或 name 兜底；max-tokens 丢弃全部 tool-call 块且 envelope 同步过滤；中断仅保留非空白 text 与 reasoning；ReplayEnvelope 为 {response, blocks}，丢块同位置过滤、长度不等整体丢弃（dsh assembler.ts:49-189）。
- [REQ-FR-LLM-7] assistant/message 内嵌流持久化打包 MUST 为四 record 类：text / reasoning / tool-call-chunks / chunk；时间为 dt 差分；id/name 不全的 tool-call-delta 落 raw record；block-start/end、usage、finish 恒 raw record（dsh assistant-stream.ts:107-190）。
- [REQ-FR-LLM-8] prepare_call 代际绑定 MUST：PreparedAdapterCall 冻结元数据；stream 一次性，二次派发报 INVALID_PREPARED_CALL；callConfigEquals 防跨代 capability 漂移（dsh llm/src/index.ts:956-1020）。
- [REQ-FR-LLM-9] 重试策略 MUST：mode normal（maxRetries 5、retryableCodes 五类）| always；backoff 500ms 起步、上限 10s、jitter 0.1 对称抖动；执行方为独立 retry 插件挂 agent 失败步扩展点（dsh retry-policy.ts:211-262）。
- [REQ-FR-LLM-10] fr-llm-deepseek 协议细则 MUST：messagesApiRoot 强制补全 /v1 后缀；SSE 经事件解析器，帧 event 名与 body.type 不一致 → 错误码 MALFORMED_RESPONSE；message_stop 三重校验（stop_reason 合法 + 全部块 closed + tool arguments 为合法 JSON）；stop_reason 按映射表转 finish kind；usage 自 message_start 起底、后续 delta 覆盖。
- [REQ-FR-LLM-11] 其余 provider 适配语义 MUST：适配层永不中途 throw，错误以 usage + finish(kind error/aborted) 事件收尾；toolcall_end 将已解析参数 stringify 回原始串（与 deepseek 逐段拼接同契约）；toolUpdate 能力三 provider 均无声明（2026-10-27 A2 裁决勘误）：anthropic in-history 需双 compat 旗标（ANTHROPIC_COMPAT_GATE withhold，手声明路由不可配）+内置 catalog（fr 无，19.2 条 20）结构性不可达；fr-llm-openai 两协议维持 Q74-B 无能力判定（COMPLETIONS/RESPONSES_COMPAT_GATE 双 withhold）；一律基线折叠语义（工具全集每请求重发），延迟装载不可用（真源 llm-pi-ai models.ts:75-92、anthropic-messages.ts:1141-1142；原 Q59-a 引证 stream.ts:202-227 有误系 toStreamChunks error→finish 段）。
- [REQ-FR-LLM-12] 三 provider 形态与命名 MUST（2026-10-25 Q56A/Q57B/Q58 裁决，PRD 决策 37）：三 crate 平切维持（fr-llm-deepseek/fr-llm-openai/fr-llm-anthropic；1:1 口径=行为与协议对齐，不镜像 dsh TS 包结构——dsh 真实形态为 llm-deepseek 直连 + llm-pi-ai 库背书多路由）；fr-llm-openai MUST 实现 openai-completions 与 openai-responses 两协议，fr-llm-anthropic 实现 anthropic-messages；fr-llm-deepseek 保留 dsh 自有 DEFAULT_MODELS 内置目录（2 条目逐字），fr-llm-openai 与 fr-llm-anthropic 第一天 MUST NOT 内置模型 catalog——路由 models 全手声明、请求引用未声明模型即报错（fail-closed，19.2 条 20）；attribution User-Agent MUST 为 `fly-rafter/<version> (+<url>)` 格式（version 取 CARGO_PKG_VERSION；url = 'https://github.com/greatwallisme/fly-rafter'，2026-10-25 用户给定，去 .git 对齐 dsh attribution.ts:43 主页形态）且缺省不可抑制；重放信封 response.kind：deepseek 侧 'deepseek-messages' 逐字保留、openai 族 'fr-openai'、anthropic 族 'fr-anthropic'、不可用重放降级哨兵 'fr-foreign'（adapter 私有 durable 元数据值域=自有命名，非会话 v4 结构字段）；fr-llm-deepseek Files 上传文件名前缀逐字 'dsh-'（同 endpoint+key 命名空间与 dsh 共享上传池，配额回收互通，用户裁决接受），upload-index 路径 <FR_HOME>/llm-deepseek/files-v3.json（formatVersion 3）。
- [REQ-FR-LLM-13] 重试策略解析诊断 MUST（2026-10-25 Q60-A 裁决，PRD 决策 38）：resolveRetryPolicy/resolveBackoff 全部八条拒绝消息与 dsh retry-policy.ts:128-193 逐字同文——形 `{path}.{field} must be ...`，backoff 臂路径带 `.backoff` 中段（调用方传完整 path 前缀，对齐 dsh config.ts:500/327 调用形）；normal 臂校验顺序 maxRetries→retryableCodes→backoff 同 dsh 臂内顺序；dsh mode 臂与 validateKeys unknown-key 臂由 fr 类型层与 provider 反序列化层承载（无运行时文本，非缺口）。
- [REQ-FR-LLM-14] file 块消费投影 MUST（2026-11-22 缺陷修复补遗，dsh llm/src/index.ts:1096-1100 + content.ts:136-208 真源；2026-11-22 用户裁定补条款）：请求派发前（dsh 对位=runtime adapterStream，fr 对位=各 provider adapter 请求准备最前部）对整个请求历史做无条件 file→handle 文本投影——`contentHasFile` 命中即 `projectFilesToText`，每个 `{type:"file"}` 块替换为 text 块 `fileHandleText(ref, readonlyPath)`，块序与其余块不动；投影对三 provider 全路由生效（no provider receives file blocks natively），无 file 块的历史零改动原样返回；句柄文本逐字对齐 dsh content.ts:151-159 两臂——有路径 `[File "<name>" (<bytes> bytes, sha256:<digest 前 8 hex>): verbatim read-only copy saved at "<path>". Read that path with your file tools when its contents are needed; copy it to a writable location before modifying it. When delegating file work, include this saved path in the delegation prompt; only subagents sharing this execution environment can read it.]`、无路径（attachments 解析拒绝或 fs 面不可达，降级不抛错对齐 dsh fileReadPath catch 臂）`[File "<name>" (<bytes> bytes, sha256:<digest 前 8 hex>) was uploaded, but the current execution environment cannot access a readable path. Report that limitation if its contents are needed; do not claim to have read it.]`；digest 取 attachmentId `sha256:` 前缀后 8 hex、名称以 dsh quoted 形包裹；路径解析链 = attachments face `fileHostPath`（fr-wire 方法号 9，dsh attachment fileHostPath 对位）→ fs face `processPathFromHostPath`；任一段缺席/拒绝该次投影降级 no-path 臂，请求不得因此失败；投影后历史中不得残留任何 file 块（Messages 序列化器对 file 的 unsupported 拒绝仅为防御性不变量，正常路径不可达）。
- [REQ-FR-LLM-15] provider 流式增量交付 MUST（2026-11-23 缺陷修复补遗，bug.md 根因闭环）：三 provider 的 chunk 通道 MUST 在 worker 尚未结束时增量交付——sender 每次入队后唤醒消费者（复用 `fr-llm::chunk_channel::chunk_channel`，每 `ChunkSender::send` 唤醒一次），且关闭时先释放内层 `Sender` 再唤醒（否则被唤醒的消费者对着仍存活的 sender 复查得 Empty 再次 park，形成丢失唤醒、终态永不结算；dsh 对位=AsyncIterable 每 yield 即交付）；禁令：senders MUST NOT 只在 worker 结束处唤醒一次（该形态使第 2 个 chunk 起全部滞留至整段响应结束才一次性 drain，四入口（TUI/headless/ACP/SDK）全部失去增量输出，思考与正文在结算帧整段闪现）；回归钉测 MUST 覆盖「worker 仍 park 于未闭合响应时 hub 已能 drain 出前缀 chunk」与「末次 drop 先关闭后唤醒」两点。

## Scenarios

Rule: REQ-FR-LLM-1 — adapter 契约

场景: prepare_call 代际绑定防竞态
  假设 同一 session 连续两次 prepare_call
  当 持过期代际句柄发起调用时
  那么 过期句柄返回错误被拒

Rule: REQ-FR-LLM-2 — GenerateOptions

场景: purpose 标记传递
  假设 压缩引擎与标题生成分别发起请求
  当 构造 GenerateOptions 时
  那么 返回的 purpose 分别为 compaction 与 session-title

Rule: REQ-FR-LLM-3 — StreamChunk 序

场景: usage 先于 terminal finish
  假设 一次流式请求正常结算
  当 消费 StreamChunk 流时
  那么 usage chunk 出现在 terminal finish 之前

场景: tool arguments 原始串保持
  假设 流中 tool-call-delta 交错到达
  当 拼接 arguments 时
  那么 拼接结果输出与 provider 原始 JSON 字符串逐字节一致，tool/call 事件按 unparsed 存储

Rule: REQ-FR-LLM-4 — 三 provider

场景: deepseek 无私有 wire 扩展
  假设 使用 fr-llm-deepseek 发起请求
  当 检查发出的 HTTP 请求时
  那么 请求输出目标为 base-url 加 anthropic-version 头，且无 dsh_session_log、dsh_plugin_packages 与 x-deepseek-harness 头

场景: openai base-url 覆盖
  假设 配置了自定义 base-url
  当 fr-llm-openai 发起请求时
  那么 请求发往配置端点而非硬编码地址并返回响应

场景: anthropic 官方端点
  假设 使用 fr-llm-anthropic
  当 发起请求时
  那么 请求发往 Anthropic 官方端点，输出协议头正确

Rule: REQ-FR-LLM-5 — 鉴权来源

场景: headless 与 SDK 无交互凭证库
  假设 headless 或 SDK 形态启动
  当 检查装配与凭证读取时
  那么 凭证仅从环境变量与配置读取，装配输出中无交互式凭证库插件

Rule: REQ-FR-LLM-4 — SSE fixture 回放

场景: dsh 录制 SSE 回放产出相同 chunk 序
  假设 以 dsh 真实响应录制的 SSE fixture 为输入
  当 三 provider 的 SSE 解析器回放该 fixture 时
  那么 产出的 StreamChunk 序列输出与 dsh 解析结果一致

Rule: REQ-FR-LLM-2 — 参数透传

场景: 采样参数透传 wire
  假设 GenerateOptions 携带 temperature、max_tokens 与 stop
  当 provider 构造协议请求时
  那么 三者按协议字段透传并返回响应

Rule: REQ-FR-LLM-6 — 装配结算

场景: max-tokens 与中断的块处理
  假设 流分别以 max-tokens 结束与中途中断
  当 装配结算时
  那么 max-tokens 丢弃全部 tool-call 块且 envelope 同步过滤（输出无 tool-call 块）；中断仅保留非空白 text 与 reasoning

Rule: REQ-FR-LLM-3 — StreamChunk 枚举与装配（枚举生成）

场景: chunk block-start 字段
  假设 适配器流式输出
  当 产生 block-start chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk text-delta 字段
  假设 适配器流式输出
  当 产生 text-delta chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk reasoning-delta 字段
  假设 适配器流式输出
  当 产生 reasoning-delta chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk tool-call-delta 字段
  假设 适配器流式输出
  当 产生 tool-call-delta chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk block-end 字段
  假设 适配器流式输出
  当 产生 block-end chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk usage 字段
  假设 适配器流式输出
  当 产生 usage chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: chunk finish 字段
  假设 适配器流式输出
  当 产生 finish chunk 时
那么 chunk 字段输出与 dsh types.ts 470 行定义逐字一致

场景: usage 强制先于 finish
  假设 正常结算流
  当 消费 chunk 序列时
  那么 usage 出现在 terminal finish 之前且其后无任何 chunk

场景: 重复 close 忽略
  假设 同一 block 索引收到两次 block-end
  当 装配时
那么 首次生效后续忽略，日志中仅出现一次

场景: delta 落在已关闭块
  假设 delta 的目标块已 block-end
  当 装配时
那么 该 delta 被忽略且不输出

场景: 缺 finish 默认 stop
  假设 流结束但无 finish chunk
  当 装配时
那么 默认返回 finish kind 为 stop

Rule: REQ-FR-LLM-7 — 持久化打包

场景: 内嵌流四 record 打包
  假设 一次成功 step 的 StreamChunk 全集
  当 打包进 assistant/message 时
  那么 输出 text 与 reasoning 与 tool-call-chunks 与 chunk 四类 record、dt 差分时间、id/name 不全的 tool-call-delta 落 raw、block-start/end 与 usage 与 finish 恒 raw

Rule: REQ-FR-LLM-8 — prepared call 一次性

场景: 二次派发拒绝
  假设 同一 PreparedAdapterCall 的 stream 已被消费
  当 再次派发时
  那么 返回错误 INVALID_PREPARED_CALL；callConfig 跨代 capability 不匹配亦被拒

Rule: REQ-FR-LLM-9 — 重试数值

场景: normal 模式五次退避
  假设 retryable 错误连续发生
  当 重试结算时
  那么 返回最多 5 次、backoff 500ms 起步 10s 封顶、jitter 0.1 对称抖动；always 模式不限次数

Rule: REQ-FR-LLM-10 — deepseek 协议细则

场景: /v1 补全与 SSE 帧校验
  假设 配置根地址缺 /v1 且录制帧 event 名与 body.type 不一致
  当 构造请求与解析 SSE 时
  那么 请求路径强制补全 /v1，不一致帧报 MALFORMED_RESPONSE

场景: message_stop 三重校验
  假设 stop_reason 非法、或存在未闭合块、或 tool arguments 非合法 JSON
  当 message_stop 校验时
  那么 三种情形均返回错误拒绝；其余情形 stop_reason 按映射表转 finish kind、usage 以 message_start 起底被 delta 覆盖

Rule: REQ-FR-LLM-11 — 适配层收尾与 toolUpdate

场景: 错误不中途抛出
  假设 上游连接中途失败
  当 适配层结算时
  那么 发 usage 与 finish(kind error) 收尾而非 panic；toolcall_end 参数串与 provider 原始串逐字节一致

场景: toolUpdate 能力差异
  假设 同一工具更新分别路由到 anthropic 与 fr-llm-openai 两协议模型（2026-10-27 A2 修订）
  当 应用更新时
  那么 请求输出中三 provider 均无 toolUpdate 能力——anthropic in-history 需双 compat 旗标（withhold 不可配）+内置 catalog（fr 无）结构性不可达；openai 两协议维持 Q74-B 判定；一律基线折叠（工具全集每请求重发），延迟装载不可用

Rule: REQ-FR-LLM-12 — 形态与命名

场景: openai 路由未声明模型报错
  假设 fr-llm-openai 路由未声明 models
  当 请求引用任一模型 id 时
  那么 请求被拒且错误指名未声明模型，不回退任何内置目录

场景: attribution 头格式与不可抑制
  假设 任意 provider 发起请求
  当 构造 User-Agent 时
  那么 输出值为 fly-rafter/<version> (+https://github.com/greatwallisme/fly-rafter) 格式、version 取 crate 元数据，且不存在不携带 attribution 的请求路径

场景: 重放信封 kind 命名
  假设 三 provider 各自产出重放信封
  当 读取 response.kind 时
  那么 输出 deepseek 侧为 'deepseek-messages'、openai 族为 'fr-openai'、anthropic 族为 'fr-anthropic'；不可用重放降级走 'fr-foreign' 哨兵

场景: Files 前缀与索引路径逐字
  假设 fr-llm-deepseek 经 Files API 上传一张请求图片
  当 检查 provider 端文件名与本地索引时
  那么 文件名以 'dsh-' 开头、索引位于 <FR_HOME>/llm-deepseek/files-v3.json 且 formatVersion 为 3

Rule: REQ-FR-LLM-13 — 重试策略解析诊断

场景: 诊断文案与校验顺序逐字钉死
  假设 用户在 provider 配置中写非法 retryPolicy
  当 resolveRetryPolicy 拒绝时
  那么 输出八条消息与 dsh retry-policy.ts:128-193 逐字同文（含 .backoff 路径中段）、normal 臂校验顺序 maxRetries 先于 retryableCodes 先于 backoff

Rule: REQ-FR-LLM-14 — file 块消费投影

场景: file 块派发前投影为句柄文本
  假设 请求历史含 {type:"file"} 块且 attachments fileHostPath 与 fs 面均可达
  当 任一 provider adapter 准备请求时
  那么 发往序列化层的历史无任何 file 块，原位为 text 块句柄文本（含文件名、字节数、digest 前 8 hex 与 verbatim read-only copy saved at 路径），块序与其余块逐字不动

场景: 无 file 块零投影
  假设 请求历史不含 file 块
  当 准备请求时
  那么 历史原样返回，无任何块替换或消息拷贝

场景: attachments 解析拒绝降级 no-path 臂
  假设 请求历史含 file 块且 attachments face 拒绝该引用
  当 准备请求时
  那么 请求不失败，句柄文本降级为 cannot access a readable path 臂逐字文案

场景: fs 面不可达降级 no-path 臂
  假设 请求历史含 file 块且 fs face processPathFromHostPath 拒绝
  当 准备请求时
  那么 请求不失败，句柄文本降级为 cannot access a readable path 臂逐字文案

场景: 毒化历史 resume 后可正常回合
  假设 会话日志含 file 块（投影接线前提交的会话）
  当 resume 后 deriveMessages 重建历史并发起新 turn
  那么 请求派发前投影生效，turn 正常完成且不再报 UNSUPPORTED_CONTENT

场景: 无 attachments store 时投影降级
  假设 装配不含 attachment store 且请求历史含 file 块
  当 准备请求时
  那么 请求不失败，句柄文本为 no-path 臂逐字文案

Rule: REQ-FR-LLM-15 — provider 流式增量交付

场景: worker 未结束时 hub 已能取到前缀 chunk
  假设 provider 响应的 SSE 体在首个 delta 后阻塞于未闭合的 gate
  当 hub 的 drain 在 gate 打开前轮询该 generation 时
  那么 在 worker 结束前即取到非空前缀批次且 done 为 false（增量交付，非结算整批）

场景: 末次 sender 关闭先于唤醒
  假设 消费者已 park 在 gate 上且 channel 已注册其 waker
  当 最后一个 sender 句柄 drop 时
  那么 drop 先释放内层 Sender 再唤醒；被唤醒的消费者复查即见关闭（Ready(None)），不得对着存活 sender 得 Empty 再 park（丢失唤醒）

## Dependencies

- REQ-FR-CONFIG

## Source Trace

- doc/prd.md#13.1: LlmAdapter seam、StreamChunk 七种、usage 先于 finish、prepare_call 代际绑定
- doc/prd.md#13.2: 三 provider 表；deepseek 无私有 wire 扩展（19.3）
- doc/prd.md#19.3: 仅标准 Anthropic Messages 协议
- confidence: high
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）
- doc/prd.md#13.2（2026-10-25 Q56A/Q57B/Q58 裁决段）+ PRD 决策 37 + 19.2 条 20：三 crate 平切/catalog 缺位/attribution/重放 kind/Files 前缀与索引路径
- Q58-1a url 已给定回填（2026-10-25，去 .git 对齐 dsh 主页形态）；Q59-a 已勘误落条款；Q60-A 已落 LLM-13 与场景（retry 诊断逐字）——本块无悬置
- LLM-14（2026-11-22 缺陷修复补遗）：dsh packages/llm/llm/src/index.ts:1096-1100（adapterStream 派发前无条件 projectFilesToText）+ content.ts:136-208（contentHasFile/fileHandleText 两臂/projectFilesToText）+ llm-deepseek serialize.ts:65-79（input() 对 file 的 unsupported 仅防御）；fr 侧 project_files_to_text/file_handle_text 已移植未接线（fr-llm projection.rs），本条款补消费接线义务
- LLM-15（2026-11-23 缺陷修复补遗，bug.md）：三 provider 的 ChannelStream + worker 线程 mpsc 自初始即「只在 worker 结束 wake 一次」，第 2 个 chunk 起全部滞留至整段响应结束才一次性 drain——四入口失去增量输出（非近期回归，形如 fr-llm-deepseek 初引入即带缺陷）；dsh 对位=AsyncIterable 每 yield 即交付；修复收敛为 fr-llm chunk_channel 唯一共享实现（每 send 唤醒）并纠正 drive_stream 抢占式唤醒前提；末次 drop 先释放 Sender 后唤醒以杜绝丢失唤醒

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-MCP title="MCP 客户端" tags=mcp,tools source=doc/prd.md -->
## Problem

MCP 是外部工具接入通道。fly-rafter 需要与 dsh mcp-client 对齐的 transport 与动态工具注册。

## Requirements

- [REQ-FR-MCP-1] fr-mcp MUST 支持 stdio 与 Streamable HTTP 两种 transport：stdio 子进程环境 = 净化父环境 + 配置 env；http 携 url/headers（对齐 dsh mcp-client/index.ts:119-142、transport.ts:22-36）。
- [REQ-FR-MCP-2] 服务器名 MUST 匹配 [A-Za-z0-9_-]{1,32} 且实例间唯一，活跃重名装载失败 "mcp-client: serverName \"X\" is already in use..."；MCP 工具 MUST 以 raw JSON Schema 动态注册进 tools 注册表：公名 `mcp__<server>__<raw>` 归一到 64 字符上限 [A-Za-z0-9_-]，有损变更追加 `_<12hex sha256("server\0raw")>`；raw 名仅上 wire tools/call；description/inputSchema 透传（description 缺省空串）、outputSchema 仅在支持时保留。
- [REQ-FR-MCP-3] 资源工具 3 件 MUST 提供：list_mcp_resources / read_mcp_resource / list_mcp_resource_templates；渲染逐字 `MCP server: <server>\n<JSON>`、blob 字段替换 `[binary resource: N base64 characters; available to programmatic callers]`；系统提示词 section 'mcp-resource-servers' 文本逐字 `## MCP resource servers\n\nUse list_mcp_resources, list_mcp_resource_templates, or read_mcp_resource with one of these names as the server argument: ["a","b"].`；未知/越权 server → `MCP resource server "X" is unavailable in this agent's scope`；资源操作共用 toolCallTimeoutMs。
- [REQ-FR-MCP-4] 生命周期 MUST：apply 阻塞于 connection.ready（首连+同步，成败都返回）；failOnStartupError 默认 false，true → 抛 `mcp-client(<server>): initial connection or tool synchronization failed`；首次同步 registrationFailure 仅 failOnStartupError 时 throw、此后一律 contain；dispose 停重连、5s 关闭确认、等在途尝试与同步链、注销全部工具。
- [REQ-FR-MCP-5] 服务器指令 MUST：捕获为 `### MCP server: <serverName>\n\n<trim 文本>`（无则空串）；超 maxInstructionBytes（默认 32768）该次尝试失败；发布为系统提示词 section `mcp:<server>`、order MCP_SERVERS、interpolate:false。
- [REQ-FR-MCP-6] 重连 MUST：默认 enabled、initialDelayMs 500、maxDelayMs 30000、maxAttempts 10；延迟 = min(maxDelayMs, initialDelayMs × 2^(失败次数−1))；预算仅在连接存活 ≥ maxDelayMs（稳定窗）后掉线才重置；超限 → 注销全部工具、清指令、日志 `giving up after 10 consecutive failed reconnect attempts — tools unregistered; reload the plugin or restart the Host to reconnect`，仅插件重载可再连；enabled=false → 工具持续失败或永不注册；失败尝试 5s 内无法确认 transport 关闭 → 停止重连；断连期间工具保持注册、资源请求抛 `mcp-client(<server>): server is disconnected`、死代在途调用作废；重连成功日志 `reconnected and re-synced tools (attempt N/M)`。
- [REQ-FR-MCP-7] 工具同步 MUST 两段式：先取完整新代（失败旧代不动）；raw 重名 → `server listed tool "X" more than once — invalid tool list`；换装先 dispose 旧代再注册新代；注册表冲突回滚该服务器全部工具并 contain（启动时 throw）；tools/list_changed 触发串行重同步（cacheMode 'refresh'）。
- [REQ-FR-MCP-8] 工具调用 MUST：toolCallTimeoutMs 默认 60000 并随执行信号；超时 → isError 结果；MCP isError 结果抛出提取文本；非法 CallToolResult → `Tool "<raw>" returned an invalid MCP result: <issues>`；task-required 工具 → `Tool "<raw>" requires task-based execution, which this bridge does not support`；非对象模型参数坍缩为 {}。
- [REQ-FR-MCP-9] 内容投影 MUST 逐字：text 块 '\n' 连接；resource_link → `Resource link: <name> (<uri>)`（缺名或 uri → `[resource link unavailable: the MCP block is missing its name or URI]`）；audio → `[audio result unsupported: <mime>; raw audio data remains available to programmatic callers]`；embedded → `[embedded resource unsupported; raw resource data remains available to programmatic callers]`；未知类型 → `[unsupported MCP content type: <type>]`；非对象块 → `[unsupported MCP content block: expected an object]`；空内容 → `(<toolName> returned no model-visible content)`；图片仅 PNG/JPEG/WebP/GIF canonical base64 且模型路由声明 image input 才准入，拒绝投影 `[image unavailable: <mime>; <reason>; raw image data remains available to programmatic callers]` 且 canonical 值保留原始数据。

## Scenarios

Rule: REQ-FR-MCP-1 — 双 transport

场景: stdio 服务器连接
  假设 配置了一个 stdio MCP 服务器
  当 建立连接并完成握手时
  那么 连接就绪且子进程环境为净化父环境加配置 env，列举返回工具清单

场景: Streamable HTTP 服务器连接
  假设 配置了一个 Streamable HTTP MCP 服务器
  当 建立连接并完成握手时
  那么 连接就绪且请求携带配置 url 与 headers，列举返回工具清单

Rule: REQ-FR-MCP-2 — 命名空间与动态注册

场景: 工具以命名空间前缀注册
  假设 已连接一个 MCP 服务器
  当 列举其工具时
  那么 注册表输出工具以命名空间前缀按 raw JSON Schema 动态注册

Rule: REQ-FR-MCP-3 — 资源工具

场景: 资源工具三件可用
  当 分别调用 list_mcp_resources、read_mcp_resource、list_mcp_resource_templates 时
  那么 三者均返回对应资源数据且渲染逐字 MCP server: <server> 前缀格式

场景: 资源工具越权与提示词段
  假设 agent scope 不含某服务器而调用其资源
  当 结算时
  那么 报 MCP resource server "X" is unavailable in this agent's scope，且系统提示词含逐字 mcp-resource-servers 段

Rule: REQ-FR-MCP-2 — 工具命名模式

场景: stdio 工具命名模式
  假设 已连接 stdio 服务器 server-a 且其工具名为 raw-tool
  当 注册进 ToolRegistry 时
  那么 注册表输出注册名严格为 mcp__server-a__raw-tool

场景: server 名约束
  假设 服务器名含非法字符或超过 32 字符
  当 配置加载时
  那么 返回错误拒绝（须 [A-Za-z0-9_-]{1,32} 且实例间唯一）

场景: 长名有损归一
  假设 server 加 raw 拼接超 64 字符或含非法字符
  当 生成公名时
  那么 输出归一到合法形态并追加 _加 12hex sha256 后缀，raw 名仅在 wire tools/call 使用

Rule: REQ-FR-MCP-4 — 生命周期

场景: 启动失败双形态
  假设 首连失败且分别以 failOnStartupError false 与 true 部署
  当 apply 结算时
  那么 false 时含错返回不影响装配其余部分，true 时抛 mcp-client(<server>): initial connection or tool synchronization failed

场景: dispose 语义
  假设 插件被卸载
  当 dispose 结算时
  那么 输出停止重连、5s 关闭确认、等待在途尝试与同步链、注销全部工具

Rule: REQ-FR-MCP-5 — 服务器指令

场景: 指令捕获与超限
  假设 服务器返回 instructions 且长度逼近上限
  当 发布提示词段时
  那么 输出以逐字 ### MCP server 头发布为 mcp:<server> 段（interpolate:false），超 32768 字节该次尝试失败

Rule: REQ-FR-MCP-6 — 重连

场景: 退避与稳定窗
  假设 连续 3 次连接失败
  当 计算重试延迟时
  那么 重连依次输出 500ms、1000ms、2000ms（封顶 30000ms）；仅存活满 30000ms 后掉线才重置计数

场景: 重连耗尽
  假设 连续失败超过 10 次
  当 结算时
  那么 注销全部工具并清指令，输出日志 giving up after 10 consecutive failed reconnect attempts — tools unregistered; reload the plugin or restart the Host to reconnect

场景: 断连期间调用
  假设 服务器断连且重连进行中
  当 调用其工具与资源接口时
  那么 工具保持注册但调用返回错误失败，资源请求抛 mcp-client(<server>): server is disconnected，死代在途调用被作废

Rule: REQ-FR-MCP-7 — 工具同步

场景: 两段式同步与回滚
  假设 新代获取失败与注册表冲突两种故障
  当 同步结算时
  那么 取代失败返回错误且旧代不动；注册冲突回滚该服务器全部工具并 contain

场景: 重复工具名拒绝
  假设 服务器列表返回同名工具两次
  当 同步时
  那么 返回错误 server listed tool "X" more than once — invalid tool list

场景: list_changed 触发重同步
  假设 服务器发 tools/list_changed 通知
  当 处理时
  那么 输出串行重同步且 cacheMode 为 refresh，不打断在途调用

Rule: REQ-FR-MCP-8 — 工具调用

场景: 超时与错误投影
  假设 调用超过 60000ms 默认与服务器返回 isError 两种情形
  当 结算时
  那么 超时产生 isError 结果；isError 抛出提取文本作为错误结果

场景: 非法结果与 task 工具
  假设 服务器返回不合 schema 的 CallToolResult 与声明 task 必需的工具
  当 结算时
  那么 分别返回错误文案 Tool "<raw>" returned an invalid MCP result 与 requires task-based execution

场景: 非对象参数坍缩
  假设 模型对某 MCP 工具提交非对象参数
  当 调用时
  那么 参数坍缩为 {} 上 wire 输出

Rule: REQ-FR-MCP-9 — 内容投影

场景: 特殊内容块逐字投影
  假设 结果分别含 resource_link、audio、embedded resource、未知类型、非对象块
  当 投影时
  那么 五种情形各自返回逐字占位文案，text 块以换行连接

场景: 图片准入门控
  假设 图片结果分别为合法 canonical base64 且模型支持、与模型不支持 image input
  当 投影时
  那么 前者以图像内容准入，后者投影逐字 image unavailable 占位且 canonical 值保留原始数据供程序调用方

场景: 空内容占位
  假设 工具成功返回零内容块
  当 投影时
  那么 产出 (<toolName> returned no model-visible content)

## Dependencies

- REQ-FR-TOOLS

## Source Trace

- doc/prd.md#14: transport、命名空间、动态注册、资源工具 3 件
- confidence: high

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-SUBAGENT title="子代理系统" tags=subagent,agents source=doc/prd.md -->
## Problem

复杂任务需要委派子代理。fly-rafter 提供进程内 spawn/fork 与 ACP 委派桥；明确不做 claude-code / codex 委派桥（用户裁决）。

## Requirements

- [REQ-FR-SUBAGENT-1] 进程内 spawn MUST：child id = randomUUID 会话 id（external = provider 铸造、跨父跨 provider 唯一）；重复 id → `subagent "X" already exists` 码 DUPLICATE_CHILD；subagent 工具即时返回 `{kind:'activation', subagentId}` 渲染 `started subagent <id>`；父 durable log 收 subagent/catalog 分块清单记录（childId/label/mode）；生命周期边为事件 subagent/start（{runId,provider,id,local}）与 subagent/end（+stopReason,lastAssistantMessage?）作用于委派父；spawn 不共享任何对话上下文（inheritsParentContext:false、agentPreset 能力 true）。
- [REQ-FR-SUBAGENT-2] 结果送达 MUST：manager 清理后以 user 消息投递（父空闲 queue、运行中 steer）；文案族逐字 `Background subagent <id> finished and will do no further work unless you send it more.` / `…finished. It cannot receive follow-up messages.` / `…was stopped before it finished.` / `…ran out of room…` / `…declined the task.` / `…failed before it finished.`，后接 `Its closing message:`（无则 `It left no closing message.`）与可选 `Structured result: <json>`；source {kind:'subagent-settled',form:'notice',summary,senderSessionId}；stop reasons completed/aborted/error/max-tokens/refusal；可续 provider 的子初始 prompt 追加返回指引（父 id 与 send_message 指令）。
- [REQ-FR-SUBAGENT-3] fork MUST：种子 = 父日志最后一个 turn/end 为止的均衡完成 turn 前缀（in-flight turn 排除、无完成 turn 则空），创建时一次捕获为子自有持久 transcript；子继承 preset 组合与委托策略；cwd 默认父生效目录；fork agentPreset:false、inheritsParentContext:true。
- [REQ-FR-SUBAGENT-4] interrupt_agent MUST：同步输出 `interrupt requested for agent <id>` 与 {accepted:true}，不等待；取消信号下目标可继续运行至观察点；未领取 inbox、Activation 与已发布后代保留；external 目标永久停止；local 目标 cancel({kind:'user'|'parent'},{keepInbox:true})；目标不存在为 accepted no-op；UNAUTHORIZED 判四情形：非活跃祖先、self-interrupt、他父子代、非活跃后代。
- [REQ-FR-SUBAGENT-5] send_message MUST：运行中目标下 step 准入（steer）、空闲目标开新 turn（queue/followup）；渲染 `message delivered to agent <id>` 返回 {messageId}（送达确认非答案）；child→parent 投递包裹 `Agent <id> sent a message: …` source {kind:'agent-message',form:'relay',senderSessionId}；缺席 direct child 从持久层冷续；非驻留 child 向父发送拒绝 `…cannot send to parent…` UNAUTHORIZED；external child → NOT_CONTINUABLE。
- [REQ-FR-SUBAGENT-6] list_agents MUST：scope children（默认，直接子代自持久 catalog、不加载 Agent）| descendants（递归前序、行含 parent 与 depth）；one-shot 与 external 子代不列出；诊断行 {kind:'diagnostic',reason:'corrupt'|'unsupported'|'unavailable'}；status running/inactive 自活跃注册表；空渲染 `(no subagents)`；行格式 `<id> [<status>] parent=<p> depth=<d> — <label>`。
- [REQ-FR-SUBAGENT-7] 容量与深度 MUST：per-root ActivationPool 经不间断可续父链全后代共享；超限 → `subagent limit reached (active child limit: N); wait for an existing child to finish or complete this work with the current agents`；子深度 = 父 + 1、持久头为单调下界（resume 不归零）；超帽 → `subagent depth D exceeds maxDepth M`；数字 maxDepth 需 provider depthLimit 能力否则装载失败 `provider "X" cannot enforce maxDepth (no depthLimit capability) — set maxDepth: 'provider-managed'…`；到帽 agent 获模型上下文 `Delegation depth for \`subagent\`: current D, maximum M, remaining levels 0. Do not call…`。
- [REQ-FR-SUBAGENT-8] preset 门控 MUST：请求 agentPreset 需能力且 !inheritsParentContext，否则 UNSUPPORTED_CAPABILITY "does not support independent agent preset selection"；缺 agent-presets 服务 → PRESET_UNAVAILABLE；新建 append agent-preset/selected 与 subagent/descriptor 事件；省略继承父 preset；独立选 preset 的子冷续需 preset 投影否则 NOT_RESUMABLE。
- [REQ-FR-SUBAGENT-9] 委托策略 MUST：子审批钉 'never'；父沙箱 override 与 Auto/Full-access preset 以 source:'delegation' 事件捕获；子获固定上下文 "You are a delegated subagent: your permission scope was fixed…"。
- [REQ-FR-SUBAGENT-10] subagent-acp 委派桥 MUST 把任务委派给外部 ACP agent（permission 默认 reject；`disposeEofGraceMs`/`disposeGraceMs` 配置；spawn 环境在清洗后的父环境上合并显式 env），与 fr-acp 共享 ACP 客户端代码（fr-wire 的 acp 协议模块）；外部子进程只收集 `agent_message_chunk` 文本作为最终输出；stopReason 映射 end_turn→completed、max_tokens→max-tokens、refusal→refusal、cancelled→aborted、max_turn_requests 与未知→error；MUST NOT 实现 claude-code / codex 委派桥。
- [REQ-FR-SUBAGENT-11] 外部 provider 线上面 MUST：subagents 服务接受外部 provider 注册（name、capabilities、inheritsParentContext、service 端点）；启动前按能力门控拒绝不支持的 agentOptions/agentPreset/outputSchema/数字 maxDepth；外部运行结果可轮询结算、stop 只中止该子；external 子代不列 catalog、send_message 报 NOT_CONTINUABLE、interrupt 永久停止；dispose 排干 external 子代；诊断只含 provider 级固定安全事实（不含工具标题/选项文本）。

## Scenarios

Rule: REQ-FR-SUBAGENT-1 — spawn 生命周期

场景: spawn 子会话 realm 隔离
  假设 主会话 spawn 一个子代理
  当 子代理运行时
  那么 子 agent 与子会话置于子 realm，工具即时返回 started subagent <id> 形态的 activation，子会话不进入模型主历史

场景: catalog 与生命周期事件
  假设 子代理自创建到结束
  当 检查父日志与事件时
  那么 父日志包含 subagent/catalog 分块清单，subagent/start 与 subagent/end 事件载荷含 runId/provider/id/local 与 stopReason

场景: 重复 id 拒绝
  假设 请求的 child id 已存在
  当 创建时
  那么 返回错误 subagent "X" already exists 码 DUPLICATE_CHILD

Rule: REQ-FR-SUBAGENT-2 — 结果送达

场景: 完成通知文案族
  假设 子代理分别以 completed、refusal、failed 结束且带收尾消息
  当 送达父会话时
  那么 对应逐字文案族出现并接 Its closing message: 与内容，source 为 subagent-settled notice

场景: 无收尾消息与结构化结果
  假设 子代理未留消息但产出结构化结果
  当 送达时
  那么 出现 It left no closing message. 与 Structured result: <json>

场景: 送达时机
  假设 父会话分别处于运行中与空闲
  当 子代理结束送达时
  那么 运行中走 steer 队列、空闲走 queue 开新轮并输出新 turn/start

Rule: REQ-FR-SUBAGENT-3 — fork 语义

场景: fork 前缀派生
  假设 主会话含三个完成 turn 与一个进行中 turn 时调用 subagent_fork
  当 子会话创建时
  那么 输出种子为最后 turn/end 为止的均衡前缀、in-flight 排除、delegationDepth 递增，子以后续冷续重放该 transcript 而非重新 fork

场景: fork 无完成 turn
  假设 父日志无任何完成 turn
  当 fork 时
  那么 种子为空且子会话照常创建

Rule: REQ-FR-SUBAGENT-4 — interrupt_agent

场景: 中止请求不等待
  假设 子代理运行中
  当 调用 interrupt_agent 时
  那么 立即返回 interrupt requested for agent <id> 与 accepted:true；目标可运行至观察点，未领取 inbox 与已发布后代保留

场景: 非法目标四情形
  假设 分别对不存在目标、自身、他父子代、非活跃后代调用
  当 结算时
  那么 不存在为 accepted no-op，其余三类返回 UNAUTHORIZED 错误

Rule: REQ-FR-SUBAGENT-5 — send_message

场景: 送达确认非答案
  假设 子代理运行中收到 send_message
  当 结算时
  那么 渲染 message delivered to agent <id> 并返回 messageId，消息于该子下 step 准入

场景: child 到 parent 中继
  假设 子代理向父发消息
  当 投递时
  那么 输出以 Agent <id> sent a message: … 包裹且 source 为 agent-message relay

场景: external 与缺席目标
  假设 对 external child 发消息、缺席 direct child 发消息
  当 结算时
  那么 external 返回 NOT_CONTINUABLE 错误，缺席者自持久层冷续后送达

Rule: REQ-FR-SUBAGENT-6 — list_agents

场景: 清单行格式与空态
  假设 存在直接子代与孙代、另有 one-shot 子代
  当 分别以 children 与 descendants scope 列举时
  那么 列表输出 children 仅直接子代，descendants 前序含 parent 与 depth；one-shot 不列；空时渲染 (no subagents)

场景: 诊断行与状态
  假设 catalog 存在损坏记录且部分子代活跃
  当 列举时
  那么 产出 diagnostic 行（corrupt/unsupported/unavailable）且活跃行 status 为 running

Rule: REQ-FR-SUBAGENT-7 — 容量与深度

场景: 激活池超限
  假设 活跃子代达 maxActiveSubagents 上限后再次 spawn
  当 结算时
  那么 返回错误文案 subagent limit reached (active child limit: N) 且建议等待或收敛

场景: 深度超帽
  假设 委派深度达 maxDepth 后继续委派
  当 结算时
  那么 返回错误 subagent depth D exceeds maxDepth M；到帽 agent 收到逐字 Delegation depth 上下文

场景: maxDepth 能力门控
  假设 provider 无 depthLimit 能力而配置数字 maxDepth
  当 装载时
  那么 失败并返回错误 cannot enforce maxDepth (no depthLimit capability) 指引 provider-managed

Rule: REQ-FR-SUBAGENT-8 — preset 门控

场景: 独立 preset 能力校验
  假设 fork（inheritsParentContext）请求自定义 agentPreset
  当 结算时
  那么 返回 UNSUPPORTED_CAPABILITY does not support independent agent preset selection；spawn 路径合法放行并在日志中 append agent-preset/selected 与 subagent/descriptor

场景: 冷续投影要求
  假设 独立选 preset 的子代理进程消失后冷续
  当 恢复时
  那么 preset 投影存在则恢复，缺失返回 NOT_RESUMABLE 错误

Rule: REQ-FR-SUBAGENT-9 — 委托策略

场景: 子审批与沙箱委托
  假设 父会话携带沙箱 override 与 Full-access preset 委派子代理
  当 子会话组装时
  那么 子审批策略钉 never、委托事实以 delegation 来源事件留存于文件、子获固定委派上下文文案并输出

Rule: REQ-FR-SUBAGENT-10 — ACP 桥与排除

场景: ACP 桥端到端委派
  假设 外部 ACP agent 进程可用
  当 通过 subagent-acp 委派任务时
  那么 任务结算结果回流主会话且权限请求默认返回 reject

场景: 委派桥清单仅含 ACP
  当 列举全部委派桥时
  那么 输出仅存在 subagent-acp，无 claude-code 与 codex 桥

场景: 桥的 stopReason 与诊断映射
  假设 外部 ACP agent 分别以 end_turn、max_tokens、refusal、cancelled、max_turn_requests 结束
  当 子代理结果结算时
  那么 依次映射 completed、max-tokens、refusal、aborted、error；max_turn_requests 与未知不得记为 completed，诊断只含固定安全事实

场景: 桥的权限策略
  假设 permission 配置为 reject 或 allow，外部 agent 请求权限
  当 应答时
  那么 reject 模式返回 cancelled（denied），allow 模式选择首个 allow_once 或 allow_always 选项

Rule: REQ-FR-SUBAGENT-11 — 外部 provider 线上面

场景: 外部 provider 注册与能力门控
  假设 注册 acp provider（四项能力 false、inheritsParentContext false）
  当 请求携带 agentOptions、agentPreset、outputSchema 或数字 maxDepth 时
  那么 返回 UNSUPPORTED_CAPABILITY 拒绝，provider-managed 深度放行

场景: 外部运行结算与停止
  假设 两个外部子任务分别运行中与已结算
  当 轮询结果并 stop 运行中的子时
  那么 结算返回 output/stopReason/diagnostic，stop 只中止该子且不触碰其他子代

场景: external 子代语义
  假设 对外部子代发送消息、列举、interrupt
  当 结算时
  那么 send_message 返回 NOT_CONTINUABLE 错误、list 不列出、interrupt 永久停止

## Dependencies

- REQ-FR-SESSION
- REQ-FR-AGENT-LOOP
- REQ-FR-ACP

## Source Trace

- doc/prd.md#15: 进程内 spawn/fork、配套工具、ACP 委派桥、不做 claude-code/codex
- doc/prd.md#18.3: ACP 方法面与委派桥共享客户端代码（fr-subagent-acp 行）
- confidence: high
- dsh `packages/subagent/subagent-acp/src/{index,run}.ts`：外部 provider 能力矩阵、stopReason 映射、permission 策略、dispose 阶梯（REQ-FR-SUBAGENT-10）
- dsh `packages/subagent/subagent/src`：registerProvider 外部槽（REQ-FR-SUBAGENT-11）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-COMMANDS title="斜杠命令框架" tags=commands,interaction source=doc/prd.md -->
## Problem

交互入口需要斜杠命令。fly-rafter 提供 commands 服务与内置命令；headless 任务文本不解析命令。

## Requirements

- [REQ-FR-COMMANDS-1] 解析 MUST：正则 `^\/([a-z][a-z0-9_-]*)(?=$|[\t\n\r ])`；rawInput = 精确余串含分隔空白、永不归一；无引号/转义规则（handler 自行拆分）；非命令返回未命中且不记日志；不以 / 开头（或裸 /）的输入按普通内容交给模型。
- [REQ-FR-COMMANDS-2] 注册 MUST：名称 `^[a-z][a-z0-9_-]*$`、描述与 handler 与 hint 非空；同层重名 → `command "X" is already registered…`；scoped（每 agent）定义遮蔽 global；list() 名称序；注册表变更发 commands/change；补全元数据供交互入口消费。
- [REQ-FR-COMMANDS-3] 执行语义 MUST：命令从不发给模型；handler 前 append command/run（载荷 {commandId,name,args?,source:{kind:'user'}}，recordInput:false 时省略 args）、结算后 command/done（载荷 {commandId,kind:'success'|'error',text?,sourceEventSeq?}）；二者 log-only 不进 transcript、不占 turn；commandId = `cmd-<8 位 uuid 片>-<单调序>`；handler 抛错/中止 → command/done kind:'error' 带渲染消息后重抛；附件给无附件命令 → `/<name> does not accept attachments`；无 store → `…attachments are unavailable because no attachment store is composed`。
- [REQ-FR-COMMANDS-4] 内置命令 MUST 逐字对齐：/goal（语法 `[<objective>|clear|edit <objective>|pause|resume]`，空=显示 title/Status/Blocker/Objective/Rounds/Activation/Commands 块；已设/missing-goal/GoalError 各固定错误文案；附件在 create/edit 作 "Reference attachments for the goal objective." followup、非 create/edit 报错；clear 无 goal → "No goal to clear."）；/compact（无参强制 `Usage: /compact (no arguments)`；成功 `Compacted N history items (~M tokens).`、无历史 `No compactable history yet.`、取消 "Compaction cancelled."、错误码 busy/cancelled/changed/summary/commit/persistence 各固定文案）；/feedback（recordInput:false、空白 → "Feedback text is required. Usage: /feedback <text>"、成功 "Feedback recorded for session <id>."（无匿名用户 ID 行，PRD 19.1 排除；19.2 条 46）、append log-only feedback/record）；/permission（空参报当前 preset 与可用表、未知 → `unknown preset "X" (available: …)`、成功 `preset X`）；/plan（hint `[off|message]`，off 文案族 "Plan mode off." / "Leaving plan mode (applies from the next step)." / "Plan mode entry cancelled." / "Plan mode is already inactive."，on → "Plan mode on. Use /plan off to leave." 或 "Entering plan mode (applies from the next step).…"，非 off 消息与附件经 agent.steer 转发，off 带附件 → "Attachments cannot accompany /plan off."）。
- [REQ-FR-COMMANDS-5] /help MUST NOT 注册（宿主无 help 命令；帮助卡由交互入口自行渲染）。
- [REQ-FR-COMMANDS-6] headless MUST NOT 解析任何交互命令（任务文本非命令输入）。
- [REQ-FR-COMMANDS-7] 交互入口提交路径 MUST：未命中的类命令行 → 错误 outcome 且保留草稿与附件；命中命令恒向入口报成功（结果经 command/run 与 done 广播渲染）；本地发 command/executed 事件仅提交方可见。

## Scenarios

Rule: REQ-FR-COMMANDS-1 — 解析

场景: 正则与 rawInput 保真
  假设 输入分别为 /goal 上下文含双空格、/goal、/1bad、裸 /
  当 parseCommand 结算时
  那么 解析输出首例 name 为 goal 且 rawInput 原样包含双空格；/goal 命中空参；/1bad 与裸 / 不命中且不记日志、交模型普通输入

Rule: REQ-FR-COMMANDS-2 — 注册

场景: 重名与遮蔽
  假设 同层注册重复名、另一 agent 层注册同名命令
  当 注册与列举时
  那么 同层返回错误 already registered；scoped 层遮蔽 global；list 输出名称序；变更发 commands/change 事件

Rule: REQ-FR-COMMANDS-3 — 生命周期事件

场景: run 与 done 配对
  假设 一次成功命令与一次抛错命令
  当 结算时
  那么 成功者先后产生 command/run 与 kind success 的 command/done（log-only 无 turn）；抛错者产生 kind error 后错误继续传播；commandId 形如 cmd-<8位>-<序>

场景: 附件拒绝文案
  假设 向无附件命令带附件、或在无 attachment store 部署带附件
  当 执行时
  那么 分别报 does not accept attachments 与 attachments are unavailable 逐字文案

Rule: REQ-FR-COMMANDS-4 — 内置命令

场景: /goal 语法族
  假设 依次输入空参、clear（无 goal）、非法 edit、二次创建
  当 分发时
  那么 空参渲染完整状态块；clear 无 goal 回 No goal to clear.；非法 edit 报 usage；已设 goal 报固定错误；GoalError 回固定指引文案

场景: /goal 附件规则
  假设 create 带附件与非 create 子命令带附件
  当 分发时
  那么 前者以 Reference attachments for the goal objective. followup 入队并输出，后者返回错误

场景: /compact 全分支
  假设 空闲无历史、空闲有历史、带参数、压缩被取消四种输入
  当 分发时
  那么 分别返回 No compactable history yet.、Compacted N history items (~M tokens).、Usage: /compact (no arguments)、Compaction cancelled.

场景: /feedback 与 /permission
  假设 /feedback 空白与有文本、/permission 空参与未知名
  当 分发时
  那么 feedback 返回必填文案或成功文案并落 log-only 记录；permission 返回当前 preset 表或 unknown preset 文案，合法名切换成功回 preset X

场景: /plan 文案族
  假设 依次 /plan off（活动/非活动/待进入取消）、/plan 开启消息、/plan off 带附件
  当 分发时
  那么 off 文案族按态返回正确一条；非 off 消息经 agent.steer 以用户消息转发并回开启文案；off 带附件返回错误 Attachments cannot accompany /plan off.

Rule: REQ-FR-COMMANDS-5 — 无 help 命令

场景: /help 未注册
  当 输入 /help 时
  那么 宿主注册表输出中无 help 命令，按未知命令路径处理

Rule: REQ-FR-COMMANDS-6 — headless 不解析

场景: 任务文本不触发命令分发
  假设 任务文本以 /compact 开头
  当 headless 处理时
  那么 整段文本作为任务交给模型并输出，不触发命令分发

Rule: REQ-FR-COMMANDS-7 — 交互入口提交

场景: 未命中保草稿
  假设 入口提交 /unknown cmd 带草稿与附件
  当 结算时
  那么 报错误 outcome 且草稿与附件保留不丢失；命中的命令恒报成功并以广播事件渲染结果

## Dependencies

- REQ-FR-COMPACTION

## Source Trace

- doc/prd.md#16: commands 服务、内置命令 3 件、headless 不适用
- confidence: high

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-BUILTIN-TOOLS title="内置工具集" tags=builtin-tools,tools source=doc/prd.md -->
## Problem

内置工具是模型能力面。全部工具的参数级 schema 以 dsh docs/tool-catalog.md 为权威，需以生成式文档防漂移；plugin_market 明确不做。

## Requirements

- [REQ-FR-BUILTIN-TOOLS-1] 第 17 节工具全集 MUST 实现：shell（bash、pwsh、persistent bash/pwsh，persistent 经 preset scoped 挂载且 minimal 默认）；文件（read、write、edit、read_image、glob、grep、str_replace_editor opt-in）；web（web_search、web_fetch）；任务状态（todo_write、create_goal/get_goal/update_goal、job_kill/job_list/job_output、schedule_create/delete/list/update）；交互（ask_user_question、exit_plan_mode）；会话查询（session_search、session_trace、session_event_read、session_event_search、session_event_trace）；PTY 六件套（terminal_open/read/send/signal/list/close，默认随 fr-tools-builtin 注册，`enable-run-in-background`/`max-result-bytes` 行配置驱动）；技能（skill、load_workspace_dependencies）；代码智能（lsp）；目录（working_directory）；内省管理（cordis_inspect_list、cordis_inspect_query、plugin_manager）。
- [REQ-FR-BUILTIN-TOOLS-2] 每个工具的参数级 schema MUST 对照 dsh docs/tool-catalog.md 冻结，并以生成脚本产出 fly-rafter 的 tool-catalog 供 diff 验证。
- [REQ-FR-BUILTIN-TOOLS-3] grep 工具 MUST 经内置 ripgrep 子进程（解析 PATH 上的 rg，`FR_RIPGREP` 可指认，打包期捆绑）；缺失时 grep 工具明确报错。
- [REQ-FR-BUILTIN-TOOLS-4] ask 类工具（ask_user_question 等）在 headless 下 MUST fail-closed。
- [REQ-FR-BUILTIN-TOOLS-5] MUST NOT 实现 plugin_market。
- [REQ-FR-BUILTIN-TOOLS-6] web_search 与 web_fetch MUST 支持 provider 可换（deepseek-official / exa / perplexity / http 适配位）。
- [REQ-FR-BUILTIN-TOOLS-7] attachments 服务面文件宿主路径选择子 MUST（2026-11-22 缺陷修复补遗，dsh attachment fileHostPath 对位）：`attachments` face 暴露 `METHOD_FILE_HOST_PATH`（fr-wire 方法号 9；既有 1-8 不动）——`{ref: FileAttachmentRef}` → `{path: string|null}`，返回存储根内该逐字文件对象的宿主路径（fr-attachment `LocalFileStore::file_host_path` 已有实现，本条款补 wire 暴露义务）；无效引用拒绝为 ATTACHMENT_NOT_FOUND 族错误（与 READ_FILE 同族）；owner 侧本地选择子以等值钉测绑定 fr-wire 表；消费者（provider adapter 投影链）经该选择子 + fs face `processPathFromHostPath` 完成 file 句柄文本路径解析（REQ-FR-LLM-14）。
- [REQ-FR-BUILTIN-TOOLS-8] ShellEnvRegistry 与 contributor 注册 MUST（PRD 19.2 条 25/143/144，2026-12-19）：五内置键 `FR_HOME`/`FR_SHELL`/`FR_SESSION_ID`/`FR_PROFILE`/`FR_PROFILE_DIR`；profile 对在 launcher 进程事实 `FR_PROFILE` 与 `FR_PROFILE_DIR` 均非空时成对出现在 collect 快照，缺席则保持缺席（`ShellEnvRegistry::with_launch_profile`）；contributor 注册拒绝族（空名/重复名/非法键/保留键/无描述/重复键/未声明值）文案逐字对齐 dsh shell-env；`builtin-tools` 服务增 `METHOD_REGISTER_ENV_CONTRIBUTOR=206`，载荷 `{name, variables:{key:{description}}, values:{key}}` 注册固定值 contributor（值必须已声明，重复/非法键由 registry 拒绝）。

## Scenarios

Rule: REQ-FR-BUILTIN-TOOLS-1 — 工具全集

场景: 注册表含第 17 节全部工具
  当 列举 ToolRegistry 时
  那么 含 shell、文件、web、任务状态、交互、会话查询、PTY、技能、lsp、working_directory 与内省管理的全部工具名

场景: terminal 六件套默认注册
  假设 默认装配 fr-tools-builtin
  当 列举注册工具与 section 时
  那么 terminal_open/terminal_read/terminal_send/terminal_signal/terminal_close/terminal_list 六者与 tool:pty section、terminal finalize listener 均注册

场景: terminal 行配置驱动后台与结果帽
  假设 fr-tools-builtin 配置 enable-run-in-background=false 且 max-result-bytes=96
  当 setup 后读取 terminal_send 执行与 render 面时
  那么 后台 terminal_send 被禁用且不调用 sendBackground，terminal render/finalize 截断到配置帽

场景: persistent shell 需 preset 挂载
  假设 standard/ptc/cordis preset 未包含 persistent-bash/persistent-pwsh 行
  当 编译这些 preset 的工具计划时
  那么 无持久 shell overlay 挂载，lsp 与 terminal_* 全局项被 managed allow 表遮蔽；minimal preset 经 scoped overlay 挂载持久 bash

场景: persistent shell 行配置驱动执行
  假设 fr-tools-builtin 配置 backend-type、timeout-ms、max-output-chars 与 description
  当 解析配置并执行持久 shell 时
  那么 配置值按 dsh 默认/约束解析并驱动 PTY spawn 类型、命令超时、输出截断与持久工具注册描述

Rule: REQ-FR-BUILTIN-TOOLS-2 — catalog 冻结与生成

场景: 工具 schema 与 catalog diff 为空
  假设 以生成脚本从真实装配产出 tool-catalog
  当 与冻结的参数表比对时
  那么 比对输出 diff 为空

Rule: REQ-FR-BUILTIN-TOOLS-3 — ripgrep 解析

场景: ripgrep 缺失明确报错
  假设 PATH 与 FR_RIPGREP 均无 rg
  当 调用 grep 工具时
  那么 返回明确错误而非静默降级

场景: FR_RIPGREP 指认生效
  假设 FR_RIPGREP 指向一个 rg 可执行文件
  当 调用 grep 工具时
  那么 使用该指认的 rg 执行并返回结果

Rule: REQ-FR-BUILTIN-TOOLS-7 — attachments 文件宿主路径选择子

场景: fileHostPath 返回存储路径
  假设 一个逐字文件对象已由 saveFile 提交（digest 内容寻址）
  当 以其 FileAttachmentRef require attachments 面 METHOD_FILE_HOST_PATH 时
  那么 回包 path 为存储根内该对象的真实宿主路径

场景: fileHostPath 无效引用拒绝
  假设 digest 与字节不对应的畸形引用
  当 require attachments 面 METHOD_FILE_HOST_PATH 时
  那么 拒绝为 ATTACHMENT_NOT_FOUND 族错误而非回空路径

场景: fileHostPath 方法号与 fr-wire 表等值
  假设 fr-attachment 本地选择子常量
  当 与 fr-wire services 表 METHOD_FILE_HOST_PATH 比对时
  那么 两值等值（等值钉测绑定）

Rule: REQ-FR-BUILTIN-TOOLS-8 — ShellEnvRegistry 与 contributor 注册

场景: profile 进程事实进入模型 shell 环境
  假设 以 profile 事实（web / /profiles/web）构造 ShellEnvRegistry，或无事实构造
  当 collect
  那么 有事实时快照含 FR_HOME/FR_PROFILE/FR_PROFILE_DIR/FR_SESSION_ID/FR_SHELL 五键；无事实时保持 FR_HOME/FR_SESSION_ID/FR_SHELL

场景: contributor 信封注册与拒绝
  假设 空 ShellEnvRegistry
  当 StaticContributor::from_wire(web-runtime 信封) 后 register 再 collect；另尝试重复 name 与未声明 value
  那么 FR_WEB_URL=value 出现在快照；重复 name 拒绝；未声明 value 解码拒绝

Rule: REQ-FR-BUILTIN-TOOLS-4 — ask 类 fail-closed

场景: headless 下 ask 工具 fail-closed
  假设 headless 形态调用 ask_user_question
  当 工具执行时
  那么 fail-closed 返回，模型收到拒绝结果

Rule: REQ-FR-BUILTIN-TOOLS-5 — 无 plugin_market

场景: 注册表不含 plugin_market
  当 列举全部工具与插件名时
  那么 列举输出中不存在 plugin_market

Rule: REQ-FR-BUILTIN-TOOLS-6 — web provider 适配位

场景: web_search provider 可切换
  假设 web 搜索 provider 配置为 exa
  当 调用 web_search 时
  那么 请求经 exa 适配位发出并返回响应

Rule: REQ-FR-BUILTIN-TOOLS-1 — str_replace_editor opt-in

场景: 替代编辑器默认不装配
  假设 未启用 str_replace_editor 配置
  当 列举默认装配工具时
  那么 列举输出无 str_replace_editor

Rule: REQ-FR-BUILTIN-TOOLS-1 — 后台作业与 todo 状态

场景: run_in_background 产生可管理作业
  假设 bash 以 run_in_background 执行
  当 作业运行时
  那么 job_list 输出可见、job_output 可读、job_kill 可返回终止结果

场景: todo 状态流转校验
  假设 todo 列表含 pending、in_progress 与 completed 项
  当 todo_write 提交状态变更时
  那么 非法流转返回错误被拒，合法流转写入文件

Rule: REQ-FR-BUILTIN-TOOLS-1 — 工具目录逐行枚举（catalog 生成）

场景: bash 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 bash 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

场景: bash 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: bash 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 bash 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: bash 参数 description 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（主动语态 5-10 词，置于 command 前）] 的名称与类型按目录行实现

场景: bash 参数 description 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（主动语态 5-10 词，置于 command 前）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 参数 command 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req（bash -c 命令）] 的名称与类型按目录行实现

场景: bash 参数 command 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req（bash -c 命令）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 参数 timeoutMs 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeoutMs:number:opt（执行器施加默认与上限；到期转后台 job 而非杀死）] 的名称与类型按目录行实现

场景: bash 参数 timeoutMs 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeoutMs:number:opt（执行器施加默认与上限；到期转后台 job 而非杀死）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 参数 workdir 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [workdir:string:opt（默认会话工作目录）] 的名称与类型按目录行实现

场景: bash 参数 workdir 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [workdir:string:opt（默认会话工作目录）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 参数 run_in_background 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [run_in_background:boolean:opt（无 job registry 或 enableRunInBackground:false 时不注册）] 的名称与类型按目录行实现

场景: bash 参数 run_in_background 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [run_in_background:boolean:opt（无 job registry 或 enableRunInBackground:false 时不注册）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 行为 1
  假设 工具 bash 执行时
  当 达到触发条件时
那么 每次调用全新 shell，勿用 cd 传 workdir；DSH_* 暴露 harness 事实；长输出截尾、完整输出落盘报路径；删除/移动前校验解析后绝对路径；未设变量展开为空串用 ${VAR:?} 防护；沙箱拒绝报 [sandbox: file access denied under <mode，且工具返回与事件记录可核对

场景: pwsh 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 pwsh 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

场景: pwsh 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: pwsh 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 pwsh 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: pwsh 行为 1
  假设 工具 pwsh 执行时
  当 达到触发条件时
那么 pwsh -Command 方言，每次新进程无持久 PTY；C:\ 原生路径与 $env:NAME；Windows 强杀 [exit code: 1] 视为中断；勿赋值 $HOME 等自动变量；mirror bash 但无沙箱控制，且工具返回与事件记录可核对

场景: persistent-bash 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 persistent bash 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

场景: persistent-bash 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: persistent-bash 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 persistent bash 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: persistent-bash 参数 command 形状
  假设 工具 persistent bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req] 的名称与类型按目录行实现

场景: persistent-bash 参数 command 约束
  假设 工具 persistent bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: persistent-bash 行为 1
  假设 工具 persistent bash 执行时
  当 达到触发条件时
那么 owner 隔离持久 PTY，cwd/env 跨调用保持；config backendType 默认 shell、timeoutMs 300000、maxOutputChars 16000，且工具返回与事件记录可核对

场景: persistent-pwsh 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 persistent pwsh 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

场景: persistent-pwsh 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: persistent-pwsh 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 persistent pwsh 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: read 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 read 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: read 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: read 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 read 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: read 参数 file_path 形状
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req] 的名称与类型按目录行实现

场景: read 参数 file_path 约束
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: read 参数 offset 形状
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:number:opt:1（1-based 起始行）] 的名称与类型按目录行实现

场景: read 参数 offset 约束
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:number:opt:1（1-based 起始行）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: read 参数 limit 形状
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [limit:number:opt:2000（最大行数）] 的名称与类型按目录行实现

场景: read 参数 limit 约束
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [limit:number:opt:2000（最大行数）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: read 行为 1
  假设 工具 read 执行时
  当 达到触发条件时
那么 返回行号内容；config readLimit（默认兼上限）/readMaxLineLength/readMaxBytes/readStreamMinSize（超限转流）；presence/absence 发 fs/observed，且工具返回与事件记录可核对

场景: read_image 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 read_image 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: read_image 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: read_image 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 read_image 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: read_image 参数 file_path 形状
  假设 工具 read_image 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req] 的名称与类型按目录行实现

场景: read_image 参数 file_path 约束
  假设 工具 read_image 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: read_image 行为 1
  假设 工具 read_image 执行时
  当 达到触发条件时
那么 PNG/JPEG/WebP/GIF 返回图像本体，大图自动缩；无 ctx.attachments 不注册；仅精确路由模型声明 image input 才执行否则拒绝，且工具返回与事件记录可核对

场景: write 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 write 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 diff

场景: write 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: write 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 write 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: write 参数 file_path 形状
  假设 工具 write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req（先于 content）] 的名称与类型按目录行实现

场景: write 参数 file_path 约束
  假设 工具 write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req（先于 content）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: write 参数 content 形状
  假设 工具 write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [content:string:req（完整 UTF-8）] 的名称与类型按目录行实现

场景: write 参数 content 约束
  假设 工具 write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [content:string:req（完整 UTF-8）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: write 行为 1
  假设 工具 write 执行时
  当 达到触发条件时
那么 创建或整文件替换；发 fs/write-intent；read-before-write 由 fs-observation-policy 施加，且工具返回与事件记录可核对

场景: edit 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 edit 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 diff

场景: edit 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: edit 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 edit 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: edit 参数 file_path 形状
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req（先于 old/new）] 的名称与类型按目录行实现

场景: edit 参数 file_path 约束
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req（先于 old/new）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: edit 参数 old_string 形状
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [old_string:string:req] 的名称与类型按目录行实现

场景: edit 参数 old_string 约束
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [old_string:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: edit 参数 new_string 形状
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [new_string:string:req（空串即删除）] 的名称与类型按目录行实现

场景: edit 参数 new_string 约束
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [new_string:string:req（空串即删除）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: edit 参数 replace_all 形状
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [replace_all:boolean:opt:false（false 时 old_string 须恰好出现一次）] 的名称与类型按目录行实现

场景: edit 参数 replace_all 约束
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [replace_all:boolean:opt:false（false 时 old_string 须恰好出现一次）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: edit 行为 1
  假设 工具 edit 执行时
  当 达到触发条件时
那么 UTF-8 字面替换；发 fs/edit-intent；read-before-write 同 write，且工具返回与事件记录可核对

场景: glob 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 glob 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

场景: glob 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: glob 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 glob 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: glob 参数 pattern 形状
  假设 工具 glob 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [pattern:string:req（无分隔符按任意深度 basename 匹配，带分隔符锚定深度）] 的名称与类型按目录行实现

场景: glob 参数 pattern 约束
  假设 工具 glob 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [pattern:string:req（无分隔符按任意深度 basename 匹配，带分隔符锚定深度）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: glob 参数 path 形状
  假设 工具 glob 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:opt（默认会话工作目录）] 的名称与类型按目录行实现

场景: glob 参数 path 约束
  假设 工具 glob 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:opt（默认会话工作目录）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: glob 行为 1
  假设 工具 glob 执行时
  当 达到触发条件时
那么 打包 ripgrep 经 ctx.subprocess 前台运行（永不后台 job、无 host rg 依赖、无 shell 层）；返回 ≤100 路径按 mtime 序；超限按 sampleOverCapGlobResults 顶层采样并报完整列表保存位置（spill 落盘），且工具返回与事件记录可核对

场景: grep 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 grep 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

场景: grep 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: grep 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 grep 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: grep 参数 pattern 形状
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [pattern:string:req（ripgrep 正则）] 的名称与类型按目录行实现

场景: grep 参数 pattern 约束
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [pattern:string:req（ripgrep 正则）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: grep 参数 path 形状
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:opt] 的名称与类型按目录行实现

场景: grep 参数 path 约束
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: grep 参数 include 形状
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [include:string:opt（单 glob，不支持否定）] 的名称与类型按目录行实现

场景: grep 参数 include 约束
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [include:string:opt（单 glob，不支持否定）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: grep 行为 1
  假设 工具 grep 执行时
  当 达到触发条件时
那么 匹配行+行号按文件分组 ≤250 匹配；超限报完整列表位置；config globMaxResults/grepMaxMatches/grepMaxLineBytes/searchMetaMaxBytes/rawOutputMaxBytes（溢出 SEARCH_RAW_OUTPUT_OVERFLOW，且工具返回与事件记录可核对

场景: str_replace_editor 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 str_replace_editor 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 diff(str_replace/create)+generic(view)

场景: str_replace_editor 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: str_replace_editor 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 str_replace_editor 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: str_replace_editor 参数 command 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req:enum[view|create|str_replace|insert]] 的名称与类型按目录行实现

场景: str_replace_editor 参数 command 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req:enum[view|create|str_replace|insert]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 path 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:req（绝对路径）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 path 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:req（绝对路径）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 file_text 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_text:string|null:opt（create 必填，已存在不可 create）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 file_text 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_text:string|null:opt（create 必填，已存在不可 create）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 insert_line 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [insert_line:integer|null:opt（insert 必填）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 insert_line 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [insert_line:integer|null:opt（insert 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 new_str 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [new_str:string|null:opt（str_replace 可选=删除，insert 必填）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 new_str 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [new_str:string|null:opt（str_replace 可选=删除，insert 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 old_str 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [old_str:string|null:opt（str_replace 必填，须唯一匹配否则不替换）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 old_str 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [old_str:string|null:opt（str_replace 必填，须唯一匹配否则不替换）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 view_range 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [view_range:array<integer>|null:opt（1-based，[start,-1] 到末尾）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 view_range 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [view_range:array<integer>|null:opt（1-based，[start,-1] 到末尾）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 行为 1
  假设 工具 str_replace_editor 执行时
  当 达到触发条件时
那么 view=cat -n；目录 view 列非隐藏两层；长输出截断标 <response clipped>；未用命令的 null 占位视为省略，且工具返回与事件记录可核对

场景: web_search 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 web_search 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search+web

场景: web_search 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: web_search 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 web_search 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: web_search 参数 queries 形状
  假设 工具 web_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [queries:array<string>:req（1-4 条，结果合并）] 的名称与类型按目录行实现

场景: web_search 参数 queries 约束
  假设 工具 web_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [queries:array<string>:req（1-4 条，结果合并）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: web_search 行为 1
  假设 工具 web_search 执行时
  当 达到触发条件时
那么 可选摘要答案+源 URL 列表；config searchTimeoutMs 30000、searchMaxQueries/searchMaxResults 上限；后端 deepseek/exa/perplexity，且工具返回与事件记录可核对

场景: web_fetch 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 web_fetch 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 fetch+web

场景: web_fetch 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: web_fetch 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 web_fetch 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: web_fetch 参数 url 形状
  假设 工具 web_fetch 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [url:string:req（HTTP(S)）] 的名称与类型按目录行实现

场景: web_fetch 参数 url 约束
  假设 工具 web_fetch 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [url:string:req（HTTP(S)）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: web_fetch 行为 1
  假设 工具 web_fetch 执行时
  当 达到触发条件时
那么 解码为文本；config fetchTimeoutMs 30000、fetchMaxOutputChars 200000、search/fetch 注册开关默认 true，且工具返回与事件记录可核对

场景: todo_write 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 todo_write 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 other

场景: todo_write 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: todo_write 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 todo_write 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: todo_write 参数 todos 形状
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos:array<object>:req（完整表替换）] 的名称与类型按目录行实现

场景: todo_write 参数 todos 约束
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos:array<object>:req（完整表替换）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: todo_write 参数 todos[].content 形状
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos[].content:string:req] 的名称与类型按目录行实现

场景: todo_write 参数 todos[].content 约束
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos[].content:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: todo_write 参数 todos[].status 形状
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos[].status:string:req:enum[pending|in_progress|completed]] 的名称与类型按目录行实现

场景: todo_write 参数 todos[].status 约束
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos[].status:string:req:enum[pending|in_progress|completed]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: todo_write 行为 1
  假设 工具 todo_write 执行时
  当 达到触发条件时
那么 session 持有状态；并行工作可多个 in_progress（allowParallelInProgress:true），false 则恰一活跃且多标拒绝，且工具返回与事件记录可核对

场景: create_goal 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 create_goal 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 other

场景: create_goal 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: create_goal 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 create_goal 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: create_goal 参数 objective 形状
  假设 工具 create_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [objective:string:req（直接人类请求推断的长时目标）] 的名称与类型按目录行实现

场景: create_goal 参数 objective 约束
  假设 工具 create_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [objective:string:req（直接人类请求推断的长时目标）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: create_goal 参数 max_goal_rounds 形状
  假设 工具 create_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [max_goal_rounds:number:opt（正安全整数）] 的名称与类型按目录行实现

场景: create_goal 参数 max_goal_rounds 约束
  假设 工具 create_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [max_goal_rounds:number:opt（正安全整数）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: create_goal 行为 1
  假设 工具 create_goal 执行时
  当 达到触发条件时
那么 跨自动续轮；仅长时目标，且工具返回与事件记录可核对

场景: get_goal 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 get_goal 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: get_goal 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: get_goal 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 get_goal 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: get_goal 行为 1
  假设 工具 get_goal 执行时
  当 达到触发条件时
那么 读当前 goal 含 id/revision，且工具返回与事件记录可核对

场景: update_goal 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 update_goal 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: update_goal 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: update_goal 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 update_goal 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: update_goal 参数 goal_id 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [goal_id:string:req] 的名称与类型按目录行实现

场景: update_goal 参数 goal_id 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [goal_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 revision 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [revision:number:req（精确正 revision）] 的名称与类型按目录行实现

场景: update_goal 参数 revision 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [revision:number:req（精确正 revision）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 action 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [action:string:req:enum[edit|pause|resume|complete|blocked]] 的名称与类型按目录行实现

场景: update_goal 参数 action 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [action:string:req:enum[edit|pause|resume|complete|blocked]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 objective 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [objective:string:opt（仅 edit）] 的名称与类型按目录行实现

场景: update_goal 参数 objective 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [objective:string:opt（仅 edit）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 max_goal_rounds 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [max_goal_rounds:number:opt（仅 edit）] 的名称与类型按目录行实现

场景: update_goal 参数 max_goal_rounds 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [max_goal_rounds:number:opt（仅 edit）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 blocked_reason 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [blocked_reason:string:opt（仅 blocked 必填）] 的名称与类型按目录行实现

场景: update_goal 参数 blocked_reason 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [blocked_reason:string:opt（仅 blocked 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 行为 1
  假设 工具 update_goal 执行时
  当 达到触发条件时
那么 edit/pause/resume 需直接人类 root 权威；blocked 在最小轮前被拒（blockedAfterConsecutiveRounds 默认 3），且工具返回与事件记录可核对

场景: job_kill 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 job_kill 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 execute

场景: job_kill 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: job_kill 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 job_kill 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: job_kill 参数 job_id 形状
  假设 工具 job_kill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [job_id:string:req] 的名称与类型按目录行实现

场景: job_kill 参数 job_id 约束
  假设 工具 job_kill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [job_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_kill 参数 reason 形状
  假设 工具 job_kill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [reason:string:opt（入日志并转发）] 的名称与类型按目录行实现

场景: job_kill 参数 reason 约束
  假设 工具 job_kill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [reason:string:opt（入日志并转发）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_list 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 job_list 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: job_list 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: job_list 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 job_list 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: job_list 行为 1
  假设 工具 job_list 执行时
  当 达到触发条件时
那么 列 running+finished 的 id/kind/status，且工具返回与事件记录可核对

场景: job_output 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 job_output 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: job_output 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: job_output 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 job_output 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: job_output 参数 job_id 形状
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [job_id:string:req] 的名称与类型按目录行实现

场景: job_output 参数 job_id 约束
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [job_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_output 参数 wait 形状
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [wait:boolean:opt:false] 的名称与类型按目录行实现

场景: job_output 参数 wait 约束
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [wait:boolean:opt:false] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_output 参数 timeout_ms 形状
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeout_ms:number:opt（默认 30s，钳至 maxWaitTimeoutMs 10min）] 的名称与类型按目录行实现

场景: job_output 参数 timeout_ms 约束
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeout_ms:number:opt（默认 30s，钳至 maxWaitTimeoutMs 10min）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_output 行为 1
  假设 工具 job_output 执行时
  当 达到触发条件时
那么 流式增量读取；wait 超时留 job 运行，且工具返回与事件记录可核对

场景: schedule_create 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 schedule_create 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 other

场景: schedule_create 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: schedule_create 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 schedule_create 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: schedule_create 参数 prompt 形状
  假设 工具 schedule_create 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [prompt:string:req] 的名称与类型按目录行实现

场景: schedule_create 参数 prompt 约束
  假设 工具 schedule_create 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [prompt:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: schedule_create 参数 title 形状
  假设 工具 schedule_create 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [title:string:req（≤120 字符规则）] 的名称与类型按目录行实现

场景: schedule_create 参数 title 约束
  假设 工具 schedule_create 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [title:string:req（≤120 字符规则）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: schedule_create 行为 1
  假设 工具 schedule_create 执行时
  当 达到触发条件时
那么 时区 UTC 或 IANA；不存在本地时刻跳过、重复取较早；宕机后循环提醒只补最近一次；管理走 storage domain，且工具返回与事件记录可核对

场景: schedule_delete 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 schedule_delete 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: schedule_delete 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: schedule_delete 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 schedule_delete 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: schedule_delete 参数 id 形状
  假设 工具 schedule_delete 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [id:string:req] 的名称与类型按目录行实现

场景: schedule_delete 参数 id 约束
  假设 工具 schedule_delete 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: schedule_delete 行为 1
  假设 工具 schedule_delete 执行时
  当 达到触发条件时
那么 活动/非活动均可删，不撤回已入队，且工具返回与事件记录可核对

场景: schedule_list 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 schedule_list 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: schedule_list 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: schedule_list 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 schedule_list 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: schedule_list 行为 1
  假设 工具 schedule_list 执行时
  当 达到触发条件时
那么 列当前 session 活动提醒，且工具返回与事件记录可核对

场景: schedule_update 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 schedule_update 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: schedule_update 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: schedule_update 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 schedule_update 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: schedule_update 参数 id 形状
  假设 工具 schedule_update 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [id:string:req] 的名称与类型按目录行实现

场景: schedule_update 参数 id 约束
  假设 工具 schedule_update 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: schedule_update 行为 1
  假设 工具 schedule_update 执行时
  当 达到触发条件时
那么 原地改保留 id；改相对延迟须新建；every_seconds 改动按保存时刻重对齐，且工具返回与事件记录可核对

场景: ask_user_question 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 ask_user_question 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: ask_user_question 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: ask_user_question 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 ask_user_question 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: ask_user_question 参数 questions 形状
  假设 工具 ask_user_question 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [questions:array<object>:req（[].id:req 稳定 id、[].question:req、[].header:opt、[].options:opt（label 必填+description；推荐首位加 (Recommended)）、[].multi_select:opt:false）] 的名称与类型按目录行实现

场景: ask_user_question 参数 questions 约束
  假设 工具 ask_user_question 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [questions:array<object>:req（[].id:req 稳定 id、[].question:req、[].header:opt、[].options:opt（label 必填+description；推荐首位加 (Recommended)）、[].multi_select:opt:false）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: ask_user_question 行为 1
  假设 工具 ask_user_question 执行时
  当 达到触发条件时
那么 默认阻塞等回答；config mode:timed 启用超时+pending result（timeout 默认 120s，-1 无限阻塞），且工具返回与事件记录可核对

场景: exit_plan_mode 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 exit_plan_mode 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: exit_plan_mode 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: exit_plan_mode 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 exit_plan_mode 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: exit_plan_mode 参数 plan 形状
  假设 工具 exit_plan_mode 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [plan:string:req（完整 markdown，# 标题开头）] 的名称与类型按目录行实现

场景: exit_plan_mode 参数 plan 约束
  假设 工具 exit_plan_mode 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [plan:string:req（完整 markdown，# 标题开头）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: exit_plan_mode 行为 1
  假设 工具 exit_plan_mode 执行时
  当 达到触发条件时
那么 schema 常驻防 churn；plan 外 execute 拒绝；plan 内经 user-questions 呈批 approve/继续规划；批准在 step 边界记录 inactive，且工具返回与事件记录可核对

场景: run_code 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 run_code 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic（PTC）

场景: run_code 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: run_code 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 注册表输出中工具 run_code 的说明 section 为 tools:ptc-only、order 800（dsh PTC_ONLY 真值，非 1000-3000 通用带）、文本 PTC_ONLY_INSTRUCTION 逐字（2026-11-08 用户裁决 A，dsh system-prompt/src/index.ts:136 + tools/src/index.ts:859-861 三锚）

场景: run_code 参数 code 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [code:string:req（TypeScript 程序）] 的名称与类型按目录行实现

场景: run_code 参数 code 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [code:string:req（TypeScript 程序）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 参数 description 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（5-10 词）] 的名称与类型按目录行实现

场景: run_code 参数 description 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（5-10 词）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 参数 timeoutMs 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeoutMs:number:opt（正数，受部署上限封顶）] 的名称与类型按目录行实现

场景: run_code 参数 timeoutMs 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeoutMs:number:opt（正数，受部署上限封顶）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 参数 sandbox_permissions 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sandbox_permissions:string:opt:enum[工作区写模式|danger-full-access]] 的名称与类型按目录行实现

场景: run_code 参数 sandbox_permissions 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sandbox_permissions:string:opt:enum[工作区写模式|danger-full-access]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 参数 justification 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [justification:string:opt（用户当前请求语言）] 的名称与类型按目录行实现

场景: run_code 参数 justification 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [justification:string:opt（用户当前请求语言）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 行为 1
  假设 工具 run_code 执行时
  当 达到触发条件时
那么 mode:ptc 保留传输不可过滤；子调用经完整 guarded pipeline；并发安全子调用重叠至 maxParallelSubCalls（默认 10，1=串行）；图片型子工具结果 run 后附加，且工具返回与事件记录可核对

场景: session_search 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_search 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

场景: session_search 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_search 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_search 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_search 参数 query 形状
  假设 工具 session_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [query:string:req] 的名称与类型按目录行实现

场景: session_search 参数 query 约束
  假设 工具 session_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [query:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_search 参数 availability 形状
  假设 工具 session_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [availability:enum[live|persisted]:opt（至少一选）] 的名称与类型按目录行实现

场景: session_search 参数 availability 约束
  假设 工具 session_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [availability:enum[live|persisted]:opt（至少一选）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_search 行为 1
  假设 工具 session_search 执行时
  当 达到触发条件时
那么 跨工作区搜索先前会话每会话返回最强匹配；config maxSearchResults 100、searchTimeoutMs 30000，且工具返回与事件记录可核对

场景: session_trace 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_trace 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: session_trace 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_trace 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_trace 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_trace 参数 session_id 形状
  假设 工具 session_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt（省略当前）] 的名称与类型按目录行实现

场景: session_trace 参数 session_id 约束
  假设 工具 session_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt（省略当前）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_trace 行为 1
  假设 工具 session_trace 执行时
  当 达到触发条件时
那么 读授权谱系，且工具返回与事件记录可核对

场景: session_event_read 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_event_read 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: session_event_read 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_event_read 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_event_read 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_event_read 参数 seq 形状
  假设 工具 session_event_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [seq:integer:req] 的名称与类型按目录行实现

场景: session_event_read 参数 seq 约束
  假设 工具 session_event_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [seq:integer:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_read 参数 session_id 形状
  假设 工具 session_event_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt] 的名称与类型按目录行实现

场景: session_event_read 参数 session_id 约束
  假设 工具 session_event_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_search 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_event_search 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

场景: session_event_search 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_event_search 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_event_search 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_event_search 参数 query 形状
  假设 工具 session_event_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [query:string:req] 的名称与类型按目录行实现

场景: session_event_search 参数 query 约束
  假设 工具 session_event_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [query:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_search 行为 1
  假设 工具 session_event_search 执行时
  当 达到触发条件时
那么 排除执行本调用的 step，且工具返回与事件记录可核对

场景: session_event_trace 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_event_trace 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: session_event_trace 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_event_trace 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_event_trace 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_event_trace 参数 seq 形状
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [seq:integer:req] 的名称与类型按目录行实现

场景: session_event_trace 参数 seq 约束
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [seq:integer:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_trace 参数 session_id 形状
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt] 的名称与类型按目录行实现

场景: session_event_trace 参数 session_id 约束
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_trace 行为 1
  假设 工具 session_event_trace 执行时
  当 达到触发条件时
那么 读直接替换与关系，且工具返回与事件记录可核对

场景: terminal_open 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_open 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 execute

场景: terminal_open 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_open 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_open 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_open 参数 type 形状
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [type:string:req（通常 shell）] 的名称与类型按目录行实现

场景: terminal_open 参数 type 约束
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [type:string:req（通常 shell）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_open 参数 name 形状
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [name:opt] 的名称与类型按目录行实现

场景: terminal_open 参数 name 约束
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [name:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_open 参数 cwd 形状
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cwd:opt（非绝对按 Session 目录解析）] 的名称与类型按目录行实现

场景: terminal_open 参数 cwd 约束
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cwd:opt（非绝对按 Session 目录解析）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_read 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_read 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: terminal_read 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_read 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_read 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_read 参数 sessionId 形状
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的名称与类型按目录行实现

场景: terminal_read 参数 sessionId 约束
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_read 参数 offset 形状
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:opt:0] 的名称与类型按目录行实现

场景: terminal_read 参数 offset 约束
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:opt:0] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_read 参数 count 形状
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [count:opt:500（后端封顶）] 的名称与类型按目录行实现

场景: terminal_read 参数 count 约束
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [count:opt:500（后端封顶）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_send 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: terminal_send 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_send 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_send 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_send 参数 sessionId 形状
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的名称与类型按目录行实现

场景: terminal_send 参数 sessionId 约束
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 参数 text 形状
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [text:string:req] 的名称与类型按目录行实现

场景: terminal_send 参数 text 约束
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [text:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 参数 submit 形状
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [submit:boolean:opt:true] 的名称与类型按目录行实现

场景: terminal_send 参数 submit 约束
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [submit:boolean:opt:true] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 参数 run_in_background 形状
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [run_in_background:opt（立即返回 job id）] 的名称与类型按目录行实现

场景: terminal_send 参数 run_in_background 约束
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [run_in_background:opt（立即返回 job id）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 行为 1
  假设 工具 terminal_send 执行时
  当 达到触发条件时
那么 默认等 prompt/静默/超时/退出；后台经 ctx.jobs，且工具返回与事件记录可核对

场景: terminal_signal 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_signal 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 execute

场景: terminal_signal 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_signal 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_signal 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_signal 参数 sessionId 形状
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的名称与类型按目录行实现

场景: terminal_signal 参数 sessionId 约束
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_signal 参数 signal 形状
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [signal:string:req:enum[SIGINT|SIGTERM|SIGKILL|SIGTSTP|SIGHUP]] 的名称与类型按目录行实现

场景: terminal_signal 参数 signal 约束
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [signal:string:req:enum[SIGINT|SIGTERM|SIGKILL|SIGTSTP|SIGHUP]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_signal 行为 1
  假设 工具 terminal_signal 执行时
  当 达到触发条件时
那么 shell 目标 SIGKILL 被拒用 terminal_close，且工具返回与事件记录可核对

场景: terminal_list 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_list 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: terminal_list 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_list 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_list 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_close 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_close 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 delete

场景: terminal_close 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_close 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_close 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_close 参数 sessionId 形状
  假设 工具 terminal_close 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的名称与类型按目录行实现

场景: terminal_close 参数 sessionId 约束
  假设 工具 terminal_close 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_close 行为 1
  假设 工具 terminal_close 执行时
  当 达到触发条件时
那么 等待 owned 进程树消亡，且工具返回与事件记录可核对

场景: skill 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 skill 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: skill 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: skill 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 skill 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: skill 参数 name 形状
  假设 工具 skill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [name:string:req（精确技能名）] 的名称与类型按目录行实现

场景: skill 参数 name 约束
  假设 工具 skill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [name:string:req（精确技能名）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: load_workspace_dependencies 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 load_workspace_dependencies 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: load_workspace_dependencies 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: load_workspace_dependencies 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工作区依赖加载工具的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: load_workspace_dependencies 行为 1
  假设 工具 load_workspace_dependencies 执行时
  当 达到触发条件时
那么 返回捆绑 Python+库路径与版本（numpy/pandas 等）；Node/pnpm 在 payload 提供时附上，且工具返回与事件记录可核对

场景: lsp 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 lsp 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: lsp 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: lsp 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 lsp 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: lsp 参数 operation 形状
  假设 工具 lsp 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [operation:string:req:enum[goToDefinition|findReferences|goToImplementation|hover]] 的名称与类型按目录行实现

场景: lsp 参数 operation 约束
  假设 工具 lsp 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [operation:string:req:enum[goToDefinition|findReferences|goToImplementation|hover]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: lsp 行为 1
  假设 工具 lsp 执行时
  当 达到触发条件时
那么 无 provider 返回结构化 LSP_UNAVAILABLE 不改 schema；config maxLocations 100、maxResultChars 16000、timeoutMs 60000（即 60000 归属 lsp），且工具返回与事件记录可核对

场景: working_directory 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 working_directory 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: working_directory 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: working_directory 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 working_directory 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: working_directory 参数 cd 形状
  假设 工具 working_directory 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cd:string:opt（省略读当前）] 的名称与类型按目录行实现

场景: working_directory 参数 cd 约束
  假设 工具 working_directory 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cd:string:opt（省略读当前）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: working_directory 行为 1
  假设 工具 working_directory 执行时
  当 达到触发条件时
那么 shell 与运行进程保留自身目录；origin 元数据与权限根固定，且工具返回与事件记录可核对

场景: cordis_inspect_list 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 cordis_inspect_list 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: cordis_inspect_list 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: cordis_inspect_list 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 cordis_inspect_list 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: cordis_inspect_list 行为 1
  假设 工具 cordis_inspect_list 执行时
  当 达到触发条件时
那么 列全部 Inspect Provider；写/配插件前先调用，且工具返回与事件记录可核对

场景: cordis_inspect_query 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 cordis_inspect_query 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: cordis_inspect_query 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: cordis_inspect_query 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 cordis_inspect_query 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: cordis_inspect_query 参数 platform 形状
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [platform:string:req:enum[host|client]] 的名称与类型按目录行实现

场景: cordis_inspect_query 参数 platform 约束
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [platform:string:req:enum[host|client]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: cordis_inspect_query 参数 provider 形状
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [provider:string:req（精确 ID）] 的名称与类型按目录行实现

场景: cordis_inspect_query 参数 provider 约束
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [provider:string:req（精确 ID）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: cordis_inspect_query 参数 method 形状
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [method:string:req（manifest 精确方法）] 的名称与类型按目录行实现

场景: cordis_inspect_query 参数 method 约束
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [method:string:req（manifest 精确方法）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: cordis_inspect_query 参数 input 形状
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [input:any:opt（满足 input schema）] 的名称与类型按目录行实现

场景: cordis_inspect_query 参数 input 约束
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [input:any:opt（满足 input schema）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 plugin_manager 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: plugin_manager 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: plugin_manager 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 plugin_manager 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: plugin_manager 参数 action 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [action:string:req:enum[list_plugins|list_bundles|set_plugin|set_bundle|install_bundle|remove_bundle|list_version_exemptions|set_version_exemption]] 的名称与类型按目录行实现

场景: plugin_manager 参数 action 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [action:string:req:enum[list_plugins|list_bundles|set_plugin|set_bundle|install_bundle|remove_bundle|list_version_exemptions|set_version_exemption]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 target 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [target:opt] 的名称与类型按目录行实现

场景: plugin_manager 参数 target 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [target:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 enabled 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [enabled:opt（set 必填）] 的名称与类型按目录行实现

场景: plugin_manager 参数 enabled 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [enabled:opt（set 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 runtimeVersion 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [runtimeVersion:opt（精确版本）] 的名称与类型按目录行实现

场景: plugin_manager 参数 runtimeVersion 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [runtimeVersion:opt（精确版本）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 acceptRisk 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [acceptRisk:opt] 的名称与类型按目录行实现

场景: plugin_manager 参数 acceptRisk 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [acceptRisk:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 approvedBuilds 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [approvedBuilds:opt] 的名称与类型按目录行实现

场景: plugin_manager 参数 approvedBuilds 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [approvedBuilds:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 registry 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [registry:opt] 的名称与类型按目录行实现

场景: plugin_manager 参数 registry 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [registry:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 offset 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:opt:0] 的名称与类型按目录行实现

场景: plugin_manager 参数 offset 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:opt:0] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 limit 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [limit:opt:25（1..100）] 的名称与类型按目录行实现

场景: plugin_manager 参数 limit 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [limit:opt:25（1..100）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 行为 1
  假设 工具 plugin_manager 执行时
  当 达到触发条件时
那么 每动作需 danger-full-access 或本次批准；安装可执行允许的 build 脚本，且工具返回与事件记录可核对

场景: subagent 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 subagent 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: subagent 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: subagent 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 subagent 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: subagent 参数 description 形状
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（3-5 词）] 的名称与类型按目录行实现

场景: subagent 参数 description 约束
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（3-5 词）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: subagent 参数 prompt 形状
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [prompt:string:req（自包含，child 不共享对话）] 的名称与类型按目录行实现

场景: subagent 参数 prompt 约束
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [prompt:string:req（自包含，child 不共享对话）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: subagent 参数 cwd 形状
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cwd:opt（相对按当前，省略继承；双方后续变更互不影响）] 的名称与类型按目录行实现

场景: subagent 参数 cwd 约束
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cwd:opt（相对按当前，省略继承；双方后续变更互不影响）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: subagent 行为 1
  假设 工具 subagent 执行时
  当 达到触发条件时
那么 立即返回 child id 与通知；config provider 必填、maxDepth（0=禁委托或 provider-managed；省略读 Host 默认 1）、agentPreset/allowedAgentPresets（非空才暴露 agent_preset），且工具返回与事件记录可核对

场景: interrupt_agent 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 interrupt_agent 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: interrupt_agent 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: interrupt_agent 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 interrupt_agent 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: interrupt_agent 参数 agent_id 形状
  假设 工具 interrupt_agent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [agent_id:string:req（直接子代或更深后代）] 的名称与类型按目录行实现

场景: interrupt_agent 参数 agent_id 约束
  假设 工具 interrupt_agent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [agent_id:string:req（直接子代或更深后代）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: interrupt_agent 行为 1
  假设 工具 interrupt_agent 执行时
  当 达到触发条件时
那么 请求停止不等待；外部执行永久停止；其启动的 subagent 继续跑，且工具返回与事件记录可核对

场景: list_agents 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 list_agents 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: list_agents 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: list_agents 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 list_agents 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: list_agents 参数 scope 形状
  假设 工具 list_agents 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [scope:opt:enum[children|descendants]（descendants 深>1 仅可 interrupt）] 的名称与类型按目录行实现

场景: list_agents 参数 scope 约束
  假设 工具 list_agents 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [scope:opt:enum[children|descendants]（descendants 深>1 仅可 interrupt）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: send_message 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 send_message 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: send_message 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: send_message 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 send_message 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: send_message 参数 agent_id 形状
  假设 工具 send_message 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [agent_id:string:req] 的名称与类型按目录行实现

场景: send_message 参数 agent_id 约束
  假设 工具 send_message 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [agent_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: send_message 参数 message 形状
  假设 工具 send_message 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [message:string:req] 的名称与类型按目录行实现

场景: send_message 参数 message 约束
  假设 工具 send_message 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [message:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: send_message 行为 1
  假设 工具 send_message 执行时
  当 达到触发条件时
那么 工作中者最近 step 收到，空闲者开新轮；返回送达确认非答案，且工具返回与事件记录可核对

场景: list_subagent_models 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 list_subagent_models 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: list_subagent_models 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: list_subagent_models 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 list_subagent_models 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: list_subagent_models 参数 provider 形状
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [provider:opt] 的名称与类型按目录行实现

场景: list_subagent_models 参数 provider 约束
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [provider:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: list_subagent_models 参数 model 形状
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [model:opt（需 provider）] 的名称与类型按目录行实现

场景: list_subagent_models 参数 model 约束
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [model:opt（需 provider）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: list_subagent_models 行为 1
  假设 工具 list_subagent_models 执行时
  当 达到触发条件时
那么 目录仅 advisory，且工具返回与事件记录可核对

## Dependencies

- REQ-FR-TOOLS
- REQ-FR-SANDBOX

## Source Trace

- doc/prd.md#17: 内置工具清单与关键语义；参数级 schema 权威来源 docs/tool-catalog.md
- doc/prd.md#22: ripgrep 分发对策
- confidence: high（清单级；参数级以 catalog 为权威）
- BUILTIN-TOOLS-7（2026-11-22 缺陷修复补遗）：dsh packages/attachment/attachment/src/index.ts fileHostPath + attachment-local storedFilePath；fr 侧 LocalFileStore::file_host_path（fr-attachment local.rs）已实现未暴露，本条款补 wire 暴露义务

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-HEADLESS title="headless 入口" tags=headless,entry,cli source=doc/prd.md -->
## Problem

headless 是第一个交付入口（M1）：一次性任务、`--json` 事件流、审批 fail-closed、`--session-id` 续用。装配不挂任何 Host/HTTP/Web 运行时，禁用交互式凭证插件，无 UI answerer。

## Requirements

- [REQ-FR-HEADLESS-1] CLI MUST 为 `fr headless [TASK] [--session-id <id>] [--json] [--help]`；TASK 缺省或为裸 `-` 时从 stdin 读一次整段任务文本；无 TASK 且 stdin 为 TTY MUST 返回 usage error（exit 非 0）；给了 TASK 就不读 stdin；不解析任何交互命令。
- [REQ-FR-HEADLESS-2] 默认输出 MUST：仅最终答案文本到 stdout；provider reasoning delta 实时流到 stderr（`fr: reasoning:` 标题）；错误 `fr: <code>: <message>` 到 stderr；exit 0 = 完成，1 = 中止或出错。
- [REQ-FR-HEADLESS-3] `--json` 模式 MUST：stdout 为换行分隔 JSON 事件流；首事件 `{"type":"session","sessionId":...}`，末事件 `{"type":"final", ...}`（无损最终答案）；中间事件 status / text / thinking / tool_call / tool_result。
- [REQ-FR-HEADLESS-4] `--json` 的 text/thinking MUST 从已提交 assistant message 投影（重试/丢弃 attempt 不出现；按 step 提交而非逐 token）。
- [REQ-FR-HEADLESS-5] `--json` 截断规则 MUST：除 final 外所有字符串/对象值封顶 8 KiB（标 truncated:true），单行封顶 32 KiB，嵌套 64 层截断；运行错误输出 error 事件且无 final。
- [REQ-FR-HEADLESS-6] 审批 MUST：无 answerer，一切 ask fail-closed 'unavailable'（模型收到拒绝结果）；`FR_PERMISSION_MODE=danger-full-access` 时策略 never，工具直接放行。
- [REQ-FR-HEADLESS-7] `--session-id <id>` MUST 采纳已持久化会话继续（不存在的 id 直接失败；拒绝采纳子代理/fork 会话与 agent preset 不匹配的会话）；默认新 `session-<uuid>`。
- [REQ-FR-HEADLESS-8] 装配 MUST 不挂任何 Host/HTTP/Web 运行时；禁用交互式凭证插件；无 UI answerer。

- [REQ-FR-HEADLESS-9] 续用与输出硬细则 MUST：连字符任务参数必须唯一；任务参数非空但 trim 后为空报错；--session-id trim 后判空但原串交付（空白属身份）；--json 下语法错误也发 error 事件；采纳四拒（preset 不匹配、子代理与 fork、无 cwd、cwd 不一致）加 live Agent 拒绝加 resume 双重复查；final 文本 = durable log 最后一段非空 assistant text、exit reason 取 turn/end reason；等待托管子孙结束（子代理收尾提前唤醒时以 seq 未变且无存活子判定抑制）；--json 首事件含 cwd；字符串与 key 均封顶 8KiB、行限 32KiB 二级降级梯；usage 跨 attempt 累加且任一 attempt 无样本则整 step 省略；tool_result 仅 surfaceOp 为 append 时投影（dsh startup.ts:83-113、index.ts:73-99,212-292,375-386、json-stream.ts:16-66,132-149,266-303）。
## Scenarios

Rule: REQ-FR-HEADLESS-1 — CLI 与 stdin 规则

场景: 裸连字符从 stdin 读整段任务
  假设 TASK 为裸 - 且 stdin 提供整段任务文本
  当 运行 fr headless 加该参数时
  那么 整段文本作为任务并输出，且不再等待更多输入

场景: 给了 TASK 不读 stdin
  假设 命令行已给定 TASK
  当 运行时
  那么 stdin 被忽略且不阻塞（输出无读取）

场景: 无 TASK 且 stdin 为 TTY 报 usage error
  假设 终端交互运行且未给 TASK
  当 执行 fr headless 时
  那么 输出 usage error 且 exit 非 0

Rule: REQ-FR-HEADLESS-2 — 默认输出

场景: 完整任务走通并产出 v4 会话
  假设 有效 provider 配置
  当 执行 fr headless 加任务时
  那么 最终答案到 stdout、产生 v4 会话文件且 exit 0

场景: 运行错误走 stderr 且 exit 1
  假设 provider 配置错误
  当 运行失败时
  那么 stderr 输出 fr 前缀错误行、exit 1 且 stdout 无答案文本

场景: reasoning 流到 stderr
  假设 模型输出含 reasoning delta
  当 默认模式运行时
  那么 reasoning 实时写入 stderr 且带 fr 前缀标题，stdout 不混入

Rule: REQ-FR-HEADLESS-3 — --json 事件流

场景: --json 首末事件定型
  假设 --json 模式运行成功
  当 解析 stdout 事件流时
  那么 输出首事件 type 为 session，末事件 type 为 final 且答案无损

场景: 中间事件类型齐备
  假设 任务触发工具调用
  当 解析 --json 流时
  那么 status、text、thinking、tool_call、tool_result 事件按序出现

Rule: REQ-FR-HEADLESS-4 — 已提交投影

场景: 丢弃的 attempt 不投影
  假设 流错误后重试成功
  当 解析 --json 流时
  那么 text 与 thinking 仅来自已提交 assistant message，重试尝试文本不出现

Rule: REQ-FR-HEADLESS-5 — 截断与错误事件

场景: 值截断封顶
  假设 某 tool_result 值超过 8 KiB
  当 输出该事件时
  那么 输出值被截断且标 truncated 为 true，单行不超过 32 KiB

场景: 运行错误输出 error 无 final
  假设 --json 模式运行失败
  当 输出事件流时
  那么 含 error 事件且无 final 事件

Rule: REQ-FR-HEADLESS-6 — 审批 fail-closed

场景: 需审批工具收到 unavailable
  假设 模型调用需审批工具且无 answerer
  当 工具进入审批时
  那么 模型收到 unavailable 拒绝结果

场景: danger-full-access 直接放行
  假设 FR_PERMISSION_MODE 为 danger-full-access
  当 工具执行时
  那么 返回策略为 never 且工具直接执行

Rule: REQ-FR-HEADLESS-7 --session-id 续用

场景: 续用已持久化会话
  假设 存在一个已持久化的非 fork 非 子代理会话
  当 以 --session-id 指定该 id 运行时
  那么 接续其历史继续且新事件出现在原会话日志

场景: 不存在的 session id 失败
  假设 --session-id 指向不存在的会话
  当 启动时
  那么 直接失败且不创建新会话

场景: 默认生成新会话 id
  假设 未指定 --session-id
  当 启动时
  那么 创建形如 session 加 uuid 的新会话

Rule: REQ-FR-HEADLESS-8 — 装配约束

场景: headless 装配无交互运行时
  假设 headless profile 装配完成
  当 检查装配产物时
  那么 装配输出中无 Host/HTTP/Web 运行时插件、无交互式凭证插件、无 UI answerer

Rule: REQ-FR-HEADLESS-1 — help

场景: --help 输出用法
  当 运行 fr headless --help 时
  那么 输出用法说明且 exit 0

Rule: REQ-FR-HEADLESS-9 — 续用与输出硬细则

场景: 语法错误走 JSON 契约
  假设 --json 模式传入非法参数组合
  当 解析失败时
  那么 stdout 输出 error 事件行且 exit 1

场景: key 级截断与降级梯
  假设 事件含超长 key 与超大值
  当 boundJsonLine 处理时
  那么 输出 key 与字符串值均封顶 8KiB，行超限依次降级为标量加 truncated 再到仅 type

场景: 采纳四拒与 live 拒绝
  假设 --session-id 分别指向 preset 不匹配、子代理、cwd 不一致或已被 live Agent 占用的会话
  当 采纳时
  那么 一律拒绝且给出对应错误

场景: trim 空任务参数报错
  假设 任务参数为连续空白非空串
  当 启动时
  那么 报错且 exit 非 0；--session-id 空白串同理判空失败但原串保留于错误上下文

场景: final 来源与提前唤醒抑制
  假设 会话日志含多段 assistant 文本且某子代理在收尾时提前唤醒主循环
  当 汇总输出时
  那么 输出 final 取 durable log 最后一段非空 assistant text，唤醒以 seq 未变且无存活子判定抑制、继续等待

场景: usage 累加与省略
  假设 同一 step 跨两次 attempt 且其中一次无 usage 样本
  当 投影事件时
  那么 有效样本跨 attempt 累加；任一 attempt 无样本则整 step 输出省略 usage

场景: tool_result 仅 append 投影
  假设 某工具结果曾被压缩替换（surfaceOp 非 append）
  当 投影 --json 流时
  那么 原始结果不出现，仅 append 形态的 tool_result 投影

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-SESSION
- REQ-FR-APPROVAL
- REQ-FR-CONFIG
- REQ-FR-LLM

## Source Trace

- doc/prd.md#18.1: headless 字段级规格（CLI、输出、--json、审批、多轮）
- confidence: high（PRD 18.1 字段级）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-TUI title="TUI 入口" tags=tui,entry,ratatui source=doc/prd.md -->
## Problem

TUI 是主交互入口（M2）。为 ratatui 纯投影层：订阅会话事件 fold 进状态、只读渲染；band-stack 布局、单源键路由、modal 键盘词汇，范式承袭 shadow-tui。

## Requirements

- [REQ-FR-TUI-1] 技术栈 MUST：ratatui 0.29（unstable-rendered-line-info）+ crossterm 0.28 + pulldown-cmark 0.10 + unicode-width 0.2；fr-tui 为纯投影层：`Model::apply(event)` fold 进状态，`draw()` 只读渲染。
- [REQ-FR-TUI-2] 事件循环 MUST：spawn_blocking 轮询线程 → tokio mpsc → 主循环 `tokio::select!`（按键 rx / 事件 rx / 审批信号 / 问题信号 / 补全 debounce 120ms / 100ms 重绘 ticker / shutdown watch）；通信全走 channel。
- [REQ-FR-TUI-3] 布局 MUST 为 band-stack 单列无侧栏：header(1)/分隔线/内容时间线（弹性）/docked 卡区/activity 行/输入上分隔线/输入编辑框/输入下分隔线/排队提示行（有队列才占位）/help 行/footer 统计行；输入框随 wrap 实测行数增长（clamp MAX_INPUT_ROWS）；手动滚动暂停 auto-follow，滚回底部自动恢复；极矮终端（<8 行）按序降级（排队行/help/activity/输入框）；渲染异常降级为 notice 不 panic；docked 卡不遮时间线，仅审批/问题 modal 为 overlay；footer 贪心打包占多行；max_scroll 每帧实测。
- [REQ-FR-TUI-4] 键位表 MUST 全项生效（PRD 18.2 表）：Enter 发送；Ctrl+Enter/Alt+Enter/Ctrl+J/行尾反斜杠+Enter 插入换行；readline 编辑语义；上下方向翻 prompt 历史（带 draft 保护）；Ctrl+C running 中断、idle 双击退出（3 秒窗口）；Esc 中断或关 modal；PageUp/PageDown 翻页 ±5 行 / 鼠标滚轮滚动；Shift+Tab 循环 permission mode；Ctrl+O/T/R 展开工具卡/任务面板/子代理视图；空输入时 ? 帮助 overlay；bracketed paste 整段粘贴；kitty keyboard protocol 探测 CSI u。
- [REQ-FR-TUI-5] 审批卡 MUST：浮动 modal（tool:/kind: 元信息 + 命令全文手动 wrap、尾部必须可见、超长省略标注）；三选项 Yes(y)/Yes-and-dont-ask-this-session(a)/No(n)；y/a/n 单键直判，Up/Down+Enter 导航；选中行 `>` 标记反色；modal 独占键盘，Esc/Ctrl+C 永远可退出。
- [REQ-FR-TUI-6] ask_user_question 渲染 MUST：全屏对话框；数字 1-9 直选、Space 多选切换、Enter 激活、Tab/Shift+Tab 翻问题页、Esc 拒绝、常驻 Other 自由输入行；单问题单选选中即提交，多问题结束进 review 页。
- [REQ-FR-TUI-7] 渲染 MUST：markdown 经 pulldown-cmark → styled Lines；仅 4 语义色 + bold/italic/underline；表格宽度自适应收缩 + 单元格内 wrap；流式 holdback（未闭合表格整段扣住）；标题去 #；行内 code 着色；无语法高亮；Palette accent/warn/error/add/remove/user_bg/ok/dim + 按工具族着色；ColorMode 协商 None/16/256/TrueColor，尊重 NO_COLOR/TERM=dumb/tmux；diff 渲染 unified（add/remove 色）；工具卡三态（queued 静态 / running 闪烁 / 终态显示耗时）；交互输出全走 stderr，stdout 留给数据。
- [REQ-FR-TUI-8] 终端生命周期 MUST：TerminalGuard RAII（raw mode + alternate screen + bracketed paste + kitty 探测）；信号处理；SSH/tmux/CI 降级。
- [REQ-FR-TUI-9] 四搬运模块 MUST 保留出处头注释：自 ~/project/shadow/crates/shadow-tui 拷入 src/render/markdown.rs（1440 行）、src/render/diff.rs（289 行）、src/complete.rs（725 行：fuzzy 补全与 @ mention 语法）、src/env/（1639 行：TermContext/TerminalGuard/kitty/信号）；其余按规格重写，禁止依赖 shadow-tui crate 本体。
- [REQ-FR-TUI-10] 斜杠与补全 MUST：`/` 命令补全与 `@` 文件补全，fuzzy 评分 + 120ms debounce；键位表逐项有 TestBackend 测试；tmux capture-pane 实机验证脚本入库。

## Scenarios

Rule: REQ-FR-TUI-1 — 纯投影层

场景: 事件 fold 进状态只读渲染
  假设 会话事件依次到达
  当 Model 逐事件 apply 且 draw 渲染时
  那么 渲染输出由事件序列唯一决定（TestBackend 断言）

Rule: REQ-FR-TUI-2 — 事件循环

场景: 多事件源单循环汇聚
  假设 按键、会话事件、审批、问题、补全 debounce、重绘 ticker 与 shutdown watch 多源并发
  当 任一源触发时
  那么 全部经主循环 select 处理并输出事件，且通信全走 channel

Rule: REQ-FR-TUI-3 — band-stack 布局与降级

场景: 极矮终端按序降级
  假设 终端高度小于 8 行
  当 渲染时
  那么 渲染输出按排队行、help、activity、输入框顺序降级且不 panic

场景: 手动滚动暂停与恢复 auto-follow
  假设 用户滚动离开时间线底部后滚回
  当 新事件到达时
  那么 输出中离开底部期间不跟随，回到底部后恢复自动跟随

场景: docked 卡不遮挡时间线
  当 工具卡以 docked 形式展示时
  那么 渲染输出时间线完整可见，仅审批与问题 modal 为 overlay

场景: footer 贪心打包
  假设 统计项较多
  当 渲染 footer 时
  那么 渲染输出统计项贪心打包占多行

Rule: REQ-FR-TUI-4 — 键位表

场景: Ctrl+C 中断运行中会话
  假设 会话 running
  当 按下 Ctrl+C
  那么 发送返回中断且输入恢复可编辑

场景: idle 双击 Ctrl+C 退出
  假设 空闲状态且 3 秒内第二次 Ctrl+C
  当 第二次按下时
  那么 退出 TUI 并返回终端恢复结果

场景: 多行输入与整段粘贴
  假设 输入框有焦点
  当 Ctrl+J、行尾反斜杠加 Enter 或 bracketed paste 时
  那么 换行插入或整段粘贴生效并输出到输入区

场景: Shift+Tab 循环权限模式
  当 连续按 Shift+Tab 时
  那么 按 read-only、工作区写、danger-full-access 循环切换并输出当前模式

场景: 上下方向翻 prompt 历史带 draft 保护
  假设 输入框有未发送草稿
  当 翻历史后再回到底部时
  那么 草稿内容恢复不丢失并输出到输入区

场景: PageUp PageDown 与滚轮滚动
  当 按 PageUp/PageDown 或滚动滚轮时
  那么 渲染输出时间线翻页或滚动，翻页步长 5 行

Rule: REQ-FR-TUI-5 — 审批卡

场景: y a n 单键直判
  假设 审批 modal 打开
  当 按下 y、a 或 n
  那么 立即结算对应审批选项并输出 decided 事件，无需 Enter

场景: Esc 永远可退出审批 modal
  假设 审批 modal 打开
  当 按 Esc 或 Ctrl+C 时
  那么 modal 关闭且键盘焦点回归主循环（输出恢复主视图）

场景: 超长命令全文标注
  假设 审批对象命令超过卡高
  当 渲染审批卡时
  那么 渲染输出命令全文手动 wrap、尾部必须可见且超长部分带省略标注

Rule: REQ-FR-TUI-6 — 问题对话框

场景: 数字直选与多选
  假设 ask_user_question 对话框打开
  当 数字 1-9 直选、Space 多选切换、Enter 激活时
  那么 选择生效，Esc 返回错误拒绝，Tab 与 Shift+Tab 翻问题页，Other 自由输入行常驻

Rule: REQ-FR-TUI-7 — 渲染规范

场景: 未闭合表格 holdback
  假设 流式输出中出现未闭合表格
  当 渲染时间线时
  那么 该表格整段扣住，闭合后一并输出

场景: NO_COLOR 降级
  假设 NO_COLOR 已设置
  当 渲染时
  那么 以无色彩模式输出

场景: 工具卡三态
  假设 工具卡经历 queued、running 与终态
  当 各状态渲染时
  那么 渲染输出分别呈现静态、闪烁与耗时三种形态

Rule: REQ-FR-TUI-8 — 终端生命周期

场景: TerminalGuard RAII 恢复
  假设 TUI 异常退出
  当 TerminalGuard drop 时
  那么 raw mode 与 alternate screen 恢复并输出终端状态，bracketed paste 复位

场景: CI 环境降级
  假设 运行在 CI 或非交互终端
  当 TUI 启动时
  那么 按降级路径运行或明确返回错误，不破坏终端

Rule: REQ-FR-TUI-9 — 搬运模块出处

场景: 四搬运模块保留出处头注释
  当 检查 markdown.rs、diff.rs、complete.rs 与 env 目录文件头时
  那么 源文件中均保留 shadow-tui 出处注释且代码不依赖 shadow-tui crate 本体

Rule: REQ-FR-TUI-10 — 斜杠与补全

场景: 命令与文件补全 debounce
  假设 输入以 / 或 @ 开头
  当 补全 debounce 120ms 到期时
  那么 按 fuzzy 评分排序输出候选

Rule: REQ-FR-TUI-4 — 键位补遗

场景: Enter 发送与 ? 帮助
  假设 输入框有内容或为空
  当 分别按 Enter 与 ? 时
  那么 有内容则发送并输出消息，空输入时 ? 打开帮助 overlay

场景: Ctrl+O T R 面板
  当 分别按 Ctrl+O、Ctrl+T、Ctrl+R 时
  那么 渲染输出展开最新工具卡、任务面板与子代理实时视图

场景: kitty 协议探测降级
  假设 终端不支持 kitty keyboard protocol
  当 启动探测 CSI u 失败时
  那么 按键输出回退传统语义且 Ctrl+Enter 降级可用

Rule: REQ-FR-TUI-1 — 对齐基线

场景: 不复刻 dsh pi-tui 交互形态
  假设 以 dsh 最后版 TUI（packages/ui/tui，上游 commit 10bb9cbf4a 已删除）的键位与布局对照 fr TUI
  当 评审 TUI 行为时
  那么 验收输出对齐对象为 PRD 18.2 自有规格（ratatui band-stack、PRD 键位表、shadow-tui 范式）；dsh TUI 键位（如 Ctrl+L 重绘、Ctrl+O 三态循环）不构成 fr 验收依据，仅会话语义层（命令解析、审批、问题、steer/followup）与 dsh 对齐

Rule: REQ-FR-TUI-4 — 键位全表枚举（枚举生成）

场景: 键位 Enter
  假设 TUI 运行中
  当 按下 Enter
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Ctrl+Enter
  假设 TUI 运行中
  当 按下 Ctrl+Enter
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Alt+Enter
  假设 TUI 运行中
  当 按下 Alt+Enter
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Ctrl+J
  假设 TUI 运行中
  当 按下 Ctrl+J
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 行尾反斜杠加 Enter
  假设 TUI 运行中
  当 按下 行尾反斜杠加 Enter
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Backspace
  假设 TUI 运行中
  当 按下 Backspace
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Delete
  假设 TUI 运行中
  当 按下 Delete
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 左方向
  假设 TUI 运行中
  当 按下 左方向
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 右方向
  假设 TUI 运行中
  当 按下 右方向
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Home
  假设 TUI 运行中
  当 按下 Home
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 End
  假设 TUI 运行中
  当 按下 End
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Ctrl+A
  假设 TUI 运行中
  当 按下 Ctrl+A
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Ctrl+E
  假设 TUI 运行中
  当 按下 Ctrl+E
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Ctrl+U
  假设 TUI 运行中
  当 按下 Ctrl+U
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 上方向
  假设 TUI 运行中
  当 按下 上方向
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 下方向
  假设 TUI 运行中
  当 按下 下方向
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Ctrl+C
  假设 TUI 运行中
  当 按下 Ctrl+C
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Esc
  假设 TUI 运行中
  当 按下 Esc
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 PageUp
  假设 TUI 运行中
  当 按下 PageUp
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 PageDown
  假设 TUI 运行中
  当 按下 PageDown
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Shift+Tab
  假设 TUI 运行中
  当 按下 Shift+Tab
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Ctrl+O
  假设 TUI 运行中
  当 按下 Ctrl+O
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Ctrl+T
  假设 TUI 运行中
  当 按下 Ctrl+T
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 Ctrl+R
  假设 TUI 运行中
  当 按下 Ctrl+R
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 ?
  假设 TUI 运行中
  当 按下 ?
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

场景: 键位 滚轮
  假设 TUI 运行中
  当 按下 滚轮
那么 渲染输出与 PRD 18.2 键位表一致且有 TestBackend 断言

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-APPROVAL
- REQ-FR-SESSION
- REQ-FR-COMMANDS

## Source Trace

- doc/prd.md#18.2: TUI 字段级规格（技术栈、布局、键位表、审批卡、问题对话框、渲染、终端生命周期、搬运清单、补全）
- confidence: high（PRD 18.2 字段级）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-ACP title="ACP 服务器入口" tags=acp,entry,protocol source=doc/prd.md -->
## Problem

ACP 让外部编辑器/客户端接入。fly-rafter 遵循 ACP v1（对齐 dsh @agentclientprotocol/sdk@1.4.0 行为），stdio JSON-RPC，一连接多会话并行。

## Requirements

- [REQ-FR-ACP-1] MUST 遵循 ACP v1：stdio JSON-RPC，stdout 只承载协议流量；一连接多会话并行；`agentInfo` 为 `fly-rafter-acp/0.0.1`。
- [REQ-FR-ACP-2] 方法面 MUST 对齐 dsh packages/acp/acp/README.md Protocol contract：initialize（通告 v1 + session/list/resume/close + Streamable HTTP MCP）、authenticate（直接成功）、session/new（新建持久会话；workspace 与 stdio/HTTP MCP 先校验后发布；返回完整配置选项态）、session/list（持久可恢复根会话 newest-first 分页）、session/resume（恢复非活动持久会话，不重放旧更新）、session/close（静默取消 → 排干更新 → 子孙处置 → 持久化 flush → 处置该会话 scope）、session/set_config_option（model / reasoning_effort，返回完整结果态）、session/prompt（每会话同时仅一个 in-flight prompt；text/resource-link/受支持图片；settlement 等根与子孙全部完成）、session/cancel 与 $/cancel_request（未知 id no-op）。
- [REQ-FR-ACP-3] 下行 MUST：session/update（每会话串行：已提交助手消息/thought、通用工具生命周期、配置变化、context 用量；不含原始 provider delta/重试/专有呈现）；session/request_permission（一次性 allow/reject，客户端可自动应答）。
- [REQ-FR-ACP-4] 映射 MUST：一个 ACP session = 一个持久 agent+session；模型选择在 prompt 准入时快照并 pin 整个 turn。
- [REQ-FR-ACP-5] MUST NOT 支持（与 dsh 一致）：session/load、删除、fork、额外目录、SSE/ACP-transport MCP、modes、commands、plans、terminals、客户端文件系统操作、elicitation。
- [REQ-FR-ACP-6] 配置 MUST：provider / model / `session-list-page-size`（默认 100）。

- [REQ-FR-ACP-7] 生命周期细则 MUST：image 能力条件通告且 audio 与 embeddedContext 恒 false；resume 要求 cwd realpath 物理等同并优先日志记录的路由；list 游标 base64url canonical 防伪并支持 cwd 过滤；prompt 准入期两次 agent 存活校验；config id 仅 model 与 reasoning_effort；更新经 outputTail promise 链每会话串行、交付失败仅记 outputError 不阻断；settlement 循环 race（whenIdle 对 cancelled）（dsh index.ts:180-335,479-506; session.ts:78-94,246-565）。
- [REQ-FR-ACP-8] 协议引擎 MUST：ACP v1 换行分隔 JSON-RPC over stdio；首包必须为 `initialize` 请求（非 initialize 的首包或首包为通知/响应 → 错误后关闭连接）；坏 JSON 回 `-32700`、非对象帧回 `-32600`、未注册方法回 `-32601`、handler 失败回 `-32603`；`$/cancel_request{requestId}` 中止对应在途请求并回 `-32800`，未知 id no-op；v1 不启用 JSON-RPC 批量；`initialize` 的 protocolVersion 协商为「客户端请求 >= 1 选 v1」。
- [REQ-FR-ACP-9] MCP 声明与会话隔离 MUST：session/new 与 session/resume 的 mcpServers 先校验后挂载（stdio 绝对 command、http(s) URL、env/header 合法性与去重、名称归一后重复拒绝、SSE/ACP transport 拒绝）；挂载只属于该会话（跨会话同名服务器互不可见、各自独立）；close 只卸载该会话的服务器且邻居会话不受影响；校验或挂载失败回滚未发布 agent 并以 invalidParams/internal 失败。
- [REQ-FR-ACP-10] 入口 MUST：`fr acp` profile 启动 ACP 服务器；`--help` 打印用法后退出且不启动 transport；stdin EOF 触发静默收尾退出；stdout 全程只承载协议流量。
## Scenarios

Rule: REQ-FR-ACP-1 — 传输与 agentInfo

场景: initialize 通告与 stdout 纯净
  当 ACP 客户端执行 initialize 时
  那么 响应通告 v1 与能力面，agentInfo 为 fly-rafter-acp 斜杠版本，且 stdout 无协议外流量

Rule: REQ-FR-ACP-2 — 方法面

场景: session/new 先校验后发布
  假设 客户端携带 workspace 与 stdio/HTTP MCP 配置
  当 调用 session/new 时
  那么 先校验后发布，返回完整配置选项态

场景: 每会话仅一个 in-flight prompt
  假设 某会话已有进行中的 prompt
  当 第二个 session/prompt 到达该会话时
  那么 第二个返回错误被拒绝

场景: cancel 未知 id no-op
  当 session/cancel 或 $/cancel_request 携带未知 id 时
  那么 no-op 且不返回错误

场景: set_config_option 返回结果态
  当 session/set_config_option 修改 model 或 reasoning_effort 时
  那么 返回修改后的完整结果态

场景: resume 不重放旧更新
  假设 持久会话已有历史更新
  当 session/resume 时
  那么 恢复成功并输出历史，且不重放 resume 前的更新

场景: close 排干并处置
  假设 会话正在运行且有子代理
  当 session/close 时
  那么 静默取消、排干更新、处置子孙、flush 持久化到文件并处置该会话 scope

Rule: REQ-FR-ACP-3 — 下行更新

场景: session/update 每会话串行
  假设 同一会话产生多个更新
  当 下行时
  那么 按序串行输出，且不含原始 provider delta 与重试细节

场景: request_permission 一次性
  假设 工具需要审批
  当 session/request_permission 下行时
  那么 客户端一次性 allow 或 reject 即结算并返回 decided

Rule: REQ-FR-ACP-4 — 模型 pin

场景: 模型快照 pin 整个 turn
  假设 prompt 准入时选中模型 A
  当 turn 运行中配置变化时
  那么 本 turn 输出仍使用模型 A

Rule: REQ-FR-ACP-5 — 不支持清单

场景: 不支持的方法被拒
  当 调用 session/load、modes、commands 或 elicitation 等不支持面时
  那么 返回不支持，不提供部分实现

Rule: REQ-FR-ACP-6 — 配置

场景: session/list 分页与页大小
  假设 存在多个持久根会话且页大小配置为默认 100
  当 调用 session/list 时
  那么 newest-first 返回且受页大小约束

Rule: REQ-FR-ACP-2 — authenticate 与多会话

场景: authenticate 直接成功
  当 客户端调用 authenticate 时
  那么 直接成功返回

场景: 一连接多会话并行
  假设 同一连接已建立两个会话且会话 A prompt 进行中
  当 会话 B 发起 prompt 时
  那么 B 照常执行并返回结果，不受 A 阻塞

Rule: REQ-FR-ACP-7 — 生命周期细则

场景: resume 的 cwd 与路由
  假设 持久会话记录于另一 cwd 或记录过显式模型路由
  当 resume 时
  那么 cwd 物理不等同即返回错误拒绝，恢复后优先日志记录的路由

场景: 游标防伪
  假设 客户端提交被篡改的 list 游标
  当 session/list 分页时
  那么 canonical 校验失败即返回错误拒绝

Rule: REQ-FR-ACP-2 — 方法面枚举（枚举生成）

场景: ACP initialize 契约
  假设 标准 ACP 客户端连接
  当 调用 initialize 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP authenticate 契约
  假设 标准 ACP 客户端连接
  当 调用 authenticate 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/new 契约
  假设 标准 ACP 客户端连接
  当 调用 session/new 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/list 契约
  假设 标准 ACP 客户端连接
  当 调用 session/list 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/resume 契约
  假设 标准 ACP 客户端连接
  当 调用 session/resume 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/close 契约
  假设 标准 ACP 客户端连接
  当 调用 session/close 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/set_config_option 契约
  假设 标准 ACP 客户端连接
  当 调用 session/set_config_option 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/prompt 契约
  假设 标准 ACP 客户端连接
  当 调用 session/prompt 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP session/cancel 契约
  假设 标准 ACP 客户端连接
  当 调用 session/cancel 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

场景: ACP $/cancel_request 契约
  假设 标准 ACP 客户端连接
  当 调用 $/cancel_request 时
  那么 行为与 dsh packages/acp 实现一致且 stdout 无协议外流量

Rule: REQ-FR-ACP-7 — 准入与过滤细则

场景: resume 拒绝形态
  假设 目标会话分别处于活跃或 activating、为子代理会话、为 fork 会话
  当 session/resume 时
  那么 三种形态均返回 invalidParams 拒绝；仅非活动持久根会话可恢复

场景: list 过滤与同刻决胜
  假设 会话集合含活跃、子代理、fork、cwd 缺失或非绝对与会话
  当 session/list 时
  那么 上述全部被过滤；createdAt 降序、同刻按 id 字节序决胜

场景: prompt 图片准入
  假设 prompt 含图片而能力未通告 image、或 base64 非 canonical
  当 准入校验时
  那么 返回 invalidParams 拒绝；单 in-flight 冲突亦为 invalidParams

场景: request_permission 门控与排干
  假设 权限请求非本会话所有或缺 callId
  当 拦截结算时
  那么 不下行客户端、按 unavailable fail-closed；合法请求先 drainUpdates 再下行，选项为 allow-once 与 reject-once；configOptions 请求亦经 outputTail 串行化，未知 config id 报错

Rule: REQ-FR-ACP-8 — 协议引擎

场景: 首包必须为 initialize
  假设 连接建立后首包是 session/new 请求或通知
  当 帧到达时
  那么 返回 invalidRequest 拒绝并关闭连接，不注册任何 handler

场景: 帧与 handler 错误码族
  假设 客户端发送坏 JSON 行、非对象帧、未知方法、handler 抛错
  当 分别处理时
  那么 依次返回 -32700、-32600、-32601、-32603

场景: $/cancel_request 与 session/cancel
  假设 在途请求 id 收到 $/cancel_request，另有未知 id 与无 prompt 的 session/cancel
  当 结算时
  那么 在途请求返回 -32800 中止、未知 id no-op；session/cancel 无 prompt 时取消自主工作且未知会话 no-op

Rule: REQ-FR-ACP-9 — MCP 会话隔离

场景: MCP 声明先校验后发布
  假设 session/new 携带非法 command、非绝对 URL、重复名称或非法 header
  当 调用时
  那么 以 invalidParams 拒绝且不发布 agent，会话不出现在 list 中

场景: 同名服务器跨会话隔离
  假设 两个会话各自挂载同名 MCP 服务器
  当 分别列出模型可见工具时
  那么 列表输出各自只看到本会话挂载的服务器工具，互不可见

场景: close 只卸载本会话
  假设 两个会话各挂载 MCP 服务器且 A 被 close
  当 B 继续 prompt 时
  那么 输出中 A 的服务器已卸载、B 的服务器仍可用

Rule: REQ-FR-ACP-10 — 入口

场景: fr acp 入口与 --help
  当 执行 fr acp --help 时
  那么 打印用法并以 0 退出，不启动 transport，stdout 只有用法文本

场景: stdin EOF 收尾
  假设 客户端关闭 stdin
  当 服务器收尾时
  那么 静默取消在途工作、flush 持久化并以 0 退出，stdout 无协议外字节

Rule: REQ-FR-ACP-4 — 配置目录与并发变更

场景: 配置选项目录与并发变更
  假设 会话配置项由 live provider/model 目录与精确模型 reasoning 项构成
  当 并发提交两次 set_config_option 且首个 prompt 正在运行
  那么 变更按接收顺序串行应用并输出确认，当前 turn 保持准入时选择，下一 turn 使用最后选择

Rule: REQ-FR-ACP-3 — 更新边界

场景: 更新交付失败不阻断结算
  假设 客户端拒收 session/update 通知
  当 prompt 结算时
  那么 turn 照常收尾（仅记 outputError），后续更新继续按序输出交付

场景: assistant 图片回读
  假设 已提交助手消息含图片附件
  当 下行 session/update 时
  那么 从附件存储回读并校验后以 base64 图片块输出交付

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-SESSION

## Source Trace

- doc/prd.md#18.3: ACP 协议契约级规格
- confidence: high（契约级；方法字段细节以 dsh ACP README 为权威）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）
- `@agentclientprotocol/sdk@1.4.0`（deepseek-harness/pnpm-lock.yaml:16111 版本锚）：ndjson 帧、首包 initialize、错误码、$/cancel_request、schema.json 方法面（REQ-FR-ACP-8）
- dsh `packages/acp/acp/tests/bridge.spec.ts`：同名 MCP 服务器跨会话隔离、close 隔离邻居（REQ-FR-ACP-9）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-SDK title="SDK JSON-RPC 服务器入口" tags=sdk,entry,protocol source=doc/prd.md -->
## Problem

SDK 以协议即契约方式暴露运行时：换行分隔 JSON-RPC 2.0 over stdio；不提供官方客户端 SDK（含 Python SDK 裁剪，用户裁决）。

## Requirements

- [REQ-FR-SDK-1] 传输 MUST：换行分隔 JSON-RPC 2.0 over stdio；帧规则对齐 dsh protocol/src/transport.ts（有 id+method 为请求、仅 id 为响应、仅 method 为通知；malformed 行忽略；handler 失败变错误帧）；错误码 MUST（勘误同步，源码 transport.ts:226-237 + server.ts:374-375）：SDK 方法面恒有 handler，未知方法经 default handler 抛普通 Error 得 **-32603**；-32601 仅出现在 transport 层未装配 handler 时；handler 内部错误同为 -32603；对端错误透传 wire code + data。
- [REQ-FR-SDK-2] 请求方法 MUST 全集：initialize（cwd/provider/model/reasoningEffort?/maxTokens? → serverInfo: {name: 'fly-rafter-sdk-runtime', version: CARGO_PKG_VERSION}）；session/prompt（sessionId 未知 id 惰性创建；contentBlocks 支持文本与图片块 `{type:'image', data: base64, mimeType: png/jpeg/webp/gif}` 经 durable attachment store 准入、无 store 则拒绝 → messageId；同一会话重叠 prompt 排队不互相阻塞）；session/resume（不存在或被占用则拒绝、绝不创建替代会话；仅恢复不入队 prompt，恢复使用 initialize 确立的路由但保留存储的会话身份与目录）；session/wait（等该会话及托管子孙全部结束；从不创建）；session/working-directory/get 与 set（未知 id 同样惰性创建且不启动模型 turn）；shutdown（进程级；协议内无 session/close，协议亦无 cancel 面——在途 turn 不因客户端放弃而中断）。
- [REQ-FR-SDK-3] 下行通知 MUST 全集：session.event {sessionId, event}（运行时内所有会话含子孙的完整事件逐条实时下发、服务端不过滤——过滤是客户端职责；resume 后历史事件不补发、只报新提交事件；未知事件类型按信封 {type,seq,time,data,ignorable?} 透传不拒不解释）；session.status {sessionId, status: idle|running}（状态转发不归属 turn 结果）；subagent.started {parentSessionId, childSessionId}；subagent.finished {provider, agentId, parentSessionId, childSessionId, status: ok|error, stopReason, lastAssistantMessage?}（仅 local 子女；已提交通知先于 session/wait 响应到达同一传输）。
- [REQ-FR-SDK-4] serverInfo.name MUST 为 `fly-rafter-sdk-runtime`（wire 稳定，一经发布不改）；serverInfo.version MUST 为 fr 自身 CARGO_PKG_VERSION（2026-11-10 裁决 48；dsh 恒字面量 '0.0.1'，协议无版本协商、客户端不校验）。
- [REQ-FR-SDK-5] MUST NOT 提供官方客户端 SDK；MUST NOT 交付 Python SDK（协议即契约，调用方自行封装）。

- [REQ-FR-SDK-6] 语义细则 MUST：请求 id 由客户端生成（`req_<uuid>` 格式，dsh transport.ts:122），服务端原样回显；params 非对象坍缩为空对象；subagent.finished 仅 local 子女；max-tokens 仅 maxTokensAsSuccess 才计 ok（默认 false）；initialize 为就绪边界——装配 settle 后才应答、未完成前 prompt/resume/工作目录三族一律拒绝，无适配器仅 deepseek-official 允许 fallback 并路由预检、已注册适配器不重挂、非 deepseek 无适配器直接拒绝；并发 prompt 的会话创建去重合并；wait 从不创建会话且退出有 failure 则抛；shutdown 单飞逆序 dispose、竞速关停只退出一次、在途 resume 完成后才释放（dsh server.ts:73-76,155-189,240-257,298-334,349-355,374-375）。
## Scenarios

Rule: REQ-FR-SDK-1 — 传输与错误码

场景: initialize 返回 serverInfo
  当 发送 initialize 请求时
  那么 响应含 name 为 fly-rafter-sdk-runtime 的 serverInfo 与版本号

场景: 未知方法 -32603
  当 发送未定义方法请求时
  那么 default handler 抛普通 Error，返回错误码 -32603 的错误帧（-32601 仅 transport 层未装 handler 时出现）

场景: handler 抛错 -32603
  假设 某方法 handler 内部出错
  当 该请求被处理时
  那么 返回错误码 -32603 的错误帧

场景: malformed 行忽略
  当 输入流中出现无法解析的行时
  那么 忽略该行并继续服务（输出错误事件）

Rule: REQ-FR-SDK-2 — 请求方法

场景: prompt 未知会话惰性创建
  假设 session/prompt 携带未知 sessionId
  当 处理该请求时
  那么 惰性创建会话并返回 messageId 入队回执

场景: 重叠 prompt 排队
  假设 同一会话已有在途 turn
  当 再对同一会话发送 session/prompt
  那么 请求入队返回新 messageId，两个 turn 串行不互相阻塞；并发首帧 prompt 的会话创建去重合并为同一会话

场景: resume 拒绝不存在与占用
  假设 目标会话不存在或正被占用
  当 session/resume 时
  那么 返回错误拒绝该请求

场景: working-directory 相对解析
  假设 session/working-directory/set 携带相对路径
  当 处理时
  那么 相对于当前工作目录解析并返回新 cwd

场景: working-directory 未知会话惰性创建
  假设 session/working-directory/get 携带未知 sessionId
  当 处理时
  那么 惰性创建该会话并返回 cwd，且不启动任何模型 turn

场景: wait 等待全部子孙
  假设 主会话 spawn 了子代理会话
  当 对主会话调用 session/wait 时
  那么 等待主会话与全部托管子孙结束才返回

场景: shutdown 进程级
  当 调用 shutdown 时
  那么 进程级关停并输出退出结果，协议内无 session/close

Rule: REQ-FR-SDK-3 — 下行通知

场景: 事件与状态通知实时下发
  假设 运行时内有活动会话与子孙会话
  当 事件与状态变化时
  那么 session.event 逐条实时下发且含子孙会话，session.status 在 idle 与 running 间正确切换

场景: resume 历史不补发
  假设 目标会话已有历史事件
  当 session/resume 完成后产生新事件
  那么 仅新提交的事件经 session.event 下发，历史事件不再补发（输出无历史）

场景: 通知先于 wait 响应
  假设 会话事件与 session/wait 同时在途
  当 wait 返回时
  那么 已提交的通知先于该响应到达同一传输

场景: 未知事件类型透传
  假设 运行时产生未知 type 的事件
  当 转发 session.event 时
  那么 按信封字段原样透传输出，不拒绝也不解释

场景: subagent 生命周期通知
  假设 主会话 spawn 子代理并结束
  当 子代理开始与结束时
  那么 下行输出 subagent.started 与 subagent.finished 通知

场景: status 转发不归属结果
  假设 某 turn 以错误结算
  当 session.status 转发时
  那么 状态通知输出只反映 idle|running，不携带也不归属该 turn 的结果

Rule: REQ-FR-SDK-5 — 无官方客户端

场景: 仓库不提供客户端 SDK 产物
  当 检查交付物清单时
  那么 输出产物中不存在官方客户端 SDK 与 Python SDK

Rule: REQ-FR-SDK-2 — 图片块准入

场景: 图片块经 attachment store
  假设 session/prompt 的 contentBlocks 含 png/jpeg/webp/gif 图片块
  当 处理该请求时
  那么 图片经 durable attachment store 准入并进入消息（日志中出现图片块）

场景: 无 attachment store 时图片拒绝
  假设 装配中不存在 attachment store
  当 session/prompt 的 contentBlocks 含图片块
  那么 该请求返回错误被拒绝，图片不进入消息

Rule: REQ-FR-SDK-4 — serverInfo wire 稳定

场景: serverInfo 名称冻结
  假设 SDK 服务器多次版本迭代
  当 检查 serverInfo.name 常量时
  那么 返回恒为 fly-rafter-sdk-runtime 且 wire 层一经发布不改动

Rule: REQ-FR-SDK-6 — 语义细则

场景: local 过滤与 maxTokens 结算
  假设 子代理含非 local 来源且 turn 以 max-tokens 结束
  当 下行 subagent.finished 与状态结算时
  那么 非 local 不发 finished；max-tokens 默认计 error

Rule: REQ-FR-SDK-2 — 方法与通知枚举（枚举生成）

场景: SDK initialize 契约
  假设 JSON-RPC 客户端连接
  当 调用 initialize 时
那么 响应行为与 PRD 18.4 表逐字一致

场景: SDK session/prompt 契约
  假设 JSON-RPC 客户端连接
  当 调用 session/prompt 时
那么 响应行为与 PRD 18.4 表逐字一致

场景: SDK session/resume 契约
  假设 JSON-RPC 客户端连接
  当 调用 session/resume 时
那么 响应行为与 PRD 18.4 表逐字一致

场景: SDK session/wait 契约
  假设 JSON-RPC 客户端连接
  当 调用 session/wait 时
那么 响应行为与 PRD 18.4 表逐字一致

场景: SDK session/working-directory/get 契约
  假设 JSON-RPC 客户端连接
  当 调用 session/working-directory/get 时
那么 响应行为与 PRD 18.4 表逐字一致

场景: SDK session/working-directory/set 契约
  假设 JSON-RPC 客户端连接
  当 调用 session/working-directory/set 时
那么 响应行为与 PRD 18.4 表逐字一致

场景: SDK shutdown 契约
  假设 JSON-RPC 客户端连接
  当 调用 shutdown 时
那么 响应行为与 PRD 18.4 表逐字一致

场景: SDK 通知 session.event
  假设 运行时内会话活动
  当 触发 session.event 时
那么 推送载荷字段输出与 PRD 18.4 一致且实时下发

场景: SDK 通知 session.status
  假设 运行时内会话活动
  当 触发 session.status 时
那么 推送载荷字段输出与 PRD 18.4 一致且实时下发

场景: SDK 通知 subagent.started
  假设 运行时内会话活动
  当 触发 subagent.started 时
那么 推送载荷字段输出与 PRD 18.4 一致且实时下发

场景: SDK 通知 subagent.finished
  假设 运行时内会话活动
  当 触发 subagent.finished 时
那么 推送载荷字段输出与 PRD 18.4 一致且实时下发

Rule: REQ-FR-SDK-6 — 校验与关停序

场景: initialize 参数校验
  假设 initialize 分别携带空串 reasoningEffort、非正或非整数 maxTokens
  当 处理时
  那么 两种情形均返回错误；合法值照常受理；无适配器时仅 provider 为 deepseek-official 允许惰性挂载并做路由预检

场景: wait 未知 id 报错
  假设 session/wait 携带从未存在的 sessionId
  当 处理时
  那么 返回错误且不创建任何会话；等待循环在 whenIdle 且子孙结算且事件序未变时才退出

场景: loader 就绪与 shutdown 退出序
  假设 初始化请求先于插件装载完成到达、随后调用 shutdown
  当 结算时
  那么 initialize 先等待 loader 就绪再处理；shutdown 先行响应，随后 flush 持久化、按逆序 dispose、失败聚合后 exit 0

场景: initialize 就绪边界三拒
  假设 initialize 尚未完成
  当 分别发送 session/prompt、session/resume 与工作目录请求
  那么 三族请求一律返回错误拒绝；initialize 在装配 settle 后才应答

场景: adapter 已注册不重挂
  假设 所选 provider 的适配器已注册
  当 处理 initialize 时
  那么 不重复挂载，直接以既有适配器做路由预检；非 deepseek provider 无适配器时返回错误拒绝

场景: shutdown 竞速只退一次
  假设 shutdown 与 SIGINT 几乎同时到达
  当 结算时
  那么 输出进程只执行一次关停序列：应答先行→flush 持久化→逆序 dispose→失败聚合后 exit 0；在途 resume 先结算再释放

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-SESSION
- REQ-FR-SUBAGENT

## Source Trace

- doc/prd.md#18.4: SDK 协议契约级规格（传输、方法表、通知、不提供官方客户端）
- confidence: high（契约级）
- doc/dsh-source-notes.md: 源码级技术关键点（file:line 证据）
- doc/prd.md 决策记录 48: M4 SDK 批 0 四裁决（maxTokensAsSuccess env 映射 / serverInfo.version / 请求 id 归属勘误 / 细则全管线钉入 REQ-FR-SDK）
- dsh packages/sdk 全读勘察（2026-11-10，checkout 0.2.1-rc.2）：server/src/server.ts（就绪边界 197,223,286 / 路由 170-173,422-424 / 懒创建 379-396 / wait 246-256 / local 129-147 / status 映射 73-76 / shutdown 298-334 / 错误码 349-355,374-375）、server/src/index.ts:20-21,35-37,65-92、protocol/src/transport.ts:122,226-238、protocol/src/types.ts:16-153、bundle/sdk-app/cordis.patch.yml:21、docs/config-catalog.md:2742-2764

## Open Questions

None.
<!-- /agent-spec:requirement -->


<!-- agent-spec:requirement id=REQ-FR-QUALITY title="质量门与命名硬约束" tags=quality,naming,ci source=doc/prd.md -->
## Problem

项目质量门零容忍：fmt / clippy / test / doc 四关全绿；命名遵循 Rust 风格硬约束；1:1 对齐以对照测试锚定。

## Requirements

- [REQ-FR-QUALITY-1] 质量门 MUST 四关全绿：`cargo fmt --check`、`cargo clippy -- -D warnings`（lint 配置与 dougong workspace 对齐：rust lints + clippy all/pedantic/nursery/cargo 及选定 restriction 项）、`cargo test`、`cargo doc`（无警告）。
- [REQ-FR-QUALITY-2] 工具链 MUST 与 dougong 同步钉死（1.99.1 补丁级，含 wasm32-wasip2 与 musl target）。
- [REQ-FR-QUALITY-3] 命名 MUST：Rust 标识符 snake_case/UpperCamelCase/SCREAMING_SNAKE_CASE，禁 TS 风格 camelCase；自有用户可见命名 kebab-case（CLI flag、配置键、crate 名）；环境变量 SCREAMING_SNAKE（FR_ 前缀）；dsh 协议 wire 层（会话事件、工具 schema、SDK/ACP 参数）豁免保持逐字；dsh camelCase 插件配置键转 kebab-case（serde rename 对接）。
- [REQ-FR-QUALITY-4] 对照测试 MUST：golden session 回放——构造 v4 会话文件，断言 deriveMessages 重建的冻结请求与 dsh 同场景一致；`--json` 事件流与 SDK/ACP 帧各有 wire 一致性测试；同一任务在同模型同参数下，fly-rafter 与 dsh 产出的会话日志 MUST 逐事件同型（工具名/事件类型/字段名 diff 为空）。
- [REQ-FR-QUALITY-5] 文档即生成物 MUST：tool-catalog / config-catalog 等价物由脚本从真实装配生成并校验，防文档漂移。
- [REQ-FR-QUALITY-6] MUST NOT 以放宽 lint 或断言换取绿灯；测试用例以暴露缺陷为目标。
- [REQ-FR-QUALITY-7] 服务缝名与事件名 MUST 与 dsh 逐字一致——服务缝：llm、tools、fs、shell、terminals、subprocess、sandbox、web、lsp、jobs、subagents、goals、session-title、session-persistence、spill-store、mcp-resources；事件：agent/pre-step、agent/request、agent/request-error、agent/assistant-stream、agent/turn-stopping、tools/pre-execute、tools/execute、tools/post-execute。
- [REQ-FR-QUALITY-8] Invoker 消费 MUST 统一经 `ctx.require::<Invoker>`，MUST NOT 使用 `ctx.get`；跨 dylib/wasm 边界的服务调用 MUST 一律走此通道。
- [REQ-FR-QUALITY-9] workspace MUST 按 PRD 4.5 布局（26 crate）；依赖方向 MUST：fr 只依赖 fr-config 与各入口插件，任何领域 crate MUST NOT 依赖入口 crate，全部插件 crate MUST 依赖 dougong（基座 0.3.0 crates.io 依赖，本机可叠 path 覆盖，内核改动随里程碑发版）。

## Scenarios

Rule: REQ-FR-QUALITY-1 — 四关全绿

场景: 质量门四关通过
  假设 任意提交前
  当 运行四关命令时
  那么 fmt、clippy、test、doc 全部零警告零错误

Rule: REQ-FR-QUALITY-2 — 工具链钉死

场景: 工具链与 dougong 一致
  当 读取 rust-toolchain.toml 并与 dougong 对比时
  那么 输出 1.99.1 补丁级一致且含 wasm32-wasip2 与 musl target

场景: lints 配置与 dougong 对齐
  当 对比 workspace lints 配置与 dougong 的 [workspace.lints] 时
  那么 输出 rust lints 与 clippy 组合一致且未放宽

Rule: REQ-FR-QUALITY-3 — 命名硬约束

场景: 配置键 kebab-case
  假设 新增自有配置键
  当 校验键名时
  那么 校验输出键名为 kebab-case，dsh 协议 wire 字段豁免保持原拼写

场景: Rust 标识符无 camelCase
  当 对全部 crate 运行标识符扫描与 clippy 时
  那么 扫描输出零 camelCase 标识符，serde rename 对接的 wire 原值除外

Rule: REQ-FR-QUALITY-4 — 对照测试锚点

场景: golden session 回放一致
  假设 构造与 dsh 同场景的 v4 会话文件
  当 deriveMessages 重建冻结请求时
  那么 输出与 dsh 产出的冻结请求一致

场景: 会话日志逐事件同型
  假设 同一任务在同模型同参数下分别由 fly-rafter 与 dsh 执行
  当 比对双方会话日志时
  那么 比对输出工具名、事件类型与字段名 diff 为空

场景: wire 一致性三面
  当 分别运行 --json 事件流、SDK 帧、ACP 帧的 wire 一致性测试时
  那么 三者输出与 dsh 基准一致

Rule: REQ-FR-QUALITY-5 — 文档即生成物

场景: 生成式文档无漂移
  当 重新生成 tool-catalog 与 config-catalog 等价物时
  那么 比对输出与入库版本 diff 为空

Rule: REQ-FR-QUALITY-6 — 禁止放宽

场景: 放宽 lint 的变更被拒绝
  假设 变更引入 lint 放宽或断言弱化
  当 质量门运行时
  那么 门禁返回失败且不得合并

Rule: REQ-FR-QUALITY-7 — 缝与事件名逐字

场景: 缝名与事件名清单逐字
  当 列举全部服务缝与事件名时
  那么 输出与 PRD 4.4 清单逐字一致

Rule: REQ-FR-QUALITY-8 — Invoker 消费约束

场景: ctx.get 消费被禁
  当 扫描全部插件 crate 源码时
  那么 扫描输出中不存在以 ctx.get 消费 Invoker 的用法

Rule: REQ-FR-QUALITY-9 — 依赖方向

场景: 领域 crate 依赖入口即失败
  假设 某领域 crate 引用了入口 crate
  当 运行结构检查时
  那么 检查返回失败，门禁不通过

## Dependencies

None.

## Source Trace

- doc/prd.md#21: 质量门、测试组织、对照测试、文档即生成物
- doc/prd.md#5.1: 命名规范硬约束
- doc/prd.md#1.4: 设计原则 5（质量门零容忍）
- confidence: high

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-SCOPE title="范围排除与偏差治理" tags=scope,exclusions source=doc/prd.md -->
## Problem

PRD 第 19 节记录了用户确认的裁剪与有意偏差。为防止范围蔓延与静默偏差，以 MUST NOT 形式固化，并要求新偏差先记录后确认。

## Requirements

- [REQ-FR-SCOPE-1] MUST NOT 实现 PRD 19.1 排除清单全部条目：语音输入全家；Agent Teams 9 工具；浏览器/计算机使用 6 工具；ralph；遥测（OTel、匿名用户 ID、dsh_session_log 回传）；HMR 热重载；插件市场 plugin_market；Electron 桌面端；PTC Python 后端；Python SDK 客户端；会话格式迁移链 v0→v3；子代理 claude-code / codex 委派桥。PRD 19.2 条 134 移出排除清单的范围扩展域（Hooks 桥、workflow、create_worktree、webhook、SSH 远程与 terminal/persistent-shell/LSP 工具族）按各自 REQ 落地，不在此排除面内。
- [REQ-FR-SCOPE-2] 有意偏差 MUST 限于 PRD 19.2 已记录清单（!!js 受限子集、品牌/命名替换、配置键 kebab-case，及 2026-10-21 源码核对产生的勘误与补遗记录条 5）；实现中发现新的不可避免偏差 MUST 先记录到 PRD 19.2 并经用户确认后才可继续。
- [REQ-FR-SCOPE-3] 与 DeepSeek 官方 API 交互 MUST 仅使用标准 Anthropic Messages 协议；MUST NOT 实现 dsh_session_log 回传、dsh_plugin_packages 上报与 x-deepseek-harness-* 头。
- [REQ-FR-SCOPE-4] dsh 源码漂移 MUST 视为显式决策：PRD 锚定 v0.2.1-rc.2，参照物路径固定。

## Scenarios

Rule: REQ-FR-SCOPE-1 — 排除清单

场景: 排除项不出现于装配
  假设 全部内置插件注册完成
  当 列举插件与工具名时
  那么 输出中不包含 PRD 19.1 排除清单任一名称

Rule: REQ-FR-SCOPE-2 — 偏差治理

场景: 新偏差先记录后实施
  假设 实现中发现新的不可避免偏差
  当 尚未记录到 PRD 19.2 并经用户确认时
  那么 该偏差不得落地（门禁返回失败）

Rule: REQ-FR-SCOPE-3 — 无私有 wire

场景: 官方 API 交互无私有扩展
  当 检查全部对外 HTTP 请求与代码时
  那么 请求头输出中无 dsh_session_log、dsh_plugin_packages 与 x-deepseek-harness 前缀头

Rule: REQ-FR-SCOPE-4 — 参照物锚定

场景: dsh 版本锚定
  当 检查参照物路径与版本时
  那么 文件锚定 v0.2.1-rc.2 与固定路径，升级需显式决策

Rule: REQ-FR-SCOPE-1 — 排除工具负向枚举（catalog 生成）

场景: 排除工具 ralph 不存在
  假设 全部插件注册完成
  当 列举工具与插件名时
那么 列举输出中不存在 ralph

场景: 排除工具 team_task 不存在
  假设 全部插件注册完成
  当 列举工具与插件名时
那么 列举输出中不存在 team_task

场景: 排除工具 spawn_teammate 不存在
  假设 全部插件注册完成
  当 列举工具与插件名时
那么 列举输出中不存在 spawn_teammate

场景: 排除工具 wait_agent 不存在
  假设 全部插件注册完成
  当 列举工具与插件名时
那么 列举输出中不存在 wait_agent

场景: 排除工具 stagehand 不存在
  假设 全部插件注册完成
  当 列举工具与插件名时
那么 列举输出中不存在 stagehand

场景: 排除工具 plugin_market 不存在
  假设 全部插件注册完成
  当 列举工具与插件名时
那么 列举输出中不存在 plugin_market

## Dependencies

None.

## Source Trace

- doc/prd.md#19.1: 排除清单（用户确认裁剪）
- doc/prd.md#19.2: 有意偏差 3 条与治理规则
- doc/prd.md#19.3: wire 层声明
- doc/prd.md#22: dsh 源码漂移对策
- confidence: high

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-LSP title="LSP 服务与 stdio 提供者" tags=lsp,provider source=doc/prd.md -->
## Problem

代码智能操作需要语言服务器支持：模型经 `lsp` 工具查询定义/引用/实现/悬停，操作必须精确到符号而不是文本匹配。dsh 以三包承载——`lsp`（服务：provider 注册表 + 四操作选路）、`lsp-stdio`（通用 stdio 提供者：每 provider 一进程池，瞬态 didOpen→请求→didClose）、`tool-lsp`（模型工具）。fr 1:1 对齐为 fr-lsp / fr-lsp-stdio / fr-tool-lsp 三 crate（2026-11-14 36g 六裁：Q1a 新需求含服务+提供者、Q2c 探针+body 截止都做、Q3a 自动回收含 dougong 内核、Q4a 全休眠挂载、Q5 watch+alive 混合、Q6 身份双面；2026-12-17 决策 137 将默认挂载面改为五 bundle 默认挂 fr-lsp 与 fr-tool-lsp，fr-lsp-stdio 因 servers 必填继续经部署 patch 启用）。工具面行为留守内置工具需求（REQ-FR-BUILTIN-TOOLS）；本需求覆盖服务与提供者。

## Requirements

- [REQ-FR-LSP-1] fr-lsp MUST 是 dougong 插件（provide `lsp`；缝常量落 fr-wire）：provider 注册表以「id + 扩展名集」全有全无预留——空 id/空扩展表/非法扩展名/空语言 id/同 provider 重复扩展（归一化后）五拒 `LSP_INVALID_PROVIDER`，重复 id 或跨 provider 扩展冲突 `LSP_CONFLICT`，后验失败整体回滚零发布；选路按末扩展名（小写化、补前导点、`/`与`\` 双分隔符、点文件与无扩展名不匹配任何路由）、order-independent；查询经绑定提供者的自有服务面转发（`languageId` 由选路注入）；无路=`LSP_UNAVAILABLE` 逐字；注册以调用方激活为 owner（ABI v8 `caller_activation`），owner 处置时以 `watch` 投递释放、`activation_alive` 修剪挂死残留。
- [REQ-FR-LSP-2] fr-lsp-stdio MUST 是 dougong 插件（provide 提供者面，inject fs/lsp/subprocess）：config `servers` 必填非空（空表 load 期拒）；每项 command 与 extensionToLanguage 必填，args=[]/env={}/initializationOptions=null/configuration=null/maxMessageBytes=16000000/maxStderrBytes=1000000/maxDocumentBytes=4000000/shutdownTimeoutMs=5000/killGraceMs=2000 默认，timer ≤ MAX_TIMER_DELAY_MS、字节帽正整数；登记前解析全部可执行文件（任一失败零发布）；每 canonical workspace（fs realpath+目录校验+targetKey）单飞一进程 + 完整查询生命周期串行队列；执行面=源读取（containment+文档帽+UTF-8）→lazy spawn→initialize（processId null/workspaceFolders/UTF-16 位置编码协商/CLIENT_CAPABILITIES）→didOpen→请求（findReferences includeDeclaration）→归一化（Location/LocationLink/Hover 三形）→didClose；传输失败单次重试；关闭阶梯 shutdown→exit→SIGTERM→SIGKILL（预算内），SIGTERM 后等整范围静默；帧化 Content-Length（头帽 64KiB/消息帽/JSON 合法）；stderr 尾帽入退出诊断；服务器请求=configuration 静态答/三条 lifecycle no-op/applyEdit 拒/未知拒；abort 阶梯=队列等待可中断、请求竞速 `$/cancelRequest` + killGrace 未结算即 teardown、预中止不启动。
- [REQ-FR-LSP-3] 取消与超时载体 MUST：工具预算随查询下传（body 内截止兜底）；fr-lsp-stdio 在等待切片间轮询 tools 面只读 abort 探针（Q2c），命中即走 abort 阶梯；探针不可达时仅 body 截止生效（同 MCP/子代理既有 wire-body 先例）。
- [REQ-FR-LSP-4] config rail MUST：fr-schema 增 `lsp-stdio` 组（servers 表逐键形状与默认值；未知键拒），插件 setup 激活期再校验；`tool-lsp` 组沿用现状。
- [REQ-FR-LSP-5] 挂载面 MUST：headless/tui/acp/sdk/web 五 bundle 默认挂 fr-lsp 与 fr-tool-lsp（lsp 工具恒可见，无 provider 时查询返回结构化 LSP_UNAVAILABLE 且不改 schema）；fr-lsp-stdio 因 servers 必填非空不进入任何默认 bundle，经部署 patch 启用；e2e 经 headless 默认 bundle + 测试 patch 挂 stdio provider 真装三工件。
- [REQ-FR-LSP-6] PRD 19.2 MUST 登记偏离：工具由 fr-tool-lsp 独立插件承载（Q93-A 分组在新裁下变更）；abort 探针为 fr 增设面；调用方中止传播对 wire-body 的既有平台缺口本片以 body 截止兜底；默认装配 fr-lsp/fr-tool-lsp 相对 dsh shipped base 的差异按 19.2 条 137 登记。

## Scenarios

Rule: REQ-FR-LSP-1 — 注册表与选路

场景: 末扩展名归一化
  假设 路径分别为 `src/Foo.TS`、`a/b/foo.d.ts`、`C:\proj\Main.CS`、`Makefile`、`.bashrc`、`dir.d/file`
  当 取末扩展名时
  那么 输出前三者分别为 `.ts`/`.ts`/`.cs`，后三者不匹配任何路由

场景: 注册五拒与冲突回滚
  假设 注册分别携带空 id、空扩展表、`.tar.gz` 非法扩展、空语言 id、同 provider 两形重复扩展
  当 注册时
  那么 全部返回 `LSP_INVALID_PROVIDER`；重复 id 与跨 provider 扩展冲突返回 `LSP_CONFLICT`；后验冲突的注册整体回滚（先验合法的扩展不得被预留）

场景: 选路 order-independent 与释放
  假设 两个 provider 覆盖不同扩展
  当 以任意注册序查询两扩展时
  那么 输出各自路由到正确 provider（languageId 注入）；owner 释放后同一扩展返回 `LSP_UNAVAILABLE`

场景: 无路由拒绝
  假设 无 provider 覆盖该扩展
  当 查询时
  那么 返回 `LSP_UNAVAILABLE` 且消息逐字（`no LSP provider handles "<path>"`）

Rule: REQ-FR-LSP-2 — stdio 提供者

场景: servers 配置校验
  假设 servers 分别呈现空表、缺 command、缺 extensionToLanguage、timer 超限、字节帽非正
  当 插件 setup 时
  那么 空表 load 期拒且其余逐项拒（登记前解析，失败零发布）；可执行文件解析失败同样零发布

场景: initialize 与能力协商
  假设 服务器应答 capabilities（位置编码缺省或 utf-16）
  当 初始化完成时
  那么 请求体包含 processId=null/rootUri/工作区目录列表/capabilities；非 utf-16 协商返回错误拒绝；`initialized` 通告发出

场景: 瞬态文档生命周期与请求形状
  假设 一次 goToDefinition/findReferences/goToImplementation/hover 查询
  当 执行时
  那么 输出先 didOpen（languageId/text/version 1）后请求后 didClose；findReferences 请求包含 `context.includeDeclaration=true`；结果按 Location/LocationLink/Hover 归一化

场景: 能力缺失拒绝
  假设 服务器未宣告对应 provider 能力或 textDocumentSync 不支持 open/close
  当 查询时
  那么 返回 `LSP_UNSUPPORTED_OPERATION`

场景: 传输失败单次重试
  假设 已选进程在空闲或写路径死亡
  当 查询失败且原因属于传输面
  那么 干净处置后替换进程重试一次并输出结果；第二次失败原样上报

场景: 关闭阶梯与在途收敛
  假设 插件 dispose 时存在在途查询/排队查询/空闲进程
  当 处置时
  那么 先摘路由后逐进程 shutdown→exit→SIGTERM→SIGKILL（预算内、整范围静默后返回）；在途与排队查询以处置错误结束

场景: 帧化与诊断帽
  假设 服务器发送超帽头/超帽消息/非法 JSON/多帧粘包/大小写 Content-Length
  当 解码时
  那么 合法帧逐个产出；非法立即致命关闭并终止进程（stderr 尾帽入退出消息）

场景: 服务器请求应答四臂
  假设 服务器发起 workspace/configuration、三条 lifecycle 请求、workspace/applyEdit、未知方法
  当 应答时
  那么 configuration 每项返回静态值、lifecycle 返回空、applyEdit 返回错误拒绝、未知返回错误拒绝（均不终止服务）

场景: abort 阶梯
  假设 查询在队列等待或请求在途时收到中止
  当 中止到达时
  那么 队列等待立即放弃且不启动服务器；在途请求输出 `$/cancelRequest` 并在 killGrace 内等结算，未结算即 teardown；预中止不产生 I/O

Rule: REQ-FR-LSP-3 — 所有权与取消载体

场景: owner 取自身份
  假设 fr-lsp-stdio 在 setup 登记 provider
  当 注册分发运行在另一个插件的服务面内
  那么 返回的 owner 取自内核 `caller_activation`（非请求体字段）

场景: watch 释放
  假设 fr-lsp-stdio 已登记 watch("lsp", release-by-owner)
  当 其激活处置时
  那么 内核在活性门翻转后、teardown export 前投递 `{"owner": id}`，fr-lsp 输出按 owner 批量摘除路由与 id 预留

场景: alive 修剪残留
  假设 某 owner 的 teardown 被 cleanup 预算孤儿化且释放投递未达
  当 fr-lsp 下一次注册或查询时
  那么 输出以 `activation_alive` 摘除已死 owner 的条目（查询撞死 owner 先摘后按 `LSP_UNAVAILABLE` 返回）

场景: 取消探针与 body 截止
  假设 工具调用超预算或调用方中止
  当 查询等待切片轮询 tools abort 探针时
  那么 命中中止即走 abort 阶梯并以取消性错误结算；探针服务缺席时 body 截止独立生效

Rule: REQ-FR-LSP-4 — 配置面

场景: lsp-stdio rail 默认与约束
  假设 插件 fr-lsp-stdio 已注册
  当 读取解析后配置并校验时
  那么 servers 逐键默认值按目录行生效、未知键返回错误拒绝、timer 上限与正整数约束生效并输出

Rule: REQ-FR-LSP-5 — 装配面

场景: 五 bundle 默认挂载 service 与 tool
  假设 headless/tui/acp/sdk/web 五 bundle 装配
  当 检查装配清单时
  那么 均含 fr-lsp 与 fr-tool-lsp 行，且不含 fr-lsp-stdio 行

场景: e2e 真装三工件
  假设 headless 默认 bundle + 测试 patch 挂 fr-lsp-stdio + mock stdio 服务器
  当 `fr` 二进制跑 lsp 查询时
  那么 查询经真实 dylib 装配链返回归一化结果，会话日志记录工具调用

## Dependencies

- REQ-FR-TOOLS
- REQ-FR-CONFIG
- REQ-FR-BUILTIN-TOOLS

## Source Trace

- PRD 17（`lsp` 工具行）与 PRD 4.4（`lsp` 缝名逐字）
- dsh packages/lsp/lsp/src/index.ts:158（registry/finalExtension/四操作选路）及其 tests/lsp.spec.ts
- dsh packages/lsp/lsp-stdio/src/*.ts（index/instance/connection/translate/host/framing/protocol/abort，1952 行）及 tests 矩阵
- dsh docs/config-catalog.md:2143-2184（lsp-stdio 配置面）
- dougong doc/maintenance/ownership_requirements.md（ABI v8：caller_activation/watch/activation_alive；0.10.0 已发布）
- confidence: high（源码级 1:1 对齐）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB title="Web 入口（M5：httpd 载体 + 静态面 + RPC/事件/前端）" tags=web,entry source=doc/prd.md -->
## Problem

Web 是第五入口（M5，能力清单级）。PRD 18.5 明确：动工前另出详案附录并评审；详案附录 v3（doc/appendix-web-v3.md，2026-11-22）已经用户评审通过并定稿为 M5 实现真源——用户六项裁决（①B 案分层装配；②dsh web roster 全量移植；③前端组件真源=静态样本页；④新建 settings 服务；⑤附件上传必做；⑥命令形态 `fr --profile web`）与两项补充裁决（⑦样本页全 roster 面覆盖；⑧docs 基线先单独提交）。本需求锁定能力清单与安全/装配/协议面的不可减项；实现细节以附录 v3 §0–§10 为准，其 §11 端点/事件表（dsh 源码行号锚定）与 §12 W0–W6 分期是各切片合约的直接输入。

## Requirements

- [REQ-FR-WEB-1] HTTP 载体 MUST：`fr-web::httpd`（附录 §3）阻塞式 HTTP/1.1 + RFC6455 载体栈（httparse/chunked_transfer/tungstenite 同步内核/rustls/flate2，手写只留 accept 循环、线程池、keep-alive/派发、路由双表、响应头拼装、`Expect: 100-continue` 应答）；路由双表 exact/prefix（最长前缀胜出、重复 `(kind,path)` 注册即错误）、fallback 单席位、upgrade 注册表精确路径（未注册路径 upgrade 直接销毁 socket）；index 注入表（activation 序收集 global/script/script-src/script-preload/style/html + placement head/body、raw html→html tap 序、`<base href="./">` 由 static 追加、尾部 `__FR_BOOT_READY__` settle 脚本）；gzip（web profile 行固定 `gzip/1/1024`；content-range 与 text/event-stream 不压、multipart/form-data 强制可压、`Accept-Encoding` 协商 `gzip|identity`）；bind 校验拒绝域名与通配地址（0.0.0.0/::/IPv4-mapped any，文案 `webserver: host "<value>" is an unspecified (wildcard) address, which is not supported: binding every interface would expose remote code execution to the network; bind one concrete IPv4 or IPv6 address of a local interface instead`）、`::0.0.0.1` 十六进制尾改写为 `::1` 后再解析、`%zone` 只属接口选择；TLS 材料激活前一次性读取（不可读/空文件/PEM 非法/密钥不配对 → 初始化拒绝 fail-closed，文案族 `webserver: cannot read tls.cert-file <path>: ...`；材料永不重读）；每请求兜底 handler 内失败单请求 400 不杀进程（headers 已发则 destroy）；默认监听 `127.0.0.1:3080`（port 0=OS 分配）。
- [REQ-FR-WEB-5] RPC 方法面 MUST（附录 §8、§11.2–§11.5，fr-web-api 承载；exact 路由见 REQ-FR-WEB-API）：session namespace 19 方法（list/search/page/projections/follow stream/control stream/create/rename/fork/prompt/cancel/updateQueue/selectModel/modelCatalog/initializeDefaultModel/attachment/canOpenWorkspacePath/openWorkspacePath/workspacePathApplications；`session.fork` 迁移未完成 → `session/migration-required`、`cancel` 不丢 pending inbox、`session.list` 的 `cursor` 保留未用）；`commands.execute`（不是 `commands.run`）、`goals.*` 七方法、`userQuestions.answer`+`attachWait`、`fileReferences.list`、`skills.list`、`permissionPresets.catalog`；上传两路 `fileUploads.upload`（unary base64）+`POST /api/session/uploadFileBinary`（raw streaming）写 fr-attachment content-addressed 存储返回 staged receipt（由后续 prompt/execute 认领）；roster 12 namespace 按附录 §11.4 全量端点面（terminal/job/workspace/workspaceFiles/schedule/subagents/directoryPicker/messageFeedback/sessionFeedback/sessionReferenceResolver/officeToPdf/pluginManager/pluginInventory/pluginRegistryProbe）；`pluginManager` 的 install/remove/version-exemption 族按 PRD 19.2 条 26 返回 fr 结构化拒绝（不伪造 npm 安装能力）；binary 结果按 multipart 投影；`/api` unary 传输骨架（信封/描述符校验/access 决策/聚合派发/结果投影）见 REQ-FR-WEB-RPC。
- [REQ-FR-WEB-6] 事件白名单与桥 MUST（附录 §11.8 全 28 条审计为准）：`approval/request` 与 `user-questions/request` 是 waterfall-only（fr-approval 当前 service answerer、fr-tools-builtin user-questions 需新增事件桥：answerer 请求经 `$events` 下发、等 `$events/result` 应答，fail-closed——应答链断裂 → `'unavailable'`）；`userQuestions.answer`（unary）+`attachWait`（stream）负责 continued 路径（超时 `ASK_TIMED_OUT` 同语义）；api-session/* 五事件、settings/document-updated、schedule/changed 由 fr 侧新发射；`llm/adapters-updated` 在 fr-llm 新增 emit（W3 钉测）或经用户裁决登记死源；死源/排除条目（agent-preset/selected 落地前、deepseek-account/*、cordis/*、permission-presets/catalog-changed、plugin-manager/*、plugin-market/changed）不写进客户端类型、不伪造发射。
- [REQ-FR-WEB-7] settings/credentials/llm/agentPresets 面 MUST（附录 §8.4）：`fr-settings` 新建（describe 返回命名空间/字段/版本；update/replace/mutate 带 `expectedRevision` 乐观并发；openSettingsDocument；`settings/document-updated` 写入后发射；命名空间覆盖 general/models/agent-loop/shell/subagent/web-search/session-log/plugins——具体清单 W3 合同定）；credentials describe(掩码)/set/unset；llm listProviders/listConfigurableProviders/remoteDiscoverModels；agentPresets（fr 无 preset 注册表时该 namespace 为死源如实、不写进 M5 验收）。
- [REQ-FR-WEB-9] 前端与验收 MUST（附录 §10、§13，前端工程/传输/组件三切片见 REQ-FR-WEB-FRONTEND / REQ-FR-WEB-TRANSPORT / REQ-FR-WEB-COMPONENTS）：组件真源=静态样本页（doc/appendix-web-sample/，样本不得引入 dsh 没有的交互语义）；前端构建走独立 `scripts/check-web.sh`（不折进 Rust check.sh）；Playwright e2e 覆盖 PRD 18.5 九项+roster 面+TLS 一次 https 会话+反代部署面（W6）；M5 验收=附录 §13 九条（完整 turn 流式、审批/提问 fail-closed 实测、与 headless 会话日志逐事件同型、安全面钉测全绿、settings 面、附件面、roster 面逐个、Playwright、四关全绿+code-review high 收口）。

## Scenarios

Rule: REQ-FR-WEB-1 — httpd 载体与硬化

场景: 通配地址拒绝
  假设 host 配置分别为 `0.0.0.0`、`::`、`::ffff:0.0.0.0`
  当 listener 初始化时
  那么 全部拒绝且文案逐字（`webserver: host "0.0.0.0" is an unspecified (wildcard) address, ...`）；域名 `example.com` 同样拒绝（not a concrete IPv4 or IPv6 address literal）

场景: IPv4-mapped 归一与 URL 形
  假设 host 分别为 `::ffff:127.0.0.1`、`::0.0.0.1`、`::1%eth0`
  当 解析并渲染 URL 行时
  那么 输出 `127.0.0.1`、`[::1]`、`[::1]`（zone 只属接口选择不进地址文本）；origin=协议+url-host+监听端口

场景: 路由双表与冲突
  假设 注册 exact `/api/file`、prefix `/api/`、再次注册 `(exact,/api/file)`、两家抢 fallback
  当 派发请求与装载时
  那么 `/api/file` 精确命中、`/api/other` 落 prefix、最长前缀胜出；重复注册与第二家 fallback 装载即错误；未注册路径的 WS upgrade 销毁 socket

场景: 协议硬化钉测族
  假设 客户端分别发送 CL+TE 冲突、重复 Content-Length、超长 header/请求行、HTTP/1.0 连接、慢速 header/body、pipelining 请求、`Expect: 100-continue` 大附件
  当 逐个送达时
  那么 冲突与超限拒绝/超时按钉测值；HTTP/1.0 按无 keep-alive 语义；pipelining 顺序应答；100-continue 先行 `100 Continue` 再收 body

场景: TLS 四败 fail-closed
  假设 tls.cert-file 分别为不可读路径、空文件、非法 PEM、与 key 不配对
  当 激活时
  那么 初始化拒绝且文案族 `webserver: cannot read tls.* <path>: ...`；合法材料永不重读（换证书=重载）；TLS 握手完成前不入关闭清场表

场景: gzip 协商与豁免
  假设 web profile 行（gzip/1/1024）下请求带 `Accept-Encoding: gzip` 与 `identity`，响应分别为普通 JSON、content-range、text/event-stream、multipart/form-data
  当 写响应时
  那么 普通且 ≥1024 字节压、content-range 与 event-stream 不压、multipart 强制可压；伪响应（无 socket）跳过

场景: 每请求兜底与静态分类
  假设 handler 内 panic/错误、请求 `/missing.png`（dist 内不存在）、`/../etc/passwd` 解码后越界、`.gz` 资产
  当 派发时
  那么 handler 失败单请求 400（headers 已发则 destroy）；ENOENT/EISDIR/ENOTDIR→404；traversal→403；`.gz`=application/gzip 自身字节绝不当 Content-Encoding；index 请求过 authorizeIndex 后才读字节，其余资产公开

Rule: REQ-FR-WEB-5 — RPC 方法面

场景: session 写面异常语义
  假设 `session.fork` 在迁移未完成的会话上、`session.cancel` 时有 pending inbox、`session.updateQueue` 打已开跑 occurrence、`session.prompt` 显式 resume
  当 调用时
  那么 fork → `session/migration-required`；cancel 不丢 pending inbox；updateQueue 只改仍 pending 的 occurrence；prompt resume 后采纳

场景: 上传两路与 receipt 认领
  假设 `fileUploads.upload` 收 base64 载荷、`POST /api/session/uploadFileBinary` 收原始字节、随后 `session.prompt` 认领 staged receipt
  当 上传与认领时
  那么 两路都写 fr-attachment content-addressed 存储返回 receipt；receipt 不能直接当 `session.attachment` 入参（attachment 只读已入日志图片）

场景: roster 端点面与结构化拒绝
  假设 `pluginManager.installBundle`、`removeBundle`、`setVersionExemption` 被调用；`terminal.attach`/`retain` 建立 stream；`workspaceFiles.read` 越界路径
  当 调用时
  那么 install 族返回 fr 结构化拒绝（PRD 19.2 条 26，不伪造安装能力）；terminal 字节走 stream 帧不混 RPC 信封；越界读被 fs 策略拒绝

Rule: REQ-FR-WEB-6 — 事件白名单与 fail-closed 桥

场景: approval waterfall 桥与 fail-closed
  假设 审批请求经 `$events` 下发后分别收到 `$events/result`（next/result/rejected 三形）、连接断开、应答超时
  当 桥结算时
  那么 三形 outcome 按校验函数结算；断链 → `'unavailable'`（唯一授予值 `'allowed-once'`，无持久 allow-list）；continued 提问超时 `ASK_TIMED_OUT` 同语义；`userQuestions.answer`（unary）+`attachWait`（stream）走 continued 路径

场景: 白名单死源不伪造
  假设 客户端订阅 `deepseek-account/*`、`cordis/*`、`plugin-manager/*`、`permission-presets/catalog-changed`、`plugin-market/changed`
  当 事件转发时
  那么 死源/排除条目不在 remote-events 类型面、不发射；`llm/adapters-updated` 按 W3 裁定（新增 emit 或登记死源）后如实；api-session/* 五条、settings/document-updated、schedule/changed 由 fr 侧真实发射

Rule: REQ-FR-WEB-7 — settings 面

场景: settings 乐观并发
  假设 `settings.update` 分别带正确 expectedRevision、过期 revision、缺 revision；`settings.mutate` 带 ops 数组
  当 调用时
  那么 正确=写入并 bump revision、写入后发射 `settings/document-updated`；过期=结构化冲突拒绝；`describe` 返回命名空间/字段/版本；`openSettingsDocument` 打开底层文档

Rule: REQ-FR-WEB-9 — 前端与验收收口（工程/传输/组件三切片见各自需求）

场景: 样本页契约
  假设 样本页新增面（plan/goal/fork/attach/slash/roster 全量）
  当 与 dsh 对位组件对照时
  那么 DOM 结构/令牌/几何逐值转写、不引入 dsh 没有的交互语义；构建走独立 `scripts/check-web.sh`（几何/令牌对齐由每片 code-review 人工对照，2026-11-24 用户裁决）

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-SESSION
- REQ-FR-APPROVAL
- REQ-FR-CONFIG
- REQ-FR-SESSION-PROJECTIONS
- REQ-FR-CREDENTIALS

## Source Trace

- doc/prd.md#18.5: Web 能力清单级规格；详案附录先行评审后再动工
- doc/appendix-web-v3.md: 详案附录 v3 定稿（2026-11-22 用户评审通过；§0 范围不变式、§1 分工矩阵、§2 B 案架构、§3–§8 六域设计、§9 装配与 CLI、§10 前端、§11 端点/事件源码锚定表、§12 W0–W6 分期、§13 九条验收）
- doc/appendix-web-sample/: 静态样本页（组件真源，裁决③⑦）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/host/webserver、client/connection、api/gateway、api/remote-access、api/session-controller、api/settings-controller、packages/api/remotes/src/remote-events.ts:27-54（28 条白名单）等，附录 §1 分工矩阵逐行映射
- PRD 19.2 条 26（plugin install 结构化拒绝）、条 2（品牌替换面）
- confidence: high（附录 v3 定稿；端点/事件/装配/验收全部源码锚定）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-CONNECTION title="Web 连接安全面（M5 W1-b 切片模型）" tags=web,entry,connection source=doc/appendix-web-v3.md#4 -->
## Problem

Web 入口的连接安全面（附录 v3 §4 与 §12 W1-b）：每个 `/api` 请求先过 trust fence（防 DNS rebinding 与跨站），再以启动令牌/HMAC 签名 cookie 完成浏览器与 API 两种主体的认证，Peer 承载 principal/interactions/abort 生命周期，`/api` 前缀桥把请求体按每路由声明的 buffered/streaming 方式交给下层并用 300 MiB 双帽与响应侧断连保护进程。本需求是 M5 能力需求 `REQ-FR-WEB` 的安全切片——拆出为独立需求，使 W1-b 合同恰好对应一个就绪工作单元（agent-spec 的 `requirement-multiple-specs` 规则），其合同为 `task-req-fr-web-w1b-connection.spec.md`。

## Requirements

- [REQ-FR-WEB-CONNECTION-1] connection 安全面 MUST（附录 §4，fr-web-connection 承载）：trust fence 每请求先过（Host 三选一=loopback 主机名/等于 listener bind IP 字面量任意端口/命中 `trusted-hosts` 精确 `host:port`；条目必须经受 WHATWG 规范形解析不变——path/userinfo/空白/悬挂冒号/零填充端口/非规范拼写（`0x7f.0.0.1`、百分号编码、不 bracket 的 IPv6）一律装载期拒绝 fail-loud；`Origin` 存在必须与 Host 同 authority、按 Origin scheme 解析、WHATWG 默认端口归一、`sec-fetch-site: cross-site` 拒、`Origin: null` 拒；失败 403 与「信任但未认证」401 两通道分离）；auth=进程启动铸造随机 launch token（`?token=` 仅收 `GET /` 与 `/connect` 两处、拒绝 Authorization 头通道、非根路径 index 不收 token）、`GET /` 带 token → 写 HMAC-SHA256（32 字节密钥、base64url、timing-safe 比较）签名 cookie 后 **303** 到干净 `./`、cookie 属性 host-only/`Path=/`/`HttpOnly`/`SameSite=Strict`/HTTPS 时 `Secure`（只看接住请求的 listener 协议）、默认 30 天（`cookie-max-age-days`）、cookie 名与签名 audience 均含 scheme（HTTP cookie 认证不了同 host:port 的 TLS listener）、payload v1（浏览器）/v2（API 加 PeerId）分道、密钥=credentials 存储 `web-connection/browser-session` 记录；Peer=principal+`interactions: 'answer'|'none'`（缺省 answer、非页面 API caller 默认 none、非法/重复声明 400）+abort signal+唯一 UUID、`GET /connect?token=...&interactions=...` **302** 返回 `./api/remote.mux`+签名 API cookie、一个 API socket 持清场权（重复挂接 409、关闭即移除 Peer、此后该 cookie 的 HTTP 拒绝）、处置检查先于载荷读取（`gateway/peer-disposed` 四路同判）；bridge=`/api` 前缀每 exact 路由装载前声明 buffered/streaming（buffered 双帽 300 MiB → 413+`connection: close`；streaming 响应开始时请求未读完 → 响应头加 `connection: close`；断连检测挂响应侧 close+writableEnded；响应写出尊重背压）。

## Scenarios

Rule: REQ-FR-WEB-CONNECTION-1 — trust/auth/peer/bridge

场景: Host fence 三选一与 rebinding 防护
  假设 请求 Host 分别为 `localhost:3080`、`127.0.0.2:3080`、`[::1]:3080`、bind 字面量 `192.168.1.10:9000`、`evil.example:3080`
  当 过 fence 时
  那么 前四者过（loopback 四段判定/任意端口 bind 字面量）、`evil.example` 403；HTTP 下浏览器读请求不带 Origin 时 Host 是唯一信任锚

场景: trusted-hosts 规范形七拒
  假设 trusted-hosts 条目分别含 path、userinfo、空白、悬挂冒号、零填充端口、`0x7f.0.0.1`、不 bracket 的 IPv6
  当 装载时
  那么 全部装载期拒绝 fail-loud；`app.example`（无 port 通配）与 `app.example:8443`（精确）合法

场景: Origin/sec-fetch-site 通道
  假设 请求分别带同 authority Origin、异 authority Origin、`sec-fetch-site: cross-site`、`Origin: null`
  当 过 fence 时
  那么 仅同 authority 过（HTTPS 代理走 HTTP 上游时 Host 按 Origin scheme 解析、默认端口归一）；cross-site 与 null 拒 403；信任但未认证 401（两通道钉测分开）

场景: 启动令牌两处与 303
  假设 `?token=` 分别出现在 `GET /`、`/connect`、`GET /assets/app.js`、非根路径 index、Authorization 头
  当 请求时
  那么 仅前两处收；`GET /` 带 token 写签名 cookie 后 **303** 到干净 `./`（token 从地址栏消失）；其余拒绝通道；cookie 属性 host-only/Path=//HttpOnly/SameSite=Strict/HTTPS 时 Secure

场景: cookie 校验与 scheme 隔离
  假设 cookie 分别过期、缺失、畸形、authority 不符、由 HTTP listener 签发而请求打在同 host:port 的 TLS listener
  当 authorizeIndex 时
  那么 前四者 401；scheme 隔离臂同样 401（cookie 名与签名 audience 均含 scheme）；index 字节读取前完成认证

场景: /connect Peer 生命周期
  假设 API caller 分别以合法 token、无效 token、重复 interactions、同一 cookie 二次挂接、关闭 socket 后再用该 cookie 打 HTTP
  当 走 `/connect` 与后续请求时
  那么 合法=**302** `./api/remote.mux`+v2 API cookie；无效/重复声明 400；重复挂接 409；关闭即移除 Peer、此后该 cookie 拒绝；处置检查先于载荷读取（`gateway/peer-disposed` 在 unary/streams/$events/$events/result 四路同判）

场景: bridge 帽与断连
  假设 buffered 路由收 300 MiB+1 字节（Content-Length 预检与累计计数两臂）、streaming 路由响应开始时请求未读完、客户端在响应中途消失
  当 bridge 处理时
  那么 超帽 413+`connection: close`（双帽都钉）；streaming 响应头加 `connection: close` 并在完成后销毁请求侧；断连即 abort handler signal；响应写出尊重背压（写满等 drain、close 也解除等待）

## Dependencies

- REQ-FR-WEB
- REQ-FR-CREDENTIALS

## Source Trace

- doc/appendix-web-v3.md §4（trust/auth/peer/bridge 全量移植）、§9.1（fr-web-connection 装配行）、§12 W1-b
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/client/connection/src/{api-request-trust,browser-auth,peer,http-bridge,connect-protocol,api-path,rpc-host}.ts
- 拆出于 REQ-FR-WEB（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）
- PRD 19.2 条 2（品牌替换：fr-auth- cookie 前缀、web-connection credentials scope）
- confidence: high（附录 v3 定稿；dsh host 半源码逐函数锚定）

## Open Questions

None.
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-ASSEMBLY title="Web 入口装配与 CLI（M5 W0 切片模型）" tags=web,entry,assembly source=doc/appendix-web-v3.md#9 -->
## Problem

Web 入口的装配骨架与 CLI 形状（附录 v3 §9 与 §12 W0）：12 crate 分层、`fr-web` ↔ `fr-web-connection` 的惰性挂接（无 descriptor 静态 inject 环）、每 crate 独立 kebab-case 配置面、`web` profile bundle 恒在层 1，以及 `fr --profile web` 的旗标面与 URL 广告语义。本需求是 M5 能力需求 `REQ-FR-WEB` 的装配切片——拆出为独立需求，使每个任务合同恰好对应一个就绪工作单元（agent-spec 的 `requirement-multiple-specs` 规则），装配切片合同为 `task-req-fr-web-w0-assembly.spec.md`。

## Requirements

- [REQ-FR-WEB-ASSEMBLY-1] 装配与 CLI MUST（附录 §9，B 案）：12 crate 分层（`fr-web` 入口 cdylib provide webServer/webApp；`fr-web-connection` provide connection、descriptor 静态 inject 为 credentials 与 builtin-tools 两条边（后者注册 FR_WEB_URL shell-env contributor）；`fr-web-gateway` provide typertGateway inject webServer/connection/remoteAccess；`fr-web-api` provide webApi marker inject connection/typertGateway+领域服务；`fr-remote-access`/`fr-settings`/`fr-workspace`/`fr-schedule`/`fr-agent-preset`/`fr-feedback`/`fr-office-to-pdf`/`fr-plugin-inventory` 为领域服务 cdylib）；`fr-web` 与 `fr-web-connection` 互消费用激活期 `ctx.inject` 惰性挂接（descriptor 无静态 inject 环，W0 装配探点钉死）；配置面按 crate 分开 kebab-case（fr-web：host/port/tls/compression/compression-level/compression-threshold-bytes/open-browser/print-url/public-url/surface-context；fr-web-connection：trusted-hosts/cookie-max-age-days/max-request-body-bytes/recovery 四键；fr-web-gateway：websocket-heartbeat-interval-ms/stream-inbox-bytes；fr-web-api：export-compression-level/upload-max-bytes）；web profile bundle 层 1 恒在、用户 patch 照常叠加；CLI 旗标 `--host <具体 IPv4/IPv6>`/`--port <0=OS 分配>`/`--tls-cert <file>`+`--tls-key <file>`（成对、只给一个=用法错误）/`--public-url <url>`/`--trusted-host <authority...>`（变参可重复）/`--no-open`；**没有 `fr web` 子命令、没有 `--no-print-url`**；`--public-url` 只管广告不给信任（ASCII 空白/控制字符拒、绝对 http(s)、query/fragment 拒、userinfo 拒、空 authority 拒、pathname 尾斜杠归一）；非 loopback 暴露警告只按 listener 协议判（明文 HTTP 非 loopback 即警告）；URL 行=Loader settle 后打印 `fr web: <authenticatedUrl>`；`FR_WEB_URL` bash 运行时变量；SSH 启动打印 URL 但抑制开浏览器。

## Scenarios

Rule: REQ-FR-WEB-ASSEMBLY-1 — 装配与 CLI

场景: W0 装配探点（无静态环）
  假设 web profile 真实装载（12 crate 工件 + 既有域行）
  当 装配完成时
  那么 webAssembly 探点 `require` webServer 与 connection 两面均返回 Ok；fr-web descriptor 的静态 inject 集合为空、fr-web-connection 恰为 `[credentials, builtin-tools]`；依赖方向测试 exit=0

场景: CLI 形状
  假设 `fr --profile web --help`、`fr web --help`、`--tls-cert` 单给、`--host 0.0.0.0`、`--public-url` 带 query、无 `--no-print-url`
  当 解析时
  那么 `--help` 打印旗标面不绑端口；`fr web` 不存在（profile 简写同样不展开 web 入口语义）；单给 tls 一件=用法错误；通配 host 两层拒；public-url query 拒；`--no-print-url` 不存在（print-url 只走配置）

场景: URL 行与广告面
  假设 默认启动、`--public-url https://app.example/ --trusted-host app.example`、明文 HTTP 绑非 loopback、SSH 会话启动
  当 Loader settle 后
  那么 stderr 首行命中 `fr web: <url>?token=`；`--public-url` 未同时 `--trusted-host` 时 trust fence 对非 loopback Host 返回 403；明文绑非 loopback 时 stderr 出现暴露警告一行；SSH 会话下打开浏览器的系统调用未发生；`FR_WEB_URL` 环境变量在子 shell 中等于该 URL

## Dependencies

- REQ-FR-CONFIG
- REQ-FR-CREDENTIALS

## Source Trace

- doc/appendix-web-v3.md §9（装配与 CLI）、§12 W0、§15 剩余问题 1（crate 命名/边界）
- doc/prd.md#18.5（Web 能力清单级规格）、PRD 4.4（web 缝入合同真源）
- 拆出于 REQ-FR-WEB（2026-11-23 用户裁定：逐切片需求模型）
- confidence: high（附录 v3 定稿；W0 切片已在 commit aaeba15 交付）
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-GATEWAY title="Web 网关 mux 协议面（M5 W1-c 切片模型）" tags=web,entry,gateway source=doc/appendix-web-v3.md#6 -->
## Problem

Web 网关的 mux 协议面（附录 v3 §6 与 §12 W1-c）：浏览器与 Host 之间唯一的流传输 `/api/remote.mux` 承载四型上行/三型下行 JSON 文本帧、每逻辑流独立可取消、每流 262144 字节 uplink 预算、`$events` 内部事件流（ready/emit/waterfall/cancel 与 `$events/result` 回执）、以及 `typert` 等价的 exact-named-args 校验层。socket 的物理面属载体 `fr-web`（W1-a/W1-b 已确立：载体持全部 socket，含 TLS 会话与升级后的 RFC6455 帧层），协议面属本 crate——两者以「载体每收一帧调一次网关端点、网关回下行帧与可选的关闭指令」往返，不引入第二条通道。RPC 方法注册表与业务派发桥属 W1-d；access 策略机制属 REQ-FR-WEB-REMOTE-ACCESS。本需求是 `REQ-FR-WEB` 的网关切片——拆出为独立需求，使 W1-c 合同恰好对应一个就绪工作单元（agent-spec 的 `requirement-multiple-specs` 规则），其合同为 `task-req-fr-web-w1c-gateway.spec.md`。

## Requirements

- [REQ-FR-WEB-GATEWAY-1] mux 帧协议 MUST（附录 §6.1，fr-web-gateway 承载；wire 逐字）：WS 路由 `/api/remote.mux`；浏览器上行四型 `{type:'open',streamId,endpoint,payload}` / `{type:'item',streamId,value?}` / `{type:'end',streamId}` / `{type:'cancel',streamId}`，Host 下行三型 `{type:'item',streamId,value?}` / `{type:'error',streamId,error:{code,message,details}}` / `{type:'end',streamId}`，全部 JSON 文本帧；字段集合**精确**（多一个键即非法帧）；binary 帧 `close(1003,'text messages required')`，非 JSON / 非法帧 / 对同 streamId 的重复 `open` → `close(1008,'invalid Remote stream request')`；每逻辑流独立可取消；downlink 结算后即归还 uplink（未读 item 丢弃）；**已离开表的流**（已结束/已取消）后续 `item`/`end`/`cancel` 静默丢弃（重复 `open` 是唯一关闭 socket 的协议违规）。
- [REQ-FR-WEB-GATEWAY-2] uplink 预算与失败帧 MUST（附录 §6.1）：每流 `stream-inbox-bytes`（默认 262144）按**整条 WS 文本帧 UTF-8 字节**计（含 frame overhead）；溢出以 `gateway/uplink-overflow` 失败、`end` 之后再来 item 以 `gateway/protocol` 失败，两者都以 `error` 帧下发且 **socket 不断**；行内细节带 `endpoint`。
- [REQ-FR-WEB-GATEWAY-3] `$events` 内部端点 MUST（附录 §6.1）：`open` 的 `payload` 必须恰为 `{args:{}}`（否则 `gateway/arguments-invalid`）；事件源缺席 → `gateway/service-unavailable`；开流即归还 uplink（item 丢弃）；首帧 `{type:'ready',clientId,host:{home}}` 先于一切事件；下行 `{type:'emit',event,args}` / `{type:'waterfall',event,eventId,agentId,request}` / `{type:'cancel',eventId}`；`$events` 与 `$events/result` 都要求 `peer.interactions==='answer'`（否则 `gateway/interactions-forbidden`）；`$events/result` 还要求 owner principal（否则 `gateway/invocation-unavailable`），且回执必须来自持有该事件流的**同一 Peer**（否则 `gateway/interactions-forbidden`）；waterfall 结算：`{kind:'next'}` 且仍有其它投递方时不下发结算、`{kind:'result',value?}` 结算、`{kind:'rejected',error:{name,message,code?,details?}}` 取消；校验函数逐字移植（`parseRemoteEventResult` 的 exact-keys 与 JSON 值判据）。
- [REQ-FR-WEB-GATEWAY-4] schema gate MUST（附录 §6.2）：每 RPC 端点以 **fr-schema 为唯一校验引擎**（PRD CONFIG-3 判例）声明描述符；`exact named args` = 收到对象按描述符白名单**剔除**未声明字段（dsh 的 express 语义）再逐字段校验；类型/必填失败 `gateway/input-invalid`（details 带 `field` 路径）；校验产物即派发入参；`lookup` 身份（`agentId`/`sessionId`）按 wire 值参与 access 资源解析但**不经** JSON 值校验；SRC dev-fallback 臂**不移植**（strict 全覆盖后不可达）；取消感知方法的 `signal` 由 mux 注入为最后参数，非 wire 字段。
- [REQ-FR-WEB-GATEWAY-5] 装配与线程纪律 MUST：description 静态 inject 恰 `[webServer, connection, remoteAccess]`；载体在 upgrade 前经 `connection#admit-socket` 取得 Peer（`401`/`403`/`409` 由载体写出 HTTP 拒绝应答）；网关**不持有 socket**，每帧一次 `require` 往返；插件自有线程全部在 `teardown` 返回前 join；未知方法 fail-loud（`STATUS_FAILED` + JSON error 体）。

## Scenarios

Rule: REQ-FR-WEB-GATEWAY-1 — 帧协议与流生命周期

场景: 四上行与三下行逐字校验
  假设 上行文本分别为 `{"type":"open","streamId":"s1","endpoint":"session.follow","payload":{}}`、`{"type":"item","streamId":"s1","value":1}`、`{"type":"end","streamId":"s1"}`、`{"type":"cancel","streamId":"s1"}`、缺 `streamId` 的 open、多带一个键的 item
  当 网关解析每条文本
  那么 前四条逐个归属四种上行型；缺 `streamId` 与多键者都判非法帧（`close(1008,'invalid Remote stream request')` 的判据）

场景: binary 帧与非 JSON 帧的关闭码
  假设 载体递入 binary 帧、递入 `not json`、递入 `{"type":"bogus","streamId":"s1"}`
  当 网关应答
  那么 binary 判 `1003 'text messages required'`；非 JSON 与未知 type 判 `1008 'invalid Remote stream request'`

场景: 已结束流的后续帧静默丢弃
  假设 流 `s1` 已 `end` 并离开交互表，随后又收到 `item`/`end`/`cancel` 帧；另一 `open` 用已离表的 `s1`
  当 网关处理
  那么 三条后续帧静默丢弃（不产生下行、不关闭）；重复 open 只在流仍在表时判 1008

场景: 重复 open 关闭 socket
  假设 流 `s1` 仍活跃时再发 `{"type":"open","streamId":"s1",...}`
  当 网关处理
  那么 应答 `close(1008,'invalid Remote stream request')`

Rule: REQ-FR-WEB-GATEWAY-2 — uplink 预算

场景: 溢出与 end 后 item 都以 error 帧收场且不断 socket
  假设 预算 262144；一条 item 帧整帧 262145 字节；另一条在 `end` 之后到达的 item
  当 网关计费
  那么 前者得 `gateway/uplink-overflow` error 帧、后者得 `gateway/protocol` error 帧；两者都不产生 close（socket 继续服务其它流）

场景: 预算边界与按整帧计费
  假设 预算 64 字节；一条整帧 64 字节的 item、一条整帧 65 字节的 item
  当 网关计费
  那么 64 字节收下、65 字节溢出（判据是整条文本帧字节而非 payload 字节）

Rule: REQ-FR-WEB-GATEWAY-3 — $events

场景: ready 帧先于一切事件
  假设 有事件源注册，客户端 open `$events` payload `{args:{}}`
  当 网关开流
  那么 首个下行帧即 `{type:'ready',clientId,host:{home}}`，且 `clientId` 非空

场景: payload 与事件源缺席的失败
  假设 open `$events` 的 payload 分别为 `{args:{}}`、`{args:{x:1}}`、`{}`；另在无事件源注册时 open
  当 网关开流
  那么 后三者都失败：payload 非空 args 与缺 args 都是 `gateway/arguments-invalid`，无事件源是 `gateway/service-unavailable`

场景: interactions 与 principal 双门
  假设 interactions=`none` 的 Peer open `$events`；interactions=`answer` 但 principal 非 owner 的 Peer 调 `$events/result`
  当 网关判定
  那么 前者 `gateway/interactions-forbidden`、后者 `gateway/invocation-unavailable`

场景: waterfall 回执必须来自同一 Peer
  假设 事件流 A 与 B 同属两个 Peer；waterfall 投给 A 的 Peer，回执由 B 的 Peer 提交
  当 网关结算
  那么 跨 Peer 回执被拒（`gateway/interactions-forbidden`），该事件保持未结算

场景: outcome 三形与非法 outcome
  假设 `$events/result` 载荷分别为 `{kind:'next'}`、`{kind:'result'}`、`{kind:'result',value:1}`、`{kind:'rejected',error:{name:'E',message:'m'}}`、`{kind:'rejected',error:{name:''}}`、`{kind:'bogus'}`
  当 网关校验
  那么 前四个合法；`name` 为空串与未知 `kind` 都判非法（`gateway/input-invalid`）

Rule: REQ-FR-WEB-GATEWAY-4 — schema gate

场景: exact named args 剔除未声明字段
  假设 描述符声明 `{streamId: string(required)}`；收到的 args 为 `{streamId:"s1", extra:1}`
  当 网关校验
  那么 未声明的 `extra` 被剔除、派发入参只含 `streamId`

场景: 缺必填与类型错带 field 路径
  假设 同描述符；args 分别为 `{}`、`{streamId:1}`
  当 网关校验
  那么 两者都失败 `gateway/input-invalid`，details 的 `field` 为 `streamId`

场景: 描述符 schema 形态全覆盖与未知形态即构造错误
  假设 描述符使用 string/integer/number/boolean/object/array/dict/union/any 八种形态；另一描述符写 `{"kind":"date"}`
  当 构建描述符
  那么 前者八种都能转成校验器；未知 kind 报构造错误（fail-loud，不接受静默放过）

Rule: REQ-FR-WEB-GATEWAY-5 — 装配面

场景: descriptor 静态边与未知方法
  假设 读取 descriptor；调用未定义方法 999
  当 检查
  那么 inject 恰为 `["webServer","connection","remoteAccess"]`、provide 恰为 `["typertGateway"]`；未知方法 `STATUS_FAILED` + JSON error 体

## Dependencies

- REQ-FR-WEB
- REQ-FR-WEB-CONNECTION
- REQ-FR-WEB-REMOTE-ACCESS

## Source Trace

- doc/appendix-web-v3.md §6（gateway：mux 逻辑流、schema gate、access 决策点、remote-events 白名单）、§9.1（fr-web-gateway 装配行）、§12 W1-c
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/gateway/src/{stream-protocol,stream-server,index,access,types,remote-error-codes}.ts
- 拆出于 REQ-FR-WEB（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）
- confidence: high（附录 v3 定稿；dsh gateway 2682 行 host 半逐函数锚定）

## Open Questions

None.
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-REMOTE-ACCESS title="Web remote-access 策略机制（M5 W1-c 切片模型）" tags=web,entry,access source=doc/appendix-web-v3.md#7 -->
## Problem

Web 的非 owner 方法级访问控制机制（附录 v3 §7 与 §12 W1-c）：网关在 codec 解码之后、lookup 解析之前调用 `decide()`；每个 principal kind 只能注册一条业务策略；策略的 `bindings()` 每次决策重算（不跨决策缓存，时间态语义）；策略抛错收敛为 `policy-failed` 且同策略后续失败静默直至 `invalidate()`；资源解析有三级优先级；每个 Peer 各自读取访问快照（index 基线 + `follow()` 流）。M5 只交付**机制**——业务策略（liveshare 类）另裁，W1-c 用测试策略钉住 decide/快照/follow。本需求是 `REQ-FR-WEB` 的访问控制切片——拆出为独立需求，使 W1-c 合同恰好对应一个就绪工作单元，其合同为 `task-req-fr-web-w1c-gateway.spec.md`。

## Requirements

- [REQ-FR-WEB-REMOTE-ACCESS-1] decide MUST（附录 §7）：签名 `{principal, action, resources, args?}`；返回 allow 或 `{deny, reason}`；**owner 恒 allow**、`remoteAccess/follow` 恒 allow（动作名 camelCase 逐字，不是 `remote-access/follow`）；无策略 → `deny no-allow`；一个动作在**每一个**列出的资源上都须有「资源匹配 + 角色列出该动作 + 无 condition 或 condition 允许」的绑定；首个拒绝 condition 的 reason 优先，其次 `explain()`，再次 `no-allow`；`bindings()`/condition/`explain()` 抛错 → `deny policy-failed`。
- [REQ-FR-WEB-REMOTE-ACCESS-2] 单策略与时态 MUST（附录 §7）：每个非 owner principal kind **至多一条**策略，二次注册即错误；`bindings()` 每次决策/过滤/快照各调一次，**不跨决策缓存**（同一决策内不得二次调用）；策略失败后同策略的后续失败**静默**直至 `invalidate()`（首失败记日志）；`invalidate(principal?)` 清除已报告集合并在有 principal 时只唤醒该 principal 的 follow 生成。
- [REQ-FR-WEB-REMOTE-ACCESS-3] 资源解析 MUST（附录 §7、§6.3）：三优先级=方法 `resources` reader > lookup 参数 provider 声明 > `typert.resources` 默认字段；无资源 → `global` 单元素；`global` 授权不外推（资源独立）；无效资源（reader 抛错、reader 返回空列表、默认字段是数组、资源 id 非非空字符串）→ `resource-invalid`，**不经** decide 直接拒。
- [REQ-FR-WEB-REMOTE-ACCESS-4] 快照与 follow MUST（附录 §7）：`snapshotFor(principal)`——owner → `{type:'baseline',owner:true}`；非 owner → `{type:'baseline',owner:false,grants:[...]}`，每资源一条 grant（动作集=该资源上无参可 allow 的动作，**`event:` 动作不入快照**，空集无行，动作序集排序）；`follow` 流 = 一条 baseline + upsert/remove 帧，仅在 `invalidate()` 与策略注册/移除后重算，`signal` 中止或服务卸载即终。
- [REQ-FR-WEB-REMOTE-ACCESS-5] 事件帧决策与注入 MUST（附录 §7）：事件动作名 `event:<name>`，按转发条目 reader 命名的资源**整帧**决策（拒则对该流丢弃，payload 永不修剪）；每事件至多一资源；index 注入恒发 `__FR_REMOTE_ACCESS__` 全局行 = owner baseline。

## Scenarios

Rule: REQ-FR-WEB-REMOTE-ACCESS-1 — decide 语义

场景: owner 与 follow 恒 allow
  假设 owner principal 对一个其策略会拒绝的动作请求 decide；非 owner 请求 `remoteAccess/follow`
  当 判定
  那么 两者都 allow（越过策略查表）

场景: 无策略即 no-allow，首拒绝原因优先
  假设 某 non-owner kind 未注册策略；另一 kind 有策略但其 condition 拒绝并给 reason
  当 判定
  那么 前者 `deny no-allow`；后者 `deny` 且 reason 为该 condition 的 reason

场景: 全资源须允许
  假设 动作列出两个资源，策略只授权其一
  当 判定
  那么 拒绝（每个列出的资源都须有允许绑定）

场景: condition 抛错即 policy-failed 且后续静默
  假设 策略的 condition 首次抛错，随后同一策略再被问
  当 判定
  那么 首次 `deny policy-failed` 并记一条日志；第二次仍拒绝但不再记日志，直到 `invalidate()`

Rule: REQ-FR-WEB-REMOTE-ACCESS-2 — 单策略与时态

场景: 二次注册即错误
  假设 已有 kind `k` 的策略，再注册一次 `k`
  当 注册
  那么 报错且原策略保持

场景: bindings 不跨决策缓存
  假设 `bindings()` 首次返回空、第二次返回允许绑定
  当 连续两次 decide
  那么 第一次拒绝、第二次允许（证明每次重算）；同一决策内 `bindings()` 只被调用一次

Rule: REQ-FR-WEB-REMOTE-ACCESS-3 — 资源解析

场景: 三优先级与 global 兜底
  假设 方法声明 reader、其 lookup 参数有 provider 资源、且存在 typert 默认字段
  当 解析资源
  那么 reader 覆盖 lookup 与默认字段；无任何资源来源时得 `global` 单元素

场景: 无效资源不经 decide
  假设 reader 抛错、reader 返回空列表、默认字段是数组、资源 id 为空串
  当 解析
  那么 四种都以 `resource-invalid` 拒，且不调用 decide

Rule: REQ-FR-WEB-REMOTE-ACCESS-4 — 快照与 follow

场景: owner 与非 owner 的 baseline 形状
  假设 owner 与持有两资源授权的 non-owner 分别请求快照
  当 生成
  那么 owner 得 `{type:'baseline',owner:true}`；non-owner 得带 grants 的 baseline，且 grant 的动作集合里不含 `event:` 动作、按排序、空集资源无行

场景: follow 仅在 invalidate 后重算
  假设 非 owner 的 follow 流已打开，策略授权在某次 `invalidate()` 后变化
  当 流产生
  那么 先得一条 baseline；`invalidate()` 之后得 upsert/remove 帧；没有 `invalidate()` 时流不回推变化

Rule: REQ-FR-WEB-REMOTE-ACCESS-5 — 事件与注入

场景: 事件帧整帧决策
  假设 事件携带 session 资源，非 owner 的该资源被拒
  当 转发
  那么 对该流丢弃该帧（payload 不修剪），其它流不受影响

场景: index 注入恒发 owner 基线
  假设 渲染 index 的注入行
  当 收集行
  那么 恒有 `__FR_REMOTE_ACCESS__` 全局行，值等于 owner baseline

## Dependencies

- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §7（remote-access 全量移植）、§6.3（access 决策点时序）、§9.1（fr-remote-access 装配行）、§12 W1-c
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/remote-access/src/{index,types,snapshot}.ts、packages/api/gateway/src/access.ts
- 拆出于 REQ-FR-WEB（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）
- confidence: high（附录 v3 定稿；dsh remote-access 574 行逐函数锚定）

## Open Questions

None.
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-API title="Web RPC 适配层 exact routes（M5 W1-d 切片模型）" tags=web,entry,api source=doc/appendix-web-v3.md#8 -->
## Problem

Web RPC 适配层的精确 HTTP 路由面（附录 v3 §8.2/§8.3/§12 W1-d）：`/api/file`（内联图片/文件读取，状态族 400/403/404/413/499）、`/api/session.export`（会话 ZIP 导出，400/404/500 + HEAD）、deliverables 五路由（`present.host`/`present.open`/`changes.summary`/`changes.open`/`changes.diff`，fr 无 native 时的真实缺省应答）、以及载体侧每路由 `body-mode` 声明制（buffered 双帽 413、streaming 逐块泵与响应侧断连）。socket 属载体 `fr-web`（W1-a/W1-b/W1-c 判例），路由在 `/api` fence+admit 之后派发；`fr-web-api` 只承载 exact 路由的字节语义，不持有 socket。上传两路（`fileUploads.upload` + `/api/session/uploadFileBinary`）与 receipt 认领属 W2（附录 §12 W2「上传链」整段，2026-11-23 用户裁决），W1-d 只交付载体的 streaming body-mode 机制。RPC 方法注册表（session/commands/goals 等）属 W2；本需求是 `REQ-FR-WEB` 的 API 适配切片——拆出为独立需求，使 W1-d 合同恰好对应一个就绪工作单元，其合同为 `task-req-fr-web-w1d-api.spec.md`。

## Requirements

- [REQ-FR-WEB-API-1] `/api/file` MUST（附录 §8.2，fr-web-api 承载；dsh `media-references.ts` 逐字）：`path` 查询参数缺失或空 → 400 `missing path`；含 NUL 或非绝对路径 → 400 `absolute path required`；`fs.resolve` 后 HEAD 走 `fs.stat`、GET 走 `fs.readBytes`（上限=图片上限 `maxImageBytes`，取自 `attachments#image-limits`）；fs 错误码映射 `FS_NOT_FOUND`→404、`FS_NOT_REGULAR_FILE`/`FS_PERMISSION_DENIED`/`FS_SANDBOX_DENIED`→403、`FS_TOO_LARGE`→413、`FS_ABORTED`→499、其余→500；响应对所有状态恒带 `Cache-Control: private, no-store`、`X-Content-Type-Options: nosniff`、`Content-Security-Policy: sandbox; default-src 'none'`；成功响应带 `Content-Type`（按目标显示路径的扩展名白名单，未知=`application/octet-stream`）与 `Content-Length`；HEAD 与 GET 同状态同头但无 body。
- [REQ-FR-WEB-API-2] `/api/session.export` MUST（附录 §8.2，dsh `session-log-export` 逐字）：`sessionId` 缺失或空、或 `includeDescendants` 存在却不属 `{true,false}` → 400；`session-persistence`/`attachments`/`session-query` 任一依赖缺席 → 500（**响应文本绝不回显宿主路径**）；根日志读取失败（flush/open/read 任一）→ 500（同样不回显错误详情）；会话不存在 → 404；活跃会话先 `flush` 再读；ZIP 条目 = 根日志正文（canonical JSONL，名 `session.v4.jsonl`）+ `includeDescendants=true` 时每个后代 `subagents/<安全段(id)>/session.v4.jsonl` + 每个被日志引用的文件 `files/<digest 前 2>/<digest>/<safe name>` + 每个被引用的图片 `media/<attachmentId>.<ext>`；文件名 `fr-session-<安全段(id)>.zip`（安全段=非 `[A-Za-z0-9_-]` 逐字符替 `_`）；响应头 `content-type: application/zip` + `content-disposition: attachment; filename="..."`；HEAD 与 GET 同状态同头但取消 body；压缩级别取行配置 `export-compression-level`（默认 6）。
- [REQ-FR-WEB-API-3] deliverables 五路由 MUST（附录 §8.2/§8.5；W1-d 交付真实缺省应答，W5 接真服务）：`GET /api/present.host` → `{name: <宿主名>, available: false, fileManager: null}`（fr 无 native 打开器时）；`present.open`（GET/POST）、`changes.open`（GET/POST）、`changes.diff`（GET）、`changes.summary`（GET）在摘要/桌面服务缺席时答结构化不可用——`present.open`/`changes.open` 桌面不可用 409 `Host desktop unavailable.`、`changes.summary`/`changes.diff` 摘要缺席 404 `Change summary unavailable.`；坐标非法（缺 `sessionId`/`seq` 或非安全整数）→ 400；任何路径不得伪造 native 打开或伪造变更摘要。
- [REQ-FR-WEB-API-4] 载体 body-mode 机制 MUST（附录 §4.4，fr-web 承载）：`/api` 下每条 exact 路由装载时声明 `buffered` 或 `streaming`，载体在读取任何请求体**之前**读声明；`buffered` 走「Content-Length 预检 + 累计计数」双帽（上限=`connection#limits.maxRequestBodyBytes`，默认 300 MiB），超帽 `413` 且响应带 `connection: close`；`streaming` 逐块交 handler 端点（帧 `{seq, chunk(base64), end}`，应答 `{ack, response?}`）——响应在请求体读尽前开始则响应头加 `connection: close`。`/api/session.export` 与 `/api/file` 声明 `buffered`；上传路由（W2）声明 `streaming`。本切片以通用探点钉测两模式与 413 双帽，不交付任何具体上传语义。
- [REQ-FR-WEB-API-5] 装配与线程纪律 MUST：`fr-web-api` 经 `fr-web` 在 ADOPT_FACTS 之后 emit 的 `web/api/attach` 事件（`fr-web` 同时以 `grant(webServer→webApi)` 授出注册面）拿到 `webServer` 端点的调用权，随后逐条注册 exact 路由；descriptor 静态 inject 集合保持附录 §9.1 行表（`connection`/`typertGateway` + 领域服务 fs/attachments/session-persistence），不新增 `webServer` 静态边（惰性挂接，沿用 W1-b/W1-c 判例）。`fr-web-api` 无自有线程；`teardown` 前清空体流游标表；未知方法 fail-loud（`STATUS_FAILED` + JSON error 体）。大体积响应用「头先写、体分块拉取」（每块 ≤256 KiB，`body-chunk` 端点游标）绕开单次 dylib 回复 16 MiB 上限，写失败即 `cancel-body` 并断连。

## Scenarios

Rule: REQ-FR-WEB-API-1 — /api/file

场景: path 校验三拒
  假设 请求分别缺 `path`、`path=`、`path` 含 NUL、`path` 为相对路径
  当 GET 时
  那么 缺/空 → 400 `missing path`；NUL 与非绝对 → 400 `absolute path required`

场景: fs 错误码到状态映射
  假设 fs 面分别返回 `FS_NOT_FOUND`、`FS_NOT_REGULAR_FILE`、`FS_PERMISSION_DENIED`、`FS_SANDBOX_DENIED`、`FS_TOO_LARGE`、`FS_ABORTED`、其它
  当 GET 时
  那么 依次 404、403、403、403、413、499、500，文案为错误 `code`

场景: 成功响应头与 HEAD
  假设 存在一个 1 KiB 的 `a.png` 与一个无扩展名文件
  当 GET 与 HEAD 时
  那么 GET 200 带 `content-type: image/png` + `content-length: 1024` + 三条基线安全头；HEAD 同状态同头但 body 空；无扩展名文件 `content-type: application/octet-stream`

场景: 超帽文件 413
  假设 目标文件大小超过图片上限
  当 GET 时
  那么 413 `FS_TOO_LARGE`（fs 面 readBytes 带上限触发，不回显路径）

Rule: REQ-FR-WEB-API-2 — /api/session.export

场景: 参数校验 400
  假设 `sessionId` 缺失或空、`includeDescendants` 为 `yes` 或 `1`
  当 GET 时
  那么 400，文案 `missing or invalid sessionId query parameter`

场景: 依赖缺席与读取失败 500 不回显
  假设 `session-persistence`/`attachments`/`session-query` 任一缺席；另一次根日志读取失败
  当 GET 时
  那么 500，文案不含绝对路径与内部错误文本（依赖缺席 `session log export is unavailable: ...`、读取失败 `session log export failed to read the stored log`）

场景: 会话未找到 404
  假设 `sessionId` 非空但存储无该会话
  当 GET 时
  那么 404 `session not found`

场景: ZIP 条目与文件名
  假设 会话含一个 file 块与一个 image 块，`includeDescendants=true` 且有后代
  当 GET 时
  那么 条目含根 `session.v4.jsonl`、每个后代 `subagents/<安全段>/session.v4.jsonl`、`files/<digest前2>/<digest>/<safe>`、`media/<id>.<ext>`；`content-disposition` 文件名 `fr-session-<安全段>.zip`；HEAD 取消 body

场景: 安全段归一
  假设 sessionId 为 `a/../b:c`
  当 生成文件名
  那么 非 `[A-Za-z0-9_-]` 逐字符替 `_`，得 `fr-session-a_.._b_c.zip`

Rule: REQ-FR-WEB-API-3 — deliverables

场景: present.host 缺省应答
  假设 fr 无 native 打开器
  当 GET `/api/present.host`
  那么 200 JSON `{name:<宿主名>, available:false, fileManager:null}`

场景: 桌面与摘要缺席的结构化不可用
  假设 `present.open`/`changes.open` 在桌面不可用时调用、`changes.summary`/`changes.diff` 在摘要缺席时调用
  当 GET/POST 时
  那么 前者 409 `Host desktop unavailable.`；后两者 404 `Change summary unavailable.`

场景: 坐标非法 400
  假设 `present.open` 缺 `sessionId`、`seq` 非安全整数、`changes.summary` 缺 `seq`
  当 GET 时
  那么 400（不回显内部错误）

Rule: REQ-FR-WEB-API-4 — 载体 body-mode

场景: buffered 双帽都判 413
  假设 buffered 路由上限 8 字节；请求甲声明 `Content-Length: 9`、请求乙无声明但累计到达 9 字节
  当 判定
  那么 两者 413 且响应带 `connection: close`

场景: streaming 未读尽即加 connection close
  假设 streaming 路由在请求体读尽前开始响应、另一例读尽后响应
  当 组装响应头
  那么 前者注入 `connection: close`；后者不注入

场景: 每路由声明先于读体
  假设 同一 `/api` 下 buffered 与 streaming 两条路由
  当 载体受理请求
  那么 受理前已取到该路由的声明（streaming 走逐块泵、buffered 走双帽读体），声明缺席默认 buffered

Rule: REQ-FR-WEB-API-5 — 装配与线程纪律

场景: 惰性挂接后注册路由
  假设 `fr-web` 在 ADOPT_FACTS 后 emit `web/api/attach` 并 grant `webServer`
  当 `fr-web-api` 收到事件
  那么 它逐条注册 exact 路由；descriptor 静态 inject 不含 `webServer`

场景: 大体积响应分块拉取
  假设 一次 `/api/file` 响应体超过单次 dylib 回复上限
  当 载体写响应
  那么 头先写、体按 `body-chunk` 游标多块拉取（每块 ≤256 KiB），每块仍是合法 dylib 回复；写失败即 `cancel-body`

## Dependencies

- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §8.2（精确路由表与状态族）、§8.3（`/api/file` 帽）、§4.4（bridge body-mode）、§9.1（fr-web-api 装配行）、§12 W1-d
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/session-controller/src/media-references.ts、packages/session-query/session-log-export/src/{index,archive,routes}.ts、packages/client/ui-deliverables/src/{presented,present-open,changes}.ts、packages/client/connection/src/rpc-host.ts:207-232
- 拆出于 REQ-FR-WEB（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；上传路由整段归 W2（用户裁决 2026-11-23）
- confidence: high（附录 v3 定稿；dsh 路由面逐函数锚定；16 MiB 单回复上限为 dougong 源码实证）
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-RPC title="Web RPC 派发桥（M5 W2-a 切片模型）" tags=web,entry,rpc source=doc/appendix-web-v3.md#8.6 -->
## Problem

Web 端的 unary RPC 传输面（附录 v3 §8.6 与 §12 W2 的骨架部分）：浏览器对 `/api/<namespace>/<method>` 发 POST `{type:'client-request',rpcId,method,payload:{args}}`，Host 在 `/api` prefix 座位上完成信封校验、描述符解析、exact named args 校验、access 决策，再派发给聚合适配器 `fr-web-api` 得到结果，并按 dsh 的 `{type:'server-response',rpcId,result}` 封套（含 binary 的 multipart 投影）作答。这一层是 dsh `api/gateway` 的 `dispatchRpc`/`invokeRpc`/`prepareInvocation` 与 `client/connection` 的 `rpcFetchHandler`/`fullResponse` 的逐函数对位，且必须落在既有的「载体持 socket、网关持协议、适配器持业务」三面判例之内：载体 `fr-web`（W1-a）只把已准入的请求交出去，网关 `fr-web-gateway`（W1-c）已持描述符注册表与 access 决策点，`fr-web-api`（W1-d）已持 `/api` 的 exact 路由与领域读面。本需求只锁定**传输与校验骨架**：各 namespace 的业务方法（session 19 方法、commands/goals/userQuestions 等）、上传两路与事件桥属后续切片，使本合同恰好对应一个就绪工作单元，其合同为 `task-req-fr-web-w2a-rpc-bridge.spec.md`。

## Requirements

- [REQ-FR-WEB-RPC-1] `/api` RPC 座位 MUST（附录 §8.6；dsh `rpc-host.ts` `rpcFetchHandler` 逐字）：网关在 `webServer` 上注册 `prefix` 形状的 `/api` 路由，其 handler 端点接收载体交来的 `RouteRequest` 并作答 `RouteReply`；非 `POST` 或端点段不合法（空段、`.`、`..`、含 `[A-Za-z0-9_$.-]` 之外的字符）→ 404 `not found`；`content-type` 去除参数后不是 `application/json` → 415 `content type must be application/json`；体不是 JSON → 400 `body is not JSON`；信封必须是精确的 `{type:'client-request',rpcId:string,method:string,payload}`（多键/缺键/类型错 → 400，且可解出 `rpcId` 时以 `{type:'server-response',rpcId,result:{ok:false,error:{code:'gateway/bad-request',message:'invalid client-request message',details:{issues:[...]}}}}` 作答，否则 `rpcId` 用常量 `invalid-request`）；信封 `method` 与路径端点不一致 → 同封套 `gateway/bad-request`（message `method "<m>" does not match endpoint "<e>"`）；成功作答 `{type:'server-response',rpcId,result:{ok:true,value?}}`（业务结果为 void/缺席时不带 `value` 键），失败作答 `{type:'server-response',rpcId,result:{ok:false,error:{code,message,details}}}`；handler 自身抛错 → 500 `handler failure: <detail>`。
- [REQ-FR-WEB-RPC-2] 描述符注册与 schema gate MUST（附录 §6.2/§8.6）：适配器在 attach 后经 `typertGateway#register-endpoint` 逐条注册端点描述符（`{namespace,method,mode,parameters[{wire,required,schema}],resources?,cancellation?}`），注册时即把每个参数的 wire schema 转换为 `fr_schema::Schema` 并证明可转换（未知 kind 是注册期错误，不接受）；调用时先按键集精确校验（dsh `assertExactArguments`：未声明键与缺必填键均 `gateway/arguments-invalid`，**不**剔除，`details.field` 为首个违规键），再逐字段以 `fr-schema` 校验（PRD CONFIG-3 判例：不引入第二套校验逻辑）——`args` 不是对象 → `gateway/internal`（dsh `remoteRequest` 普通错误）；类型不符 → `gateway/input-invalid` 且 `details.field` 为该 wire 字段；未注册端点的描述符解析 → `gateway/invocation-unavailable`；unary 调用命中 `mode=stream` 描述符（或反之）→ `gateway/signature-invalid`。
- [REQ-FR-WEB-RPC-3] access 决策 MUST（附录 §6.3；dsh `prepareInvocation` 顺序）：顺序固定为「Peer 存活 → 描述符解析 → exact named args → 校验 → **access decide** → 派发」，任何被拒调用都不得触达适配器；`gateway/peer-disposed` 用于已释放的 Peer；owner principal 恒放行；非 owner 的 `remoteAccess` 服务失败 → `remote-access/denied`（`details.reason='policy-failed'`，fail-closed），策略拒绝 → `remote-access/denied` 且 `details={action, reason}`；资源无法解析 → 拒绝（`reason='resource-invalid'`）。owner 判定与交互能力来自 `connection` 服务在载体 admission 时给出的 Peer 快照，不得由请求体自报。
- [REQ-FR-WEB-RPC-4] 派发与结果投影 MUST（附录 §2/§8.6）：网关把 `{endpoint, args, principal, rpcId}` 交聚合适配器 `webApi#rpc-call`（一个 face 承载全部 namespace：附录 §9.1 行 4 明确 fr-web-api 是「RPC 适配器聚合」），适配器应答 `{ok:true,value?,attachments?}` 或 `{ok:false,error}`；`attachments` 按 dsh `fullResponse` 投影为 `multipart/form-data`——`metadata` 部件是信封 JSON，其中 `attachments` 表在**顶层**（`[{path, codec:'bytes', part:'bytes-<i>'}]`，dsh `fullResponse`），每个字节部件以 `bytes-<i>` 命名；无附件时作答纯 JSON（`content-type: application/json`）；适配器返回的失败封套原样透传（业务错误码不被网关改写）；适配器调用失败（服务不可达）→ `gateway/service-unavailable`；适配器内部 panic/不可解析应答 → `gateway/internal`。
- [REQ-FR-WEB-RPC-5] 装配与线程纪律 MUST：`fr-web-gateway` 以其静态 inject 的 `webServer` 注册 `/api` prefix 路由；`fr-web-api` 在 attach 事件（全部行 committed 之后）里先 `grant('typertGateway','webApi')` 再注册描述符，从而网关可单向 `require` 聚合适配器（dylib 实例调用不可重入，适配器绝不在同一请求内回调网关）；descriptor 静态 inject 集合不变（网关 `[webServer, connection, remoteAccess]`，适配器 `[connection, typertGateway, fs, attachments, session-persistence]`）；网关与适配器均无自有线程；未知方法 fail-loud（`STATUS_FAILED` + JSON error 体）；`fr-wire` 承载两端共享的错误码常量与该 face 的选择子。

## Scenarios

Rule: REQ-FR-WEB-RPC-1 — /api RPC 座位与信封

场景: 非 POST 与非法端点的 404
  假设 请求分别为 `GET /api/session/list`、`POST /api/session//list`、`POST /api/session/../list`、`POST /api/session li st`
  当 网关的 /api 座位收到
  那么 全部 404 `not found`，且不进入信封解析

场景: content-type 与体解析的 415/400
  假设 请求分别为 `content-type: text/plain`、`content-type: application/json; charset=utf-8` 但体为 `not json`
  当 网关收到
  那么 前者 415 `content type must be application/json`；后者 400 `body is not JSON`

场景: 信封精确键集与 bad-request 封套
  假设 体分别为缺 `rpcId`、多带一个键、`type` 为 `server-response`、`rpcId` 非字符串
  当 网关校验
  那么 全部以 `gateway/bad-request`（message `invalid client-request message`、`details.issues` 非空）作答；可解出 `rpcId` 时回显之，否则为 `invalid-request`

场景: method 与端点不一致
  假设 信封 `method` 为 `session/list` 而路径端点为 `session/page`
  当 网关校验
  那么 作答 `gateway/bad-request`，message 为 `method "session/list" does not match endpoint "session/page"`

场景: 成功与失败封套形状
  假设 适配器分别答复 `{ok:true,value:{items:[]}}`、`{ok:true}`（void）、`{ok:false,error:{code:'session/x',message:'m',details:{}}}`
  当 网关作答
  那么 依次为带 `value` 的成功封套、不带 `value` 键的成功封套、原样透传的失败封套（`code` 不被改写）

Rule: REQ-FR-WEB-RPC-2 — 描述符注册与 schema gate

场景: 注册期拒绝未知 wire kind
  假设 描述符参数 schema 为 `{"kind":"bogus"}`
  当 注册端点
  那么 注册失败（错误文本含构造失败原因），该端点保持未注册

场景: exact named args 剔除未声明字段
  假设 描述符声明 wire 字段 `sessionId`（必填 string），调用 args 额外带 `extra:1` 与合法 `sessionId`
  当 校验
  那么 校验产物只保留 `sessionId`（未声明字段被剔除），调用继续

场景: 缺必填与类型不符的 input-invalid
  假设 调用缺 `sessionId`；另一调用 `sessionId` 为数字
  当 校验
  那么 均为 `gateway/input-invalid` 且 `details.field = "sessionId"`

场景: 非对象 args
  假设 调用 `args` 为数组或字符串
  当 校验
  那么 `gateway/arguments-invalid`

场景: 未注册端点与 mode 不符
  假设 调用未注册的 `session/bogus`；对 `mode=stream` 端点走 unary 派发
  当 网关解析描述符
  那么 前者 `gateway/invocation-unavailable`；后者 `gateway/signature-invalid`

Rule: REQ-FR-WEB-RPC-3 — access 决策

场景: owner 恒放行且不触达策略
  假设 admission 给出 owner principal
  当 调用任一已注册端点
  那么 直接派发，`remoteAccess` 不被询问

场景: 策略服务失败 fail-closed
  假设 非 owner 调用且 `remoteAccess` 不可达或抛错
  当 决策
  那么 `remote-access/denied`，`details.reason='policy-failed'`，适配器未被调用

场景: 策略拒绝带动作与原因
  假设 非 owner 调用且策略返回拒绝（reason `no-grant`）
  当 决策
  那么 `remote-access/denied`，`details={action:'<ns>/<method>', reason:'no-grant'}`

场景: 决策在参数校验之后
  假设 非 owner 调用，args 违反描述符
  当 处理
  那么 先得 `gateway/input-invalid`，策略未被询问

场景: 已释放 Peer
  假设 Peer 已 release 后再发请求
  当 网关处理
  那么 `gateway/peer-disposed`

Rule: REQ-FR-WEB-RPC-4 — 派发与结果投影

场景: 聚合派发携带端点与已校验参数
  假设 一次合法调用
  当 网关派发
  那么 适配器收到 `{endpoint:'<ns>/<method>', args:<已剔除校验后的对象>, principal, rpcId}`，且 `args` 中不含未声明字段

场景: binary 结果按 multipart 投影
  假设 适配器答复带一个 `attachments` 条目（path `["data"]`、字节 `<bytes>`）
  当 网关作答
  那么 响应 `content-type` 为 `multipart/form-data`，含 `metadata` 部件（信封 JSON，`result.attachments[0]` 为 `{path:["data"],codec:'bytes',part:'bytes-0'}`）与 `bytes-0` 字节部件

场景: 无附件时纯 JSON
  假设 适配器答复不带 `attachments`
  当 网关作答
  那么 `content-type` 为 `application/json`

场景: 适配器不可达与内部失败
  假设 适配器服务不可达；另一情形适配器答复不可解析
  当 网关派发
  那么 前者 `gateway/service-unavailable`；后者 `gateway/internal`

Rule: REQ-FR-WEB-RPC-5 — 装配与线程纪律

场景: 网关注册 /api 前缀路由
  假设 网关激活并收到 attach 之后的适配器注册
  当 载体派发 `/api/session.list`
  那么 由网关的 `/api` prefix 路由承接（不是任何 exact 路由），exact 路由（如 `/api/file`）仍优先命中

场景: 惰性授权与描述符注册次序
  假设 适配器在 attach 里先 `grant('typertGateway','webApi')` 再注册描述符
  当 网关派发
  那么 网关可单向 `require` 适配器；若授权缺席则派发失败为 `gateway/service-unavailable`（不静默放行）

## Dependencies

- REQ-FR-WEB
- REQ-FR-WEB-GATEWAY
- REQ-FR-WEB-API

## Source Trace

- doc/appendix-web-v3.md §8.6（RPC 契约纪律）、§6.2–§6.3（schema gate、access 顺序）、§9.1（装配行表）、§12 W2
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/client/connection/src/{rpc-host.ts,rpc-schema.ts,rpc.ts}、packages/api/gateway/src/index.ts（dispatchRpc/invokeRpc/prepareInvocation/encodeRpcResult/rpcFailure）
- 拆出于 REQ-FR-WEB 条款 5（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；各 namespace 业务方法与事件桥归后续切片
- confidence: high（dsh 源码逐函数锚定；fr-schema 单一校验引擎为 PRD CONFIG-3 既有判例）
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-SESSION title="Web session RPC 命名空间（M5 W2-b 切片模型）" tags=web,entry,rpc,session source=doc/appendix-web-v3.md#8.1 -->
## Problem

`/api` unary RPC 传输骨架（REQ-FR-WEB-RPC，W2-a）之上，`session` 命名空间是 Web 端会话面的业务主体：浏览器通过 `session.list/search/page/projections/modelCatalog` 读会话面、通过 `create/rename/fork/prompt/cancel/updateQueue/selectModel/initializeDefaultModel` 写会话面，以及 `canOpenWorkspacePath/workspacePathApplications/openWorkspacePath` 的桌面探测面（附录 v3 §8.1、§11.3；dsh `api/session-controller/src/index.ts` 与各子控制器）。fr 侧不重建会话业务，而是把既有 domain 服务（`agent`/`session-persistence`/`session-query`/`session-projections`/`session-projection-cache`/`session-title`/`llm`/`attachments`）经 `webApi#rpc-call` 聚合派发组合起来。本需求锁定 W2-b 的 16 个 unary 方法面（`follow/control` stream 与 `attachment` multipart 归 W2-c），其合同为 `task-req-fr-web-w2b-session.spec.md`。

## Requirements

- [REQ-FR-WEB-SESSION-1] 读面组合 MUST（附录 §8.1；dsh `ApiSessionList`/`SessionHistoryController`/`SessionController.projections`/`buildModelCatalog`）：`list` 返回可见普通会话行（排除 `origin=subagent` 子会话）按 `updatedAt` 降序、每行带 `sessionId/updatedAt/agentAvailable/running/blank/parentSessionId?/origin?/cwd?`；`search` 在当前 `session-query` 引擎处于搜索禁用终态（`SESSION_QUERY_SEARCH_DISABLED`）时答 dsh「provider absent」文本 `gateway/internal`，且空查询/超 500 UTF-16/含 NUL → `gateway/bad-request`；`page` 按 `throughSeq/beforeSeq/maxMessages/turnWindow` 做消息对齐后向分页（`user/message`/`assistant/message` 且 `surfaceOp=append`），`throughSeq` 越过游标 → `gateway/bad-request`、会话缺失 → `session/not-found`；`projections` 先取活的 `session-projections#checkpoint`+`#view` 块（`kind:'sequenced'`），缺失则取 `session-projection-cache#cached-snapshot`，会话不存在答 `null`，缓存缺失答 `session/projections-unavailable`；`modelCatalog` 由 `llm#list-providers`+`#list-models`+`#resolve-model-info` 合成 `{default,routableProviders,groups,failures}`，某 provider 目录失败落 `failures` 不致命。
- [REQ-FR-WEB-SESSION-2] 写面组合 MUST（附录 §8.1；dsh `SessionCommandController`）：`create` 拒绝 `workspaceId` 与 `cwd` 同时给（`gateway/bad-request`），否则经 `agent#create`（`meta.cwd` 合并、可选 `agentPreset`）返回 `{sessionId, agentPreset?}`；`rename` 经 `session-title#rename`，空/纯空白标题 → `session/title-invalid`；`fork` 经 `session-persistence#session-fork-seed` 取前缀与边界（`atSeq` 越界/不存在 → `session/fork-unavailable`，源缺失 → `session/not-found`），再经 `agent#create` 建出可续聊子会话并挂靠源所在 workspace（W6-c 修订：原「直接转发 `session-persistence#session-fork`」形态已由 dsh api 层编排取代）；`prompt` 校验非空白内容（否则 `gateway/bad-request`）、`clientTimeZone` 形（非法 → `session/invalid-time-zone`）、`file` 部件在无 staged receipt 认领面（W2 upload）时按 dsh `FILE_NOT_STAGED` 拒（`session/attachment-invalid`）、对冷会话先经 `agent#resume`（携带持久请求头 provider/model，缺则省略）再采纳（resume 报 not found → `session/not-found`），把每个 `image` 内容部件经 `attachments#save-images` 提升为持久引用（失败 → `session/attachment-invalid`），按 `mode` 走 `agent#steer` 或 `agent#followup` 并答 `{accepted:true}`；`cancel` 会话未 live → `session/not-found`，否则 `agent#cancel{keepInbox:true}`；`selectModel` 校验非空 provider/model 后经 `agent#set-options` 返回 `{selected}`，失败 → `session/model-unavailable`；`initializeDefaultModel` 取目录首个可路由模型，无 → `session/provider-models-unavailable`。
- [REQ-FR-WEB-SESSION-3] 队列变更 MUST（附录 §8.1；dsh `SessionCommandController.updateQueue` + `agent.inbox.replace/remove`）：`updateQueue` 的 `edit` 只接受纯文本内容（否则 `session/attachment-invalid` reason `QUEUE_EDIT_NON_TEXT`）、非空白（否则 `gateway/bad-request`），`remove` 直接移除，`steer` 在当前实现答 `session/steer-unavailable`；变更经新 `agent#inbox-mutate` 面落到 loop 侧 durable splice——shell 先读折叠的 `inbox` 投影判定 `found`，非 pending 的 id 答 `{accepted:false,found:false}`（适配器映射 `session/queue-item-not-found`）且不入队任何 splice，pending 命中才入队 `InboundCommand::Mutate` 由 loop 线程 `replace`/`remove`；`agent#inbox-mutate` 参与 realm 路由（与 send/steer/followup 同）。
- [REQ-FR-WEB-SESSION-4] 桌面探测面 MUST（附录 §8.1/§8.2）：fr 无 native 打开器，`canOpenWorkspacePath` 答 `false`、`workspacePathApplications` 答空列表、`openWorkspacePath` 对空路径答 `gateway/bad-request` 否则如实答 `gateway/internal`（`path open failed: ...`）——不伪造 `opened`；`workspaceDesktop`（`/api/present.host`）归 W1-d 已有 exact 路由。
- [REQ-FR-WEB-SESSION-5] 聚合归属与隔离 MUST：16 方法全部由 `fr-web-api::session` 经 `webApi#rpc-call` 的聚合入口按 `<namespace>/<method>` 派发，非 `session` 命名空间交后续适配器（`dispatch` 答 `None`），未导出的 `session/*` 方法答 `gateway/invocation-unavailable`；`follow/control`（stream）与 `attachment`（multipart）本片不实现，`itemId` 语义遵循 `agent#inbox-mutate` 的 `found` 判定；descriptor 静态 inject 集合不变。

## Scenarios

Rule: REQ-FR-WEB-SESSION-1 — 读面组合

场景: 列表排除子会话并按活动排序
  假设 persisted-list 返回三行，其中一行为 `origin=subagent`
  当 `session/list`
  那么 返回两行普通会话，按 `updatedAt` 降序，子会话被排除

场景: 检索不可用时如实答内部错误
  假设 `session-query` 未挂载搜索后端
  当 `session/search`（含合法查询与空查询）
  那么 合法查询答 `gateway/internal`，空查询答 `gateway/bad-request`

场景: 分页游标越过日志即拒绝
  假设 已存日志最后 seq=2
  当 `session/page` 的 `throughSeq` 为 2 与 99
  那么 2 返回记录页、99 答 `gateway/bad-request`；会话缺失答 `session/not-found`

场景: 投影取活块或缓存或不可用
  假设 活 checkpoint 块存在 / 仅缓存块存在 / 会话缺失
  当 `session/projections`
  那么 依次 `kind=sequenced`（活）、`kind=sequenced`（缓存）、`null`

场景: 模型目录合成与隔离失败
  假设 一个 provider 列模型成功并声明推理档、另一个目录失败
  当 `session/modelCatalog`
  那么 成功 provider 成一个 group（模型带 `reasoning`）、失败 provider 落 `failures`

Rule: REQ-FR-WEB-SESSION-2 — 写面组合

场景: create 互斥与转发
  假设 同时给 `workspaceId` 与 `cwd`；另一次只给 `cwd`+`agentPreset`
  当 `session/create`
  那么 前者 `gateway/bad-request`；后者经 `agent#create` 转发 `meta.cwd` 并答 `{sessionId,agentPreset}`

场景: rename 映射标题非法
  假设 标题服务答空标题拒绝 / 成功快照
  当 `session/rename`
  那么 前者 `session/title-invalid`；后者答 `{title,seq}`

场景: fork 边界与不可用
  假设 `atSeq=3` 成功；`atSeq=9` 边界不存在
  当 `session/fork`
  那么 前者经 fork-seed 取边界 3 的前缀并经 `agent#create` 建出子会话；后者 `session/fork-unavailable`

场景: prompt 校验与图片提升
  假设 内容纯空白 / 非法时区 / 合法文本+图片
  当 `session/prompt`
  那么 依次 `gateway/bad-request`、`session/invalid-time-zone`、图片经 `save-images` 提升后转发 `followup`（消息携带持久引用与 `rpcId`）

场景: cancel 与 selectModel 的域映射
  假设 会话未 live / 已 live；选项设置失败
  当 `session/cancel`、`session/selectModel`
  那么 未 live 答 `session/not-found`、已 live 转发 `keepInbox:true`；选项失败答 `session/model-unavailable`

场景: initializeDefaultModel 首个可路由模型
  假设 目录有一个 group 含一模型 / 无 provider
  当 `session/initializeDefaultModel`
  那么 前者答首个 `{provider,model}`；后者 `session/provider-models-unavailable`

Rule: REQ-FR-WEB-SESSION-3 — 队列变更

场景: 队列变更的 found 判定与落盘
  假设 `inbox` 投影不含该 id / 含该 id
  当 `agent#inbox-mutate`
  那么 不含答 `{accepted:false,found:false}` 且不入队；含则入队变更命令，loop 侧 edit/remove 提交 durable splice

场景: 队列变更的参数拒绝
  假设 edit 带非文本块 / 空白文本；action 为 steer
  当 `session/updateQueue`
  那么 依次 `session/attachment-invalid`（`QUEUE_EDIT_NON_TEXT`）、`gateway/bad-request`、`session/steer-unavailable`

场景: 非 pending 的 id 映射 not-found
  假设 `agent#inbox-mutate` 答 `found:false`
  当 `session/updateQueue`（remove）
  那么 `session/queue-item-not-found`

Rule: REQ-FR-WEB-SESSION-4 — 桌面探测面

场景: 桌面面如实不可用
  假设 fr 无 native 打开器
  当 `canOpenWorkspacePath`/`workspacePathApplications`/`openWorkspacePath`
  那么 依次答 `false`、`[]`、空路径 `gateway/bad-request` 否则 `gateway/internal`

Rule: REQ-FR-WEB-SESSION-5 — 聚合归属与隔离

场景: 非 session 命名空间与非导出方法
  假设 endpoint 为 `commands/list`；另一为 `session/bogus`
  当 聚合派发
  那么 前者交后续适配器（不认领）；后者 `gateway/invocation-unavailable`

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §8.1（session 19 方法）、§8.6（RPC 契约纪律）、§11.3（session 端点源码行号）、§12 W2
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/session-controller/src/{index,agent,list,history,commands,control,catalog,model-selection-projection}.ts、packages/api/gateway/src/index.ts
- 拆出于 REQ-FR-WEB 条款 5（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；`follow/control` stream 与 `attachment` multipart 归 W2-c，上传两路与事件桥另属切片
- confidence: high（dsh 源码逐函数锚定；fr domain 服务经既有 service 面组合）
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-SESSION-STREAM title="Web session stream 面（M5 W2-c1 切片模型）" tags=web,entry,rpc,session,stream source=doc/appendix-web-v3.md#8.1 -->
## Problem

Web 端的 session **stream** 面（附录 v3 §8.1 的 `follow`、§6.1 的 mux 逻辑流；dsh `api/session-controller/src/history.ts` 的 `SessionHistoryController.page/follow` 与 `api/agent` 的 `assistant-stream.ts`）。W2-b 已交付 16 个 unary 方法，W2-c 交付其余三条：`session.follow`（stream）、`session.control`（stream）、`session.attachment`（multipart）。本需求锁定 **W2-c1**：让 RPC 面在真实装配下第一次真正可达（描述符注册从未发生的功能洞）、为 mux 引入下行推送通道（现有协议是严格请求-应答，stream 帧无路可走）、并交付 `session.follow` 的 snapshot + durable 事件 + assistant-stream 三形帧。`session.control` 与 `session.attachment` 归 W2-c2。

## Requirements

- [REQ-FR-WEB-SESSION-STREAM-1] 描述符注册 MUST（附录 §6.2/§9.1 行 4；W2-a 条款 2 的实现缺口）：`fr-web-api` 在 attach 事件里、`grant('typertGateway','webApi')` 成功之后，经 `typertGateway#register-endpoint` 逐条注册它导出的每一个方法描述符（W2-b 的 16 个 unary + 本片的 `follow` stream），注册载荷的 `mode`/`parameters`（`wire`/`required`/`schema`）/`resources` 与各方法实际读取的 wire args 一致；任一注册失败即 attach 失败并写 stderr 诊断（dylib ABI 无拒绝文本通道）。注册必须真实发生：boot 之后网关描述符表非空，`POST /api/session/list` 抵达 `webApi#rpc-call` 而不是 `gateway/invocation-unavailable`。
- [REQ-FR-WEB-SESSION-STREAM-2] mux 下行推送 MUST（附录 §6.1 的缺口补全；载体持 socket 判例）：网关新增选择子 `typertGateway#mux-poll`——请求 `{streamIds:[string]}` 只含该 socket 打开过的 id，应答 `{downlinks:[frame], closed:[string]}`；`downlinks` 是这些流自上次 poll 以来所有待发下行帧按入队序拼接，`closed` 是已经服务端终止（`end`/`error` 已入队）的 id。网关为每个 live 逻辑流维护一条待发队列，`open` 一个 stream 端点时由该端点的首帧 pump 入队，`cancel`/settle 即丢弃队列，`mux-close` 即清空该 socket 全部流。载体 `fr-web` 在 mux 循环里：只要有 live 流就每 `POLL_TICK_MS`（16ms）poll 一次，每次收到上行帧之后也 poll 一次；无 live 流时退回心跳节拍（不改心跳语义）。写帧顺序与入队序一致；poll 应答不可解析即结束该 socket（诊断文本）。
- [REQ-FR-WEB-SESSION-STREAM-3] `session.follow` 帧流 MUST（附录 §8.1；dsh `history.ts` `follow` 逐函数）：`follow` 是 `mode=stream` 端点，wire args 为 `{address, maxMessages?, turnWindow?, assistantStream?}`；`address` 的 `kind` 为 `session` 时按 `sessionId`、`subagent` 时按 `childSessionId`（且 `parentSessionId` 必须与日志头 `parentSession` 一致，否则 `subagent/unauthorized`），会话缺失 → `session/not-found`（`subagent` 为 `subagent/not-found`）。首帧 `{type:'snapshot', header, cursor, records, hasMore, projections, assistantStream?}`：`cursor` 为日志最大 seq（空日志 `-1`），`records`/`hasMore` 与 `page` 同一分页函数同参计算，`projections` 为 `{asOfSeq, values}`（无投影时 `{asOfSeq:cursor, values:{}}`），`assistantStream` 仅在请求 `assistantStream:true` 时出现（`{revision, activeAttempt?}` 的折叠快照）。后续 durable 帧逐条 `{type:'event', event}`，seq 必须从 `cursor+1` 起连续，跳号即 `gateway/internal`（`session event stream skipped seq N`）；`assistantStream:true` 时额外下发 `{type:'assistant-stream', frame}` 无游标帧（`start.startedAfterSeq` = 该帧观测时的已提交 seq）。
- [REQ-FR-WEB-SESSION-STREAM-4] assistant-stream 折叠 MUST（dsh `assistant-stream.ts`）：网关 listen `agent/assistant-stream`（batch 载荷 `{sessionId, frames}`），按 dsh `SessionAssistantStreamAccumulator` 语义折叠为 per-session `{revision, activeAttempt?}`——`start` 且 `revision==1` 且当前 `revision!=0` 时先重置；`revision != current+1` 记为断代（清 `activeAttempt`、置 `dirty`、采纳新 `revision`）；连续 `start`/`chunk`/`end` 维护 attempt 的 `attemptId`/`startedAfterSeq`/`turn`/`step`/`nextIndex`/`stream`（`chunk.index != nextIndex` 即放弃 attempt）。`follow` 开流时以该折叠的快照作答 `snapshot.assistantStream`，此后只下发 `ordinal` 大于开流切点的帧（同一 attempt 既在基线里又重复下发属错误）。`agent/disposed` 等价事件（`session/disposed`）清除该 session 的折叠。
- [REQ-FR-WEB-SESSION-STREAM-5] 装配与线程纪律 MUST：`follow` 的 durable 事件源是网关 listen 的 `session/event`（载荷含 `sessionId` 与完整 `event`），网关按 map 投递给已打开的 followers；`session/created` 时若该 id 有 follower 且持久化已前进，按快照游标补投后缀事件（dsh `snapshotEvents(snapshotCursor+1)`）。网关与适配器仍无自有线程；载体只新增 poll 节拍，不新增线程。`fr-web-api` 的 descriptor 静态 inject 集合不变；新增的 `mux-poll` 选择子在 `fr-wire` 与网关本地常量之间有等值钉测。

## Scenarios

Rule: REQ-FR-WEB-SESSION-STREAM-1 — 描述符注册

场景: 真实 boot 后描述符表非空且 unary 可达
  假设 web profile 真装启动完成
  当 对 `POST /api/session/list` 走网关 `/api` 座位
  那么 不答 `gateway/invocation-unavailable`；适配器被调用（描述符已注册）

场景: 注册失败即 attach 失败
  假设 `register-endpoint` 拒绝第一个描述符（未知 wire kind）
  当 attach
  那么 attach 返回失败（stderr 有诊断），此后该端点调用答 `gateway/invocation-unavailable`

场景: follow 以 stream 模式注册
  假设 attach 完成
  当 用 unary 路径调用 `session/follow`
  那么 `gateway/signature-invalid`（描述符 mode=stream）

Rule: REQ-FR-WEB-SESSION-STREAM-2 — mux 下行推送

场景: 无待发帧时 poll 为空
  假设 一条已 open 的流且队列空
  当 `mux-poll`
  那么 `downlinks` 与 `closed` 均为空，socket 不断

场景: 首帧 pump 入队并在 poll 取回
  假设 open 一个 stream 端点，其首帧为 snapshot
  当 `mux-poll` 该 streamId
  那么 取回该 snapshot 帧一次；再次 poll 为空（不重复）

场景: 结束流进 closed 且不再取舍
  假设 一条流已入队 `end` 帧
  当 `mux-poll`
  那么 取回 `end` 帧且该 id 出现在 `closed`；此后该 id 的 poll 不再返回帧

场景: cancel 与 mux-close 丢弃队列
  假设 一条流入队了若干帧后分别收到 `cancel` 帧 / socket 的 `mux-close`
  当 poll
  那么 不再返回该流的帧

场景: 载体 poll 节拍与写序
  假设 载体 socket 打开一条 live 流，网关随后入队两帧
  当 载体读超时 tick
  那么 载体 poll 并按入队序写回两帧（无上行帧也能下行）

Rule: REQ-FR-WEB-SESSION-STREAM-3 — session.follow

场景: snapshot 首帧
  假设 日志有 3 条事件，最大 seq=2，请求 `maxMessages:50`
  当 `session/follow` open
  那么 首帧 `snapshot` 的 `cursor=2`、`records`/`hasMore` 与 `page(throughSeq=2)` 一致、`projections.asOfSeq` 为整数

场景: 后续 durable 帧 seq 连续
  假设 follower 打开后日志追加 seq=3、4
  当 网关投递
  那么 依次收到 `{type:'event',event.seq:3}`、`{type:'event',event.seq:4}`

场景: seq 跳号即内部错误
  假设 follower 期望 seq=3 却收到 seq=5
  当 网关校验
  那么 对该流答 `gateway/internal`（message 含 `skipped seq 3`）并终止该流

场景: 会话缺失与子代理归属
  假设 未知 sessionId；另一情形 address.kind=subagent 但 parentSessionId 不匹配
  当 `session/follow`
  那么 前者 `session/not-found`；后者 `subagent/unauthorized`

场景: assistant-stream 基线仅在 opt-in 时出现
  假设 折叠有 revision=2 的活动 attempt
  当 分别以 `assistantStream:false`（缺省）与 `true` open
  那么 前者 snapshot 无 `assistantStream` 键；后者带 `{revision:2, activeAttempt:{...}}`

场景: assistant-stream 后续帧按切点过滤
  假设 开流时折叠 revision=2，此后收到 ordinal 大于切点的 chunk 帧
  当 网关投递
  那么 只下发改帧（`{type:'assistant-stream', frame}`），不小于等于切点的重复帧不下发

Rule: REQ-FR-WEB-SESSION-STREAM-4 — assistant-stream 折叠

场景: 断代重置活动 attempt
  假设 折叠在 revision=5 有活动 attempt
  当 收到 `start` 且 revision=1
  那么 活动 attempt 清空，revision 归 1，后续 chunk 另起 attempt

场景: chunk 索引不连续放弃 attempt
  假设 活动 attempt 的 `nextIndex=2`
  当 收到 `chunk.index=4`
  那么 活动 attempt 清空（该 attempt 作废），revision 照常推进

场景: session/disposed 清除折叠
  假设 某 session 有折叠快照
  当 收到 `session/disposed`
  那么 该 session 的折叠被移除（后续 follow 的 snapshot 无 assistantStream 活动 attempt）

Rule: REQ-FR-WEB-SESSION-STREAM-5 — 装配与线程纪律

场景: 网关投递 durable 事件给 follower
  假设 一条 follower 打开且网关 listen 到该 session 的 `session/event`
  当 事件到达
  那么 该事件入该 follower 的待发队列（别的 session 的 follower 不受影响）

场景: session/created 补投后缀
  假设 follower 的快照游标为 2，随后该 id 的 `session/created` 携带 seq=3 的后缀
  当 网关处理
  那么 补投 seq=3 的事件（不跳过）

场景: mux-poll 选择子等值
  假设 fr-wire 的常量与网关本地常量
  当 比较
  那么 两者相等且 `mux-poll` 不与其他选择子冲突

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-GATEWAY

## Source Trace

- doc/appendix-web-v3.md §6.1（逻辑流）、§8.1（session 19 方法，follow/control 的 stream 形态）、§12 W2、§13 验收 1（浏览器流式渲染）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/session-controller/src/{history,assistant-stream,types}.ts、packages/api/gateway/src/stream-server.ts、packages/api/agent/src/assistant-stream.ts
- 拆出于 REQ-FR-WEB-SESSION 条款 5 的后续切片（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；`control`/`attachment` 归 W2-c2
- 描述符注册缺口：W2-a 条款 2 已定「适配器在 attach 后逐条注册」，但实现与测试均未落地——本片补实现、补真装配探点
- confidence: high（dsh 源码逐函数锚定；mux-poll 为跨 FFI 不可推送事实下的载体拉取设计，语义与 dsh async iterator 等价）
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-SESSION-CONTROL title="Web session control/attachment 面（M5 W2-c2 切片模型）" tags=web,entry,rpc,session,stream,multipart source=doc/appendix-web-v3.md#8.1 -->
## Problem

Web 端 session 面的最后两个端点：`session.control`（stream：全宿主 live 投影基线 + 逐条替换帧）与 `session.attachment`（unary + multipart 二进制投影：读**已入会话日志**的图片）。W2-c1 已交付描述符注册、mux 下行推送与 `session.follow`；本需求收口 W2-c2，把 `control` 接到现无变化通知的投影服务上，把 `attachment` 接到现无读面的日志引用校验上。两者都不是新业务：`control` 组合既有 `session-projections` 与 `session-persistence`，`attachment` 组合既有 `session-persistence` 日志读与 `attachments#read-image`；fr 侧不重建会话或附件语义。

## Requirements

- [REQ-FR-WEB-SESSION-CONTROL-1] `control` baseline 帧 MUST（附录 §8.1；dsh `SessionControlController.baseline` + `projectionBaseline` 逐函数）：`control` 注册为 `mode=stream`，wire args 为空；开流首帧恒为且仅为一条 `{type:'baseline', value:{projections}}`，其中 `projections` 是每个**当前可见会话** `sessionId → {asOfSeq, values}` 的块，`asOfSeq` 为该会话投影快照的水位、`values` 为投影键值；非 owner 按 `remoteAccess.allows({kind:'session', id})` 逐会话过滤（owner 全量）；无任何可见会话时 `projections` 为 `{}`（不省 baseline 帧）。
- [REQ-FR-WEB-SESSION-CONTROL-2] `control` projection 替换帧 MUST（dsh `sessionProjections.onChanged` 广播 + `SessionProjectionUpdate`）：投影服务每次发布一个投影键的新值即向所有打开中的 control 流广播一条 `{type:'projection', sessionId, key, value, seq}`（`seq` 为发布水位）；帧是**替换**语义而非增量（消费方按 `(sessionId,key)` 覆盖）；非 owner 逐帧按 `allows({kind:'session', id})` 过滤，被拒帧静默不下发（不可下发占位帧）；多个 control 流各自收到同一批帧；流结束（客户端取消、mux-close、服务卸载）即停止入队且丢弃未发队列。
- [REQ-FR-WEB-SESSION-CONTROL-3] 投影变化 emit 载体 MUST：`session-projections` 当前不发布任何变化通知（`METHOD_UPDATE` 只回执）；必须新增一条变化发射面（事件名与载荷形 `{sessionId, key, value, seq}`，绑定 `fr-wire` 常量并以等值钉测对齐网关本地常量），在每次成功发布投影值之后 emit；发射失败 MUST NOT 回滚已发布的投影值（投影是权威态，事件是通知）；无监听者时 emit 为无操作且不报错。
- [REQ-FR-WEB-SESSION-CONTROL-4] `session.attachment` 引用校验 MUST（dsh `commands.attachment` + `referencedImage` + `imageInEvent`）：wire args 为 `{sessionId, attachmentId}`；先读该会话日志（缺失 → `session/not-found` 携带 `sessionId`；读失败 → `gateway/internal` 且 message 形 `attachment authorization unavailable for session "<id>": <cause>`）；再在**已入日志的**事件中查找引用该 `attachmentId` 的图片块；未找到 → `session/attachment-invalid`（message `Image is not referenced by this session.`、details `{reason:'ATTACHMENT_NOT_REFERENCED'}`）。上传端点返回的 staged receipt MUST NOT 充当本端点的授权凭据（本端点只认日志引用）。
- [REQ-FR-WEB-SESSION-CONTROL-5] `session.attachment` 读取与投影 MUST：引用成立后经 `attachments#read-image` 读取并校验存储完整性，应答 `{attachment:<ref>, data:<canonical base64>}`；读取失败为 AttachmentError 时 → `session/attachment-invalid`（details `{reason:<该错误码>}`），其余 → `gateway/internal`（message `Unable to read image attachment.`）；结果按 §8.6 multipart 二进制投影对客户端可见（`data` 为 base64 文本，`attachment` 保留 ref 元数据）；本端点不写日志、不改投影、不落盘。

## Scenarios

Rule: REQ-FR-WEB-SESSION-CONTROL-1 — control baseline

场景: baseline 为开流第一帧且每条流各一份
  假设 两个会话有投影快照，打开两条 control 流
  当 两条流各自读取首帧
  那么 每条流的首帧都是 `{type:'baseline'}`，`projections` 含这两个会话的 `{asOfSeq,values}`

场景: 无可见会话时 baseline 仍在但块为空
  假设 宿主没有任何可见会话
  当 打开 control 流
  那么 首帧为 `{type:'baseline', value:{projections:{}}}`（帧不省略）

场景: 非 owner 的 baseline 按会话过滤
  假设 非 owner 只被允许会话 A，宿主有 A 与 B
  当 打开 control 流
  那么 baseline 的 `projections` 只含 A，不含 B

Rule: REQ-FR-WEB-SESSION-CONTROL-2 — projection 替换帧

场景: 投影发布即广播替换帧
  假设 control 流打开，会话 A 的 `plan` 投影由旧值更新为新值、水位 seq=7
  当 投影服务发布
  那么 流收到 `{type:'projection', sessionId:A, key:'plan', value:<新值>, seq:7}`

场景: 被拒会话的帧不下发
  假设 非 owner 的 control 流，投影在未授权会话 B 上变化
  当 广播
  那么 该流不收到 B 的帧（无占位帧）

场景: 流结束后不再入队
  假设 一条 control 流被客户端取消
  当 之后投影继续发布
  那么 该流不再收到任何帧且不报错

Rule: REQ-FR-WEB-SESSION-CONTROL-3 — 投影变化 emit 载体

场景: 成功发布后 emit 变化
  假设 投影服务在会话 A 上发布键 `k` 的值 v、水位 3
  当 发布成功
  那么 变化事件载荷为 `{sessionId:A, key:'k', value:v, seq:3}`

场景: emit 失败不回滚已发布值
  假设 变化事件的监听者处理失败
  当 发布投影
  那么 投影值仍为已发布的新值（查询得到 v），发布不因通知失败而失败

场景: 无监听者时 emit 无操作
  假设 没有任何 control 流或其它监听者
  当 发布投影
  那么 发布成功且无错误（emit 为无操作）

Rule: REQ-FR-WEB-SESSION-CONTROL-4 — attachment 引用校验

场景: 已入日志的图片可读
  假设 会话日志的某事件引用了图片 attachmentId=X 且存储完好
  当 `session/attachment {sessionId, attachmentId:X}`
  那么 应答含 `attachment` 与该图片的 base64 `data`

场景: 未引用的附件被拒
  假设 会话日志未引用 attachmentId=Y（或 Y 只存在于上传 staged receipt）
  当 `session/attachment {sessionId, attachmentId:Y}`
  那么 `session/attachment-invalid`，details.reason 为 `ATTACHMENT_NOT_REFERENCED`

场景: 会话缺失
  假设 请求的 sessionId 不存在
  当 `session/attachment`
  那么 `session/not-found`，details 含该 sessionId

Rule: REQ-FR-WEB-SESSION-CONTROL-5 — attachment 读取与投影

场景: 读取失败映射为附件无效
  假设 引用成立但存储读取报 AttachmentError（如校验和不符）
  当 `session/attachment`
  那么 `session/attachment-invalid`，details.reason 为该附件错误码

场景: 非附件错误映射为内部错误
  假设 引用成立但读取路径抛出非 AttachmentError
  当 `session/attachment`
  那么 `gateway/internal`，message 为 `Unable to read image attachment.`，不回显宿主路径

场景: 本端点无写副作用
  假设 会话日志与投影在调用前后的内容
  当 一次成功的 `session/attachment`
  那么 日志行数与投影值不变（只读）

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-GATEWAY
- REQ-FR-WEB-SESSION-STREAM
- REQ-FR-SESSION-PROJECTIONS

## Source Trace

- doc/appendix-web-v3.md §8.1（session 19 方法：`control` stream 与 `attachment` 读已入日志图片）、§8.6（multipart 二进制投影）、§11.3（端点表两行）、§12 W2
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/session-controller/src/{control,commands,index,types}.ts（`SessionControlController`、`baseline`/`projectionBaseline`/`broadcast`、`attachment`、`referencedImage`/`imageInEvent`、`SessionControlFrame`/`SessionProjectionUpdate`）
- 拆出于 REQ-FR-WEB-SESSION 条款 5 的后续切片（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；`follow` 归 W2-c1 已交付
- 投影变化 emit 为 fr 侧缺口（`session-projections` 现无任何 changed 通知）；`attachments#read-image` 已存在（fr-wire `METHOD_READ_IMAGE`=6）
- confidence: high（dsh 源码逐函数锚定；emit 面按 fr 插件事件模型落地，语义与 dsh `onChanged` 等价）
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-EVENTS title="Web $events 转发事件桥与 answerer 转发（M5 W2-d 切片模型）" tags=web,entry,events,waterfall,rpc source=doc/appendix-web-v3.md#6.4 -->
## Problem

Web 端的跨宿主通知面：`$events` 逻辑流把宿主通知（`emit`）与作用域请求（`waterfall`）下发给浏览器，浏览器用 `$events/result` 回执。W1-c 已交付网关的 `$events` 帧协议、`EventHub`、`interactions` 门与结果校验，但**下发与回执两侧仍是存根**：`open_events` 把每个 generation 的 peer 硬编码为常量、把 `answers` 恒置 true（非 owner 也能收 waterfall）；`$events/result` 的 peer 恒为常量、owner/interactions 由客户端 payload 自报；`broadcast_event` 用恒拒的占位决策器且任何非 `global` 资源即判无效；`/api` 座位也还没有认领 `$events/result`（dsh `claimsEndpoint` 对它特判）。同时 `fr-web-api` 侧没有任何事件源：没有 register-events、没有白名单 listen、也没有 `api-session/*` 发射。本需求收口 W2-d，把两端接成真实链路：网关按真实 Peer 身份开门与回执、按真实策略过滤广播；`fr-web-api` 注册事件源、按 dsh 唯一白名单转发 28 条、并作为 approval/user-questions 的 answerer 把请求经 waterfall 下发、有界等待浏览器回执。

## Requirements

- [REQ-FR-WEB-EVENTS-1] `$events` 开流身份 MUST（附录 §6.1；dsh `openRemoteEvents`）：`$events` 的 open 必须读**载体外层帧**注入的 admitted Peer（`FramePayload.peer`），绝不读浏览器内层 payload（客户端可伪造内层 `peer`）；缺失外层 peer → 拒绝（`gateway/peer-disposed`，与 unary 座位、stream open 同一 fail-closed 规则），绝不当 owner；`interactions != answer` → `gateway/interactions-forbidden`；payload 必须恰为 `{args:{}}`，否则 `gateway/arguments-invalid`；事件源未注册 → `gateway/service-unavailable`。开流首帧恒为 `{type:'ready',clientId,host:{home}}` 先于任何事件；`clientId` 非空且唯一。

- [REQ-FR-WEB-EVENTS-2] waterfall 只发给 owner generation MUST（dsh `answers = peer.principal.kind === 'owner'`）：一条 generation 的 `answers` 由**开流 peer 的 principal** 决定，owner 为 true、非 owner 为 false；`start-waterfall` 只把 waterfall 帧投给 `answers=true` 的 generation，非 owner generation 永远收不到 waterfall（它只能收受 access 过滤的 emit）；`hasLiveClient` 只计 `answers=true` 的 generation（非 owner 广播流、裸 WS、已取消的流都不计）。

- [REQ-FR-WEB-EVENTS-3] `$events/result` 回执身份 MUST（附录 §6.1；dsh `dispatchRpc` 的 `$events/result` 特判）：`$events/result` 是 `/api` 座位认领的一个端点（它无描述符，须由座位特判，不等同普通 RPC）；回执的 Peer 取自**该 `/api` 请求携带的 admitted Peer**，绝不取 payload 自报字段；校验顺序逐条对齐 dsh：Peer 存在（缺失 → `gateway/peer-disposed`）→ `interactions==answer`（否则 `gateway/interactions-forbidden`）→ principal 必须为 owner（否则 `gateway/invocation-unavailable`，"only owner Peers answer forwarded Remote events"）→ 结果文档 `{clientId,eventId,outcome}` 逐字校验（`outcome` 为 `next` / `result`{可带 value} / `rejected`{error:{name,message,code?,details?}}，非法 → 输入无效）→ `clientId` 必须对应一条活动 generation（否则无此目标）→ 该 generation 的 peer 必须就是回执 Peer（否则 `gateway/interactions-forbidden`，"Remote event result belongs to another Peer"）；通过后按 `EventResult` 结算：`result`/`rejected` 立即结算，`next` 仅委派该 generation（无其它持有者时结算），向仍在持有该事件的其它 generation 广播 `cancel`。

- [REQ-FR-WEB-EVENTS-4] 广播按真实 access 过滤 MUST（附录 §6.4/§7；dsh `broadcastRemoteEvent`）：`broadcast-event` 接到适配器的 `{event,args,resources?}`；owner generation 全收；对非 owner generation，事件的资源由**该事件白名单条目声明的 resources reader** 解析（`session` 读会话 identity、无声明为 `global`），经真实 `remoteAccess#decide` 以动作名 `event:<name>` 整帧决策——允许则收整帧、拒绝或资源无效则对该 generation 丢弃（payload 永不修剪、绝不发占位帧）；解析或决策失败 MUST fail-closed 丢弃（不发、不广播全场）。无任何 answering generation 时广播为无操作且不报错。

- [REQ-FR-WEB-EVENTS-5] 事件源注册与白名单转发 MUST（dsh `apply` + `API_REMOTE_FORWARDED_EVENTS`）：`fr-web-api` 在装配期向网关注册事件源（`register-events`，携带宿主 home）、监听 dsh 唯一白名单（`packages/api/remotes/src/remote-events.ts`，28 条 = 2 waterfall + 26 emit）中的 **live 条目**，并把每次宿主 emit 转发为 `broadcast-event`；白名单条目分三类——live（转发，`commands/change`/`credentials/record-updated`/`credentials/reference-updated`/`goal/activation-changed` 等既有发射面）、fr 新发射（`api-session/added|removed|status|error|activity` 五条由本片在 `fr-web-api` 新发射、`settings/document-updated`/`schedule/changed`/`llm/adapters-updated` 等归后续切片）、死源/排除（`cordis/*`、`plugin-manager/*`、`plugin-market/changed`、`deepseek-account/*`、`agent-preset/selected`、`permission-presets/catalog-changed` 等）不监听、不转发、不写入客户端类型；白名单条目集合与资源声明 MUST 以 `fr-wire` 常量表承载，并以等值钉测对齐 dsh 真源。

- [REQ-FR-WEB-EVENTS-6] `api-session/*` 五条发射 MUST（dsh `session-controller/src/index.ts`）：`fr-web-api` 必须新发射五条带 `session` 资源的事件，载荷逐字对齐 dsh（`api-session/added` = 会话 summary；`api-session/removed` = `sessionId`；`api-session/status` = `(sessionId, running: bool)`；`api-session/error` = `(sessionId, message)`；`api-session/activity` = `(sessionId, updatedAt)`），触发面挂既有内核事件（`session/created`→added、`session/disposed`→removed、`agent/status`→status、`agent/error`→error、`session/event` 的 user 消息→activity），不得自造第二套会话状态源；发射失败 MUST NOT 影响内核事件的生产方（通知而非权威）。

- [REQ-FR-WEB-EVENTS-7] approval / user-questions answerer 转发 MUST（附录 §11.8；dsh `forwardWaterfall`）：`fr-web-api` 注册为 `approval` 与 `user-questions` 的 answerer（D31 grant 后经 `METHOD_REGISTER_ANSWERER` 注册端点）；收到 answerer 请求即向网关发起一条 `approval/request` / `user-questions/request` 的 `waterfall`（携带 agentId 与 wire-safe request），**有界等待**浏览器经 `$events/result` 回执：存活闸（teardown 立即 fail-closed）→ 短切片轮询 → 总预算兜底，全部非应答出口（stop/预算/断连）回 fail-closed delegate（审批 `{"answer":"delegate"}`、提问 `{"delegate":true}`）并写一行 stderr 说明出口；预算可注入（默认生产上限，钉测注入短预算）；等待期间 MUST NOT 持有网关锁或任何 dougong per-instance 锁（避免 `reentrancy_cycle`）；回执 `result` 解出答案词、`next`/`rejected`/断连按 fail-closed delegate；迟到回执（等待方已离开）不得静默丢弃。`userQuestions.answer`（unary）与 `attachWait`（stream）continued 路径归余量切片。

## Scenarios

Rule: REQ-FR-WEB-EVENTS-1 — $events 开流身份

场景: 开流使用载体 peer 而非内层声明
  假设 载体在外层帧注入 peer={principal:'owner'}，浏览器内层 payload 伪造 peer={principal:'other'}
  当 打开 $events
  那么 generation 的 peer 取外层 owner，ready 帧正常返回

场景: 缺失 peer 的开流 fail-closed
  假设 载体未在帧中注入 peer
  当 打开 $events
  那么 拒绝为 `gateway/peer-disposed`，绝不当作 owner

场景: interactions 非 answer 被拒
  假设 外层 peer 的 interactions 为 none
  当 打开 $events
  那么 `gateway/interactions-forbidden`

场景: 非空 payload 被拒
  假设 开流 payload 为 `{args:{x:1}}`
  当 打开 $events
  那么 `gateway/arguments-invalid`

Rule: REQ-FR-WEB-EVENTS-2 — waterfall 只发给 owner

场景: 非 owner generation 不收 waterfall
  假设 一个非 owner generation 与一个 owner generation 同时打开
  当 宿主发起一条 approval/request waterfall
  那么 只有 owner generation 收到 waterfall 帧

场景: hasLiveClient 只计 answering 的 owner 流
  假设 仅一个非 owner generation 打开
  当 查询 has-live-client
  那么 结果为 false；owner generation 打开后为 true

Rule: REQ-FR-WEB-EVENTS-3 — $events/result 回执身份

场景: 非 owner 回执被拒
  假设 一条非 owner generation 已打开
  当 该 Peer 发 $events/result
  那么 `gateway/invocation-unavailable`（only owner Peers answer）

场景: 异 Peer 回执被拒
  假设 generation 由 Peer A 打开，Peer B 发同一 clientId 的回执
  当 处理 $events/result
  那么 `gateway/interactions-forbidden`（belongs to another Peer）

场景: 同 Peer owner 回执结算
  假设 owner generation 收到一条 waterfall，同 Peer 回执 outcome=result
  当 处理 $events/result
  那么 事件结算、其它持有该事件的 generation 收到 cancel

场景: next 委派且无其它持有者时结算
  假设 只有一条 generation 持有该 waterfall
  当 它回执 outcome=next
  那么 该事件结算（cancel 回到该 generation）

Rule: REQ-FR-WEB-EVENTS-4 — 广播 access 过滤

场景: owner 全收
  假设 owner generation 打开
  当 广播一条带 session 资源的事件
  那么 owner generation 收到整帧

场景: 非 owner 被拒则丢弃
  假设 非 owner generation 未被允许某会话，广播该会话资源的事件
  当 广播
  那么 该 generation 不收该帧（无占位帧、payload 不修剪）

场景: 决策失败 fail-closed
  假设 remoteAccess 决策返回错误
  当 广播到非 owner generation
  那么 该 generation 不收该帧，owner 仍收

Rule: REQ-FR-WEB-EVENTS-5 — 白名单转发

场景: live 条目转发为 broadcast
  假设 宿主 emit `commands/change`
  当 事件源收到
  那么 fr-web-api 向网关发一条 `commands/change` 的 broadcast-event

场景: 死源条目不转发
  假设 宿主有 `cordis/request-run` 之类死源事件
  当 检查事件源监听集合
  那么 该类事件不被监听、不转发

Rule: REQ-FR-WEB-EVENTS-6 — api-session 五条发射

场景: 会话创建发射 added
  假设 内核发出 `session/created`
  当 fr-web-api 处理
  那么 发射 `api-session/added` 携带会话 summary

场景: 状态翻转发射 status
  假设 内核发出 `agent/status` status=running
  当 fr-web-api 处理
  那么 发射 `api-session/status` 载荷为 (sessionId, true)

Rule: REQ-FR-WEB-EVENTS-7 — answerer 转发

场景: 审批请求经 waterfall 下发并有界等待
  假设 一条 approval answerer 请求到达、浏览器 owner generation 打开
  当 转发
  那么 网关产出 approval/request waterfall，等待浏览器回执后以答案词应答

场景: 非应答出口 fail-closed delegate
  假设 预算耗尽或 teardown 发生时仍无回执
  当 转发等待结束
  那么 审批回 `delegate`（提问回 `delegate`），并写一行 stderr 说明出口

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-GATEWAY
- REQ-FR-WEB-REMOTE-ACCESS
- REQ-FR-WEB-SESSION

## Source Trace

- doc/appendix-web-v3.md §6.1（$events 逻辑流、ready/emit/waterfall/cancel、$events/result 校验）、§6.4（remote-events 白名单 28 条）、§7（event:<name> 动作名、整帧决策、拒则丢弃）、§11.8（白名单逐条 fr 提供方审计）、§12 W2
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/gateway/src/{index.ts,stream-protocol.ts,client/remote-events.ts}（openRemoteEvents、broadcastRemoteEvent、dispatchRpc 的 $events/result 特判、deliverRemoteEvent、receiveRemoteEventResult）、packages/api/remotes/src/{remote-events.ts,index.ts}（API_REMOTE_FORWARDED_EVENTS、remoteEventSource、forwardWaterfall）、packages/api/session-controller/src/index.ts（api-session/* 五条发射触发面）
- 拆出于 REQ-FR-WEB-GATEWAY 的 W1-c 存根后续（2026-11-23 逐切片需求模型；见 doc/coverage-audit.md §九）；W1-c 已交付帧协议与 EventHub，网关身份/策略接线归本片
- fr 侧缺口：网关 open/result/broadcast 三处存根（硬编码 peer、恒拒决策器、资源恒无效）；fr-web-api 无 interaction 模块、无事件源、无 api-session 发射
- confidence: high（dsh 源码逐函数锚定；answerer 有界等待形状沿用 PRD 19.2 条 58 既定三件套）
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-FRONTEND title="Web 前端工程（M5 W1-e-1 切片模型）" tags=web,entry,frontend,build source=doc/appendix-web-v3.md#10 -->
## Problem

M5 Web 入口需要一个真实可构建的前端工程（附录 v3 §10、W1-e-1）：`web/`（workspace 顶层）React 18 + Vite 6 + TypeScript，产物 `web/dist`，生产入口由 `FR_WEB_DIST` 指向 dist 供 fr-web 静态面服务（W1-a 已实现 `DistConfig::from_index`）。组件真源=静态样本页 `doc/appendix-web-sample/`（2026-11-22 裁决③：DOM/令牌/几何逐值转写，样本不得引入 dsh 没有的交互语义，实现不得偏离样本几何与令牌——几何/令牌对齐由每片 code-review 人工对照，2026-11-24 用户裁决）。构建走独立 `scripts/check-web.sh`（node/pnpm 是 web 门禁的显式前置，不进 Rust check.sh、不成全仓硬依赖——2026-11-24 用户裁决维持）。版本基底与配置形状逐字取自 dsh `apps/web`（检出 687f282e：vite ^6.4.3、vitest ^4.1.11、typescript ^^6.0.3、react ^18.2.0、@vitejs/plugin-react ^4.7.0、`base:'./'`、`target:'es2022'`、`dedupe:['react','react-dom']`）。样本页五件令牌 CSS（tokens/dsh-base/dsh-elevation-font/dsh-scrollbar/dsh-corner-shape/dsh-focus）逐字复制进工程。

## Requirements

- [REQ-FR-WEB-FRONTEND-1] 工程形态 MUST（附录 §10；dsh apps/web）：`web/` 为 npm 单工程（`package.json` `type:module`、scripts `build=vite build`/`test=vitest run`/`typecheck=tsc --noEmit`），devDependencies 含 react ^18.2.0、react-dom ^18.2.0、@vitejs/plugin-react ^4.7.0、vite ^6.4.3、vitest ^4.1.11、typescript ^6.0.3；`vite.config.ts` `base:'./'`（相对资产 URL，fr-web 静态面按原样服务）、`build.target:'es2022'`、`resolve.dedupe:['react','react-dom']`；`index.html` 结构对齐 dsh 形状（`<div id="root">` + `/src/main.ts` module 入口），标题为 Fly Rafter。
- [REQ-FR-WEB-FRONTEND-2] 样本真源落位 MUST（附录 §10；裁决③）：`doc/appendix-web-sample/` 的 tokens.css/dsh-base.css/dsh-elevation-font.css/dsh-scrollbar.css/dsh-corner-shape.css/dsh-focus.css 六件逐字复制到 `web/src/styles/`；theme.css（壳层装配）与样本一致地装配令牌；`web/src/main.ts` 挂载 `#root`（对齐 dsh apps/web/src/main.ts 的入口形状，fr 侧无 desktop boot 臂——SRC dev-fallback/desktop 死臂不移植）。
- [REQ-FR-WEB-FRONTEND-3] 独立构建门 MUST（附录 §10；2026-11-24 用户裁决）：`scripts/check-web.sh` 在 `web/` 依次跑 `npm install --no-audit --no-fund`（幂等）、`npm run typecheck`（tsc --noEmit 零错误）、`npm run test`（vitest run 零失败）、`npm run build`（vite build 零警告产出 `web/dist/index.html`）；脚本缺席 node/npm 时给出明确安装指引并以非零退出（不在 Rust check.sh 中调用）；`.gitignore` 增 `web/node_modules/` 与 `web/dist/`。
- [REQ-FR-WEB-FRONTEND-4] FR_WEB_DIST 前置对接 MUST（附录 §10；fr-web W1-a 既有）：`FR_WEB_DIST` 指向 `web/dist` 时静态面服务 index 与资产（index 过认证、其余资产公开——既有钉测面不回退）；`cargo test -p fr-web` 全绿不受 web/ 引入影响（四关保持纯 Rust，node 永不进 cargo test——2026-11-24 用户裁决）。

## Scenarios

Rule: REQ-FR-WEB-FRONTEND-1 — 工程形态与版本基底

场景: npm 门四步全绿
  假设 web/ 工程就绪且 node/npm 可用
  当 scripts/check-web.sh 运行
  那么 typecheck 零错误、vitest 零失败、vite build 产出 dist/index.html，任一步失败脚本以非零退出

场景: 版本与配置逐字对齐 dsh
  假设 dsh apps/web/package.json 与 vite.config.ts（检出 687f282e）
  当 对照 web/package.json 与 web/vite.config.ts
  那么 vite/vitest/typescript/react/plugin-react 主版本与 dsh 一致；base='.'/target='es2022'/dedupe 三项配置同形

Rule: REQ-FR-WEB-FRONTEND-2 — 样本令牌真源

场景: 六件令牌 CSS 逐字
  假设 doc/appendix-web-sample/ 六件令牌 CSS 为真源
  当 与 web/src/styles/ 对应文件比对
  那么 字节一致（diff 为空）；theme.css 壳层职责与样本一致

场景: 入口挂载形状
  假设 index.html 含 `<div id="root">`
  当 main.ts 执行
  那么 React 根挂载到 #root，样本页令牌样式随入口导入生效

Rule: REQ-FR-WEB-FRONTEND-3 — 独立门边界

场景: 缺 node 时明确拒绝
  假设 PATH 无 node 或 npm
  当 scripts/check-web.sh 运行
  那么 打印安装指引并以非零退出，不产生半成品 dist

场景: 四关不依赖 node
  假设 环境 PATH 无 node
  当 cargo test -p fr-web 与全量四关运行
  那么 全绿（web 门不折进 Rust 四关；fr-web 静态面钉测不读 web/）

Rule: REQ-FR-WEB-FRONTEND-4 — FR_WEB_DIST 对接

场景: dist 被静态面服务
  假设 FR_WEB_DIST=web/dist 且 listener 已绑端口
  当 GET /（过认证）与 GET /assets/<chunk>.js
  那么 index 返回 200 且含 base href 与注入行；资产按 MIME 白名单返回

## Dependencies

- REQ-FR-WEB-ASSEMBLY
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#10: 前端工程、样本真源、传输客户端、check-web.sh 独立门
- doc/appendix-web-sample/: 组件真源（裁决③⑦）；README 六件令牌 CSS 逐字副本清单
- dsh 检出 687f282e: apps/web/package.json、apps/web/vite.config.ts、apps/web/index.html、apps/web/src/main.ts
- 2026-11-24 用户裁决: 前端合约验证面不建桥（spec 绑 Rust 面，TS 逻辑由 check-web.sh 承担）；几何/令牌对齐由 code-review 人工对照
- confidence: high（工程三件逐字基底；门禁形状=既有 check.sh 判例的 web 侧镜像）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-TRANSPORT title="Web 传输客户端（M5 W1-e-2 切片模型）" tags=web,entry,frontend,transport,ws,rpc source=doc/appendix-web-v3.md#10 -->
## Problem

浏览器侧需要与 fr 后端五缝（`/api` unary、`/api/remote.mux` mux、`/connect` token exchange）逐字对齐 dsh 的传输客户端（附录 v3 §10；dsh 真源四件：`packages/client/connection/src/client/rpc.ts` 的 fetch RPC 信封与响应校验、`client/connection.ts` 的 Connection generation 恢复梯、`api/gateway/src/client/stream-client.ts` 的 mux 逻辑流复用、`client/remote-events.ts` 的 `$events` generation source）。恢复梯数值是需求面的硬约束：500ms→1s→2s→4s→8s→10s 封顶持续、50–100% jitter、ready warn 3s 不取消、timeout 15s abort、`$events` 是唯一 generation 源、ended/错误/非 ready 开场/畸形帧任一 → generation 失效重连。fr 侧 web/ 是单工程不移植 cordis Context/typert，行为逐值对齐、结构按单工程重造。

## Requirements

- [REQ-FR-WEB-TRANSPORT-1] fetch RPC MUST（dsh rpc.ts 逐行为）：`POST api/<namespace>/<method>`（信封 `{type:'client-request',rpcId:<uuid>,method,payload:{args}}`，content-type application/json，`signal` 直传 fetch）；非 2xx → `transport failure for <channel>/<endpoint>: HTTP <status>`（carrier error）；multipart/form-data 应答按 dsh `parseBinaryResponse` 解析（顶层 `metadata` 信封 + `attachments[]` 按 `path` 逐段回填 bytes，未知字段/非 Blob part/placeholder 非 null → TypeError）；JSON 应答校验 `{type:'server-response',rpcId,result:{ok,value}|{ok:false,error:{code,message,details}}}`（type/rpcId/result 形不合法 → TypeError；rpcId 不匹配 → `rpcId mismatch for <endpoint>`）；endpoint 段校验（空/`.`/`..`/非法字符 → `invalid RPC target`）。
- [REQ-FR-WEB-TRANSPORT-2] mux 逻辑流 MUST（dsh stream-client.ts 逐行为）：单一物理 WebSocket（`/api/remote.mux`，https→wss），多逻辑流复用（`open{streamId,endpoint,payload}` / `item{streamId,value?}` / `end{streamId}` / `cancel{streamId}`）；服务端帧经流 inbox 分发（unknown streamId 静默丢弃、terminal 帧即停 uplink pump）；畸形下行帧（非文本/非 JSON/键集不符）→ 物理载体失败：fail 全部活跃流 + 关 socket 4002 `invalid Remote stream frame` → generation 失效重连；流终止未 terminal 时发 `cancel`；消费方 abort → inbox.fail 并停 pump。
- [REQ-FR-WEB-TRANSPORT-3] 恢复梯 MUST（dsh connection.ts 逐值）：`backoffCap(attempt)=min(10000, 500*2^max(0,attempt-1))`、`delay=cap/2+random()*cap/2`（50–100%）；ready warn 3s（只 console.warn 不取消）；ready timeout 15s（generation 取消重连）；generation 源 settle（ended）即进入下一 attempt；attempt 在 ready 后归零；手动 reconnect/reset 置 attempt=0 立即重试；sink 异常隔离（回调抛错只记日志不杀循环）。
- [REQ-FR-WEB-TRANSPORT-4] `$events` 唯一 generation 源 MUST（dsh remote-events.ts 逐行为）：`open('$events',{args:{}},signal)` 为唯一注册的 generation source；首帧必须 ready（`{type:'ready',clientId,host:{home}}` 键集精确，否则 generation 失败重连）；emit 帧 → 分发订阅回调（含 listener 异常隔离）；waterfall 帧 → 交付 UI 审批/提问组件并经 `connection.rpc.call('/api','$events/result',{args:{clientId,eventId,outcome}})` 应答（outcome `{kind:'next'}|{kind:'result',value?}|{kind:'rejected',error}`）；cancel 帧 → abort 对应 eventId 的在途交付；generation 信号 abort → 全部在途交付 abort、任务排空后 settle（进入重连）。
- [REQ-FR-WEB-TRANSPORT-5] 协议事实锚共享 MUST（2026-11-24 用户裁决：前端合约验证面=spec 绑 Rust 面）：`web/test-fixtures/` 落帧样本与恢复梯数值表（JSON），`web/src/transport/` vitest 与 Rust 侧钉测（`crates/fr/tests/web_frontend_contract.rs` 或就近 crate）共读同一文件——恢复梯 6 档 cap 值、mux 四上行/三下行帧样本、$events 三类帧样本、unary 信封样本在两侧断言同值；TS 行为测试（vitest，fake WebSocket/fake fetch）由 scripts/check-web.sh 承担，不进 agent-spec lifecycle。

## Scenarios

Rule: REQ-FR-WEB-TRANSPORT-1 — fetch RPC

场景: 信封与 rpcId 校验
  假设 fake fetch 返回 `{type:'server-response',rpcId:<其他 id>,result:{ok:true,value:1}}` 与合法回显两种
  当 `call('/api','session/list',{args:{}})`
  那么 rpcId 不匹配抛 `rpcId mismatch for session/list`；合法回显返回 `{ok:true,value}`；请求体信封四键精确且 method 等于 endpoint

场景: 非法目标与传输失败
  假设 endpoint 含 `..` 段；fake fetch 返回 HTTP 503 与 content-type multipart 两种
  当 call 时
  那么 `..` 抛 `invalid RPC target`；503 抛 `transport failure for /api/...: HTTP 503`；multipart 按 attachments path 回填（placeholder 非 null → TypeError）

Rule: REQ-FR-WEB-TRANSPORT-2 — mux 逻辑流

场景: 多流复用与 cancel
  假设 fake WebSocket；两个 open 后一个收到 end
  当 消费两个流
  那么 同一物理 socket 两流各自收帧；end 后该流泵停且 wire 上出现 cancel（若未自然终止）；消费方 abort 立即 inbox.fail

场景: 畸形帧物理失败
  假设 服务端推送非 JSON 文本
  当 帧到达
  那么 全部活跃流 fail、socket 以 4002 关闭、generation 失效（重连由恢复梯接管）；unknown streamId 的合法帧静默丢弃

Rule: REQ-FR-WEB-TRANSPORT-3 — 恢复梯

场景: 退避表与 jitter 边界
  假设 attempt=1..7
  当 计算 backoff
  那么 cap 依次 500/1000/2000/4000/8000/10000/10000（ms），delay 落 [cap/2, cap)；fixture 数值表与 Rust 侧同值

场景: warn 不取消、timeout 取消
  假设 ready 3.1s 到与 15s 不到两种
  当 等待 ready
  那么 3.1s 场景 warn 后正常 ready（generation 存活）；15s 场景 generation 被 abort 进入重连；ready 后 attempt 归零

Rule: REQ-FR-WEB-TRANSPORT-4 — $events generation

场景: ready 门与三类帧
  假设 下行序列分别为 emit/waterfall/cancel 与非 ready 开场（emit 先到）
  当 处理
  那么 非 ready 开场 → generation 失败重连；emit 分发订阅、waterfall 交 UI 并回 `$events/result`（outcome 三形逐字）、cancel abort 对应 eventId；畸形帧 → generation 失败

场景: generation 结束语义
  假设 `$events` 流自然 end
  当 source settle
  那么 全部在途 waterfall 交付 abort、任务排空、generation 失效重连（`$events` 是唯一 generation 源——session.follow 等业务流不注册 generation）

## Dependencies

- REQ-FR-WEB-GATEWAY
- REQ-FR-WEB-RPC
- REQ-FR-WEB-EVENTS
- REQ-FR-WEB-FRONTEND

## Source Trace

- doc/appendix-web-v3.md#10: 传输客户端数值面（恢复梯全数值）
- dsh 检出 687f282e: packages/client/connection/src/client/rpc.ts、client/connection.ts（backoffCap/backoffDelay/waitForReady）、api/gateway/src/client/stream-client.ts、client/remote-events.ts（parseRemoteEventReady/parseRemoteEventFrame）
- 2026-11-24 用户裁决: 协议事实锚=共享 fixture（web/test-fixtures/，Rust 与 vitest 共读）；TS 行为测试归 check-web.sh
- confidence: high（四真源逐行为转写；数值表为需求面硬约束）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-COMPONENTS title="Web 核心面组件（M5 W1-e-3 切片模型）" tags=web,entry,frontend,components source=doc/appendix-web-v3.md#10 -->
## Problem

W1-e 的可见面：把样本页（组件真源，裁决③）的核心交互接到 W2 已建成的后端面上——会话列表/新建/续用（session.list/create + 冷会话 resume）、时间线流式渲染（session.follow + page 历史回填 + assistant 流折叠）、prompt/cancel（session.prompt/cancel）、审批 waterfall 与提问（$events waterfall 帧 → 应答卡 → `$events/result`）、`$events` 事件订阅注册。几何/令牌逐值对齐样本页（由每片 code-review 人工对照，2026-11-24 用户裁决）；不引入样本与 dsh 之外的交互语义。

## Requirements

- [REQ-FR-WEB-COMPONENTS-1] 会话面 MUST：侧栏列表经 `session.list`（子会话排除、updatedAt 降序如实渲染后端行）；新建经 `session.create{cwd?}`；续用对非 live 会话先 resume 语义（后端 session.prompt 已内置 ensure_live，前端只透传）；搜索胶囊经 `session.search`（后端不可用态如实呈现错误行，不伪造结果）。
- [REQ-FR-WEB-COMPONENTS-2] 时间线 MUST：进入会话先 `session.page`（throughSeq=日志尾、turnWindow 对齐样本 turn 折叠头）回填历史，再 `session.follow` 开流；`assistant/message` 事件按后端 W2-c1 折叠语义渲染流式增量（样本页 shimmer/工具行/diff 卡几何）；`session.control` 的 projection 替换帧驱动 plan 面板占位（W3 落全量）；`session/disposed`/错误 terminal 帧按 RemoteStream 语义处理（业务流不注册 generation，不驱动全局重连）。
- [REQ-FR-WEB-COMPONENTS-3] 输入与审批 MUST：prompt 输入卡（样本 InputBar 几何）经 `session.prompt{content,clientTimeZone}`；cancel 钮经 `session.cancel`；审批/提问卡（样本 QuestionComposer 几何）由 `$events` waterfall 帧驱动，应答经 outcome 三形（`result`/`next`/`rejected`）回 `$events/result`；fail-closed 契约（应答链断裂 → 后端 `'unavailable'`）由后端保证，前端呈现不可用态不伪造成功。
- [REQ-FR-WEB-COMPONENTS-4] 事件订阅注册 MUST（附录 §11.8 白名单前端消费侧）：`$events` 的 emit 帧按白名单事件名分发到 UI（api-session/* 五条驱动列表刷新；其余 live emit（agent/assistant-stream 等）由时间线消费）；死源/排除条目不写进客户端类型、不注册监听。
- [REQ-FR-WEB-COMPONENTS-5] 呈现真源 MUST：DOM 结构/类名/令牌逐值来自样本页转写（React 组件 + 样本 CSS 类名映射）；交互语义不得超出样本页演示集（2026-11-24 裁决：几何/令牌对齐由每片 code-review 人工对照样本页；行为面 vitest 钉测归 check-web.sh）。

## Scenarios

Rule: REQ-FR-WEB-COMPONENTS-1 — 会话面

场景: 列表与续用
  假设 后端 session.list 返回两行普通会话；点击其中一行
  当 渲染列表并进入会话
  那么 列表按后端行序渲染（子会话不出现——后端已滤）；prompt 提交后前端不额外发 resume 请求（后端 ensure_live 负责）

场景: 新建与搜索
  假设 新建按钮与搜索胶囊
  当 点击新建/提交搜索
  那么 新建经 session.create 并切到新会话空时间线；搜索经 session.search 且后端错误如实呈现（gateway/internal 显示诊断行）

Rule: REQ-FR-WEB-COMPONENTS-2 — 时间线

场景: 历史回填 + 流式增量
  假设 会话日志已有 3 条事件且 agent 正在流式输出
  当 进入会话
  那么 page 回填 3 条后 follow 开流，assistant 增量按折叠语义追加渲染（不重复基线帧）；turn 折叠头几何对齐样本

场景: 业务流终止不驱动重连
  假设 session.follow 收到 terminal 帧
  当 流结束
  那么 仅该会话时间线呈现终态（不触发全局 generation 重连——`$events` 才是 generation 源）

Rule: REQ-FR-WEB-COMPONENTS-3 — 输入与审批

场景: prompt 与 cancel
  假设 输入卡有文本；agent 运行中
  当 提交/点击取消
  那么 prompt 经 session.prompt（clientTimeZone=浏览器时区）、cancel 经 session.cancel；输入卡几何对齐样本 InputBar

场景: 审批卡 outcome 三形
  假设 `$events` 收到 approval/request waterfall 帧
  当 用户在审批卡选择 允许一次/拒绝/不答（断链模拟）
  那么 分别回 `{kind:'result',value:'allowed-once'}`、`{kind:'result',value:'unavailable'}`（拒绝语义）、断链时后端答 unavailable（前端呈现不可用态）；提问卡同几何（样本 QuestionComposer）

Rule: REQ-FR-WEB-COMPONENTS-4 — 事件订阅

场景: 白名单分发与死源不注册
  假设 `$events` emit `api-session/added` 与 `deepseek-account/*`（死源）
  当 事件到达
  那么 api-session/added 驱动列表刷新；死源事件名不在订阅表（白名单常量来自 fr-wire FORWARDED_EVENTS 同名清单的前端投影）

## Dependencies

- REQ-FR-WEB-TRANSPORT
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-SESSION-STREAM
- REQ-FR-WEB-EVENTS

## Source Trace

- doc/appendix-web-sample/: 组件真源（DOM/令牌/几何；InputBar、QuestionComposer、turn 折叠头、shimmer）
- doc/appendix-web-v3.md#10/#11.8: 核心面与白名单前端消费
- dsh 检出 687f282e: packages/client/ui-chat/ui-conversation/ui-approval/ui-user-questions/ui-plan（几何对照）；api/gateway/src/client/index.ts（invoke/invokeStream 语义）
- 2026-11-24 用户裁决: 几何/令牌对齐由 code-review 人工对照；行为面 vitest 归 check-web.sh
- confidence: high（后端面 W2 全部就绪；组件为纯消费侧）

## Open Questions

None.
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-INTERACTION title="Web interaction/aux RPC 命名空间（M5 W2-e 切片模型）" tags=web,entry,rpc,interaction source=doc/appendix-web-v3.md#11.3 -->
## Problem

`session` 命名空间（REQ-FR-WEB-SESSION）之外的交互与辅助 RPC 面：斜杠命令（`commands.list`/`commands.execute`）、goal 面板（`goals.*` 七法）、提问 continued 路径（`userQuestions.answer`）、权限预设目录（`permissionPresets.catalog`）、技能目录（`skills.list`）与 `@` 文件候选（`fileReferences.list`）。dsh 真源：`interaction/commands/src/index.ts`（list :314 / execute :360）、`goal/goal/src/index.ts`（get :276 / edit :328 / pause :351 / resume :363 / complete :390 / clear :432 / remoteExportCreate :646）、`interaction/user-questions/src/index.ts`（answer :164 / attachWait :215 stream）、`interaction/permission-presets/src/index.ts`（catalog :292）、`api/session-controller/src/{skill-catalog,file-references}.ts`（list :35 / list :32）。fr 侧把既有 domain 服务（`commands`/`goals`/`user-questions`/`permission-presets`/`skills`）经 `webApi#rpc-call` 聚合派发组合；`fileReferences` 无既有服务，按 fr-tui `complete.rs` 权威移植的双路由语义在 fr-web-api 内落（1:1 口径=复制不重写）。lookup 机制（dsh `typert.lookups.register('agent', {wire:'agentId', resource:'session'})`）由 descriptor 的 `agentId` 参数 + session-scoped 资源承载。

## Requirements

- [REQ-FR-WEB-INTERACTION-1] commands 面 MUST（dsh `commands.list`/`execute`）：`commands.list{agentId}` 经 `commands#list{agent}` 投影 `{commands:[{name,description,hint?}]}`（name 升序由域保证）；`commands.execute{agentId,line,submittedAttachments?}` 经 `commands#execute{agent,rawInput,attachments?}`，未匹配答 `value:null`（dsh `undefined` 的 wire 形），匹配答 `{commandId,result:{kind,text?}}`；agentId 空 → `gateway/bad-request`。
- [REQ-FR-WEB-INTERACTION-2] goals 七法 MUST（dsh `GoalService` @Remote 面）：`goals.get{agentId}` → `{goal:View|null}`；`goals.edit{agentId,ref,request}` / `goals.pause{agentId,ref}` / `goals.resume{agentId,ref}` / `goals.complete{agentId,ref}` → `{goal:View}`；`goals.clear{agentId,ref}` → `{}`；`goals.remoteExportCreate{agentId,request}` → `{ref:{id,revision}}`（不是完整 view）。fr-wire `goals` 补 `METHOD_COMPLETE=1607`、fr-tools-builtin 补 serve 分支（GoalService::complete 已存在）；`ref` 形 `{id,revision}`（`ref.revision` 非整数 → `gateway/bad-request`）。域错误 GoalError 直传 wire（`{code:GOAL_*,message,details:{}}`——dsh rpcFailure 对非 RemoteError 的 HarnessError 压 `gateway/internal`+message，fr 直传域 code 属 1:1 内有意偏差，须在 spec Decisions 点名：UI 只透传 `{code,message}` 文本，语义等价）；域服务不可达 → `gateway/internal`。
- [REQ-FR-WEB-INTERACTION-3] userQuestions.answer MUST（dsh `answer` :164）：`userQuestions.answer{agentId,callId,answer}`；答案批 `{answers:[{id,selected:[labels],custom?}]}`；continued 问题（折叠投影 `userQuestions` 中 state=continued 的 callId）之外 → 答 `false`；批不恰好命名每个问题一次 → `userQuestions/BAD_ANSWER` 文本语义（`the answer batch for <callId> must name each of its N questions exactly once`）；已排队重复回复 → `REPLY_QUEUED` 同语义；通过则组 `user-question-reply` source 消息（content 文本=`JSON.stringify({kind:'answer_to_pending_question',tool:'ask_user_question',callId,questions,answers})`）经 `agent#steer` 入 inbox 答 `true`；折叠 fold 已消费该 source 形状 settle 问题（fr-tools-builtin 既有）。fr-wire `user_questions` 补 `METHOD_ANSWER=1204`、fr-tools-builtin 补 serve 分支（Q16d archival ruling 的 answer 缺席由本片撤销）。非 live 会话 → `session/not-found`（dsh lookup resolve `agents.get` 失败 → `gateway/lookup-failed` 族；fr 按 W2-b 冷会话判例以 `session/not-found` 呈现）。
- [REQ-FR-WEB-INTERACTION-4] userQuestions.attachWait stream MUST（dsh `attachWait` :215 + `TimedQuestionWait.attach`）：`userQuestions.attachWait{agentId,callId}` stream；无挂起 foreground wait → 开流即 end（dsh `wait === undefined` 静默返回）；有则挂 claim、首帧 `{remainingMs}`（Host 时钟剩余），wait settle（close/timeout/answer）→ 尾帧 end 并释放 claim；断连/取消释放 claim（dsh `release` 恢复 Host 侧计时）。fr 适配器等待按切片轮询 `user-questions` 新 `wait-status` 面（或既有 TimedWaits#get + TimedQuestionWait#aborted/reason），切片 ≤200ms、无总预算上限（流随连接生命周期）但 MUST NOT 持任何 dougong per-instance 锁等待（锁边 L_web-api → L_tools-builtin 单向，web_lock_order 判例形状）。fr-wire `user_questions` 补 `METHOD_WAIT_STATUS=1205`、fr-tools-builtin TimedWaits 补 `get(agent,call_id)`。
- [REQ-FR-WEB-INTERACTION-5] permissionPresets.catalog MUST（dsh `catalog` :292）：无参 → `permission-presets#catalog(1)` 应答投影为 dsh wire 键 `{options:[{value,name,description?}],defaultOptions:[...],defaultPreset}`（fr serde 无 rename，投影改键是适配器职责）；服务不可达 → `gateway/internal`。
- [REQ-FR-WEB-INTERACTION-6] skills.list MUST（dsh `skill-catalog.list` :35）：`skills.list{sessionId}`；会话不在持久列表 → `session/not-found`（dsh SESSION_QUERY_SESSION_NOT_FOUND 映射逐字）；经 `skills#list(1501){session}` 转发并投影补 `modelInvocable:false`（fr registry 无 model-invocation 行的如实值——dsh `SkillEntry.modelInvocable` 为必填键）；`{skills:[{name,path?,description,whenToUse?,modelInvocable}]}`；域失败 → `gateway/internal`（`skill listing failed: ...`）。
- [REQ-FR-WEB-INTERACTION-7] fileReferences.list MUST（dsh `file-references.list` :32 → `file-reference-local` 双路由）：`fileReferences.list{agentId,query}`；会话 cwd 解析=活会话 cwd / persisted header.cwd / working-directory 默认目录（dsh skill-catalog 同序）；双路由语义逐行为对齐 fr-tui `complete.rs` 权威移植（查询含 `/` → 列一个活目录直接子项、打分排序；裸词 → 有界 ≤50000 项的整树索引打分；排除目录/隐藏段规则同）；候选 `{path,kind:'file'|'directory'}` 数组；fs 访问经 `fs` 服务（`list-dir`/`stat`），不走 std::fs 直读；查询为空答空数组。
- [REQ-FR-WEB-INTERACTION-8] 聚合归属与资源 MUST：11 方法全部由 `fr-web-api::interaction::dispatch` 按 `<namespace>/<method>` 派发（非本组命名空间答 `None` 交后续适配器；未导出方法答 `gateway/invocation-unavailable`）；descriptor 表逐方法声明参数（`agentId`/`sessionId` string required、其余按 dsh wire 形）与 `session` 资源（lookup 对位：`agentId`/`sessionId` 参与既有 session-resource reader——reader 扩展读 `agentId`）；`attachWait` 为 stream 模式（cancellation true）；静态 inject 集合不变（`commands`/`goals`/`user-questions`/`permission-presets`/`skills`/`fs`/`session-persistence`/`working-directory` 走请求期 require）。

## Scenarios

Rule: REQ-FR-WEB-INTERACTION-1 — commands 面

场景: 列表转发与未匹配执行
  假设 commands#list 返回两条描述符；execute 对 `/bogus` 答 matched:false
  当 commands.list 与 commands.execute(`/bogus`)
  那么 列表投影 {commands:[...]}; execute 答 value:null

场景: 匹配执行与参数拒绝
  假设 execute 对 `/clear` 答 {matched:true,commandId,result}
  当 commands.execute{line:'/clear'} 与 agentId 缺失
  那么 前者投影 {commandId,result:{kind,text?}}; 后者 gateway/bad-request

Rule: REQ-FR-WEB-INTERACTION-2 — goals 七法

场景: get 与 remoteExportCreate 的返回形差
  假设 会话有一个 active goal; 另一会话无 goal
  当 goals.get 与 goals.remoteExportCreate
  那么 get 答 {goal:View}|{goal:null}; create 答 {ref:{id,revision}}（无 goal 键）

场景: 完整迁移链与域错误直传
  假设 一个 goal 经 create→pause→resume→complete→clear; 每步带正确 revision; 另一次带 stale revision
  当 七法顺序调用
  那么 每次 mutation 答 {goal:View}（clear 答 {}）; stale revision 答 GOAL_STALE_REVISION 域 code 直传

场景: 编辑校验与 ref 形拒绝
  假设 edit 请求 objective 与 maxGoalRounds 均缺; ref.revision 为非整数
  当 goals.edit
  那么 前者 GOAL_INVALID_EDIT; 后者 gateway/bad-request

Rule: REQ-FR-WEB-INTERACTION-3 — userQuestions.answer

场景: continued 命中与批量校验
  假设 折叠投影有一个 continued callId（两问题）; answer 批恰好命名两问题; 另一批只命名一个
  当 userQuestions.answer
  那么 前者组 user-question-reply 消息经 steer 入 inbox 答 true; 后者 BAD_ANSWER 同文本

场景: 未知 callId 与重复排队
  假设 callId 不在任何 continued 问题; 同 callId 已有一条排队回复
  当 userQuestions.answer
  那么 前者答 false; 后者 REPLY_QUEUED 同语义

场景: 非 live 会话
  假设 agentId 不在 live 集
  当 userQuestions.answer
  那么 session/not-found

Rule: REQ-FR-WEB-INTERACTION-4 — attachWait

场景: 无挂起 wait 即结束
  假设 callId 无 foreground wait
  当 打开 userQuestions.attachWait
  那么 流立即 end（零数据帧）

场景: 挂起 wait 的首帧与 settle
  假设 一个 timed wait 挂起（剩余 5000ms）
  当 打开 attachWait
  那么 首帧 {remainingMs}>0; wait settle 后尾帧 end 并释放 claim

Rule: REQ-FR-WEB-INTERACTION-5 — permissionPresets.catalog

场景: 目录投影 wire 键
  假设 permission-presets#catalog 答 {options,default_options,default_preset}
  当 permissionPresets.catalog
  那么 应答 {options,defaultOptions,defaultPreset}（dsh wire 键）

Rule: REQ-FR-WEB-INTERACTION-6 — skills.list

场景: 会话存在与缺失
  假设 sessionId 在持久列表; 另一 id 不在
  当 skills.list
  那么 前者经 1501 转发投影 [{name,description,whenToUse?,modelInvocable:false}]; 后者 session/not-found

Rule: REQ-FR-WEB-INTERACTION-7 — fileReferences.list

场景: 目录路由与索引路由
  假设 会话 cwd 下有 doc/ 目录（含 a.md）; 裸词查询 "a"
  当 fileReferences.list{query:'doc/'} 与 {query:'a'}
  那么 前者列 doc/ 直接子项 {path,kind}; 后者按索引打分返回 a.md（kind:'file'）

场景: 空查询与越界会话
  假设 query 为空串; agentId 非 live 且无持久行
  当 fileReferences.list
  那么 前者答 []; 后者 session/not-found

Rule: REQ-FR-WEB-INTERACTION-8 — 聚合归属与资源

场景: 命名空间隔离与未导出方法
  假设 endpoint 为 session/list（非本组）; goals/bogus
  当 聚合派发
  那么 前者不认领（session 适配器接手）; 后者 gateway/invocation-unavailable

场景: agentId 贡献 session 资源
  假设 非 owner 调 goals.get{agentId:'s1'} 且策略拒绝 s1
  当 access decide
  那么 拒绝为 remote-access/denied（资源=[s1]——reader 从 agentId 读出）

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §11.3（端点源码行号）、§12 W2（余量面）、§8.6（RPC 契约纪律）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/interaction/commands/src/index.ts、packages/goal/goal/src/{index,runtime,domain,types}.ts、packages/interaction/user-questions/src/{index,types,timed-wait}.ts、packages/interaction/permission-presets/src/{index,types}.ts、packages/api/session-controller/src/{skill-catalog,file-references}.ts、packages/context/file-reference/{types,src}、packages/api/gateway/src/index.ts（rpcFailure :1499 / resolveParameter :1045 / lookup 注册 core/agent :258）
- 拆出于 REQ-FR-WEB 条款 5（2026-11-23 逐切片需求模型）；attachWait/answer 的 continued 路径在 REQ-FR-WEB-EVENTS-7 中明示归本片
- confidence: high（dsh 源码逐函数锚定；fr 域服务面现状逐一核对，缺口=goals.complete 分支/user-questions answer+wait-status/TimedWaits#get）
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-UPLOAD title="Web 附件上传链（M5 W2-f 切片模型）" tags=web,entry,rpc,upload,attachment source=doc/appendix-web-v3.md#8.5 -->
## Problem

附件上传两路与 receipt 认领：`fileUploads.upload`（unary，base64 编码）+ `POST /api/session/uploadFileBinary`（exact route，raw streaming）+ `session.prompt` 的 `file` 内容部件从 FILE_NOT_STAGED 占位拒绝换成真 receipt 认领。dsh 真源：`client/file-upload/src/index.ts`（upload :104 / uploadStream :128 / resolve :155 / bindPrompt :168）、`http-route.ts`（handleFileUploadHttp 全语义 :28-88）、`protocol.ts`（FILE_UPLOAD_PATH）；`api/session-controller/src/commands.ts`（resolvePromptFileReceipts :565 / prompt 认领 :338-349）；`attachment/attachment/src/index.ts`（admitEncodedFile）。W1-d 已交付 streaming body-mode 机制（`webApi#body-frame` 无消费者）；本片接线。

## Requirements

- [REQ-FR-WEB-UPLOAD-1] fileUploads.upload MUST（dsh `upload` :104 → `admitEncodedFile`）：`fileUploads.upload{agentId,request:{data,name?}}`；data 为 canonical base64（解码失败 → `gateway/bad-request`）；经 `attachments#save-file(7)` 持久提交 → mint receipt（fr-web-api 进程内 per-session 表，`receipt-<uuid>`）→ 答 `{receiptId,file:<FileAttachmentRef wire 形>}`；域失败 → `session/attachment-invalid`（reason=AttachmentError code）。
- [REQ-FR-WEB-UPLOAD-2] uploadFileBinary exact route MUST（dsh `handleFileUploadHttp` 逐字）：route=`/api/session/uploadFileBinary`（exact，bodyMode streaming，挂既有 `METHOD_DISPATCH` 座位）；非 POST → 405（`allow: POST` 头）；content-type 分号前小写 ≠ `application/octet-stream` → 415 文本 `content type must be application/octet-stream`；`sessionId` query 缺/空 → 400 `sessionId is required`；`name` query 可选；body 经 `body-frame` 逐块累积（300 MiB bridge 帽既有）后经 `attachments#save-file` 提交 → **HTTP 200** + JSON 信封 `{ok:true,value:{receiptId,file}}` 或 `{ok:false,error:{code,message,details}}`（错误也 200——dsh 语义逐字），头 `content-type: application/json; charset=utf-8` + `cache-control: no-store`；会话不存在按 dsh `resolveAgent` 失败映射 `{ok:false,error:{code:'session/not-found',...}}`（仍 200）。
- [REQ-FR-WEB-UPLOAD-3] prompt receipt 认领 MUST（dsh `resolvePromptFileReceipts` :565 + `prompt` :338-349）：`session.prompt` 的 content 中 `{type:'file',receiptId}` 部件：查 per-session receipt 表 → 命中则 content 部件替换为 `{type:'file',attachment:<ref>}` 并收集 receiptIds；未命中 → `session/attachment-invalid` `File was not uploaded for this session.`（reason `FILE_NOT_STAGED`——dsh 逐字保留）；认领后 receipt 保留可重复引用（dsh `resolve` 语义），会话 disposed 时清表（既有 session/disposed 监听扩展）；跨会话 receipt 引用按未命中拒绝（表按 session 键隔离——dsh resolve(agent,...) 的 agent 作用域对位）。
- [REQ-FR-WEB-UPLOAD-4] 聚合归属 MUST：`fileUploads/upload` 由 interaction 派发表外的本模块命名空间答领（`fileUploads` namespace 一法）；uploadFileBinary 进 fr-web-api ROUTES 表（exact + streaming bodyMode）；静态 inject 集合不变；receipt 表随 fr-web-api 实例生命周期（teardown 清空——fail-closed）。

## Scenarios

Rule: REQ-FR-WEB-UPLOAD-1 — fileUploads.upload

场景: 编码上传持久化并铸 receipt
  假设 request.data 为合法 base64 字节
  当 fileUploads.upload
  那么 attachments#save-file 收到 {data,name?}；应答 {receiptId:receipt-*,file:{...ref}}；receipt 在表内可查

场景: 非法 base64 与域失败
  假设 data 含非 base64 字符; 另一次 store 拒绝
  当 fileUploads.upload
  那么 前者 gateway/bad-request；后者 session/attachment-invalid（reason=域 code）

Rule: REQ-FR-WEB-UPLOAD-2 — uploadFileBinary

场景: 逐字拒绝链
  假设 依次发 GET / 无 content-type / sessionId 缺失
  当 路由分发
  那么 405（allow: POST）、415 文本逐字、400 sessionId is required

场景: 成功上传 200 信封
  假设 POST octet-stream 带合法 sessionId 与 2KiB 体
  当 流式读完提交
  那么 HTTP 200 + {ok:true,value:{receiptId,file}} + content-type charset=utf-8 + cache-control no-store

场景: 错误也 200
  假设 sessionId 无持久会话行
  当 上传完成提交前校验
  那么 HTTP 200 + {ok:false,error:{code:'session/not-found',...}}（HTTP 状态恒 200 的 dsh 语义）

Rule: REQ-FR-WEB-UPLOAD-3 — prompt 认领

场景: 命中认领替换
  假设 会话 s1 已 staged receipt r1（file ref f1）
  当 session.prompt content 携带 {type:'file',receiptId:'r1'}
  那么 content 部件替换为 {type:'file',attachment:f1} 后按既有 prompt 链转发

场景: 未命中与跨会话
  假设 receiptId 未知; 另一次用 s2 的请求引 s1 的 receipt
  当 session.prompt
  那么 都答 session/attachment-invalid FILE_NOT_STAGED（跨会话按表隔离同形）

Rule: REQ-FR-WEB-UPLOAD-4 — 聚合归属

场景: fileUploads 命名空间与路由注册
  假设 endpoint fileUploads/upload; 路由表注册后 boot
  当 派发与 attach
  那么 fileUploads/upload 由本模块应答（未知 fileUploads/* 方法 invocation-unavailable）；uploadFileBinary 在 ROUTES 表（exact streaming）

## Dependencies

- REQ-FR-WEB-SESSION
- REQ-FR-WEB-API
- REQ-FR-WEB-INTERACTION

## Source Trace

- doc/appendix-web-v3.md §8.2/§8.5/§11.3/§12 W2（上传链；200 MiB 图片聚合帽/300 MiB body 帽既有）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/client/file-upload/src/{index,http-route,protocol,types}.ts、packages/api/session-controller/src/commands.ts（resolvePromptFileReceipts :565）、packages/attachment/attachment/src/index.ts（admitEncodedFile）
- 拆出于 REQ-FR-WEB 条款 5（2026-11-23 逐切片需求模型）；W1-d 交付的 streaming body-mode 机制在本片接线（fr-web-api plugin_shell body_frame 的「no upload route」注释随之收口）
- confidence: high（dsh 源码逐函数锚定；fr attachments#save-file 与 body-frame 机制现状核对）
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-SETTINGS title="Web settings 面（M5 W3-a 切片模型）" tags=web,entry,rpc,settings source=doc/appendix-web-v3.md#8.4 -->
## Problem

设置页的 settings 命名空间（credentials/llm/agentPresets 归 W3-b 后续片）：`settings.describe`、写入三法 `update`/`replace`/`mutate`（`expectedRevision` 乐观并发）、`openSettingsDocument`，与 `settings/document-updated` 事件。dsh 真源：`api/settings-controller/src/index.ts`（describe :97 / update :115 / replace :132 / mutate :151 / openSettingsDocument :166 / rejected :228）、`packages/settings/settings/src/index.ts`（SettingsForms：describe :217 / update :259 / replace :267 / mutate :275 / write :295 / cloneJsonShaped :139 / mergeLayers :181 / applyPathOp :81）、`types.ts`（SettingsNamespaceView / SettingsPathOpView / SettingsDescribeValue）。fr 承载=新建 `fr-settings` cdylib（W0 骨架激活），settings 文档=`<FR_HOME>/fr.patch.yml`（附录 §8.4 既裁）；两层裁决（PRD 19.2 条 48/49，2026-11-25 用户）：写入=文档即时落盘+revision bump+事件即时发射、**行值重启生效**（fr 无 watcher/热重载，条 43 判例）；`openSettingsDocument`=物化+`xdg-open`（无桌面层，头部环境检测 fail-closed）。与 dsh 的两点结构性对位偏差（条 48 收敛面，spec Decisions 点名）：volatile 判定不移植（重启生效使其失去可观察后果）；外部编辑 watcher 臂不存在（documentPath/revision 读**装配期事实**——boot 时解析的合并后 config + 用户层字面，写入以 boot 事实为基）。

## Requirements

- [REQ-FR-WEB-SETTINGS-1] describe MUST（dsh describe :97 + SettingsForms.describe :217 + namespaceView 投影）：无参 → `{writable:true, hasDocument:true, namespaces:[<view>...]}`；view=行级投影 `{ns:<装配行 id>, autoGenerate:true, schema:<fr-schema JSON Schema 投影>, value:<合并后 config（条 48 即时事实）>, base:<bundle/根层贡献，缺省 null>, user:<用户层字面 config，缺省 null>, applies:'live', secrets:[], revision:<单调计数>}`；键序逐字（ns/autoGenerate/schema/value/base/user/applies/secrets/revision）；空 config 行 `value:null`。fr 对位注记（spec Decisions 全文）：dsh ns=profile entry id（cordis Config schema 所有者）；fr 行=装配行（bundle+用户层组合），全部装配行有 schema（PRD 6.3）；行 schema 查缺 → 行不进 namespaces（dsh absent 标注语义）。
- [REQ-FR-WEB-SETTINGS-2] 写入三法 MUST（dsh update/replace/mutate → write :295）：`settings.update{ns,patch,expectedRevision?}` → 用户层行 config 与 patch 做 mergeLayers（对象递归合并、其余整体替换、undefined=跳过）；`settings.replace{ns,section,expectedRevision?}` → `mergeLayers(base_user, section)`（base_user=用户层既有 config，非 bundle 基值）；`settings.mutate{ns,ops,expectedRevision?}` → 逐 op set/unset 路径编辑（set 创中间对象；unset 对数组索引=删除元素、对路径=删键，与 dsh applyPathOp 同形；mutate set/unset 以用户层既有值为基——dsh unset 先读 base 回填继承值的继承臂在 fr 无载体，见 REQ-FR-WEB-SETTINGS-5）；全部写入经 cloneJsonShaped 全量校验（仅 JSON 数据：对象/数组/字符串/有限数/布尔/null；非有限数/循环引用/非纯对象根 → `settings/rejected`）。写入持久化到 `<FR_HOME>/fr.patch.yml` 用户层行（无行则追加、有行则只改其 config 键、其他行字节保留按 serde_yaml_ng 全文重写），成功应答**完整 redacted 命名空间视图**（dsh `settings-controller` 的 `namespaceView` 形：`{ns, autoGenerate, schema, value, base, user, applies, secrets, revision}`，含 bump 后的新 revision 与秘密剥离；2026-11-27 W6-d 用户裁决「修后端对齐 dsh」——此前 fr 只回 `{value}`，dsh 前端靠该 view 折入 describe 镜像做 revision 围栏；无 fr-schema 声明的行答 `schema: null` 而仍如实回 view，`describe` 的 absent 过滤不变）；bump revision + 发射事件（REQ-FR-WEB-SETTINGS-3）。行值重启生效（条 48）。`ns` 空/非串 → `gateway/bad-request`；`expectedRevision` 非整数或负 → `gateway/bad-request`；未知 ns → `settings/rejected`（`no configurable plugin entry "<ns>"` 文案逐字）。
- [REQ-FR-WEB-SETTINGS-3] revision 与 document-updated MUST（dsh SettingsForms.revisions + emit）：每行 revision 单调计数（进程内 BTreeMap，键=装配行 id），变更持久化（按 id 键（条 48 收敛——重启后行集合可能不同），外部编辑不可见（无 watcher）；describe 幂等（同状态重复读不 bump）；写入（update/replace/mutate）成功后 bump + emit `settings/document-updated` 载荷 `{ns, revision}`（bus emit；网关白名单条目自动广播）；write 后 describe 幂等不重复发射。
- [REQ-FR-WEB-SETTINGS-4] 乐观并发 MUST（dsh write :295 冲突臂 + SettingsConflictError）：带 `expectedRevision` 的写入在变更应用前校验（check+apply 同锁原子——双写竞争一胜一负）；`expectedRevision ≠ 当前` → `settings/conflict` `{ns, expected:<提交值>, actual:<当前值>}`（消息 `settings namespace "<ns>" changed since it was read (expected revision E, now A)` 逐字）；省略 expectedRevision → 无条件写。
- [REQ-FR-WEB-SETTINGS-5] openSettingsDocument MUST（dsh :166 + 条 49 裁决）：无参 → 物化（fr.patch.yml 路径已存在即为物化完成）→ 头部环境检测（`DISPLAY`/`WAYLAND_DISPLAY` 皆缺 → `gateway/internal` `settings document open failed: no desktop environment`，不 spawn）→ `xdg-open <path>` spawn（不等待退出）；成功 → `{opened:true}`；xdg-open spawn 失败 → `gateway/internal` `path open failed: ...`（dsh 文案族逐字）；`settings/document-updated` **不**发射（无写入）。
- [REQ-FR-WEB-SETTINGS-6] 适配器与白名单 MUST：`fr-web-api` descriptor 表增五行（settings describe/update/replace/mutate/openSettingsDocument，全部 unary、无参数描述（dsh 无参方法 descriptor parameters=[]）——update/replace/mutate 的 ns/patch/section/ops/expectedRevision 载荷自校验（zod `ns.min(1)` 对位）；`settings` 非本组命名空间答 None（聚合派发既有序不变）；`fr-wire` forwarded_events 表 `settings/document-updated` provision Dead→NewEmit（四关钉测 `each_forwarded_event_provision_is_one_of_the_four_kinds` 的 NewEmit↔api-session/ 前缀等值断言随本片扩形：NewEmit 集 = 五条 api-session + 本条）；网关 broadcast_listened_events 动态派生（翻 provision 即接线，无第二真源）；静态 inject 集（fr-web-api 与 fr-settings）不变（fr-config 宿主库直链 + 装配期事实环境面，非服务）。
- [REQ-FR-WEB-SETTINGS-7] 写入 schema 校验 MUST（PRD 19.2 条 50/142，2026-12-19）：声明行（fr-schema lookup 命中 `row.name`）的 `write` 在 `!!js` 文档拒绝检查之后、文档落盘之前校验有效表单值 `merge_layers(row.base, next_section)`（`row.base`=boot 层组合基值；`next_section`=本次变更后的用户段；保留稀疏 patch 语义）；违规 → `settings/rejected`，message 为 `fr_schema::validate_plugin_config` 文案（`<plugin> config: <path>: <message>` 或根级 `<plugin> config: <message>`），details `{ns}`；文档不动、revision 不 bump、document-updated 不发射；无声明行（schema 查缺）保持 absent 不校验；`!!js` 文档校验优先于 schema 校验。

## Scenarios

Rule: REQ-FR-WEB-SETTINGS-1 — describe

场景: 空文档装配快照
  假设 全新 profile（无用户层行）；web bundle 20 行
  当 settings.describe
  那么 writable=true hasDocument=true；namespaces 一行一装配行（id 序=装配序）；每行 schema=fr-schema 投影、value=合并 config、base=null、user=null、revision=0、secrets=[]、applies='live'

场景: 用户层行的分层投影
  假设 用户层有一行 id=web-entry config={port:3080}
  当 settings.describe
  那么 该行 user={port:3080}、value=合并后 config、base=非用户层贡献、其余行 user=null

场景: 无 schema 行的缺席
  假设 装配快照含一行 schema 注册表查缺（第三方工件同形）
  当 settings.describe
  那么 该行不进 namespaces（其余行照常）

Rule: REQ-FR-WEB-SETTINGS-2 — 写入三法

场景: update 深合并与整体替换
  假设 用户层无 llm-primary 行
  当 settings.update{ns:'llm-primary',patch:{port:3081,compression:{level:6}}}
  那么 用户层 config={port:3081,compression:{level:6}}（对象递归合并；fr-llm-deepseek schema additionalProperties 开放）；应答为完整命名空间视图（value=合并后、revision=新值、secrets=剥离清单）；文档重写且其他行字节保留

场景: 写应答携带完整视图与秘密剥离
  假设 llm-primary 行有 fr-schema 声明（fr-llm-deepseek additionalProperties 开放）；patch 含 api-key 字面量
  当 settings.update{ns:'llm-primary',patch:{provider:'deepseek-official',reasoning-effort:'max','api-key':'sk-x'}}
  那么 应答键序 ns/autoGenerate/schema/value/base/user/applies/secrets/revision；revision=1；值不含 sk-x 而 secrets 含 {path:['api-key'],set:true}；schema 为对象

场景: 无声明行的写应答
  假设 assembly 含一行无 fr-schema 声明（如 settings 行）
  当 settings.update{ns:'settings',patch:{note:'x'}}
  那么 应答 schema=null 且 value.note='x'、revision=1；describe 仍不含该行

场景: replace 以用户层为基
  假设 用户层 web-entry config={port:3080,openBrowser...}（既有）；bundle 基值不同
  当 settings.replace{ns:'web-entry',section:{host:'127.0.0.1'}}
  那么 用户层 config={host:'127.0.0.1'}（用户层既有清空后整段替换；bundle 基值不受影响）

场景: mutate 的 set 与数组 unset
  假设 用户层 llm-primary 行 config={list:['a','b']}（fr-llm-deepseek additionalProperties 开放）
  当 settings.mutate{ns:'llm-primary',ops:[{op:'set',path:['list','0'],value:'z'}]} 与 settings.mutate{ns:'llm-primary',ops:[{op:'unset',path:['list','0']}]}
  那么 set 后 list=['z','b']；unset 后 list=['b']；set 创中间对象（{a:{b:1}}）

场景: cloneJsonShaped 拒绝
  假设 patch 含字符串 "1e999" 解析为非有限数（wire JSON 解析 Infinity 由 fr-web 载体拒绝；本门=防御）
  当 update
  那么 settings/rejected（不落盘、不 bump、不 emit）

场景: 未知 ns
  假设 ns='no-such-row'
  当 update/replace/mutate
  那么 settings/rejected，消息 `no configurable plugin entry "no-such-row"`（逐字）

场景: 请求校验
  假设 ns=''；expectedRevision=1.5；expectedRevision=-1
  当 三法各带上述载荷
  那么 gateway/bad-request

Rule: REQ-FR-WEB-SETTINGS-3 — revision 与 document-updated

场景: 写入 bump 与事件载荷
  假设 行 revision=0
  当 settings.update 成功
  那么 revision=1；document-updated 载荷 {ns, revision:1}

场景: describe 幂等
  假设 连续两次 describe、无写入
  当 第二次 describe
  那么 revision 不变（0→0）；无 document-updated 发射

Rule: REQ-FR-WEB-SETTINGS-4 — 乐观并发

场景: 过期拒绝与消息逐字
  假设 行 revision=1；调用方带 expectedRevision=0
  当 settings.update
  那么 settings/conflict details={ns,expected:0,actual:1}；消息 `settings namespace "..." changed since it was read (expected revision 0, now 1)` 逐字；文档未变

场景: 匹配与省略
  假设 行 revision=1；调用方带 expectedRevision=1；另一调用省略 expectedRevision
  当 各写入一次
  那么 都成功；revision 2；文档重写

Rule: REQ-FR-WEB-SETTINGS-5 — openSettingsDocument

场景: 成功打开
  假设 DISPLAY 有值；fr.patch.yml 路径存在
  当 settings.openSettingsDocument
  那么 xdg-open 被 spawn（不等待）；应答 {opened:true}；无 document-updated

场景: 无桌面环境拒绝
  假设 DISPLAY 与 WAYLAND_DISPLAY 皆缺
  当 settings.openSettingsDocument
  那么 gateway/internal `settings document open failed: no desktop environment`；无 spawn

Rule: REQ-FR-WEB-SETTINGS-6 — 适配器与白名单

场景: descriptor 行与聚合派发
  假设 boot 后 descriptor 注册
  当 gateway describe 表含 settings 五方法（unary、parameters=[]）；/api/settings/list 不认领（聚合派发序）
  那么 settings/describe 由 fr-web-api 应答（转发 fr-settings）；settings/bogus → invocation-unavailable（settings 命名空间内未导出）

场景: document-updated 广播接线
  假设 fr-settings 写入后 bus emit document-updated
  当 网关自监听
  那么 $events 收到 {event:'settings/document-updated', args:[{ns,revision}]}

Rule: REQ-FR-WEB-SETTINGS-7 — 写入 schema 校验

场景: 非法值被 schema 拒绝且不落盘
  假设 web-entry 行声明 fr-web schema；无用户层文档
  当 settings.update{ns:'web-entry',patch:{port:'not-a-number'}}
  那么 settings/rejected，消息含 `fr-web config: port: expected integer`；fr.patch.yml 未创建、revision 不 bump、无 document-updated

场景: 封闭 schema 的未知键拒绝而合法稀疏 patch 通过
  假设 同前一行 schema
  当 update 写 {bogus-key:true} 与另一路 update 写 {port:3090}
  那么 前者以 unknown key `bogus-key` 拒绝且不落盘；后者成功落盘

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md §8.4/§9.1（fr-settings 行）/§11.3（端点源码行号）/§11.8（事件白名单）/§12 W3
- PRD 19.2 条 48（写入重启生效）/条 49（xdg-open 打开器）——2026-11-25 用户裁决
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/settings-controller/src/{index,types,credentials}.ts、packages/settings/settings/src/{index,types,redact,schema}.ts
- 拆出于 REQ-FR-WEB 条款 7（2026-11-23 逐切片需求模型）；credentials/llm/agentPresets 归 W3-b 后续片
- confidence: high（dsh 源码逐函数锚定；fr 承载面=fr-config 宿主库直链+装配期事实注入，W0 骨架激活）
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-CREDENTIALS title="Web credentials 面（M5 W3-b 切片模型）" tags=web,entry,rpc,credentials source=doc/appendix-web-v3.md#8.4 -->
## Problem

设置页的 credentials 命名空间：`credentials.describe(refs)`（批掩码状态）、`credentials.set(ref,value)`、`credentials.unset(ref)`。dsh 真源：`api/settings-controller/src/credentials.ts` 全文（MAX_DESCRIBE_REFS=64、credentialRefSchema `^[A-Za-z_][A-Za-z0-9_]*$`、describeRequestSchema/setRequestSchema/unsetRequestSchema、parseRequest → `gateway/bad-request` `invalid payload for <method>`、projectCredentialInfo 逐字段投影、provider 缺席 `gateway/internal`、写拒绝 `credential/rejected {ref}` message=seam 原文、details 只带 ref 不带 value）。fr 承载：fr-credentials-local 九选择子齐（describe=1/set=2/unset=3），`CredentialInfo{configured,source?,writable}` serde camelCase 已对 dsh；适配器缺口=fr-web-api 侧（语法/上限/非空校验、批投影、拒绝直传）+ descriptor inject 增 `credentials`。秘密值单向：无任何读路径返回值。

## Requirements

- [REQ-FR-WEB-CREDENTIALS-1] describe MUST（credentials.ts:82-95）：`credentials.describe{refs}` → refs 逐条经 fr-credentials `describe`（METHOD_DESCRIBE=1）→ `Record<ref, CredentialInfo>`（键=请求名，值 `{configured, source?, writable}` 逐字段投影、无额外键）；ref 不合语法（`^[A-Za-z_][A-Za-z0-9_]*$`）或 refs 缺失/非数组/超 64 → `gateway/bad-request` 消息 `invalid payload for credentials.describe`；服务不可达 → `gateway/internal`（结构化保留宿主 code/message）。
- [REQ-FR-WEB-CREDENTIALS-2] set/unset MUST（credentials.ts:99-120 + write :128-148）：`set{ref,value}` 要求 value 非空串（min(1)）、ref 合语法，经 METHOD_SET=2 落库；`unset{ref}` 经 METHOD_UNSET=3；写拒绝（seam 失败）→ `credential/rejected` details `{ref}`（无 value），message=seam 原文逐字；校验失败 → `gateway/bad-request` 逐字文案族。credentials-local 内部 CredentialRef::new 语法闸为第二道（防御性一致）。
- [REQ-FR-WEB-CREDENTIALS-3] 适配器与描述符 MUST：descriptor 三行（describe{refs[]}/set{ref,value}/unset{ref}，unary，session 不寻址——global 判定）；`credentials` 进 fr-web-api INJECTED_SERVICES（dougong undeclared 门判例）；`credentials/*` 两事件白名单 provision 已 Live（网关自监听转发既有机制，本片无事件改动）；锁序 `L_fw → L_cred` 单向（credentials-local 无 outbound require）。

## Scenarios

Rule: REQ-FR-WEB-CREDENTIALS-1 — describe 批读

场景: 批掩码状态
  假设 DEEPSEEK_API_KEY 已配置（source=file）、OTHER 未配置
  当 credentials.describe{refs:["DEEPSEEK_API_KEY","OTHER"]}
  那么 {DEEPSEEK_API_KEY:{configured:true,source:"file",writable:true}, OTHER:{configured:false,source 缺键,writable:true}}

场景: 语法与上限拒绝
  假设 refs 含 "WITH-DASH" 或 refs 长 65 或 refs 缺失
  当 credentials.describe
  那么 gateway/bad-request，消息 `invalid payload for credentials.describe`

Rule: REQ-FR-WEB-CREDENTIALS-2 — 写入与拒绝

场景: set 落库后 describe 变化
  假设 NEW_KEY 未配置
  当 credentials.set{ref:"NEW_KEY",value:"sk-1"} 后 credentials.describe{refs:["NEW_KEY"]}
  那么 set 应答 `{}`（dsh Promise<void>→null）；describe configured=true source=file

场景: 空值拒绝
  假设 value=""
  当 credentials.set{ref:"K",value:""}
  那么 gateway/bad-request（min(1) 逐字）

场景: unset 后 describe
  假设 K 已配置
  当 credentials.unset{ref:"K"} 后 describe
  那么 configured=false

Rule: REQ-FR-WEB-CREDENTIALS-3 — 描述符与装配

场景: descriptor 与聚合派发
  假设 boot 后描述符注册
  当 /api/credentials/describe 带 {args:{refs:[...]}}
  那么 fr-web-api 认领并转发；/api/credentials/bogus → invocation-unavailable

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SETTINGS

## Source Trace

- doc/appendix-web-v3.md §8.4/§11.3（credentials 三行端点源码行号）/§11.8（credentials/* 两事件 Live）
- PRD 19.2 条 52/53（本批裁决）
- dsh 检出 687f282e8625c6b8d11ff58211a90524be2e4317：packages/api/settings-controller/src/credentials.ts（全文 156 行）；fr 对位 crates/fr-credentials（DTO/语法）+ crates/fr-credentials-local（九选择子壳）
- 拆出于 REQ-FR-WEB 条款 7（2026-11-23 逐切片需求模型）；credentials 部分自 REQ-FR-WEB-SETTINGS Source Trace 注记收口
- confidence: high
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-LLM title="Web llm 面（M5 W3-b 切片模型：目录+discovery 全量）" tags=web,entry,rpc,llm source=doc/appendix-web-v3.md#8.4 -->
## Problem

设置页的 llm 命名空间：`llm.listProviders`/`llm.listConfigurableProviders`/`llm.remoteDiscoverModels{settingsNs,request}`。dsh 真源：LlmRuntime 的三个 @Remote（llm/llm/src/index.ts:482/:554/:642）+ 目录注册与 discovery 都挂在适配器插件（llm-deepseek-api-key:36 单条目录；llm-pi-ai discovery.ts 363 行 HTTP 侦察：目录内 provider 答目录、LISTABLE_PROTOCOLS={anthropic-messages,openai-completions,openai-responses}、listingUrl openai 族 `{base}/models` / anthropic `{root}/v1/models?limit=1000`、MAX_RESPONSE_BYTES=4MiB content-length 预检+累计双段帽、readListing 收 data[] 或 models{} map + capacity/label 多候选链、usableProbeKey 预检、错误族 `could not reach <url>`/`<url> answered <status>`/`did not answer with JSON`/协议不可读 DISCOVERY_UNSUPPORTED/无目录 DISCOVERY_FAILED）。`LlmConfigurableProvider` wire 形（types.ts:245-277）。`llm/adapters-updated` emit（index.ts:365-391 非否决逐 listener 容错）在 fr-llm 未发射。fr 承载裁决（PRD 19.2 条 53）：fr-llm 壳加目录表 + adapters-updated 发射；fr-llm-deepseek 注册单条目录（deepseek/settingsNs=llm-primary/settingsPath=[]）与 discovery 回调（目录内答 default_models()；草稿 baseURL 走 ureq GET {base}/models——DeepSeek 是 openai-completions 族）；fr-llm-openai/anthropic 不注册目录（dsh 无对应物）。

## Requirements

- [REQ-FR-WEB-LLM-1] listProviders MUST（index.ts:482-489 对位 fr 既有 METHOD_LIST_PROVIDERS=10）：适配器直通投影 `{providers:[{id,name}]}`（注册序 dsh=registration order；fr 既有实现按 id 排序——保持 fr 既有钉测口径，登记于 spec Decisions）。
- [REQ-FR-WEB-LLM-2] listConfigurableProviders MUST（index.ts:554-557 + directory commit 语义 :495-553）：fr-wire llm 面新增 METHOD_LIST_CONFIGURABLE=13 → `{providers:[<LlmConfigurableProvider 投影>]}`；目录表在 fr-llm 壳（provider 插件 setup 经 METHOD_REGISTER_DIRECTORY=14 注册 `{providers:[...]}`，校验对齐 dsh commit：provider/displayName/settingsNs 非空、settingsPath 段非空、重复声明拒绝 INVALID_DIRECTORY/DUPLICATE_DIRECTORY 文案逐字、all-or-nothing）；`adapters-updated` 在目录变更/路由注册/注销时 emit（载荷 dsh 无参 → fr 发 `{}`，白名单 provision Dead→NewEmit，等值钉测 minted 集扩 llm/adapters-updated）。
- [REQ-FR-WEB-LLM-3] remoteDiscoverModels MUST（index.ts:642-668 + pi-ai discovery.ts 全文移植到 fr-llm-deepseek）：fr-wire llm 面 METHOD_DISCOVER_MODELS=15 `{settingsNs, request}` → `{models:[<LlmDiscoveredModel>]}`；无注册 → LlmError `no model discovery is registered for "<settingsNs>"`（NO_DISCOVERY）→ 适配器映射 `llm/model-discovery-rejected {settingsNs, baseURL?}`；request.provider 命中目录内 provider → 答 default_models()（无网络）；baseURL 草稿 → HTTP GET 侦察（LISTABLE_PROTOCOLS/anthropic 族判定/listingUrl/4MiB 双段帽/data[]+models{} 收录/capacity+label 候选链/usableProbeKey API key 合法性（fr-llm api_key.rs 既有唯一判定）/错误文案族逐字）；`api` 缺省按 dsh 默认 openai-completions；不可读协议 → DISCOVERY_UNSUPPORTED 逐字。signal 臂不移植（条 53：wire 无取消通道，ureq read window 承担超时，descriptor cancellation:false）。
- [REQ-FR-WEB-LLM-4] 适配器与描述符 MUST：descriptor 三行（listProviders{}/listConfigurableProviders{}/remoteDiscoverModels{settingsNs,request}）；fr-web-api INJECTED_SERVICES 增 `llm`；锁序 `L_fw → L_llm` 单向（fr-llm→provider face 通道边既有单向，无环）；discovery 的 HTTP I/O 在 fr-llm-deepseek 侧执行（fr-llm 只转发 discovery 调用，L_llm → L_deepseek 单向）。

## Scenarios

Rule: REQ-FR-WEB-LLM-1 — listProviders

场景: 注册路由投影
  假设 deepseek 路由已注册
  当 llm.listProviders
  那么 {providers:[{id:"deepseek-official",name:"DeepSeek"}]}

Rule: REQ-FR-WEB-LLM-2 — 目录

场景: 目录注册与列举
  假设 fr-llm-deepseek setup 注册单条目录
  当 llm.listConfigurableProviders
  那么 [{provider:"deepseek",displayName:"DeepSeek",settingsNs:"llm-primary",settingsPath:[]}]

场景: 目录变更发射
  假设 目录注册成功
  当 注册完成
  那么 llm/adapters-updated bus emit；网关自监听转发 $events

场景: 目录校验拒绝
  假设 注册载荷 displayName 空 或 provider 重复
  当 METHOD_REGISTER_DIRECTORY
  那么 INVALID_DIRECTORY / DUPLICATE_DIRECTORY 文案逐字拒绝（all-or-nothing，现目录不变）

Rule: REQ-FR-WEB-LLM-3 — discovery

场景: 目录内 provider 答目录
  假设 request.provider="deepseek"（目录内）
  当 remoteDiscoverModels{settingsNs:"llm-primary",request}
  那么 models=default_models() 投影（无网络 I/O）

场景: 草稿 baseURL 侦察
  假设 本地 HTTP mock 提供 GET /models 应答 {data:[{id:"m1",name:"M1",context_length:8192}]}
  当 remoteDiscoverModels{settingsNs:"llm-primary",request:{baseURL:<mock>,api:"openai-completions",apiKey:"sk-test"}}
  那么 {models:[{id:"m1",name:"M1",contextWindow:8192}]}

场景: 错误族逐字
  假设 mock 连接拒绝 / 应答 401 / 应答非 JSON / api 不可读 / settingsNs 无注册
  当 remoteDiscoverModels 各载荷
  那么 `llm/model-discovery-rejected` 且 message 分别 `could not reach <url>` / `<url> answered 401; check the API key` / `<url> did not answer with JSON` / pi-ai protocol 不可读逐字 / `no model discovery is registered for "..."`

场景: 4MiB 帽
  假设 mock 应答 body >4MiB（content-length 声明或累计）
  当 remoteDiscoverModels
  那么 `<url> answered with more than 4194304 bytes` DISCOVERY_FAILED

Rule: REQ-FR-WEB-LLM-4 — 描述符与装配

场景: descriptor 与聚合派发
  假设 boot 后描述符注册
  当 /api/llm/listProviders
  那么 fr-web-api 认领转发 fr-llm；/api/llm/bogus → invocation-unavailable

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SETTINGS

## Source Trace

- doc/appendix-web-v3.md §8.4/§11.3（llm 三行）/§11.8（llm/adapters-updated W3 新增 emit 裁决行）
- PRD 19.2 条 53（本批裁决：目录与 discovery 挂 fr-llm-deepseek；signal 臂不移植）
- dsh 检出 687f282e：packages/llm/llm/src/index.ts（:365-391 emitAdaptersUpdated/:482/:554/:642）+ src/types.ts（:223-311 wire 形）；packages/llm/llm-pi-ai/src/discovery.ts（363 行全文）+ src/index.ts:128-151（directoryEntries）；packages/llm/llm-deepseek-api-key/src/index.ts:36-38（单条目录）
- fr 对位：crates/fr-llm（壳/generation/api_key.rs）+ crates/fr-llm-deepseek（models.rs DEFAULT_MODELS/transport）+ crates/fr-net（UreqFetch）
- confidence: high
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-AGENT-PRESETS title="Web agentPresets 面（M5 W3-b 切片模型：registry 全量）" tags=web,entry,rpc,agent-preset source=doc/appendix-web-v3.md#8.4 -->
## Problem

设置页与 seat 的 agentPresets 命名空间：`remoteExportList`/`readDocument`/`select`，与 `agent-preset/selected` 事件。dsh 真源（全链）：registry（agent-preset-registry/src/index.ts——list:194 order 升序+id localeCompare、readDocument:217 YAML dump(entryListSchema 方言、!!js 原样)、select:348 串行+blank 判据 turnBoundary.openTurnStartSeq===null&&lastTurn===0+幂等+append+locked；resolve/retain 的 not-found/invalid 错误词表；default 行 config）；声明通道=装配行 `@deepseek-ai/dsh-agent-preset`（config={id,name?,description?,order?,plugins}；web-app 档 presets/{standard,ptc,minimal,cordis}.patch.yml 四份 + registry 行 config.default=standard）；session.create/resume/fork 的 composeAgent/claim/reuseLive/reuseSetup/presetForObservation 全链（agent.ts:387-538 + commands.ts:273-286/:521）；types.ts wire 形（AgentPresetRow/Roster/Document + RemoteErrorDetailsMap）。fr 承载（PRD 19.2 条 52 全量裁决）：装配行 `name: fr-agent-preset` 为声明通道；registry 本体=fr-agent-preset 激活枚举装配文档 preset 行；select 写入链=session-append(类型已声明)+投影(已注册)+bus emit(白名单 Dead→Live)；headless adopt preset-mismatch 真实生效；web 档四份 preset 行移植。结构偏差（条 52(e)）：plugins 子清单不运行时 mount（fr 装配静态），只读元数据保留。

## Requirements

- [REQ-FR-WEB-AGENT-PRESETS-1] registry 声明面 MUST（条 52(a)(b) + agent-preset/src/index.ts + registry register/activate/list :152-207）：fr-agent-preset 激活时经 fr-config 直链读装配文档（boot 快照同源：bundle 层+profile 层+用户层 compose 后的行集），枚举全部 `name == "fr-agent-preset"` 的行 → 定义表 `{id, name?, description?, order?, plugins:<原样值含 !!js tagged 表示>, broken?}`；`config.default`（registry 行）→ defaultId（缺省恒 standard；selectedDefault volatile 不移植——条 48 收敛）；重复 id/空 id → 行级 broken（entryListProblem 对位文案）；`list()` 排序 order 升序（Infinity 兜底）+ id localeCompare；broken 行如实入列。
- [REQ-FR-WEB-AGENT-PRESETS-2] remoteExportList MUST（index.ts:194-202 + types.ts AgentPresetRoster）：`{presets:[{id, isDefault, name?, description?, order?, broken?}]}`（isDefault=id==defaultId；键序逐字；缺省键不出现）；无参 descriptor。
- [REQ-FR-WEB-AGENT-PRESETS-3] readDocument MUST（index.ts:217-235 + types.ts AgentPresetDocument）：`{agentPreset}` → `{agentPreset, content, name?, description?}`；content=该行 config.plugins 的 YAML 渲染（Loader 方言：!!js 表达式原样保留——fr-config tagged 值表示，serde_yaml_ng 序列化按 dsh entryListSchema 形状：id/name/config/disabled/group/isolate 键序逐字段对位 dsh dump 输出形状）；未知 id → `agent-preset/not-found {agentPreset, available:[<全部 id>]}` 消息 `Unknown agent preset: <id>` 逐字。
- [REQ-FR-WEB-AGENT-PRESETS-4] select MUST（index.ts:348-386 守卫序 + session.append + 事件）：`{agentId, agentPreset}` → (a) per-session 串行（switches 有序队列对位）；(b) blank 判据经 `session-projections#state-of(agentId,"turnBoundary")`：投影存在且 (openTurnStartSeq!==null || lastTurn>0) → `agent-preset/locked {sessionId, agentPreset}` 消息 `This session has already started` 逐字；(c) 目标存在且当前投影 agentPreset==目标 → 幂等返回目标；(d) 未知目标 → `agent-preset/not-found`；(e) broken 目标 → `agent-preset/invalid {agentPreset, reason}`；(f) 通过 → `session-persistence#session-append(agentId, "agent-preset/selected", {agentPreset})`（类型已声明）→ bus emit `agent-preset/selected` 载荷 `{sessionId, agentPreset}`（fr 承载形；白名单 provision Dead→Live 翻转，网关自监听转发）→ 应答 committed id 字符串；会话不存在 → `session/not-found`。headless adopt 消费链（adopt.rs current_preset/preset_mismatch）随记录真实生效——不需要新代码，钉测钉「select 后 adopt 拒绝」端到端形状。
- [REQ-FR-WEB-AGENT-PRESETS-5] session.create 链 MUST（agent.ts composeAgent:387-401/claim:459-505/reuseLive:516-539/commands.ts create:110-149 + rejectCreation :521-526）：`session.create{agentPreset}` → registry resolve（not-found/invalid 词表同上）→ meta.agentPreset 落 header（既有）；blank 复用链：复用候选按投影 `presetForSession`（state-of agentPreset）≠目标 → 走 select（locked → 放弃复用转 minted，逐字）；会话已开轮次（非 blank）复用点名 preset → `agent-preset/conflict {sessionId, requestedPreset}` 消息 `the deployment composes no agent preset roster, so session "<id>" cannot run preset "<requested>"` 逐字（fr registry 恒在——conflict 臂=装配破坏的结构化保留，spec Decisions 登记）；应答 `{sessionId, agentPreset?}`（创建走 resolvedId；复用走投影当前值——agent.ts created() 语义）。resume/fork：投影即事实，无新操作（fork child meta 继承既有已落）。
- [REQ-FR-WEB-AGENT-PRESETS-6] web 档四 preset 行与描述符 MUST：web bundle 追加 `agent-preset-registry` 行（config.default=standard）+ `crates/fr-config/src/bundles/web/presets/{standard,ptc,minimal,cordis}.yml` 四份 preset 声明行（以 dsh 同名文件为基底：fr 同名插件行直接对位、行序/排序/order 值逐字、dsh 独有件如实省行并在 spec Decisions 登记清单、!!js disabled 条件保留）；descriptor 三行（remoteExportList{}/readDocument{agentPreset}/select{agentId, agentPreset}——select lookup:agent session-scoped，readDocument/list global）；fr-web-api INJECTED_SERVICES 增 `agentPresets`；`agent-preset/selected` 白名单 provision Dead→Live（等值钉测 minted 集扩：api-session×5+settings+llm/adapters-updated 之外的 Live 化条目——该条从 NewEmit 等值断言中拆出为 Live 断言）。

## Scenarios

Rule: REQ-FR-WEB-AGENT-PRESETS-1 — registry 声明面

场景: web 档四行清单
  假设 web profile boot（bundle 四 preset 行 + 用户层无覆盖）
  当 registry list
  那么 四行 {id:standard,ptc,minimal,cordis} 按 order 1/2/3/4 升序；isDefault 仅 standard

场景: broken 行如实
  假设 用户层加一行 preset 重复 id=standard
  当 registry list
  那么 两行均列且 broken 文案指名重复/冲突（entryListProblem 对位）

Rule: REQ-FR-WEB-AGENT-PRESETS-2 — remoteExportList

场景: roster 形状
  假设 四行装配
  当 agentPresets.remoteExportList
  那么 {presets:[...]} 每行 isDefault/order 键形逐字；无 broken 键的行不出现该键

Rule: REQ-FR-WEB-AGENT-PRESETS-3 — readDocument

场景: content YAML 渲染
  假设 standard preset 行 plugins 含 persona 与 tool-bash（!!js disabled 条件）
  当 agentPresets.readDocument{agentPreset:"standard"}
  那么 content YAML 含 id/name/config 行序与 `disabled: !!js ...` 原样表达式；顶层键 agentPreset/name（如声明）

场景: 未知 id
  假设 id="no-such"
  当 readDocument{agentPreset:"no-such"}
  那么 agent-preset/not-found {agentPreset:"no-such", available:[standard,ptc,minimal,cordis]}，消息逐字

Rule: REQ-FR-WEB-AGENT-PRESETS-4 — select

场景: blank 会话选择成功
  假设 新建会话（零轮次）；registry 四行
  当 agentPresets.select{agentId:<blank>, agentPreset:"ptc"}
  那么 应答 "ptc"；日志追加 agent-preset/selected {agentPreset:"ptc"}；投影 agentPreset="ptc"；$events 收到事件载荷

场景: 已开轮次拒绝
  假设 会话已完成一轮（turnBoundary.lastTurn=1）
  当 select
  那么 agent-preset/locked {sessionId, agentPreset}，消息 `This session has already started` 逐字；日志无追加

场景: 幂等与未知与 broken
  假设 会话投影已是 ptc；另一调用点名 no-such；第三调用点名 broken 行
  当 select 三连
  那么 幂等应答 "ptc" 无第二次 append；not-found 逐字；invalid {agentPreset, reason} 逐字

场景: select 后 headless 拒绝链
  假设 会话被 select 到 ptc 后 dispose
  当 fr headless --session-id <该会话>
  那么 拒绝消息 `runs under agent preset "ptc", which the one-shot runner does not compose`（既有 adopt 面，钉端到端形状）

Rule: REQ-FR-WEB-AGENT-PRESETS-5 — session.create 链

场景: create 带 agentPreset
  假设 registry 四行
  当 session.create{agentPreset:"minimal"}
  那么 应答 {sessionId, agentPreset:"minimal"}；header.meta.agentPreset=minimal

场景: create 未知 preset
  假设 agentPreset="no-such"
  当 session.create
  那么 agent-preset/not-found 词表逐字；会话未创建

场景: blank 复用换 preset（locked 转 minted）
  假设 已存在 blank 会话（投影 standard）；create{agentPreset:"ptc", sessionId:<blank>}
  当 create 走复用链
  那么 select 成功 → 应答 agentPreset="ptc"；若目标 locked（已开轮次）→ 转 minted 新会话（dsh reuseLive locked 分支逐字）

场景: 非 blank 复用点名 → conflict
  假设 会话已开轮次；create{sessionId:<该会话>, agentPreset:"ptc"}
  当 create
  那么 agent-preset/conflict {sessionId, requestedPreset} 消息逐字

Rule: REQ-FR-WEB-AGENT-PRESETS-6 — 描述符与白名单

场景: descriptor 与聚合派发
  假设 boot 后描述符注册
  当 /api/agentPresets/remoteExportList
  那么 fr-web-api 认领转发；/api/agentPresets/bogus → invocation-unavailable

场景: 事件转发接线
  假设 select 成功 emit
  当 网关自监听
  那么 $events 收到 {event:"agent-preset/selected", args:[<载荷>]}

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SETTINGS

## Source Trace

- doc/appendix-web-v3.md §8.4/§9.1（fr-agent-preset 行）/§11.3（三端点行号）/§11.8（agent-preset/selected）
- PRD 19.2 条 52（全量裁决：装配行声明/registry 本体/select 写入链/不 mount 登记/web 档四行）
- dsh 检出 687f282e：packages/preset/agent-preset-registry/src/{index,types,preset,session,mount,definition}.ts、packages/preset/agent-preset/src/index.ts、packages/bundle/web-app/{cordis.patch.yml:586,presets/*.patch.yml}、packages/api/session-controller/src/{agent,commands}.ts、packages/subagent/tool-subagent/src/preset-selection.ts（fr-subagent 能力位既有）
- fr 既有承载：crates/fr-subagent（PRESET_SELECTED_EVENT declare+fold 注册）、crates/fr-session（header agentPreset/vocabulary）、crates/fr-agent-loop（turn_boundary）、crates/fr-headless（adopt.rs preset 拒绝链）、crates/fr-web-api（session.create agentPreset 既有）
- confidence: high
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-PLAN-GOAL title="Web plan/goal 面板与导出（M5 W3-c 切片模型）" tags=web,entry,rpc,projection,goal source=doc/appendix-web-v3.md#8.4 -->
## Problem

composer 区两块面板与导出入口：plan 模式 chip（`session.projections`/`session.control` 的 `plan` projection 客户端视图 + `commands.execute('/plan off')` 退出）、goal 长期目标条（`goals.*` 编辑面 + `goal/activation-changed` 实时 activation 徽标）、会话导出按钮（`/api/session.export` ZIP/HEAD 下载接线）。dsh 真源（全链）：plan 投影单元（plan-mode/src/index.ts:129-168——wire.view 裁剪 `{active,pending}`、client view schema；ui-plan/src/client/PlanModeControl.tsx——`pending ? !active : active` 显隐判据 + exitPlanMode）；goal 投影单元（goal/goal/src/index.ts:167——wire.view=`state.current`，SessionProjectionMap.goal=`GoalProjection|null`；goal/goal/src/index.ts:496-516 setActivation——activation 边仅在实际变化时发布，载荷 `{sessionId, goal?:{id,revision,activation}}`、clear 后无 goal 键；ui-goal/src/client/{GoalBar.tsx,activation-source.ts,slots.ts}——phase 标签表 active/paused/blocked、complete 不渲染条、active+armed 显暂停、paused 或 active+disarmed 显续跑、编辑走 inline 表单、pendingRef 防同帧双 CAS）；客户端投影值仓库（api/session-controller/src/client/sessions/projection-store.ts——`sequenced` 行高 seq 胜、`cached` 行无 seq 让位一切 sequenced 写、baseline 丢弃全部 cached 再播种）。fr 既有承载与缺口：goals.* 七法（REQ-FR-WEB-INTERACTION-2 已交付）、`/api/session.export` ZIP/HEAD（REQ-FR-WEB-API 已交付）、plan/goal 投影注册+push 链（W0 起）；三处真缺口——(a) fr push 值形状泄露宿主 fold 状态（plan 推 PlanUnitState 四键而非 wire view 裁剪 `{active,pending}`、goal 推 GoalProjectionState 三键而非 `current`），浏览器按 dsh 客户端视图 schema 解析必失败；(b) `goal/activation-changed` 白名单标 Live 但 fr 生产者侧在 M1「无消费者即丢弃」裁决下从未 emit（goal 面板消费者入场，装配完备性=消费方存在即注册义务存在；credentials 两个 Live 事件的生产者缺口归 credentials 面切片，不在本片）；(c) 前端 plan/goal 面板与导出按钮未消费。

## Requirements

- [REQ-FR-WEB-PLAN-GOAL-1] 投影客户端视图形状 MUST（dsh wire.view 语义）：fr 四键 push 值与 `session.projections`/`session.control` baseline 交付给浏览器的每键值必须是 dsh 客户端视图形——`todos`=状态全量（dsh `view: state => state`）、`goal`=`state.current`（`GoalProjection|null`；非 null 时 `{goal,roundsStarted,createdAt,updatedAt}` 键序逐字）、`plan`=裁剪视图 `{active,pending}`（pending=`(running?.wanted ?? wanted) 存在且 ≠ active`）、`userQuestions`=`state.questions`。宿主 fold 状态（PlanUnitState 四键、GoalProjectionState 三键）绝不跨 wire。`session.projections` 应答与 control baseline/projection 替换帧同形受益（同一 push 值源）。
- [REQ-FR-WEB-PLAN-GOAL-2] goal/activation-changed 生产者 MUST（dsh setActivation :496-516 + types.ts :150）：fr-tools-builtin goal 激活机在实际 activation 变化点（commit 应用臂与 pending 清除臂）发布 `goal/activation-changed`（复制的 emit vtable，llm/adapters-updated 判例同形）；载荷 `{sessionId, goal:{id,revision,activation}}`，投影缺失/失败或无 current goal 时省略 goal 键（`{sessionId}`）；activation 未变不发布（dsh `if (runtime.activation === activation) return`）。白名单 provision Live 断言与现实对齐（fr-web-gateway 自监听广播即达 `$events`）。审批侧 credentials 两个 Live 事件（credentials/record-updated、credentials/reference-updated）的生产者缺口不在本片范围，其白名单条目维持 Live 分类（网关监听无害），生产者落地归 credentials 面切片并在该切片合同点名。
- [REQ-FR-WEB-PLAN-GOAL-3] plan chip 前端 MUST（dsh PlanModeControl + 样本页 planChip 几何）：值源=本会话 `plan` 投影客户端视图（follow snapshot `projections.values.plan` 播种 → control 替换帧与 follow 后续事件帧驱动更新，高 seq 胜、cached 让位——projection-store 语义）；显隐判据 `pending ? !active : active`（undefined=能力缺席不渲染）；点击退出经 `commands.execute{agentId,line:'/plan off',submittedAttachments:[]}`，失败呈现错误文本不伪造成功；几何/类名逐值样本转写（planChipWrap/planChip/planChipGlyph/planRest/planExit）。
- [REQ-FR-WEB-PLAN-GOAL-4] goal bar 前端 MUST（dsh GoalBar + activation-source + 样本页 goalDock/goalBar 几何）：值源=`goal` 投影客户端视图（GoalProjection|null；complete/absent 不渲染条）；编辑面=goals.get 初始读 + `goals.edit{agentId,ref{ id,revision},request:{objective}}` inline 表单 + `goals.pause`/`goals.resume`/`goals.clear`（ref=投影 current goal 的 `{id,revision}` CAS；错误呈现 `{code,message}` 文本）；activation 徽标=goals.get 活跃读播种 + `goal/activation-changed` 订阅实时刷新（按 payload.sessionId 过滤；clear 事件无 goal 键=清空徽标）；按钮显隐=dsh GoalBar 判据（active+armed 显暂停、paused 或 active+disarmed 显续跑、编辑/清除恒显）；pendingRef 同帧双 CAS 防抖；几何/类名逐值样本转写（goalDock/goalBar/goalGlyph/goalLabel/goalObjective/goalActions/goalIconBtn）。
- [REQ-FR-WEB-PLAN-GOAL-5] 会话导出接线 MUST（W1-d 路由消费）：会话菜单导出动作经 `GET /api/session.export?sessionId=<id>`（HEAD 探测同路由；成功=浏览器下载 ZIP；4xx/5xx 呈现错误文本不伪造成功）；凭据 cookie 随请求同源携带（fetch credentials:'include' 判例）；前端只接线既有路由，不改路由语义（REQ-FR-WEB-API 既有）。

## Scenarios

Rule: REQ-FR-WEB-PLAN-GOAL-1 — 投影客户端视图形状

场景: plan 键裁剪视图
  假设 fr-tools-builtin 收到 plan/mode 事件（active=true）
  当 projection push 链交付 plan 键值
  那么 值恰为 {"active":true,"pending":false} 两键；无 wanted/running/activeAtLastHeader 宿主键

场景: goal 键裁剪视图
  假设 目标已创建（current=GoalProjection）
  当 projection push 链交付 goal 键值
  那么 值为 {"goal":{...},"roundsStarted":N,"createdAt":T,"updatedAt":T}；clear 后值为 null（非三键宿主形）

Rule: REQ-FR-WEB-PLAN-GOAL-2 — activation 事件生产者

场景: 暂停目标发布激活边
  假设 会话有 active goal（activation=armed）
  当 goals.pause 成功（activation 翻 disarmed）
  那么 bus emit goal/activation-changed {sessionId, goal:{id,revision,activation:"disarmed"}}；网关 $events 收到同载荷

场景: 激活未变不发布
  假设 会话有 active goal（activation=armed）
  当 goals.edit（不改 activation）
  那么 无 goal/activation-changed 发布（日志有 goal/change 但事件面无新帧）

场景: 清除目标省略 goal 键
  假设 会话有 goal 且 activation=disarmed
  当 goals.clear 成功
  那么 事件载荷恰为 {sessionId}（无 goal 键）

Rule: REQ-FR-WEB-PLAN-GOAL-3 — plan chip

场景: 计划模式 chip 显示与退出
  假设 会话 plan 投影 {active:true,pending:false}
  当 渲染 composer 区
  那么 planChip 显示；点击后 commands.execute('/plan off') 发出；投影 {active:false} 后 chip 消失

场景: 能力缺席不渲染
  假投 会话无 plan 投影值（undefined）
  当 渲染 composer 区
  那么 planChipWrap 不出现在 DOM

Rule: REQ-FR-WEB-PLAN-GOAL-4 — goal bar

场景: 编辑目标走 CAS
  假设 goal 投影 current {id,revision,objective,phase:'active'}
  当 编辑提交新目标文本
  那么 goals.edit{agentId,ref:{id,revision},request:{objective}} 发出；成功后条内文本更新

场景: paused 显续跑 armed 显暂停
  假设 投影 phase='paused'、activation='armed' 的 active goal 各一会话
  当 渲染 goal bar
  那么 paused 会话显续跑钮（resume）、armed active 会话显暂停钮（pause）；complete 会话不渲染条

场景: activation 事件实时刷新徽标
  假设 goal bar 已挂载（goals.get 已播种 armed）
  当 goal/activation-changed {sessionId:<本会话>, goal:{...,activation:'disarmed'}} 到达
  那么 徽标更新为 disarmed 文案；其它会话的事件不触碰本条

场景: 错误呈现不伪造
  假设 goals.resume 因 revision 过期被域拒绝（GOAL_REVISION_MISMATCH 族）
  当 点击续跑
  那么 条内呈现 {code,message} 文本行；条不消失、值不伪造更新

Rule: REQ-FR-WEB-PLAN-GOAL-5 — 导出接线

场景: 导出下载
  假设 会话 s1 存在且可导出
  当 点击导出
  那么 GET /api/session.export?sessionId=s1 发出（cookie 同源携带）；ZIP 字节落地下载

场景: 导出失败如实
  假设 sessionId 不存在
  当 点击导出
  那么 404 应答呈现错误文本行；不落下载、不伪造成功

## Dependencies

- REQ-FR-WEB-INTERACTION
- REQ-FR-WEB-RPC
- REQ-FR-WEB-EVENTS
- REQ-FR-WEB-COMPONENTS
- REQ-FR-SESSION-PROJECTIONS

## Source Trace

- 拆出于 REQ-FR-WEB 附录条款 7（plan mode 与 goal 面板）与条款 3/4 的消费侧（2026-11-23 逐切片需求模型）
- PRD 19.2 偏差登记：投影 wire view 形状根修（宿主 fold 状态不跨 wire，dsh ProjectionDefinition.wire.view 语义补齐）与 goal/activation-changed 生产者补齐（M1 无消费者裁决撤销，消费方入场）
- dsh 检出 687f282e：packages/plan/plan-mode/src/index.ts:129-168（wire.view 裁剪）、packages/client/ui-plan/src/client/PlanModeControl.tsx、packages/goal/goal/src/index.ts:167（wire.view=state.current）/:496-516（setActivation）、packages/goal/goal/src/types.ts:107-152、packages/client/ui-goal/src/client/{GoalBar.tsx,activation-source.ts,slots.ts,index.ts:90-145}、packages/api/session-controller/src/client/sessions/projection-store.ts、packages/api/remotes/src/remote-events.ts:39
- fr 既有承载：crates/fr-tools-builtin（states() push 链/goal_service 激活机/plan_controller）、crates/fr-session-projections（push 注册/view 面/checkpoint）、crates/fr-web-api（session.projections 读面 + interaction goals 派发 + export 路由）、crates/fr-web-gateway（session.control 基线/替换帧 + 白名单广播）、web/src（transport stream/events + state app-store）
- confidence: high
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-WORKSPACE title="Web workspace 工作区注册表与文件面（M5 W4-a 切片模型）" tags=web,entry,rpc,workspace,storage source=doc/appendix-web-v3.md#8.5 -->
## Problem

Web 侧栏的 workspace 分组（工作区 CRUD/排序/归档/pin + 会话按 cwd 归组）与右栏文件页签（只读预览/目录列表/变更观察）。dsh 真源（全链）：workspace-controller（api/workspace-controller/src/{index.ts 268 行,commands.ts 252,feed.ts 196,types.ts 176}——十法 + follow stream；错误码 workspace/invalid-path|name-conflict|session-active|move-invalid|not-found、gateway/bad-request（rename 空标题/pin archived）、session/not-found 映射；follow 帧 baseline/upsert/remove/order/archived/pinned + access 过滤降级 replace）；workspace 底座（packages/workspace/workspace/src/index.ts 909——domain `workspace` v2（global state {initialized,defaultWorkspaceId?,workspaceIds,archivedSessionIds,pinnedSessionIds,pendingMutation?} + workspaces 表 {path,title,sessionIds,createdAt,updatedAt}）、realpath=唯一 canon、bootstrap 按 session 头 cwd 分组（newestAt 降序 + path localeCompare）、pendingMutation 两写恢复、enqueue 串行写链、archive 拒绝经 session-activity waterfall、stopActivity 经 session-stop parallel；entity.ts 222——mutate 单写路径（updatedAt 戳 + 候选修剪）；paths.ts 57——fullyQualifiedWorkspacePath/defaultWorkspaceTitle/realpathNormalize）；workspace-files（api/workspace-files/src/index.ts 466——workspaceFileScope lookup（header.cwd ?? sandboxPolicy.workspaceRoot）、read 行窗口（maxBytes 2MiB 页帽、NUL/非 UTF-8 拒 not-text）、readBytes（整文件帽 32MiF/字节窗口帽/baseFile 相对解析）、stat、list（workspace 内约束 maxEntries 2000 截断 + workspace 相对路径应答）、changes stream（fs/observed 过滤 + ready/change 帧；越界拒 outside-workspace、watch 不可用拒 watch-unsupported）；changes.ts 162——target 匹配（targetKey）+ stat 投影 {absolutePath,version}|{absent:true}）。fr 既有承载：fr-storage domain 面（global+table+两阶段 open）、fs 面 1001-1015 全读（METHOD_WATCH=1015 结构性拒绝「Filesystem watching is not supported by this provider.」——Q105′A 既记 watcher 未落地）、session-persistence persisted-list（header.cwd）、fr-web-api Services。缺口：workspace 域与注册表全缺、fr-schedule 式投递无 workspace 对位、web 适配器 15 端点（十 unary + follow stream + workspaceFiles 四 unary + changes stream）全缺、前端侧栏分组与文件页签未消费。

## Requirements

- [REQ-FR-WEB-WORKSPACE-1] workspace 域与注册表 MUST（dsh spec.ts/index.ts 1:1）：fr-workspace 打开 fr-storage 域 `workspace` v2（global state 五键 + 可选 defaultWorkspaceId/pendingMutation + workspaces 表）；create 经 realpath 规范化（fs#resolve）+ 目录校验（非目录拒 `workspace/invalid-path`，path 进 details）+ 同 canon 幂等返回 {workspace,created:false} + 新行 prepend 进 workspaceIds + pendingMutation 两写协议（create：marker→record→order+清理；delete：order→marker→record 删除→清理；恢复臂=启动期 marker 存在且 order 无该 id → 补 record 删除）；rename 空白标题拒 gateway/bad-request、重名拒 workspace/name-conflict {name}；delete 未知 id 幂等 false→ workspace/not-found 映射在 commands 层；insertBefore DOM-insertBefore 语义（无锚=append；锚不在 order 或 id 不在 order → workspace/not-found）；insertSessionBefore（会话/锚不在账内 → workspace/move-invalid {workspaceId,sessionId,beforeSessionId?}）；archiveSession（未知会话（live+persisted 均无）→ session/not-found {sessionId}；active 拒绝臂=dsh waterfall 在 fr 无多 provider composition，M5 owner-only 语义=无 activity provider 恒空 → 不拒（dsh「composition without providers archives freely」逐字）；stopActivity=true 同样无 provider → 无操作（dsh「providers stop that work」空集逐字）；archiving 同写清除 pin）；unarchive/unpin 幂等不写；pinSession（archived → gateway/bad-request dsh 文本逐字；未知 → session/not-found；已 pin 幂等）；全部写操作经串行写链（enqueueOperation 判例：Mutex 串行 + 每操作前 recoverPendingMutation）；timestamps ISO-8601（createdAt 建时戳死、updatedAt 每次接受写入戳）。
- [REQ-FR-WEB-WORKSPACE-2] bootstrap 与会话归组 MUST（dsh index.ts bootstrap 1:1）：初始化（initialized=false）时从 session-persistence persisted-list 的 header.cwd 分组建工作区（canonical cwd 分组、组内 newestAt 降序 + path localeCompare 排序、每组取未被账内会话建行、updatedAt/createdAt=newest header 时刻）；已初始化且表非空时重建 header 索引（候选过滤视图用）；会话归组视图=record.sessionIds 的过滤投影（cwd 缺失/解析失败/canonical ≠ workspace path/头缺失的候选不返回——missing-cwd-ENOENT 候选保留、其它 fs 失败不保留；后续 mutation 落盘修剪）；live 会话 attach 时 header cwd canonical == path 才入账（attach 幂等）。
- [REQ-FR-WEB-WORKSPACE-3] workspaceFollow stream MUST（dsh feed.ts + index.ts follow 1:1）：open 产 baseline（items=registry 顺序全量 + archivedSessionIds + pinnedSessionIds）+ 尾订阅（fr-storage `domain/changed` bus 过滤 domain=='workspace'）；帧序与判据逐字——order 表 '' put：新 id 逐个 upsert（registry 引用缺失 fail-loud 内部错误）→ order 变化发 order 帧 → archived/pinned 变化各发 archived/pinned 帧；workspaces 表 deleted → remove 帧；put → upsert（record 解码）；owner 语义下 access 过滤恒全通过（M5 无非 owner workspace 策略——filtered() 结构保留 + 钉测用 fake decider 验过滤/replace 降级路径）；stream 生命周期=adapter-poll 尾型（网关 16ms tick require webApi#METHOD_STREAM_POLL，适配器转发 fr-workspace 增量读面）。
- [REQ-FR-WEB-WORKSPACE-4] workspaceFiles 读面 MUST（dsh index.ts 1:1）：scope 解析=sessionId → header.cwd ?? working-directory 默认（无 cwd 时 sandbox root 对位=fr-working-directory defaultDirectory）；read（行窗口 1-based、offset/limit 默认 1/maxLines=5000、limit>5000 拒 gateway/bad-request、页字节帽 2MiB 超=workspace-file/too-large {path,limit}、NUL=not-text、非 UTF-8=not-text、目录/符号链接最终组件=not-regular-file {path,kind}、缺=not-found、应答 {absolutePath,version,bytes?,offset,text,lines,eof}）；readBytes（整文件帽 32MiB、窗口帽 maxBytes 2MiB、offset+length safe-integer 校验、baseFile 相对解析（空/绝对/带 scheme/含 NUL 拒 gateway/bad-request）、应答 {…,offset,data,eof}）；stat（{absolutePath,version,bytes?}）；list（非目录拒 not-directory、resolve+contains 越界拒 workspace-file/outside-workspace {path}、maxEntries 2000 截断 truncated:true、应答 path=workspace 相对路径（根=''）+entries {name,type,size?}）；字节应答 multipart 化归网关既有 attachments 通道（16 MiB 单回复上限判例——readBytes 帽 32MiB > 16MiB 需 bodyStream 游标或 16MiB 内帽裁定，合同 Decisions 定）；文件读不走 workspace 内约束（dsh「read follows the composed filesystem's read access, including paths outside the workspace」逐字——只有 list/changes 目录面受 workspace 约束）。
- [REQ-FR-WEB-WORKSPACE-5] workspaceFiles.changes stream MUST（dsh changes.ts 语义在 fr watcher 缺席下的真臂）：stream open → fs#watch(1015) 真实调用 → 结构性拒绝「Filesystem watching is not supported by this provider.」→ `workspace-file/watch-unsupported` {path} error 帧终流（dsh watch 不可用臂逐字——不是功能砍除，是 fs-local watcher 落地前的真实 refusal；watcher 底座归后续切片）；目录越界校验先行于 watch（resolve+contains → outside-workspace）；Q105′A 既记不改。
- [REQ-FR-WEB-WORKSPACE-6] 前端侧栏分组 MUST（样本页 wbRoot/projectRow/groupSection 几何）：侧栏会话列表按 workspace.follow baseline 分组渲染（projectRow=workspace 标题行、组内 sessionRow=既有列表行组件、归档会话不进组、pinned 组置顶置序——dsh pin 语义「ahead of unpinned」）；无 workspace 数据时回落扁平列表（既有行为，能力缺席不破坏既有面）；文件页签（右栏 filesPane）按 workspaceFiles.list 渲染目录树（level/item/row/rowText 类名逐值样本转写）+ workspaceFiles.read 文本预览；错误如实呈现不伪造树。

## Scenarios

Rule: REQ-FR-WEB-WORKSPACE-1 — 域与注册表

场景: create 规范化与幂等
  假设 目录 /tmp/ws-a 存在（含符号链接别名 /tmp/link-a → /tmp/ws-a）
  当 workspace.create{path:'/tmp/link-a'}
  那么 记录 path=canonical（/tmp/ws-a）；再 create{path:'/tmp/ws-a'} 答 created:false 同 workspaceId

场景: create 非目录拒绝
  假设 /tmp/file-a 是普通文件
  当 workspace.create{path:'/tmp/file-a'}
  那么 workspace/invalid-path {path}；无行写入

场景: rename 空标题与重名
  假设 已有 ws1（title=alpha）与 ws2
  当 workspace.rename{workspaceId:ws2,title:'  '} → gateway/bad-request；rename{workspaceId:ws2,title:'alpha'} → workspace/name-conflict {name:'alpha'}

场景: insertBefore 锚缺失
  假设 order=[w1,w2]，w3 不存在
  当 workspace.insertBefore{workspaceId:w1,beforeWorkspaceId:w3}
  那么 workspace/not-found {workspaceId:w3}

场景: pin archived 拒绝与 archive 清 pin
  假设 会话 s1 未归档未 pin
  当 workspace.pinSession{s1} → {pinnedSessionIds:[s1]}
  当 workspace.archiveSession{s1} → {archivedSessionIds:[s1]} 且 pinnedSessionIds=[]

场景: delete 幂等两写恢复
  假设 ws1 在册
  当 workspace.delete{workspaceId:ws1} → {deleted:true}；再 delete → workspace/not-found {workspaceId:ws1}
  当 启动时 pendingMutation={delete,id:X} 且 order 无 X
  那么 启动补 X 的 record 删除后清 marker（恢复臂）

Rule: REQ-FR-WEB-WORKSPACE-2 — bootstrap 归组

场景: 冷启动按 cwd 建组
  假设 持久层有 s1(cwd=/tmp/ws-a, t=100) 与 s2(cwd=/tmp/ws-a, t=200) 与 s3(cwd=/tmp/ws-b, t=300)
  当 fr-workspace 首次激活（initialized=false）
  那么 建 ws(/tmp/ws-b,[s3],createdAt=300) 与 ws(/tmp/ws-a,[s2,s1],createdAt=200)；order 按 newestAt 降序=[ws-b,ws-a]

场景: 候选过滤投影
  假设 ws-a 账内 [s1,s2]，s2 现存头 cwd 改为 /tmp/other
  当 registry 列出 ws-a
  那么 sessionIds=[s1]（s2 canonical 失配被过滤）；无写入发生

Rule: REQ-FR-WEB-WORKSPACE-3 — follow stream

场景: baseline 与 order 帧
  假设 注册表 [w1,w2]
  当 workspace.follow 开流
  那么 首帧 baseline{items:[w1view,w2view],archivedSessionIds:[],pinnedSessionIds:[]}
  当 workspace.insertBefore{w2, before:w1} 落盘（domain/changed order 表）
  那么 后续帧恰为 {type:'order',workspaceIds:[w2,w1]}

场景: upsert 与 remove
  假设 follow 已开（baseline 已交）
  当 workspace.create{path:'/tmp/ws-new'} 落盘
  那么 {type:'upsert',workspace:{...}}；当 delete 该 workspace 落盘 → {type:'remove',workspaceId}

场景: rename 推 upsert
  假设 follow 已开
  当 workspace.rename{w1,title:'beta'} 落盘
  那么 {type:'upsert',workspace:{workspaceId:w1,title:'beta',...}}

Rule: REQ-FR-WEB-WORKSPACE-4 — 文件面

场景: read 行窗口与页帽
  假设 文件 100 行、maxLines=5000
  当 workspaceFiles.read{scope,path,range:{offset:2,limit:3}}
  那么 {offset:2,text:'第2行\n第3行\n第4行',lines:3,eof:false,version,absolutePath}

场景: NUL 拒绝
  假设 文件含 NUL 字节
  当 workspaceFiles.read
  那么 workspace-file/not-text {path}

场景: list 越界拒绝
  假设 workspace root=/tmp/ws-a，目标 /tmp/outside
  当 workspaceFiles.list{scope,path:'/tmp/outside'}
  那么 workspace-file/outside-workspace {path}

场景: list 截断与相对路径
  假设 目录 2500 项
  当 workspaceFiles.list{scope,path:''}
  那么 entries=2000 项 truncated:true path=''

场景: readBytes 窗口
  假设 文件 100 字节
  当 workspaceFiles.readBytes{scope,path,options:{range:{offset:10,length:5}}}
  那么 {offset:10,data:<5字节>,eof:false}

Rule: REQ-FR-WEB-WORKSPACE-5 — changes 真臂

场景: watch 不可用如实终流
  假设 fs#watch 为结构性拒绝（fr fs-local watcher 未落地）
  当 workspaceFiles.changes{scope,path:'notes.md'} 开流
  那么 error 帧 workspace-file/watch-unsupported {path:'notes.md'} 且流终

场景: 越界目录先行拒绝
  假设 目标目录在 workspace 外
  当 workspaceFiles.changes{scope,path:'../outside'}
  那么 workspace-file/outside-workspace {path} error 帧（不经 watch）

Rule: REQ-FR-WEB-WORKSPACE-6 — 前端分组

场景: 侧栏按工作区分组
  假设 workspace.follow baseline items=[{title:'fly-rafter',sessionIds:[s1,s2]}]
  当 渲染侧栏
  那么 projectRow 'fly-rafter' 下组内 sessionRow s1/s2（类名 wbRoot/groupSection/projectRow/sessionRow 逐值）

场景: 能力缺席回落扁平
  假设 workspaceFollow 流 error 终
  当 渲染侧栏
  那么 扁平 sessionList 照常（session.list 数据源）；无空分组壳

场景: 文件树渲染与预览
  假设 workspaceFiles.list 返回 entries=[{name:'crates',type:'directory'},{name:'CLAUDE.md',type:'file',size:1024}]
  当 渲染文件页签
  那么 level/item/row 行渲染；点击文件行发 workspaceFiles.read 并渲染文本预览

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SESSION-STREAM
- REQ-FR-WEB-COMPONENTS
- REQ-FR-SESSION-PROJECTIONS

## Source Trace

- 拆出于 REQ-FR-WEB 附录 §8.5 roster 表 workspace/workspaceFiles 两行（2026-11-23 逐切片需求模型）；W4 用户裁决（2026-11-26）：三子片、terminal=fr-shell band、stream 尾型=adapter-poll、schedule 平移
- dsh 检出 687f282e：packages/api/workspace-controller/src/{index.ts,commands.ts,feed.ts,types.ts,default-directory.ts,default-workspace.ts}、packages/workspace/workspace/src/{index.ts,entity.ts,spec.ts,paths.ts,types.ts}、packages/api/workspace-files/src/{index.ts,changes.ts,types.ts}
- fr 既有承载：crates/fr-storage（domain 面 global/table/两阶段 open + domain/changed emit）、crates/fr-tools-builtin fs 面（1001-1015 读词表 + watch 结构性拒绝 Q105′A）、crates/fr-session（persisted-list header.cwd）、crates/fr-web-api（Services/adapter-poll 转发）、crates/fr-working-directory（defaultDirectory 对位 sandbox root）
- 偏差登记（PRD 19.2 草条，随本片落 PRD）：(a) fr fs#watch 结构性拒绝期 changes=watch-unsupported 真臂（dsh watch 可用；fs-local watcher override 落地后翻真帧）；(b) session-activity/stop provider composition 在 fr 无多 provider 水面 → archive 不拒/stop 无操作（dsh 空 provider 集逐字，非降级）；(c) M5 owner-only 下 workspace follow 的 access 过滤臂保留结构、fake decider 钉测
- confidence: high
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-SCHEDULE title="Web 定时任务面：fr-schedule 服务插件平移与 schedule 五法（M5 W4-b 切片模型）" tags=web,entry,rpc,schedule,storage source=doc/appendix-web-v3.md#8.5 -->
## Problem

Web 定时面三消费面（header 钟形按钮 + schedMenu popover、viewSchedule 任务管理页 + 交付历史、schedule_create Turn 级创建卡片）需要的后端承载：dsh 真源（全链）：schedule/schedule（index.ts 471——ScheduleService：storage 域 `schedule` v1 tasks 表两阶段 open（key≠record.id 拒）、serialize FIFO 链、create（恰一 selector、title 必填 trim≤120、subagent 拒、queue-time now 锚）、list（storage 序 active 过滤）、catalog（scheduledAt localeCompare→id、record 展开 + sessionId/status/可选 lastDelivery）、history（limit safe-integer 1..100 否则 throw invalid_rule；task/sessionId 错位→{id,code:'schedule_not_found'}；delivery-history.ts 77 行 deliveryHistoryOf 回落 lastDelivery 单条+earlierRecordsUnavailable、deliveryHistoryPage before=messageId 游标 findIndex、-1→delivery_cursor_not_found、newest-first、prompt 可选、nextBefore=start>0 时最旧 messageId、retention 回显）、delete（serialize 内幂等 not_found 值形）、update（refusal/not_found/schedule_ended 值形、resolveScheduleUpdate CAS：expected 深比较→conflict、retainedTitle、scheduleTitle/schedulePrompt 校验、changedRecord 等价 timing 保 committed target 否则按 create 语法重算）、emitChanged（写后 emit schedule/changed 无载荷）、workspace archive admission（session-activity waterfall + session-stop——fr 无 provider 水面，W4-a 判例同型不接）、runtime.ts 166——单 timer、requestDrive 重算、drive（due 组批、recurring 同 session 批、followup→flush 确认→commit appendDelivery、失败 failed 集）、dispose 排空；types.ts 480——六种 record（after/at/every/daily/weekly/cron）、ScheduleCatalogEntry/ScheduleView(state+deliveryMode:host)/九错误码（invalid_prompt/invalid_selector/invalid_rule/invalid_time_zone/not_future/time_out_of_range/frequency_too_high/subagent_session/internal_error）/ScheduleUpdateMiss/ delivery history 形状、'schedule/changed'() 无载荷 emit；update.ts 179——validateChange（keys 恰 kind+selector）、retainedTitle、withContent、changedRecord 五臂等价判定；storage.ts 60——scheduleTaskSchema 严格键集 + lastDelivery-matches-latest refine + messageId 唯一）；tool-schedule/index.ts 590——四工具经 ctx.schedule 服务面（scheduleView 投影 state=now>=target?'overdue':'scheduled'+deliveryMode:'host'；validateCreateArgs/validateUpdateArgs/timingChange/subagentCallerRefusal 本地校验；operationError=值形错误直传；internalError='The schedule schedule operation failed.'——逐字 'The schedule operation failed.'）。fr 既有承载：fr-tools-builtin/src/schedule/ 5579 行已全量实现（domain 1604/occurrences 1755/service 1271/runtime 406/tools 505；Schedules 服务+ScheduleSeams 七法+runtime 线程+两阶段 open；WireScheduleSeams：storage-domain 三读写+agent#followup+session-persistence#flush+emit schedule/changed+delegation_depth 恒 0；四工具注册行 METHOD 113-124+service.rs 分派+BuiltinTools.schedules）。缺口：fr-schedule crate 是 W0 骨架（只答 describe）——dsh 同构（schedule/schedule 独立 package）要求平移为独立插件；web 适配器 schedule 五法全缺；forwarded_events 表 schedule/changed provision=Dead（活源缺席）；前端三消费面零实数据（schedTrigger/schedMenu/viewSchedule/schedCreateCard 全为样本静态形）。

## Requirements

- [REQ-FR-WEB-SCHEDULE-1] fr-schedule 服务插件平移 MUST（用户裁决④逐字：fr-schedule=平移独立插件；fr-tools-builtin 四工具改 require schedule 服务转发）：domain.rs/occurrences.rs/service.rs/runtime.rs 从 fr-tools-builtin/src/schedule 逐字节平移为 crates/fr-schedule/src 模块（语义零漂移：dsh domain/occurrences 已 1:1 落地，平移不改任何判定文本/常量/排序）；插件壳 provide=["schedule"]、inject=["storage-domain","agent","session-persistence"]（dsh ScheduleService.inject 五件的 fr 对位：storageDomain+agents(followup 写面)+sessions(flush)；delegation_depth 保持恒 0——M1 wiring 判例逐字，session-persistence 只供 flush 不供 depth 读）；ShellState 持 Schedules+runtime JoinHandle+signal，dispatch=describe+五法 1..5；激活期两阶段 open schedule 域（key≠record.id→close+refuse，fr 判例逐字）+ runtime spawn 在全部 fallible 步后（插件线程判例）；teardown=signal.shutdown+join+storage-domain CLOSE（进程内再激活判例）；emitChanged 保持 link.emit("schedule/changed") 无载荷。
- [REQ-FR-WEB-SCHEDULE-2] schedule 五法服务面 MUST（dsh @Remote 五签名 1:1）：fr-wire schedule band 增 METHOD_LIST=1/METHOD_CATALOG=2/METHOD_HISTORY=3/METHOD_DELETE=4/METHOD_UPDATE=5；应答载荷逐字——list→`{records:[ScheduleRecord]}`（storage 序 active 过滤）、catalog→`{entries:[...record 展开+sessionId,status,lastDelivery?]}`（scheduledAt localeCompare→id）、history→limit 校验（非 safe-integer 或出 1..100→值形 {code:'invalid_rule',message 逐字}；task 缺/sessionId 错位→{id,code:'schedule_not_found'}；命中→deliveryHistoryPage 全形含 retention/nextBefore?）、delete→{id,deleted:true}|{id,deleted:false,code:'schedule_not_found'}、update→refusal/not_found/ended/conflict 值形或 {id,updated,record}；错误信封=域 to_error_value 值形（{code,message}），传输失败才宿主信封（registry_refusal 解包判例不适用——schedule 域答值不答 STATUS_FAILED 信封）。
- [REQ-FR-WEB-SCHEDULE-3] 工具转发面 MUST（dsh tool-schedule 执行序 1:1）：fr-tools-builtin 四工具 execute 改 require(schedule#METHOD_*)；本地校验序不动（agent 缺→internal_error 逐字、subagentCallerRefusal（恒不拒，M1 判例）、validateCreateArgs/validateUpdateArgs/timingChange 纯本地、id trim 校验、update 的 list→catalog miss 臂经转发读面）；转发应答即最终 value（render 的 JSON.stringify 语义在 value.to_string()——现有 render 不变）；schedule/模块的域文件删除、WireScheduleSeams/open_schedule_domain/schedule worker/schedule_signal/BuiltinTools.schedules 字段迁出；跨插件 rlib 直链禁止（wire 值面 JSON），preset 三处 tool-schedule 行 name 改 fr-tools-builtin（真实注册者，tool-jobs 判例同形）。
- [REQ-FR-WEB-SCHEDULE-4] schedule/changed 白名单翻活 MUST：fr-wire forwarded_events 表 schedule/changed provision Dead→Live（fr-schedule 是真实 emit 者）；provision 审计钉测（Live 名单 +1、forwarded emit 12→13）与网关 whitelist gate（12→13 entries）同步；$events 桥按既有 emit 通道转发（无载荷）。
- [REQ-FR-WEB-SCHEDULE-5] web 适配器五法 MUST（dsh Remote 应答形状逐字）：fr-web-api roster 增 schedule 命名空间（list/catalog/history/delete/update 全 global、无 session-scoped 行、无 stream）；descriptor 参数行=list{sessionId}/catalog{}/history{sessionId,id,limit,before?}/delete{sessionId,id}/update{sessionId,id,expected,change?,title?,prompt?}（expected/change 为 any，limit 为 integer）；域值应答直传（含 false 型 {id,deleted:false} / {id,updated:false,code} 与 {code,message} 错误值形）；未知方法→gateway/invocation-unavailable（roster 判例）。
- [REQ-FR-WEB-SCHEDULE-6] 前端定时面消费 MUST（样本页三面几何/令牌不偏离）：(a) header schedTrigger 实数据——catalog 读 + $events schedule/changed 订阅刷新 + 删除钮（delete 后重读，deleting 中禁用）+ aria-label「定时任务 N 个」逐字 + schedRow 行（title/frequency/nextRun 绝对+相对、overdue 行 Date.parse<=now 判据、翻单秒 interval 只在展开期）；(b) viewSchedule 任务管理页实数据——catalog 行列表（tmRow title/frequency/下次运行/已投递次数 lastDelivery 计数经 history）、过滤 tabs（全部/启用中/已完成=status）与搜索框本地过滤、交付历史分页（history limit 100 newest-first、retention 线「历史保留 30 天，逾期记录自动清理」、before 游标加载更早）；(c) schedCreateCard Turn 级卡片随工具渲染链既有面（value 含 state/deliveryMode 视图）；格式化按 dsh schedule-format.ts 忠实转写（formatScheduleFrequency 六臂、nextRunParts、orderScheduleRecords 逾期前置、zh 字典逐字）。

## Scenarios

Rule: REQ-FR-WEB-SCHEDULE-1 — 平移与装配

场景: 插件激活提供 schedule 服务
  假设 web profile boot
  当 fr-schedule 激活完成
  那么 schedule 服务在描述符表可用（web_entry 探点 SERVICES 含 schedule）；fr-tools-builtin 描述符不再含 schedule 域（无 storage-domain schedule open 双挂）

场景: 存储行损坏拒绝激活
  假设 schedule.tasks 存在 key≠record.id 的行
  当 fr-schedule 激活
  那么 两阶段 open 走 REFUSE（stderr 诊断含行键）；激活失败 fail-closed

场景: 工具经转发落行
  假设 agent 会话 s1 调 schedule_create{title,prompt,after_seconds:60}
  当 工具执行
  那么 转发 require schedule#METHOD_CREATE；应答 value 含 {kind:'after',state,deliveryMode:'host'}；storage 域 schedule.tasks 新行 sessionId=s1 status=active；schedule/changed 已 emit

场景: 到期投递经平移 runtime
  假设 s1 存在 after_seconds=1 的任务
  当 runtime 线程 drive
  那么 agent#followup 投递 framing 消息 + session-persistence#flush 确认后行转 inactive 且 lastDelivery/deliveryHistory 落行（appendDelivery 判定随平移原样）

Rule: REQ-FR-WEB-SCHEDULE-2 — 五法服务面

场景: list 过滤与会话隔离
  假设 s1 与 s2 各有 active 任务
  当 schedule#METHOD_LIST{sessionId:s1}
  那么 records 只含 s1 的（storage 序）；s2 不现

场景: catalog 排序与条目形状
  假设 任务 a(scheduledAt=T1) b(T2>T1) 与 inactive c(T0)
  当 schedule#METHOD_CATALOG
  那么 entries 序 [c,a,b]（scheduledAt 升序）；每条含 sessionId/status；c 含 lastDelivery 时条目携带

场景: history limit 越界拒绝
  假设 任务在册
  当 schedule#METHOD_HISTORY{limit:0} 与 {limit:101} 与 {limit:1.5}
  那么 值形 {code:'invalid_rule',message:'Delivery history limit must be a safe integer from 1 through 100.'}

场景: history 游标翻页
  假设 任务 deliveryHistory.records=[m1..m5]（append 序）
  当 schedule#METHOD_HISTORY{limit:2} → records newest-first [m5,m4] nextBefore=m4.messageId
  当 再 {limit:2,before:m4.messageId} → [m3,m2] nextBefore=m2.messageId；{limit:2,before:'ghost'} → {code:'delivery_cursor_not_found'}

场景: delete 幂等值形
  假设 任务 t1 属 s1
  当 schedule#METHOD_DELETE{sessionId:s2,id:t1} → {id,deleted:false,code:'schedule_not_found'}
  当 schedule#METHOD_DELETE{sessionId:s1,id:t1} → {id,deleted:true}；行删除且 saved deliveries 同亡

场景: update CAS 三值形
  假设 任务 t1 属 s1 status=active，expected 与存储一致
  当 update{sessionId:s1,id:t1,expected,change:{kind:'every',every_seconds:同值}} → 等价 timing 保 committed target，updated 反映内容变化
  当 expected 过期 → {id,updated:false,code:'schedule_conflict'}；status=inactive → schedule_ended；sessionId 错位 → schedule_not_found；subagent 绑定（depth>0 注入）→ {code:'subagent_session',message 逐字}

Rule: REQ-FR-WEB-SCHEDULE-3 — 工具转发

场景: 工具本地校验先于转发
  假设 arguments 双 selector 或 prompt 空白
  当 schedule_create/schedule_update 执行
  那么 本地 validate 拒（{code:'invalid_selector'|'invalid_prompt',message 逐字}），无 require 发生

场景: schedule 插件缺席内部错误
  假设 schedule 服务未装配（无 schedule require 路径）
  当 工具执行
  那么 {code:'internal_error',message:'The schedule operation failed.'}（dsh internalError 逐字）

场景: update 工具 miss 臂序
  假设 任务 t 已 inactive 且属 s1
  当 schedule_update{id:t}
  那么 转发 list 未命中 → 转发 catalog 命中（sessionId+id）→ {id,updated:false,code:'schedule_ended'}

Rule: REQ-FR-WEB-SCHEDULE-4 — 事件翻活

场景: changed 事件达 $events
  假设 浏览器 $events 世代已开
  当 schedule.create 落行
  那么 $events 收 {event:'schedule/changed'} 无载荷帧（白名单 emit 通道）

场景: provision 审计同步
  假设 fr-wire forwarded_events 表
  当 跑 provision 钉测与网关 whitelist gate
  那么 schedule/changed=Live；forwarded emit 计数=13；gate「13 entries」

Rule: REQ-FR-WEB-SCHEDULE-5 — web 适配器

场景: schedule.list 端到端
  假设 浏览器已过认证，会话 s1 有 active 任务
  当 POST /api {endpoint:'schedule/list',args:{sessionId:'s1'}}
  那么 200 {records:[record...]}（wire 形逐字；state 字段不在 list 应答——dsh list 返回 record 非 view）

场景: 未知方法如实拒绝
  当 POST /api {endpoint:'schedule/pause'}
  那么 gateway/invocation-unavailable {endpoint}

场景: update 请求对象直传
  假设 浏览器编辑定时任务（expected+change+title）
  当 schedule/update
  那么 adapter 把 expected/change/title 原样进载荷；应答 {id,updated,record} 直传

Rule: REQ-FR-WEB-SCHEDULE-6 — 前端消费

场景: header 触发器计数与行渲染
  假设 catalog=[t1,t2]，t2 scheduledAt 已过
  当 渲染 header
  那么 aria-label「定时任务 2 个」；schedMenu 行 t1（title+frequency+下次运行 绝对+相对）t2（schedMetadataOverdue 行）；删除中行 delete 钮 disabled

场景: changed 事件驱动重读
  假设 schedMenu 已开
  当 $events schedule/changed 帧
  那么 catalog 重读（supersede 在途读）行刷新；connection reset 同臂

场景: 管理页过滤与交付历史
  假设 catalog=[active t1,inactive t2]，t1 history 返回 2 条 + retention {days:30,records:200}
  当 过滤「启用中」→ 仅 t1 行；点开 t1 交付历史 → delivery 行 newest-first + retention 线文本逐字；before 游标按钮发 {limit:100,before}

场景: 管理页删除与失败如实
  假设 t1 在册
  当 点删除 → schedule/delete；成功后行消失（重读确认）；失败 toast 如实（行保留）

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-EVENTS
- REQ-FR-WEB-COMPONENTS
- REQ-FR-SESSION

## Source Trace

- 拆出于 REQ-FR-WEB 附录 §8.5 roster 表 schedule 行（2026-11-23 逐切片需求模型）；W4 用户裁决（2026-11-26）：fr-schedule=平移独立插件、fr-tools-builtin 四工具改 require 转发
- dsh 检出 687f282e：packages/schedule/schedule/src/{index.ts:123-471,runtime.ts,delivery-history.ts,update.ts,storage.ts,types.ts}、packages/schedule/tool-schedule/src/index.ts:235-590、packages/api/remotes/src/remote-events.ts:53（schedule/changed emit 无 resources）、packages/bundle/web-app/{cordis.patch.yml:139-140,presets/*.patch.yml tool-schedule 行}、packages/client/ui-schedule/src/client/{index.ts:84-140,catalog-source.ts:81-191,ScheduleCatalogAction.tsx,schedule-format.ts,session-schedule-state.ts:36}
- fr 既有承载：crates/fr-tools-builtin/src/schedule/*（五文件平移源）、crates/fr-tools-builtin/src/plugin_shell.rs（WireScheduleSeams 2738-2830/open_schedule_domain 2845/注册行 2399-2560/register_tools 循环 260-274）、crates/fr-schedule（W0 骨架壳）、crates/fr-wire/src/services.rs（schedule band 2358-2364、forwarded_events 1755-1760、provision 审计 2642-2671）、crates/fr-web-api/src/roster（workspace 判例形）、crates/fr-storage（域面）、crates/fr-session（persisted-list/flush）
- 偏差登记（PRD 19.2 草条，随本片落 PRD）：(a) delegation_depth 恒 0 维持（M1 wiring 判例；dsh live-agent 深度读面在 fr 的对位=fr-subagent depth 纯函数已落地但 wire 读边缺席，接线归 delegation registry 切片）；(b) workspace archive admission（session-activity/session-stop schedule 臂）不接（fr-workspace 无 provider 水面，W4-a 空 provider 判例同型）；(c) web presets tool-schedule 行 name 改 fr-tools-builtin（真实注册者对位，dsh 行语义=包名 → fr 行语义=注册插件名）
- confidence: high
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-SUBAGENT title="Web 子代理读面：注册协议 view 端点根修 + session.list 子会话行 + subagentCatalog 交付 + 谱系导航与只读 composer（M5 W5-e-2 切片模型）" tags=web,entry,rpc,subagent,projections source=doc/appendix-web-v3.md#8.5 -->
## Problem

Web 端必须能看见并进入子会话：会话头要在子会话上给出谱系徽标与父会话目录切换器，选中子会话后 composer 要换成只读接管面，且 `subagentCatalog` 要能驱动目录树。勘察发现三处缺口，前两处是既有缺陷（非本片引入）但本片数据正踩在上面：

1. **投影交付边缘的 wire view 缺失**：`fr-wire::delivery_view::client_view_of` 只有 `plan`/`goal` 两键的裁剪表，其余已注册投影把**内部 fold 状态**直发浏览器。dsh 的 `ProjectionDefinition.wire.view` 不是恒等：`subagentCatalog` 要物化成 `[{id,createdAt,mode,label?}]`、`subagent` 是 `state.identity ?? null`、`subagentTiming` 是三字段子集、`tokenUsage` 是 `state.totals`、`contextBreakdown` 是 `state.breakdown`、`contextPressure` 是三字段+派生 `projectedTokens`、`userQuestions` 是 `state.questions`、`permissions` 是 `{currentValue: derive(state)}`；`turnBoundary`/`titleInput`/`sandboxMode` 在 dsh **没有 wire 声明**，即客户端不可见（`snapshot()` 显式跳过），而 fr 此前把它们直发。`permissions` 无法在中央表裁剪——dsh 的 `derive` 需要插件本地 preset 表 + 实时 sandbox/approval 配置。

2. **`session.list` 排除了子会话**：dsh `ApiSessionList.list` 只跳过无 `cwd` 的记录，子会话照列；浏览器自己用 `sessionVisible` 隐藏 `origin === 'subagent'` 的行。fr 此前在适配器侧就过滤掉子会话，导致侧栏无法解析子会话的父标题、也无法把子会话作为可寻址会话选中。

3. **缺少子代理读面**：前端无谱系切换器、无目录树、无只读 composer；`session.follow`/`page` 的地址校验也缺 dsh `validateAddress` 的两条拒绝臂。

用户裁决（2026-11-26）：缺口 1 走 **B 案根修**——注册协议加 owner 侧 view 端点，中央裁剪表废除。

## Requirements

- [REQ-FR-WEB-SUBAGENT-1] 注册协议 owner 侧 view 端点 MUST（B 案根修，`fr-session-projections`）：`METHOD_REGISTER` 增可选 `view: {service, method}`（缺失 = host-only 单元：`METHOD_VIEW` 跳过该键、`serve_update` 不发布该键的变更帧，对齐 dsh `wire` absent 的 `snapshot()`/`cachedSnapshot()`/change-feed 三处跳过）；同一 key 的两个注册方 MUST 一致声明 view（不一致拒绝共享，避免交付形状依赖激活顺序）；`METHOD_VIEW` 对每个 `ver` 匹配的行调用该单元 owner 的 view 端点，view 应答 `{value}` 缺键 = 拒绝该行（dsh `viewSchema.parse` throw 臂），该行从 values 省略且不计入 `asOfSeq`；`serve_update` MUST NOT 回调 owner（owner → relay → owner 是跨实例环，dougong 等待图必然报 `reentrancy_cycle`，设计文档 D-V3-3）：push 载荷新增可选 `view` 字段由 registrant 直接携带自己算出的 wire 值，relay 原样作为变更帧 value 发布，缺失 `view` 的 push 不发布变更帧。宿主侧 `WireViewCaller` 经 require 调 owner 端点。`fr-wire::delivery_view` 删除，web-api `view_rows` 与 gateway `projection_changed` 不再二次裁剪。

- [REQ-FR-WEB-SUBAGENT-2] 九个 owner 插件的 wire view MUST（逐键对齐 dsh `wire.view`）：`fr-tools-builtin`（`todos`=恒等、`goal`=`state.current ?? null`、`userQuestions`=`state.questions`、`plan`=`{active,pending}` 且按 dsh `pending = wanted !== undefined && wanted !== active`，选择子 921-924；push 载荷的 `view` 同步携带四键 crop）；`fr-subagent`（`subagentCatalog`=`entries(state)` 物化 chunked-list、`subagentTiming`=`{settledMs, active?, lastTurnCompleted?}`、`subagent`=`state.identity ?? null`、`agentPreset`=恒等，选择子 921-924）；`fr-token-meter`（`tokenUsage`=`state.totals`、`contextPressure`=三字段子集+派生 `projectedTokens`、`contextBreakdown`=`state.breakdown`，选择子 7-9）；`fr-session-title`（`title`=恒等，选择子 1707；`titleInput` 无 wire 不注册）；`fr-permission-presets`（`permissions`=`{currentValue: derive(state knobs)}`，选择子 4；derive 用 owner 的 preset 表 + `SandboxModeRead`）；`fr-working-directory`（`workingDirectory`=恒等，选择子 907）；`fr-agent-loop`（`inbox`=恒等，选择子 20；`turnBoundary` 无 wire 不注册）；`fr-sandbox` 的 `sandboxMode` 无 wire 不注册。

- [REQ-FR-WEB-SUBAGENT-3] `session.list` 子会话行 MUST（dsh `ApiSessionList.list` 1:1）：列出每个持久会话（含 `origin=subagent` 子会话），仅跳过无 `cwd` 的记录；行字段保持 `sessionId/updatedAt/agentAvailable/running/blank/parentSessionId?/origin?/cwd?`，按 `updatedAt` 降序。子会话行携带 `origin:'subagent'` 与 `parentSessionId`，供前端解析父标题与判定只读。

- [REQ-FR-WEB-SUBAGENT-4] 地址校验两臂 MUST（dsh `validateAddress`）：`session.follow`/`session.page` 收到**普通 session 地址**但目标 header `origin === 'subagent'` → `session/agent-busy`，message `subagent Sessions require their durable parent address`，details `{reason:'use subagent delivery for this child session'}`；收到 **subagent 地址**时先校验 `parentSession` 归属（`subagent/unauthorized`），再读 `subagent` 身份投影：身份为 `null` → `subagent/catalog-diagnostic` `{reason:'corrupt'}`，地址声明的 `mode` 非 `unknown` 且与身份 `mode` 不符 → `subagent/unauthorized` `{childSessionId}`。

- [REQ-FR-WEB-SUBAGENT-5] 前端子代理面 MUST（样本几何/令牌不偏离）：(a) 侧栏 MUST 隐藏 `origin === 'subagent'` 的行（dsh `sessionVisible`），子会话只经会话头目录进入；(b) 会话头在选中子会话时必须渲染谱系切换器（当前标题 + 目录下拉，几何取自 dsh `SubagentHeaderLineage.module.css` 逐值：`saRoot` 等 331 行样式表），目录树每个直接子级一行（label/id、模式、活动状态点、次级信息）；根会话在有子级时渲染计数触发器（`N 个子智能体` / 运行中时带活动点与 `N 个子智能体，正在运行`）；空/未加载目录渲染「正在加载子智能体…」，绝不伪造叶子；(c) 选中子会话时 composer 位 MUST 换成只读接管面（样本 `.subagentComposer`）：一次性子会话 → 「一次性任务不支持后续消息…」、身份缺失 → 「读取子会话后才能确定是否可继续。」、continuable 且父会话在线 → 保持正常 composer（可经 `subagents.prompt` 续聊）。

- [REQ-FR-WEB-SUBAGENT-6] Web 子代理活动流 MUST（dsh `SubagentHeaderLineage` 与 `sidebar-chat`）：目录行 MUST 从子会话真实 `subagentTiming` 与 `tokenUsage` 投影派生活跃耗时、完成态和四桶 token 合计，绝不以浏览器时间或摘要 running 伪造；递归展开按 `session/projections` 读请求该级目录，读取失败给重试行，聚合 `asOfSeq` 是多 key 最低水位，只作 cached 填充而不覆盖高 seq 的控制帧。右栏 `subagentchat` tab MUST 使用 durable 直接 parent 子会话地址、复用共享 Conversation 的持续 follow 和 composer/subagents prompt/interrupt 面；session list 行刷新不得重启该流，同一子会话主视图与右栏 MUST NOT 各自跟随同一日志。

## Scenarios

Rule: REQ-FR-WEB-SUBAGENT-6 — 活动指标与右栏 Conversation

场景: 指标从真实投影派生且不伪造
  假设 子会话 `subagentTiming={settledMs:60000,active:{since:100000,through:250000},lastTurnCompleted:true}` 及 `tokenUsage` 四桶 100/23/7/2
  当 渲染目录行
  那么 耗时冻结在 210000ms、完成态为已完成、token 为 132，不依赖摘要 running

场景: 聚合水位不覆盖实时投影
  假设 子会话控制帧已把 `subagentTiming` 推进 seq=4，随后 `session/projections` 返回聚合 `asOfSeq=5` 的旧值
  当 刷新目录
  那么 保留 seq=4 的值，不把聚合最低水位误当该 key 的版本

场景: 右栏 durable 地址和消息操作
  假设 当前目录的 parent 是 P、子是 C，带 `subagentchat` 资源地址
  当 打开右栏并发送/停止消息
  那么 follow、`subagents.prompt`、`subagents.interruptByParent` 都以 P/C 为直接父子地址，不丢失嵌套关系

场景: 会话列表刷新不重启单一跟随
  假设 右栏子会话正在跟随，session/list 产生同 id 的新 summary 行 / 主视图选中同一子会话
  当 任一边发生
  那么 保持同一个长留 follow 写入一份 timeline，snapshot 继承 assistant 缓冲，无重复帧

 — 注册协议 view 端点

场景: 有 view 的单元经 owner 端点裁剪
  假设 单元 `todos` 注册时带 `view:{service,method}`
  当 `METHOD_VIEW` 处理该单元的行
  那么 交付值等于 owner view 的应答，Host fold 的内部键不出现在浏览器面

场景: host-only 单元被跳过
  假设 单元 `turnBoundary` 注册时不带 `view`
  当 `METHOD_VIEW` 处理该单元的行 / `serve_update` 接受该单元的一次 push
  那么 `values` 不含该键，且不发布变更帧（dsh `wire` absent 三处跳过）

场景: view 拒绝时省略该行
  假设 owner view 应答 `{}`（无 `value` 键，dsh viewSchema.parse throw 臂）
  当 `METHOD_VIEW` 处理该行
  那么 `values` 不含该键，`asOfSeq` 不计该行的 seq

场景: 共享键的 view 声明不一致被拒
  假设 `todos` 已带 view 注册，另一注册方不带 view 再次注册
  当 `METHOD_REGISTER`
  那么 拒绝并点名「already registered with a view endpoint」

场景: push 携带 wire 值，不回调 owner
  假设 有 view 的单元 push 载荷带 `view`
  当 `serve_update`
  那么 变更帧 value 等于 push 的 `view`，relay 全程未调用 owner 端点

Rule: REQ-FR-WEB-SUBAGENT-2 — 九个 owner 的对外形状

场景: subagentCatalog 物化为目录行
  假设 父会话 fold 状态里 `head` 是 chunked-list 的两个 chunk
  当 该单元 view（owner 端点）
  那么 交付值是按插入序的 `[{id,createdAt,mode,label?}]`，`head`/`inheritedEventCount` 不出现

场景: permissions 在 owner 侧派生
  假设 knob 状态 preset/sandbox/approval 命中表内某项 / 无命中的组合
  当 该单元 view
  那么 前者交付 `{currentValue:<name>}`，后者交付 `{currentValue:'custom'}`

场景: token 三键裁剪
  假设 tokenUsage/contextBreakdown/contextPressure 的 host 状态
  当 三个 view 端点分别调用
  那么 依次交付 `totals` / `breakdown` / 三字段子集（`surfaceTokens`、`claim` 不出现）

Rule: REQ-FR-WEB-SUBAGENT-3 — 会话列表

场景: 子会话出现在列表且无 cwd 的被跳过
  假设 persisted-list 返回普通会话、子会话、无 cwd 行
  当 `session/list`
  那么 返回前两行按 `updatedAt` 降序，子会话行带 origin/parentSessionId

Rule: REQ-FR-WEB-SUBAGENT-4 — 地址校验

场景: 普通地址命名子会话
  假设 header `origin==='subagent'`，地址 `{kind:'session'}`
  当 `session.follow`
  那么 `session/agent-busy` + reason `use subagent delivery for this child session`

场景: subagent 地址的 mode 不符与身份缺失
  假设 身份投影 mode=continuable；另一例身份为 null
  当 地址 mode=one-shot / 地址 mode=continuable
  那么 前者 `subagent/unauthorized`；后者 `subagent/catalog-diagnostic` reason corrupt；mode=unknown 时读通

Rule: REQ-FR-WEB-SUBAGENT-5 — 前端子代理面

场景: 侧栏隐藏子会话行
  假设 列表含普通行与子会话行
  当 渲染侧栏
  那么 子会话行不出现在侧栏，普通行照常

场景: 只读 composer 三臂
  假设 选中子会话
  当 身份 mode=one-shot / 身份为 null / 身份 continuable
  那么 依次渲染「一次性任务…」/「读取子会话后…」/ 正常 composer

场景: 目录树不伪造叶子
  假设 会话无 subagentCatalog 值 / 值为空数组
  当 渲染目录
  那么 前者「正在加载子智能体…」，后者按 dsh isKnownLeaf 视为已知叶子

<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-TERMINAL title="Web terminal/jobs 面：fr-shell browser band + terminal/job 适配器 + 终端页/任务菜单（M5 W4-c 切片模型）" tags=web,entry,rpc,terminal,jobs,stream source=doc/appendix-web-v3.md#8.5 -->
## Problem

Web 右栏终端页（用户交互终端，非模型 PTY 工具）与 composer 任务菜单需要的后端承载。dsh 真源（全链）：terminal-controller（api/terminal-controller/src/index.ts 353——TerminalController 八 @Remote：environment{lookup:agent}→TerminalEnvironment{cwd,maxInputBytes,maxBufferedBytes,maxCols,maxRows,scrollback}（workingDirectory.get 无 fs 校验）、shells{lookup:agent}→TerminalShell[]（discoverShells：configured/default（windows→cmd.exe 否则 /bin/sh）→profile(args：cmd=[]|pwsh/powershell=['-NoLogo']|其它=['-i'])→resolveExecutable 逐候选验、kind（exe 去后缀小写）去重保首、PATH 候选 ['zsh','bash','fish','pwsh','powershell','cmd'] 默认先行）、list{sessionId}→WebTerminalInfo[]（不激活 agent，owners map 读 retained+allocations）、create{lookup:agent,request{shellPath?,id,cols,rows}}→WebTerminalInfo（id 正则 [\w-]{1,128} 否则 Invalid terminal identity；dimensions 校验 cols 2..maxCols/rows 1..maxRows 否则 Terminal dimensions exceed the configured limits；幂等 open 身份返回既有；closedIds 永拒 terminal/unavailable「Terminal was closed in this Session」；maxTerminals(8) 拒 terminal/limit-reached{limit}「Session terminal limit reached」；spawn=workingDirectory.ensure+resolveShell(或 shellPath 命中 shells)+subprocess.spawnTerminal{argv:[shell.path,...args],cwd,cols,rows,terminalType:'xterm-256color',env:DSH_SESSION_ID=agent.id,shellActivity:true,graceMs}；spawn 失败落 allocations {state:'failed',error}+cleanup）、retain{sessionId,id} stream→TerminalRetentionFrame{type:'retained'} 单帧+开放流（缺失/关闭/owner 终止拒 terminal/unavailable「Terminal is closing or unavailable」；hold 与 attach 同源 holders 集、unattended 7.2h 空闲回收+30s 观察+60s 重试）、attach{lookup:agent,id} stream 双向→TerminalFrame 序（snapshot{sequence,screen,xterm serialize,info,writable,inputWindow?}→output{sequence,data}→state{info,writable}→ack{sequence,refusal?:'read-only'|'not-running'}；上行 TerminalInput write{sequence,data}(≤maxInputBytes 否则 Terminal input exceeds the configured limit)/resize{sequence,cols,rows}(尺寸校验同 create；PTY+screen+info 同步+state 广播)；sequence 从 1 连续、gap → 「Terminal input sequence has a gap」fail 本流不杀终端；单 controller 排他输入（requireController：not-running→control-unavailable{reason:'not-running'}、非 controller→{reason:'read-only'}→ack refusal；其余错误上抛 fail 流）；followers 每流 2MiB 有界队列超限 fail「Terminal output consumer exceeded its buffer; reconnect to recover the current screen」；旧 attach 保持收输出；exit 投影 info state exited+exitCode 或 failed+error；close→terminate→drain→followers finish）、rename{lookup:agent,id,title}（trim 空/超 120 拒「Terminal title must contain 1–120 characters」，rename 落 title+state 广播）、close{lookup:agent,id}（幂等成功；closedIds.add 先行；等 pending；terminals→terminal.close/allocations→cleanup.close；失败保留重试）；BrowserTerminal（terminal.ts 238：headless xterm 屏幕+serialize 快照、followers、enqueue 串行操作链、consume 泵 output→screen.write+output 帧、exit 投影）；TerminalFollower（stream.ts 87：2MiB Deque、push/fail/finish/close、read 排干）；TerminalRetention（retention.ts 132：holders/epoch/timer、retain{type:'retained'}、invalidate、schedule、close/dispose）；shells.ts 66（resolveShell/discoverShells/profile/executableName/shellKind）；types.ts（WebTerminalId/WebTerminalInfo{id,title,shell{path,args,name},cwd,cols,rows,state:'running'|'exited'|'failed',exitCode,error?}/TerminalCreateRequest/TerminalInput/TerminalFrame/TerminalRetentionFrame/TerminalEnvironment/TerminalShell/错误码 terminal/unavailable{}|terminal/control-unavailable{reason}|terminal/limit-reached{limit}）；job-controller（api/job-controller/src/index.ts 130——JobController 三 @Remote：list{request{sessionId}} stream→JobListFrame{type:'rows',jobs:JobView[]}（rows.ts 60 streamJobRows：open 一帧全量、订阅 registry.events owners:'all' 过滤 owner===undefined||owner===sessionId、非 output 事件 wake、flushMs=100 合并窗、output append 不刷新 roster、无自然端）、follow{request{sessionId?,jobId,from?}} stream→JobFollowFrame（observe.ts：from 负/非整拒「invalid observe offset」、opened{job,from=from??output.earliest}、订阅过滤 id、removed 中途→status(removed.job) 终流、readAt(cursor) 增量、64KiB 帧预算大 chunk 整发、lossy 传播、settle 且排干→status(job) 终流正常关闭）、kill{request{sessionId,jobId}}→{outcome:'requested'|'already-finished'}（jobs.get 先行 unknown/foreign→job/not-found{sessionId,jobId}「unknown job/belongs to another session 合一渲染」；kill reason 逐字 'cancelled by the user'；模型完成通知不受影响）；types.ts（JobListRequest/JobKillRequest/JobKillValue/JobFollowRequest/JobFollowFrame）；ui-jobs locale zh（count.live「{count} 个后台任务运行中」/count.idle/list.aria 后台任务/section.live 进行中/section.settledCount 已结束 {count}/section.clear 清空/kill.stop 停止任务 {label}/kill.confirm 再次点击确认停止/kill.failed 停止失败/status.* 运行中正在停止已完成已取消已失败/duration.seconds|minutes|hours）；ui-sidebar-terminal locale zh（title/new/loading/connecting/disconnected/reconnect/readonly/control/closed/exited({code})/failed/rename/unavailable/retry/shell*/terminalLimit 等）。fr 既有承载：fr-shell LocalPtySession（terminal_session.rs：scrollback BoundedTextBuffer+ReadPage 行页+start_send 独占+Condvar+pump 线程 append；无增量 delta 队列/无屏幕快照）、TerminalRegistry（owner 键控 spawn/close/dispose、BackendSession trait pid/status/motd/read/signal/start_send/close、PendingSpawn fence、host_exit 注册）、BashTerminalBackend（spawn_session=policy fence+spawn_terminal{argv,cwd,env,rows,cols,grace}+initialize/pwsh preamble；SessionConfig rows/cols/scrollback/max_read_bytes/dispose_grace）、fr-shell jobs registry（LocalJobRegistry：list(caller)/get/read_at(偏移校验 safe-integer)/kill→'requested'|'already-finished'/wait/remove；JobView/JobChunk serde snake_case 线；SettlementAnnounce 只 emit job/settled；无 registered/progress 事件面）、fr-web-gateway（adapter-poll 全通用：Subscription::Adapter{stream_id,cursor}+adapter_claims+16ms tick require webApi#METHOD_STREAM_POLL→{frames,cursor,closed}+失败 fail-closed；uplink 帧解析 ClientFrame::Item+262144 预算已全有但 item 值丢弃不投递——$events uplink dropped 判例）、web_transport mux client open(endpoint,payload,signal,uplink?) pumpUplink 全有（前端零改动）。缺口：fr 无 browser terminal 底座（terminal 3000+ band 是模型 PTY 工具面）；terminal 八法+job 三法 web 适配器全缺；fr-web-api 硬转 workspace 的 stream_poll 需多域路由；uplink 输入通道缺；前端终端页/任务菜单全静态。

## Requirements

- [REQ-FR-WEB-TERMINAL-1] fr-shell browser 终端域 MUST（用户裁决②③：fr-shell 4000+ band；PTY 内核原处复用）：BrowserTerminal 域新模块（terminal_browser.rs）owner='web:<sessionId>' 域经既有 TerminalRegistry spawn（BackendSpawnSpec session_id=web id、name=title），BrowserTerminal 层=滚动缓冲快照（fr 对位 dsh xterm serialize：screen=ReadPage 全量文本）+ 输出增量差分队列（pump append 差分入 per-follower 有界帧队列 2MiB 超限 fail 流不杀终端）+ 单 controller 排他输入（写走 start_send 判据改造=handle.write 直写非 submit、resize=handle.resize+SessionConfig 同步+state 广播）；八法面 METHOD_ENVIRONMENT=4000{agent}→{cwd,maxInputBytes,maxBufferedBytes,maxCols,maxRows,scrollback}（cwd 经 working-directory#METHOD_GET；限值常量=dsh Config 默认逐字 maxTerminals=8/maxCols=500/maxRows=200/scrollback=1000/maxBufferedBytes=2MiB/maxInputBytes=64KiB）、METHOD_SHELLS=4001{agent}→TerminalShell[]（discoverShells 移植：候选 ['zsh','bash','fish','pwsh','powershell','cmd']+default（linux /bin/sh）→profile(args 判据逐字)→subprocess resolveExecutable 验+kind 去重保首默认先行）、METHOD_LIST=4002{sessionId}→WebTerminalInfo[]（不激活 agent；owners 表）、METHOD_CREATE=4003{agent,request{shellPath?,id,cols,rows}}→WebTerminalInfo（校验序=identity 正则→dimensions→幂等 open→closedIds 永拒→limit-reached→spawn；env 注 FR_SESSION_ID 对位 DSH_SESSION_ID=agent.id（FR_ 前缀命名规则；协议值语义同源））、METHOD_RETAIN_OPEN=4004（retain 流代持 hold）+METHOD_RETAIN_POLL=4005（{token}→{frames,closed}：open 帧 {type:'retained'}；owner 终止/终端关闭→closed）、METHOD_ATTACH_OPEN=4006{agent,id}→{streamId,open:TerminalFrame snapshot}（uplink 队列代收 TerminalInput）、METHOD_ATTACH_POLL=4007（{streamId,cursor}→{frames,cursor,closed}：output/state/ack 增量；uplink item 消费=write{sequence,data}（连续性校验 gap 拒 fail 流）→handle 写→ack 帧；resize 同理；refusal ack read-only/not-running）、METHOD_RENAME=4008{agent,id,title}（trim 1..120 校验逐字）、METHOD_CLOSE=4009{agent,id}（幂等；closedIds 永拒 create）；错误值形=dsh RemoteError 逐字（terminal/unavailable|terminal/control-unavailable{reason}|terminal/limit-reached{limit}）；进程表/独立 owner 生命周期=既有 Registry（session/disposed 清理沿用 web:<sessionId> owner）；retention 对位=简化真实臂（hold=流存在即持、无 unattended 定时回收——dsh unattendedTimeout 在 fr 对位=web 流断开即 close 主臂、7.2h 空闲回收不接备案）。
- [REQ-FR-WEB-TERMINAL-2] terminal 八法 web 适配器 MUST（dsh @Remote 逐字）：fr-web-api roster 增 terminal 命名空间（descriptor 行=environment{agentId}/shells{agentId}/list{sessionId}/create{agentId,request}/rename{agentId,id,title}/close{agentId,id} unary（environment/shells/attach/rename/close session-scoped 资源行对位 lookup:agent；list/retain 同 list 判例显式 sessionId）+retain{sessionId,id}/attach{agentId,id} stream）；八法转发 fr-shell 4000+ band（值形直传）；attach 流 open={snapshot}+Adapter tail（term-attach-<uuid>），retain 流 open={retained}+Adapter tail（term-retain-<uuid>）；terminal 面无 forwarded 事件（dsh 无 terminal 行）。
- [REQ-FR-WEB-TERMINAL-3] jobs 观察面 MUST（dsh job-controller 逐字）：fr-shell jobs band 增 METHOD_LIFECYCLE_SUBSCRIBE=1009（{sessionId?}→{token,cursor}——registry 增 lifecycle 变化队列（register/settle/remove/progress/stopping 落队、output append 不入队；flushMs 100 合并窗）；SettlementAnnounce 同型扩 announce 形）+METHOD_ROWS=1010（{sessionId,cursor}→{changed:bool,rows:JobView[]}——changed 才答全量 rows 帧）；fr-web-api job.list stream=Adapter tail（open 帧 {type:'rows',jobs}）+poll 变化驱动；METHOD_FOLLOW_OPEN=1011（{sessionId?,jobId,from?}→{token,opened:{job,from}}——from 校验 safe-integer 逐字、unknown/foreign 拒 job/not-found 值形、opened 锚=from??earliest）+METHOD_FOLLOW_POLL=1012（{token,cursor}→{frames:{type:'output',chunks,next,lossy?}|{type:'status',job},closed}——64KiB 帧预算大 chunk 整发、removed/settle 排干→status 终流 closed:true）；METHOD_KILL=1013（{sessionId,jobId}→{outcome:'requested'|'already-finished'}|job/not-found{sessionId,jobId}（reason 逐字 'cancelled by the user'））；JobView/JobChunk wire 键 camelCase 逐字（startedAt/finishedAt/outputLimitBytes/spillPaths/output{total,earliest}——fr-shell serde 投影层 rename，模型消费面不变（既有 serve_jobs 保持 snake_case，新法面单独 camelCase 值形））。
- [REQ-FR-WEB-TERMINAL-4] 网关上行通道与多域 poll 路由 MUST：fr-web-gateway StreamTable 增 per-stream uplink 队列（Subscription::Adapter 流的 ClientFrame::Item 值入队 262144 预算内超限 gateway/uplink-overflow fail 流；end/cancel 清队）；fr-web-api stream_poll 按 streamId 前缀路由（ws-follow-*→workspace#FOLLOW_POLL 既有；job-*→jobs 1009-1012；term-attach-*→terminals 4006/4007；term-retain-*→4004/4005；unknown 前缀→{} frames 空答）；uplink 投递面 METHOD_UPLINK=web_api band 新选择子（{streamId,items:[...]}→{}——网关 mux_frame 折 Item 帧时对 Adapter 流改投 webApi#UPLINK（越锁判据与 attach-wait 同型：锁外投递）→适配器转发域流队列；逐字对位 dsh uplink 语义「gateway-decoded commands」）。
- [REQ-FR-WEB-TERMINAL-5] descriptor/装配 MUST：fr-web-api INJECTED_SERVICES + jobs/terminals/working-directory 三行（undeclared gate 判例——真机探点先红后绿钉住）；fr-web-api descriptor roster 表 +13 行（terminal 六 unary+二 stream、job 三）；网关 whitelist 计数消息含 adapter-poll 尾型计数同步（若有计数钉测）。
- [REQ-FR-WEB-TERMINAL-6] 前端终端页与任务菜单消费 MUST（样本几何/令牌不偏离 roster.css）：(a) 右栏终端页 rightTerminal——dkStrip 页签（dkTab/dkTabActive/dkTabClose 关闭钮/dkStripFill/dkStripChrome/dkAddTab 新建/终端菜单钮）+termRoot（termScreen 文本流渲染=快照+增量 append+termCursor；termStatus「bash · 工作目录 <cwd>」+重连钮）+ terminal zh 字典逐字（title/new/connecting/disconnected/reconnect/readonly/control/closed/exited/failed/rename/terminalLimit）；数据流=terminal.environment（cwd+限值）→terminal.create（cols/rows 由容器尺寸推导夹取限值内）→terminal.attach mux 流（uplink=write 输入序号连续/resize）+断流重连（list→attach 恢复快照臂）+terminal.rename/dkTabClose=terminal.close；(b) composer 任务菜单 jobMenu——jobTrigger 计数钮（aria-label「后台任务运行中 N」逐字 count.live）+jobMenu popover（jobSectionHeader「进行中」/jobRow 状态点 stateDot+jobLabel+jobKind+jobStatus+jobDuration+jobStop 停止钮二次确认 kill.confirm/已结束节 section.settledCount+清空=逐 job remove 判据 absent；数据源=job.list rows 流全量替换）+ ui-jobs zh 字典逐字（list.aria/kill.stop/status.*/duration.*）。

## Scenarios

Rule: REQ-FR-WEB-TERMINAL-1 — browser 域

场景: create 幂等与 closedIds 永拒
  假设 会话 s1 的 web 域
  当 terminal.create{id:'t1',cols:80,rows:24} 两次
  那么 第二次返回同一 WebTerminalInfo（不重启进程）；terminal.close{id:'t1'} 后再 create{id:'t1'} → terminal/unavailable「Terminal was closed in this Session」

场景: limit-reached
  假设 maxTerminals=8 且 s1 已有 8 个终端
  当 terminal.create{id:'t9'}
  那么 terminal/limit-reached {limit:8}「Session terminal limit reached」

场景: identity 与 dimensions 拒绝
  当 create{id:'bad id!'} → Invalid terminal identity；create{id:'ok',cols:1,rows:24} → Terminal dimensions exceed the configured limits

场景: rename 校验
  当 rename{id,title:'  '} → 「Terminal title must contain 1–120 characters」；rename{title:121 字} 同拒；合法 title → info.title 更新且 state 帧广播

场景: 快照与增量
  假设 终端 t1 已输出 'abc\n'
  当 attach 流 open
  那么 首帧 snapshot{sequence,screen 含 'abc\n',info,writable:true}；进程续写 'def' → output{sequence, data:'def'} 帧（增量非全量）

场景: 排他输入与 ack
  假设 attach A 为 controller
  当 attach B 开流 → B 的 snapshot writable:false 且 state 帧同判
  当 A write{sequence:1,data:'ls\n'} → ack{sequence:1} 且字节达 PTY
  当 B write{sequence:1,...} → ack{sequence:1,refusal:'read-only'}
  当 A write{sequence:3,...}（跳号） → A 流 fail「Terminal input sequence has a gap」且终端不接收

场景: resize 同步
  当 attach write{sequence,cols:120,rows:40}
  那么 PTY 尺寸变 + info{cols:120,rows:40} + state 帧广播；resize{cols:1000}（>maxCols）→ ack refusal not-running 判据外：Terminal dimensions exceed the configured limits（流 fail 判据同 dsh throw）

场景: 退出投影与 close 幂等
  假设 t1 的 shell exit 3
  当 输出排干
  那么 state{info{state:'exited',exitCode:3},writable:false}；terminal.close{t1} → {}；再 close → {}（幂等）

Rule: REQ-FR-WEB-TERMINAL-2 — 适配器

场景: environment 读 cwd 与限值
  假设 s1 header cwd=/tmp/ws-a
  当 POST /api {endpoint:'terminal/environment',args:{agentId:'s1'}}
  那么 {cwd:'/tmp/ws-a',maxInputBytes:65536,maxBufferedBytes:2097152,maxCols:500,maxRows:200,scrollback:1000}

场景: shells 默认先行去重
  假设 宿主有 bash 与 zsh
  当 terminal/shells{agentId}
  那么 首元素=默认 shell（linux /bin/sh 解析）；kind 去重；args 判据（bash ['-i']）

场景: list 不激活
  假设 s1 无 live agent（冷会话）
  当 terminal/list{sessionId:'s1'}
  那么 200 {terminals:[...retained]}（空表=[]）——不触发会话激活

场景: retain 流
  假设 t1 在册
  当 open terminal/retain{sessionId:'s1',id:'t1'}
  那么 首帧 {type:'retained'}；t1 close 后流 closed:true 终

场景: attach 流快照帧与未知终端拒
  当 open terminal/attach{agentId:'s1',id:'ghost'}
  那么 error 帧 terminal/unavailable「Terminal no longer exists in this Session」

场景: unknown method 如实拒
  当 POST /api {endpoint:'terminal/paste'}
  那么 gateway/invocation-unavailable {endpoint:'terminal/paste'}

Rule: REQ-FR-WEB-TERMINAL-3 — jobs 观察面

场景: list 全量帧与变化驱动
  假设 s1 有 running j1
  当 open job/list{sessionId:'s1'}
  那么 首帧 {type:'rows',jobs:[j1 camelCase]}；j2 注册（100ms 合并窗后）→ 后续帧 jobs 全量两行；输出 append 不触发新帧

场景: follow opened 锚与增量
  假设 j1 已输出 total=100 earliest=20
  当 open job/follow{sessionId:'s1',jobId:'j1'}（无 from）
  那么 opened{job,from:20}；再 {from:50} → opened.from=50
  当 续写 'xyz' → output{chunks:[{at:100,text:'xyz'}],next:103}
  当 j1 settle completed 且排干 → status{job status:'completed'} 帧后流 closed

场景: follow 偏移与缺失拒
  当 follow{jobId:'j1',from:-1} → invalid observe offset 拒（值形）；follow{jobId:'ghost'} → job/not-found

场景: kill 词形与通知语义
  假设 j1 running 属 s1
  当 job/kill{sessionId:'s1',jobId:'j1'} → {outcome:'requested'}；j1 detail 记 'cancelled by the user'
  当 再 kill → {outcome:'already-finished'}；kill{sessionId:'s2',jobId:'j1'} → job/not-found {sessionId:'s2',jobId:'j1'}

场景: camelCase 线形
  假设 j1 outputLimitBytes=131072 startedAt=1700000000000
  当 rows 帧序列化
  那么 键逐字 startedAt/outputLimitBytes/spillPaths/output{total,earliest}（无 snake_case 混入）

Rule: REQ-FR-WEB-TERMINAL-4 — 网关上行与路由

场景: uplink item 投递到域队列
  假设 term-attach 流已开
  当 浏览器发 {type:'item',streamId,value:{type:'write',sequence:1,data:'ls\n'}}
  那么 网关折帧投 webApi#UPLINK → fr-shell attach 队列收 write → 下一 poll 出 ack 帧

场景: uplink 超预算 fail
  假设 单帧 >262144 字节
  当 item 入队
  那么 gateway/uplink-overflow fail 流（帧不下发域）

场景: poll 多域路由
  假设 三流并存 ws-follow/job-list/term-attach
  当 16ms tick poll
  那么 stream_poll 按前缀各转发对应域读面；互不串扰（cursor 独立）

Rule: REQ-FR-WEB-TERMINAL-5 — 装配

场景: inject 三行钉测
  假设 fr-web-api descriptor
  当 读 inject 表
  那么 含 jobs/terminals/working-directory；缺行时真机探点红（undeclared gate）

场景: descriptor 计数
  当 读 roster 表
  那么 terminal 八行+job 三行齐备（六 unary session-scoped 标注 list/retain 显式 sessionId）

Rule: REQ-FR-WEB-TERMINAL-6 — 前端

场景: 终端页建流与输入
  假设 选中会话 s1 右栏终端页
  当 打开终端页
  那么 environment 读 cwd/限值→create{cols,rows 容器推导}→attach 流快照渲染 termScreen；键入 'ls\n' → uplink write{sequence:1} → 回显经 output 帧
  当 点 dkAddTab → 新 create+新 attach（dkTab 页签+1）；点 dkTabClose → terminal.close 页签消失

场景: 断流重连
  假设 attach 流 error 终
  当 termStatus 显示「连接已断开。」+重连钮
  点重连 → list→attach 重新快照恢复（不重复 create 进程）

场景: 任务菜单计数与行
  假设 job.list rows=[j1 running,j2 completed]
  当 渲染 header jobTrigger
  那么 aria-label「1 个后台任务运行中」计数 1；jobMenu「进行中」节 j1（jobLabel/jobKind/jobStatus 运行中/jobDuration 计时+jobStop）；已结束节「已结束 1」j2（灰行无 stop）
  当 点 j1 jobStop 二次确认 → job/kill → 行转 stopping→已结束

场景: 停止失败如实
  假设 kill 拒（job/not-found）
  当 行内提示
  那么 「停止失败」如实呈现（行保留不假绿）

## Dependencies

- REQ-FR-WEB-RPC
- REQ-FR-WEB-SESSION-STREAM
- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB-WORKSPACE

## Source Trace

- 拆出于 REQ-FR-WEB 附录 §8.5 roster 表 terminal/job 两行（2026-11-23 逐切片需求模型）；W4 用户裁决（2026-11-26）：browser 终端底座=fr-shell 扩 4000+ band（PTY 内核原处复用，owner=web:<sessionId> 域）、六 stream 尾型=adapter-poll、uplink 投递=网关锁外转发 webApi#UPLINK
- dsh 检出 687f282e：packages/api/terminal-controller/src/{index.ts:118-253,terminal.ts,stream.ts,retention.ts,shells.ts,types.ts}、packages/api/job-controller/src/{index.ts:75-129,rows.ts,observe.ts,wake.ts,types.ts}、packages/subprocess/subprocess/src/{index.ts:111-162,types.ts:206-297}、packages/api/session-controller/src/agent.ts:178（lookup:agent 真源）、packages/client/ui-jobs/src/client/{JobListAction.tsx,locales.ts}、packages/client/ui-sidebar-terminal/src/client/locales.ts
- fr 既有承载：crates/fr-shell/src/{terminal_session.rs,terminal_registry.rs,terminal_bash.rs,jobs_local.rs,jobs_types.rs,service.rs,plugin_shell.rs}、crates/fr-web-api/src/{roster,plugin_shell.rs,descriptors.rs}、crates/fr-web-gateway/src/{streams.rs,mux.rs,plugin_shell.rs,frames.rs}、web/src/transport/mux.ts（uplink pump 全有）
- 偏差登记（PRD 19.2 草条，随本片落 PRD）：(a) 屏幕=plain-text 滚动缓冲快照+文本流渲染（dsh headless xterm serialize；fr 前端无 xterm.js——九依赖钉死，转义序列不作全仿真，text 面逐字透传）；(b) retention 简化真实臂=流断开即 close 主臂、unattended 7.2h 空闲回收+activity 观察不接（fr 无 shellActivity 观察面；清理归 session/disposed 与 close 面）；(c) env 注入 FR_SESSION_ID 对位 DSH_SESSION_ID（FR_ 前缀命名规则）；(d) jobs camelCase 线形=新法面投影 rename，模型工具消费面（snake_case 既有）不动
- confidence: high
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-W5E3 title="Web 四面组件：插件清单卡 + 交付物卡 + 反馈面 + 子代理徽标核实（M5 W5-e-3 切片模型）" tags=web,entry,frontend,components,deliverables,feedback,plugins source=doc/appendix-web-v3.md#8.5 -->
## Problem

W5 的 roster 后端面已全部落地（`pluginInventory.list` 真快照、`deliverables/presented` 事件、`workspace/changes` + `/api/changes.summary` 真路由、`messageFeedback` 四法、`sessionFeedback.record`），但前端无对应组件：设置页没有插件清单卡，会话里没有交付物卡，消息动作行没有反馈按钮与弹窗。本片补齐这四面，并把一面（子代理徽标）的"已齐"结论坐实。

勘察中逮住一处会让反馈面首写必然失败的既有缺陷：`messageFeedback.put` 的 `ifVersion` 在 dsh 类型里是 `MessageFeedbackVersion | null`（首写传 `null` 表示"尚无项"），而 fr 的 descriptor 声明为必需 `string`、roster 适配器的必需字段闸要求非空字符串，三层联合把显式 `null` 打回 `gateway/bad-request`（探针实测）。本片必须一并根修，否则反馈面的第一个 👍 永远失败。

## Requirements

- [REQ-FR-WEB-W5E3-1] `messageFeedback.put` 的 ifVersion null 冷写臂 MUST 根修：dsh 类型是 `MessageFeedbackVersion | null`，首写传 `null`。修三层——(a) descriptor 的 `ifVersion` 声明为接受 null 的形态（`fr-schema` Union 无 null 变体，故用 `any` kind + 适配器严格校验，对齐 `address`/`content` 的嵌套参数自校验判例，`required` 保持 true）；(b) roster 适配器的必需字段闸接受显式 `null` 与非空字符串，缺失键与非字符串/非 null 值拒绝并点名字段；(c) `delete` 的 `ifVersion` 是裸 Version（dsh types.ts），保持字符串必需。engine 侧无需改（`None` 折叠与 dsh `(existing?.version ?? null)` 比较同构）。

- [REQ-FR-WEB-W5E3-2] 插件清单卡 MUST：读真实 `pluginInventory.list`（`entries:[{entryId,moduleName,enabled,fiberPhase:null}]`），样本 `invSection/invSectionHead/invStatus/invCatalog/invSearch/invCards/invCard/...` 几何逐值；loading/error/ready 三态与空行/空搜索如实；搜索过滤 moduleName+entryId；enabled 用 `stateDot dotRunning`「启用」，否则 `dotIdle`「停用」；不伪造 fiberPhase 与 display meta；不提供安装/移除入口（PRD 19.2 条 26/31 无 npm 载体）；挂设置页第四张 pmCardRow。

- [REQ-FR-WEB-W5E3-3] 交付物卡 MUST：presented 卡数据源=durable `deliverables/presented` 事件（`{turn,callId,files:[{path,description?}]}`，按 dsh `isPresentedData`/`isPresentedFile` 守卫解码）；changed-files 卡数据源=`workspace/changes` 事件的 turn + `/api/changes.summary` 真路由（五字段投影）；样本 `presentedCard`/`changedFilesCard`/`changedFilesHeader`/`changedFileRow`/`changedFilesToggle` 几何逐值；presented 折叠 4、changed 折叠 4；单文件只渲染 header；binary/oversized 分支；两卡挂在 `turn/end` 后（dsh `conversation.chat.turnTail` 对位）；打开按钮走 `/api/present.open`，409 如实 toast（fr 无桌面打开器，PRD 19.2 条 59(7)）；不实现 `/api/changes.diff` 查看器与右栏 review tab（无右栏载体，排除范围登记）。

- [REQ-FR-WEB-W5E3-4] 反馈面 MUST：`messageFeedback.list/put/delete` + `sessionFeedback.record` 四法；per-session controller 按 dsh `controller.ts` 语义（cold/loading/ready/error 四态、单次 list 播种、operationTail 串行、`version-conflict` 用 `error.current` 对账而非重取全量、dispose 双闸、畸形失败信封不 dereference undefined）；消息动作行 `fbAction` 上下两键（aria-pressed + data-active + disabled，hover/focus 播种）；`fbModal`/`fbDialog`/`fbCategories`/`fbChip`/`fbChipActive`/`fbDetail`/`fbSubmit` 几何逐值；分类 chip 用 dsh 7 类真实 durable id 与 zh 标签（用户 2026-11-26 裁决：样本 6 个示意标签无法映射 7 个 id，wire 词表胜出，偏差登记 PRD 19.2）；已记录评分点击撤回，未记录点击开弹窗、提交后才记录。

- [REQ-FR-WEB-W5E3-5] 子代理徽标 MUST 保持两处且不新增：dsh 全仓无 per-message 子代理徽标（rg 无匹配），徽标只有 `SessionHeader` 的 `.subagentBadge`（会话头）与 `SubagentReadOnlyComposer` 位两处，二者已在前序切片落地并经锚点钉测；本片核实并记录结论，不新造第三处。

## Scenarios

Rule: REQ-FR-WEB-W5E3-1 — ifVersion null 冷写臂

场景: 显式 null 走通冷写
  假设 消息 m1 尚无反馈
  当 `messageFeedback.put` 携带 `ifVersion: null`
  那么 适配器放行并转发到 domain，返回创建的项

场景: 非法 ifVersion 被拒
  假设 put 请求的 ifVersion 缺失 / 为数字 / 为空串
  当 适配器校验
  那么 `gateway/bad-request` 且点名字段 ifVersion，domain 未被触达

场景: delete 保持字符串必需
  假设 delete 请求的 ifVersion 为 null
  当 适配器校验
  那么 拒绝（dsh delete 的版本是裸 Version，不接受 null）

场景: engine 冷写与版本对账
  假设 无现有项
  当 put(if_version=None) 创建项后，用陈旧版本再 put
  那么 version-conflict 携带 current；用匹配版本 put 则替换并换新 token；再次 null put 冲突

Rule: REQ-FR-WEB-W5E3-2 — 插件清单卡

场景: 真实快照渲染与搜索
  假设 pluginInventory.list 返回若干行
  当 渲染卡片并按 moduleName 搜索
  那么 仅匹配行渲染，头行显示 "N 行 · M 启用"

场景: 不伪造与不安广告
  假设 后端返 fiberPhase:null 且无 meta
  当 渲染任一行
  那么 不显示 phase 与 display meta；卡片不出现安装/移除入口

场景: 读取失败如实
  假设 pluginInventory.list 抛错
  当 渲染
  那么 显示失败原因与重试，不显示空列表伪装成功

Rule: REQ-FR-WEB-W5E3-3 — 交付物卡

场景: presented 与 changes 两源分派
  假设 时间线含 deliverables/presented 与 workspace/changes 事件
  当 turnDeliverablesOf 分组
  那么 同一 turn 的两类事件归一组，presented 按 path 去重保首见序

场景: 畸形事件不渲染
  假设 deliverables/presented 的 turn/files 形状非法
  当 解码
  那么 返回 undefined，不渲染任何卡

场景: 打开如实失败
  假设 点击 presented 卡的打开
  当 /api/present.open 答 409
  那么 toast 显示后端拒绝文本，不显示已打开

Rule: REQ-FR-WEB-W5E3-4 — 反馈面

场景: 播种一次与版本对账
  假设 会话已有反馈项
  当 首次点击评分
  那么 只发一次 list；put 携带观测版本；冲突时用 current 更新本地

场景: 首写传 null 版本
  假设 会话无该消息反馈
  当 提交评分与备注/分类
  那么 put 的 ifVersion 为 null，note/category 原样携带

场景: 撤回与串行
  假设 已记录 positive
  当 撤回 negative / 撤回 positive；或并发两次 rate
  那么 前者 no-op 不发 delete、后者发 delete；并发两次的第二次看到第一次提交的版本

场景: 七类词表与失败文案
  假设 渲染分类 chip 与失败提示
  当 检查 id 与文案
  那么 7 个 durable id 与 zh 标签齐备，六码描述逐字 dsh

Rule: REQ-FR-WEB-W5E3-5 — 子代理徽标

场景: 两处徽标已齐不新增
  假设 检查前端徽标位
  当 检索 subagentBadge 使用点
  那么 仅会话头与只读 composer 两处（dsh 无 per-message 徽标）

## Dependencies

- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB-SUBAGENT
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#8.5 roster 表 pluginInventory/pluginManager/messageFeedback/sessionFeedback/deliverables 各行
- doc/appendix-web-sample/{index.html,app.js,roster.css}: 组件真源（invCard/presentedCard/changedFilesCard/fbAction/fbModal 几何与文案；2026-11-26 用户裁决反馈分类改用 dsh 7 类真实词表）
- dsh 检出 687f282e: packages/feedback/message-feedback/src/{index.ts:166-206,types.ts:94-133}（put 的 ifVersion Version|null）、packages/client/ui-message-feedback/src/client/{controller.ts,dialog.ts,MessageFeedbackActions.tsx,FeedbackDialog.tsx,locales.ts}、packages/client/ui-settings-plugin-inventory/src/client/PluginInventorySettingsTab.tsx、packages/client/ui-deliverables/src/client/{Deliverables.tsx,ChangedFiles.tsx,PresentedFileCard.tsx,turn-deliverables.ts,locales.ts}、packages/client/ui-subagent/src/client/SubagentReadOnlyComposer.tsx
- fr 承载：crates/fr-plugin-inventory/src/engine.rs（inventory_list）、crates/fr-feedback/src/{engine.rs,plugin_shell.rs}、crates/fr-changes/src/recorder.rs（summary）、crates/fr-web-api/src/{descriptors.rs,roster/feedback.rs,routes.rs}、crates/fr-tools-builtin/src/present_tool.rs
- confidence: high
<!-- /agent-spec:requirement -->
<!-- agent-spec:requirement id=REQ-FR-WEB-W6A title="Web 附件上传面：拖拽/粘贴/草稿轨道 + 两路上传 + imageLimits 投影（M5 W6-a 切片模型）" tags=web,entry,frontend,attachment,upload,projections source=doc/appendix-web-v3.md#8.3 -->
## Problem

PRD 18.5 的「附件上传/拖拽/粘贴（图片草稿预览）」在后端已由 W2-f 落地（`fileUploads.upload` unary 经 `attachments#save-file`、`POST /api/session/uploadFileBinary` streaming、`session.prompt` 的 `{type:'file',receiptId}` 认领、`{type:'image',data,mediaType,name}` 经 `attachments#save-images` 提升），但前端没有任何入口：`web/src` 里没有上传 API 模块、没有附件轨道、没有拖拽遮罩、没有粘贴 intake、没有图片草稿预览。用户无法把任何文件或图片送进一次 prompt。

本片补齐这条链。同时必须补一处后端增量：dsh 的前端在提交前用 `imageLimits` 投影做本地准入校验（`api/session-controller/src/list.ts:93-104` 注册，view = `attachments.imageLimits`），而 fr 全仓没有这个投影的注册方——缺它则超限图片只能由后端在 prompt 时拒绝，前端无法给出「最多 {count} 张 / 每张 {size}」这类样本页文案（`doc/appendix-web-sample/app.js` 的 `dropDesc`）。

## Requirements

- [REQ-FR-WEB-W6A-1] 上传 API 模块 MUST（dsh `client/file-upload/src/client/runtime.ts` 的两条载体语义）：`web/src/api/upload.ts` 提供 `uploadFile(sessionId, data, name?, signal?, onProgress?)`——`Uint8Array` 走 unary `fileUploads.upload{agentId,request:{data:<canonical base64>,name?}}`（复用 `callApi` 的信封与失败三元组），`Blob`/`ReadableStream` 走 `POST /api/session/uploadFileBinary?sessionId=…&name=…`（`content-type: application/octet-stream`、`credentials:'include'`）；后者按 dsh `parseFileUploadResult` 逐条校验 `{ok:true,value:{receiptId,file:{attachmentId,name,bytes}}}` / `{ok:false,error:{code,message,details}}`，畸形信封抛 `TypeError` 而非静默返回 undefined；HTTP 状态非 200 抛 `file upload transport failed with HTTP <status>`（dsh 文案逐字）。两条路径都答同一个 `{receiptId,file}` 值形。

- [REQ-FR-WEB-W6A-2] 草稿登记与并发队列 MUST（dsh `ConversationController.createDrafts`/`beginFileUpload`/`pumpFileUploads`）：dsh 把附件分成两臂——`image/png|jpeg|webp|gif` 的 browser MIME 走 image draft（object URL 预览、字节随 prompt 以 base64 发、不经上传），其余一律走 file draft（立即后台上传、prompt 里带 `receiptId`）。fr 侧同形：`createDrafts(sessionId, files)` 返回有序草案描述符；file 草案立刻进入上传队列（并发帽默认 2、FIFO、可重试、可取消），每项状态为 `uploading{loaded,total?}` / `ready{receiptId,file}` / `error{message}`；image 草案只持 object URL 预览与尺寸探测。移除草案必须 abort 其上传并 revoke 其 object URL；服务释放时 abort 全部在途上传、清空队列、revoke 全部预览。

- [REQ-FR-WEB-W6A-3] 附件轨道与拖拽遮罩 MUST（样本真源）：`web/src/components/AttachmentRail.tsx` + Composer 内的座位渲染样本的 `attRail`/`attItem`/`attThumb`/`attRemove`/`fileCard`/`fileCardFailed`/`fileCardSpinner`/`fileCardProgress` 几何逐值；文件名、字节数、`上传中…`、`上传失败，点击重试` 文案取自 dsh `ui-conversation` zh 字典（`file.uploading`/`file.uploadFailed`/`file.retry`/`file.pending`/`file.label`）；拖拽遮罩按 dsh `installDocumentDropEvents` 语义（`dragDepth` 计数、`preventDefault` 仅在 `Files` 类型、`dropEffect = canAcceptDrop ? 'copy' : 'none'`、离开视口的 `dragleave` 复位、`dragend` 复位），遮罩文案 `attachment.dropTitle`/`attachment.dropDesc`（带 limits 的 `{count}`/`{size}` 插值）/`attachment.dropBlocked`。目录拖入按 dsh `droppedDirectories` 识别并拒（`attachment.directoryDesktopOnly`），不做静默展开。

- [REQ-FR-WEB-W6A-4] 粘贴 intake MUST（dsh `keymap.ts` PASTE_COMMAND 臂）：粘贴事件的 `clipboardData.items` 里 `kind === 'file'` 的项逐个 `getAsFile()` 进 intake；同时取 `text/plain`——有文本则走文本粘贴，无文本但有文件则消费事件（`preventDefault`），两者皆无则不拦。图片文件按 MIME 分派到 image draft（见 2）。

- [REQ-FR-WEB-W6A-5] 提交编排 MUST（dsh `sendSession` 序列）：一次提交把有序草案序列化为 prompt content parts——image → `{type:'image', data:<base64>, mediaType, name?}`，file → `{type:'file', receiptId}`（未 `ready` 的 file 草案必须在提交前拒绝并给出 `file.stillUploading` 直译文案，不得发出会被后端 `FILE_NOT_STAGED` 打回的请求）；序列化后拼上 `{type:'text',text}`（空文本不带），经既有 `session.prompt` 提交。提交成功才释放草案；提交失败保留草案供用户修正（dsh「error outcome keeps the draft and attachments」语义）。

- [REQ-FR-WEB-W6A-6] 准入上限读取 MUST（本片唯一后端增量；dsh `list.ts:93-104` 的数据对位）：新 unary 面 `fileUploads.limits{}` 答 `attachments#image-limits` 的六键文档逐字（`{maxImageBytes,maxImagesPerMessage,maxMessageImageBytes,maxImagePixels,maxImageDimension,mediaTypes}`）；`attachments` 不可达答 `gateway/internal`，绝不伪造上限。前端读该面做提交前准入校验：图片张数超 `maxImagesPerMessage` → `image.tooMany`、单张超 `maxImageBytes` → `image.fileTooLarge`、聚和超 `maxMessageImageBytes` → `image.totalTooLarge`、侧长超 `maxImageDimension` → `image.dimensionTooLarge`、MIME 不在 `mediaTypes` → `image.unsupportedType`；该面缺席或失败时不做本地拦截（后端仍 fail-closed 拒绝）。**形态差异（PRD 19.2 登记）**：dsh 把同一文档建模为 `imageLimits` 会话投影，其 wire view 在 registrant 内执行；fr 的投影 relay 持有自身实例锁调用 view 端点，`webApi` 自持 view 会闭合 `webApi → relay → webApi` 成 dougong `reentrancy_cycle`（实测），故改由 unary 面暴露同一文档。

- [REQ-FR-WEB-W6A-7] 失败文案与如实呈现 MUST：后端返回的 `session/attachment-invalid` 且 `details.reason` 为已知码（`FILE_NOT_STAGED`/`TOO_MANY_IMAGES`/`IMAGES_TOO_LARGE`/`INVALID_IMAGE`/`INVALID_IMAGE_BASE64`/`IMAGE_TYPE_MISMATCH`/`IMAGE_TOO_LARGE`/`IMAGE_TOO_MANY_PIXELS`/`IMAGE_DIMENSION_TOO_LARGE`/`MODEL_DOES_NOT_SUPPORT_IMAGES`）按 dsh `attachmentErrorText` 的 switch 映射到 zh 文案；未知码回落到 `image.sendFailed`（带 `{reason}` 原样）。任何情况下不得把失败显示为成功，不得隐藏失败。

## Scenarios

Rule: REQ-FR-WEB-W6A-1 — 两路载体

场景: 字节走 unary 编码上传
  假设 草案持 `Uint8Array` 字节与可选 name
  当 调用 uploadFile
  那么 经 `fileUploads/upload` 发 `{agentId,request:{data:<base64>,name?}}`，返回 `{receiptId,file}`

场景: Blob 走二进制路由
  假设 草案持浏览器 File/Blob
  当 调用 uploadFile
  那么 经 `POST /api/session/uploadFileBinary?sessionId=…` 发 octet-stream，`credentials:'include'`

场景: 畸形信封与传输失败如实抛错
  假设 二进制路由答 200 但 body 缺 `receiptId`；另一次答 502
  当 解析
  那么 前者抛 TypeError，后者抛 `file upload transport failed with HTTP 502`

Rule: REQ-FR-WEB-W6A-2 — 草稿与队列

场景: 图片走草案、其他文件走上传
  假设 一次 intake 含 `image/png` 与 `application/pdf`
  当 createDrafts
  那么 前者得 object URL 预览且不发上传请求，后者立即进队列

场景: 并发帽与状态流转
  假设 同时 intake 5 个文件且并发帽为 2
  当 队列泵送
  那么 任一时刻在途上传不超过 2；每项最终为 ready 或 error

场景: 移除与释放的清理
  假设 一个上传在途、一个已 ready
  当 移除在途项 / 释放全部
  那么 在途项 abort 且其 object URL 被 revoke；释放后队列为空且无残留在途请求

Rule: REQ-FR-WEB-W6A-3 — 轨道与遮罩

场景: 轨道三类卡片
  假设 轨道含一张上传中、一张失败、一张图片
  当 渲染
  那么 分别显示 `上传中…`、`上传失败，点击重试`（可点击重试）、缩略图与移除按钮

场景: 拖拽遮罩计数
  假设 连续 dragenter 两次后 dragleave 一次
  当 观察遮罩
  那么 遮罩仍显示；再 dragleave 一次后隐藏

场景: 非 Files 拖拽不拦
  假设 拖入 `text/plain` 而非文件
  当 dragover
  那么 不 preventDefault，不显示遮罩

Rule: REQ-FR-WEB-W6A-4 — 粘贴

场景: 粘贴图片进草案
  假设 剪贴板只有 `image/png` 文件项
  当 paste
  那么 该图片成为 image draft，事件被消费

场景: 纯文本粘贴不拦
  假设 剪贴板只有 text/plain
  当 paste
  那么 文本走常规粘贴，不 preventDefault

Rule: REQ-FR-WEB-W6A-5 — 提交编排

场景: 序列化顺序与形状
  假设 草案顺序为 [图片, 文件]
  当 提交
  那么 content 依序为 `{type:'image',data,mediaType}` 与 `{type:'file',receiptId}`，其后才是 text part

场景: 未就绪文件拒绝提交
  假设 存在 uploading 状态的 file 草案
  当 提交
  那么 不发出 prompt，提示 `文件还在上传，请等待上传完成后发送`

场景: 成功释放、失败保留
  假设 一次提交后端接受；另一次后端拒绝
  当 分别提交
  那么 前者清空草案，后者草案保留且失败文案呈现

Rule: REQ-FR-WEB-W6A-6 — imageLimits 投影

场景: 上限面从 attachments 取真值
  假设 attachments#image-limits 答 20MiB/20 张/8192 侧长/四型
  当 读 `fileUploads.limits`
  那么 wire 值为该六键逐字，`maxImagesPerMessage` 为 20

场景: 上限面缺席不伪造上限
  假设 attachments 服务不可达
  当 读 `fileUploads.limits`
  那么 答 `gateway/internal`，不返回一个假上限

场景: 本地准入按上限拒
  假设 limits 为 20 张、单张 20MiB
  当 intake 21 张 / 单张 21MiB
  那么 前者给 `一条消息最多添加 20 张图片`，后者给 `单张图片不能超过 …`

Rule: REQ-FR-WEB-W6A-7 — 失败文案

场景: 已知码映射
  假设 后端答 `session/attachment-invalid` 且 reason 为 `FILE_NOT_STAGED`
  当 渲染失败
  那么 文案为 `文件尚未上传成功，请重新添加后再试`

场景: 未知码回落
  假设 reason 为未收录的码
  当 渲染失败
  那么 文案为 `图片发送失败（<reason>），请重新添加图片后再试`

## Dependencies

- REQ-FR-WEB-UPLOAD
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#8.3（两条上传路径、上限、图片草稿 object URL）/§11.3（fileUploads.upload、uploadFileBinary 路由行）
- doc/appendix-web-sample/{index.html:495-533 附件轨道, app.js:816-851 拖拽遮罩, composer.css:303-500 轨道与卡片几何}: 组件真源（裁决③）
- dsh 检出 687f282e: packages/client/file-upload/src/{client/runtime.ts:186-338,http-route.ts,protocol.ts,types.ts}、packages/client/ui-conversation/src/client/{service.ts:140-620,apply.ts:66-71/295-307,image-labels.ts,locales.ts:32-69}、packages/client/ui-attachment/src/{AttachmentRail.tsx,FileCard.tsx,DropOverlay.tsx,client/ComposerAttachments.tsx,client/drop-events.ts}、packages/client/ui-conversation/src/client/input/editor/keymap.ts:158-186（PASTE_COMMAND）、packages/api/session-controller/src/list.ts:32-104（imageLimits 投影注册）
- fr 承载：crates/fr-web-api/src/{upload.rs（两路后端已落地）,plugin_shell.rs（ROUTES 表 streaming 行、attach 时序）,descriptors.rs}、crates/fr-attachment/src/{plugin_shell.rs（METHOD_IMAGE_LIMITS 应答）,limits.rs（ImageAttachmentLimits 六字段）}、crates/fr-session-projections/src/{projections.rs（register/update/view 三面）,plugin_shell.rs（WireViewCaller）}
- 2026-11-26 用户三裁：W6 切四片各自合约；设置页逐包移植 dsh 表单（W6-d）；补 export+model 两个 host 命令（W6-b）
- confidence: high（后端两路与 image-limits 应答均已存在；缺的是前端全链 + 一处投影注册）
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-W6B title="Web 斜杠命令面 + 引用菜单：/ 菜单 8 项 + @ 文件/会话引用 + /export host 命令 + /model popupSelect（M5 W6-b 切片模型）" tags=web,entry,frontend,commands,references,export,model source=doc/appendix-web-v3.md#11.1 -->
## Problem

PRD 18.5 的第 6 项「斜杠命令」与第 9 项设置页之前的交互面，后端在 W2-e 已全部交付（`commands.list/execute`、`fileReferences.list`、`sessionReferenceResolver.remoteExportCandidates`、`skills.list`、`permissionPresets.catalog`），但 `web/src` 里没有任何入口：输入框不认识 `/`、不认识 `@`、没有菜单、没有键盘仲裁、没有命令执行。用户在 Web 端只能发纯文本 prompt。

真源核对的结论（2026-11-26 用户三裁后确定）：
- dsh 的斜杠菜单是 **8 项**（`ui-commands/src/client/presentation.ts:19-22` `add:[file,goal,plan,feedback]` + `commands:[compact,permission,model,export]`），样本页只画了 7 项（缺 `/model`）。
- `/export` 是 **host command**（`session-query/session-log-export/src/index.ts:79`），只挂在 web-app bundle（`packages/bundle/web-app/cordis.patch.yml:76`）；TUI bundle 无此命令。fr 的 `fr-commands` 内置 5 条且同时挂 tui+web 两个 bundle。
- `/model` **不是** host command，是 **client contribution**（`ui-model-selection/src/client/index.ts:130`，`kind:'popupSelect'`，选项来自 `session.modelCatalog`，选中走 `session.selectModel`）。dsh 的 host `commands.list` 永不含 `model`。
- `/file` 同样是 client contribution（`ui-conversation/src/client/apply.ts:296-307`，`kind:'action'` 调 `inputHub.pickFiles`），对位 fr 已有的隐藏 `<input type=file>`。
- `@` 引用菜单在两处后端都已就绪（`fileReferences.list` 与 `sessionReferenceResolver.remoteExportCandidates`），前端全缺。

## Requirements

- [REQ-FR-WEB-W6B-1] 触发检测 MUST（dsh `ui-input-trigger/src/core/detect.ts` 逐字）：`detectTrigger(draft, caret, guard)` 返回 `{trigger, query, quoted, position, span}` 或 null。`@` 先走共享文法（`/(?:^|\s)(@"([^"]*))$/u` 优先于 `/(?:^|\s)(@([^\s]*))$/u`）；`/` 从 caret 反向扫到首个空白，并做词边界判定（起点、空白之后、标点之后才算触发；`/` 后接 `:` 且再前一字符非空白 = scheme 分隔符，`//` 的第二斜杠，都判非触发）。守卫三档 `plain`（两字符都活）/`claimed`（只压 `/`）/`frozen`（全压）。`position` 为 `leading`（去掉前导空白后起点即在 trigger）或 `inline`。

- [REQ-FR-WEB-W6B-2] 菜单归约 MUST（dsh `ui-input-trigger/src/core/menu.ts` 逐字）：`seedGroups` 按 source 顺序造 pending 组；`hit` 换 generation 且保留既有 items（stale-while-revalidate）；`source-settled` 只在 generation 与 open 对齐时收；`source-failed` 静默移除该组；全组 ready 且为空（或无组）自动关闭；`move` 在 ready 项之间跨组循环；`hover` 只停在 ready 项；stale / 无变化的 reduce 返回同一引用。

- [REQ-FR-WEB-W6B-3] 斜杠候选合成 MUST（dsh `ui-commands/src/client/service.ts:216-244`）：候选 = host 目录行（内置命令换成 zh 字典的 label/description/token）+ client contribution 行（按 `available` 过滤；与 host 同名即**抛错**，不遮蔽）。`position==='leading' || hint===undefined` 的可见性过滤。空 query 走 `sectionRows`（`add` 段 4 项按用法序 + `commands` 段 4 项按用法序 + 未列出的行按目录序收尾，每行带所在段名），非空 query 走 `rankByName`。目录缓存按 `commands/change` 转发帧失效。

- [REQ-FR-WEB-W6B-4] 斜杠三条选择路径 MUST（dsh `service.ts:246-420`）：①菜单拾取（contribution → popup/action；host 有 input → claim；host 无 input → 消费 token 后 detached execute）；②空格式（只 host `leadingInput` 声称，同步读热目录）；③Enter（contribution 只接受 bare token；host 有 input → claim；host 无 input → detached execute；**带附件而命令不声明 `attachments` → 抛 `/{command} 不接受附件，请先移除附件`**）。claim 的 `token` 是菜单拾取用本地化拼写、空格/Enter 用用户输入拼写，而 `submit` 恒用目录名。

- [REQ-FR-WEB-W6B-5] `/export` host 命令 MUST：`fr-commands` 新增内置 `export`（`definition_id = "fr-command-export"`、description `Download this Session log as a ZIP archive`、无 hint、不接受附件、`record_input: true`），handler 逐字 dsh：`rawInput.trim()` 为空答 `success{text:"Session log download requested."}`，非空答 `error{text:"The Web /export command does not accept a path."}`。它**只在 web bundle 注册**（TUI bundle 无该命令）：`fr-commands` 的 setup 读配置开关（`web-commands: true`），web 行置 true、tui 行不置（默认 false）。前端在 `commands.execute` 成功且命令名为 `export` 时调用既有的 `downloadSessionExport` → `saveExportBlob` 链（dsh 靠 `command/executed` 本地事件；fr 的 unary 应答已足以判定，不新增事件面）。**形态差异（PRD 19.2 登记）**：dsh 用「独立插件 + bundle 挂载」控制，fr 用「同 crate + 配置开关」。

- [REQ-FR-WEB-W6B-6] `@` 引用候选 MUST（dsh `ui-reference/src/client/index.ts:105-130`）：`fileReferences.list{agentId,query}` 与 `sessionReferenceResolver.remoteExportCandidates{query}` **并行**取；文件行 `{name: name + ('/' if directory), description: parent（有面包屑头时省略）, icon:'folder'|'file', section:'文件'|'目录', value: JSON}`，目录行带 `drill: true`；会话行 `{name: label, description: 位置?'位置 · 年龄':年龄, icon:'session', section: 子会话段或普通段}`，子会话行排在普通会话之前；两处失败都按空数组降级且不阻断另一路。

- [REQ-FR-WEB-W6B-7] `@` 的 drill 与插入 MUST（dsh 同文件 `onPick`/`header`）：目录行的 drill 动作（Tab / 行内 chevron / 面包屑）答 `{text: mention, continue: true}`（保持菜单开、草稿文本加深一层）；settle 答 `insert`（`ref = mention`、`label`、`appearance: 'folder'|'file'|'session'`、`clipboardText = mention`）。面包屑只在「drilled 且 query 含 `/`」时给出（根 + 每层段，末段 `current: true`）；任何一段无法写回 mention 文本时整条头不显示。mention 格式逐字 dsh `formatFileMention`：目录尾带 `/`，含空白或显式引号时用 `@"…"`（目录保持引号开），非法字符（控制字符或 `"`）返 undefined 即不出该行。

- [REQ-FR-WEB-W6B-8] `/model` popupSelect MUST（dsh `ui-model-selection` + `ui-commands/popup.ts`/`PopupSelectView.tsx`）：一个持焦的选择壳——内层 search input 拿焦点，本地过滤（`fuzzy-label` 模式按 label 模糊排名；空搜索保留全量），Enter/Tab 接受当前高亮、↑↓ 走格（循环、滚动可见）、Esc/Shift+Tab 关闭并回焦 composer、任何壳外指针交互关闭。选项来自 `session.modelCatalog`（`{default,routableProviders,groups,failures}`）按 provider 分组，失败 provider 也列但不可选且带 `目录加载失败：{message}`；打开时高亮停在「当前值」行（`current`），否则首行。选中走 `session.selectModel{sessionId,provider,model,reasoningEffort?}`；成功即更新共享目录、失败在壳内展示 `错误码: 消息` 并保留可重试。

- [REQ-FR-WEB-W6B-9] 当前模型值读取 MUST（dsh `model-selection-projection.ts` 的对位）：本片新增持久 `modelSelection` 会话投影（key=`modelSelection`、stateVersion=2、view=`{lastUsed, next}`、fold 认 `model/selection` 与 `request/header` 两事件，owner=fr-agent-loop 自持视图端点），`session.selectModel` 成功后追加 `model/selection` 事件；前端 `current = projected.next ?? catalog.default`，读不到即 `null` 且 popup 无 active 行。

- [REQ-FR-WEB-W6B-10] 输入面接线 MUST：`/` 菜单与 `@` 菜单共用同一份触发与键盘仲裁（先菜单、后提交）；popup 壳与两者互斥（打开任一即关闭其它）；`prompting` 或只读子会话期间抑制触发（只读子会话取 `frozen`）。菜单几何逐值取样本 `slashMenu`/`slashViewport`/`slashItem`/`slashItemIcon`/`slashItemName`/`slashItemAlias`/`slashItemDesc`/`slashSectionTitle`，popup 几何取样本 `cmdSelect`/`cmdSearch`/`cmdRow`/`cmdBadge`/`cmdDetail`/`cmdCheck`/`cmdStatus`；`refMenu` 复用斜杠菜单几何且不显示组标题。补充样式（若需要）落独立样式表，不改 17 份样本转写表的任何字节。

## Scenarios

Rule: REQ-FR-WEB-W6B-1 — 触发检测

场景: 斜杠在行首触发
  假设 草稿为 `/go`，caret 在末尾
  当 detectTrigger with guard plain
  那么 trigger 为 `/`，query 为 `go`，position 为 `leading`

场景: URL 里的斜杠不触发
  假设 草稿为 `https://example.com/pa`，caret 在末尾
  当 detectTrigger
  那么 返回 null

场景: 双斜杠的第二斜杠不触发
  假设 草稿为 `see //foo`，caret 在末尾
  当 detectTrigger
  那么 返回 null

场景: 空白之后的斜杠触发且为 inline
  假设 草稿为 `hello /pl`，caret 在末尾
  当 detectTrigger
  那么 trigger 为 `/`，query 为 `pl`，position 为 `inline`

场景: at 引用带引号的路径跨空白
  假设 草稿为 `see @"my file.rs`，caret 在末尾
  当 detectTrigger
  那么 trigger 为 `@`，query 为 `my file.rs`，quoted 为 true

场景: 冻结档不触发任何菜单
  假设 guard tier 为 frozen
  当 detectTrigger 任一草稿
  那么 返回 null

场景: 声称档压制斜杠但保留 at
  假设 guard tier 为 claimed，草稿为 `/go` 与 `@src`
  当 detectTrigger
  那么 前者返回 null，后者正常返回

Rule: REQ-FR-WEB-W6B-2 — 菜单归约

场景: hit 换代并保留既有候选项
  假设 菜单已开且有候选
  当 以新 query 收 hit
  那么 generation 加一、各组转 pending、既有 items 保留

场景: 过期代次的结算被丢弃
  假设 当前 generation 为 3
  当 收到 generation 2 的 source-settled
  那么 状态引用不变

场景: 全组就绪且为空自动关闭
  假设 只有一个 source 且结算为空数组
  当 source-settled
  那么 菜单关闭

场景: move 跨组循环
  假设 两组各有 2 项且高亮在最后一组末项
  当 move(+1)
  那么 高亮回到第一组首项

场景: hover 只停就绪项
  假设 目标组为 pending
  当 hover 该组某项
  那么 状态引用不变

Rule: REQ-FR-WEB-W6B-3 — 候选合成

场景: 空 query 按段编排
  假设 host 目录含 compact/export/feedback/goal/permission/plan，contribution 含 file 与 model
  当 candidates with empty query
  那么 顺序为 file,goal,plan,feedback,compact,permission,model,export，且前 4 行段为「添加」、后 5 行段为「指令」

场景: contribution 与 host 同名抛错
  假设 contribution 取名 `plan` 且 host 目录含 plan
  当 candidates
  那么 抛错「/plan 与 host 命令冲突」，不遮蔽 host 行

场景: 带 hint 的行在内联位置不可见
  假设 某命令声明 hint，query 非空且 position 为 inline
  当 candidates
  那么 该行不在结果里

场景: commands/change 使缓存失效
  假设 目录已缓存
  当 收到 commands/change 转发帧
  那么 下一次 candidates 重新向 host 请求

Rule: REQ-FR-WEB-W6B-4 — 三条选择路径

场景: 菜单拾取无参命令走 detached execute
  假设 命令 `export` 无 input 声明
  当 菜单拾取该行
  那么 消费触发 token 并执行 `/export`

场景: 带附件执行不接受附件的命令被拒
  假设 草稿有 2 个附件
  当 Enter 执行 `/compact`
  那么 抛「/compact 不接受附件，请先移除附件」，且不执行

场景: 带附件执行声明接受附件的命令
  假设 命令 `/goal` 声明 attachments
  当 Enter 执行 `/goal 目标` 且带附件
  那么 正常声称并提交

场景: 空格不声称非 leadingInput 命令
  假设 命令 `export` 无 input 声明
  当 完成 leading token `/export` 后敲空格
  那么 不产生 claim，空格按普通文本输入

场景: claim 的显示拼写与提交名分离
  假设 用户输入 `/计划`
  当 Enter 声称
  那么 claim token 为 `/计划 `，提交行以 `/plan ` 开头

Rule: REQ-FR-WEB-W6B-5 — /export

场景: 无参导出请求成功
  假设 web bundle 活跃
  当 执行 `/export`
  那么 命令结果为 success 且文本为 `Session log download requested.`，随后浏览器触发一次 `/api/session.export` 下载

场景: 带参导出报错
  假设 任意 bundle
  当 执行 `/export some/path`
  那么 命令结果为 error 且文本为 `The Web /export command does not accept a path.`

场景: TUI bundle 无 export 命令
  假设 tui bundle 活跃且未置 web-commands
  当 commands.list
  那么 结果不含 export

场景: 导出路由失败如实呈现
  假设 `/api/session.export` 答 500
  当 触发下载
  那么 呈现失败文本，不产生文件

Rule: REQ-FR-WEB-W6B-6 — at 候选

场景: 文件与会话两路并行合成
  假设 fileReferences 答 2 个文件、sessionReferenceResolver 答 1 个会话
  当 candidates for `@`
  那么 结果含 2 个文件行 + 1 个会话行

场景: 目录行带 drill 且名称带尾斜杠
  假设 fileReferences 答 kind 为 directory 的 `src`
  当 candidates
  那么 该行 name 为 `src/`、icon 为 folder、drill 为 true

场景: 一路失败不阻断另一路
  假设 sessionReferenceResolver 答失败
  当 candidates
  那么 文件行仍完整返回

场景: 子会话行排在普通会话之前
  假设 会话路答 1 个子会话与 1 个普通会话
  当 candidates
  那么 子会话行在前

Rule: REQ-FR-WEB-W6B-7 — at 的 drill 与插入

场景: 目录 drill 保持菜单并加深文本
  假设 目录行 `src/` 高亮
  当 按 Tab
  那么 草稿变为 `@src/`，菜单仍开

场景: 目录 settle 插入目录引用
  假设 目录行 `src/` 高亮
  当 行点击
  那么 插入 `@src/` 且 appearance 为 folder

场景: 含空白路径用引号形式
  假设 文件名含空格
  当 插入
  那么 文本为 `@"my file.rs"`

场景: 非法字符不出行
  假设 路径含控制字符
  当 候选合成
  那么 该行被跳过

场景: 面包屑只在 drill 后给出
  假设 未 drill、query 为 `src/pl`
  当 header
  那么 不给面包屑

Rule: REQ-FR-WEB-W6B-8 — /model popup

场景: 打开时高亮停在当前模型
  假设 catalog 有 2 组且 current 为第二组某模型
  当 打开 popup
  那么 高亮落在该 current 行

场景: 搜索本地过滤不重取
  假设 已加载 5 个选项
  当 输入搜索词
  那么 结果按 label 过滤，且不发生新的 catalog 请求

场景: 选中提交 selectModel
  假设 用户选中 provider=openai model=gpt-x
  当 接受
  那么 发 `session/selectModel`，成功后共享 current 更新

场景: 选中失败保留壳可重试
  假设 selectModel 答 `session/model-unavailable`
  当 接受
  那么 壳内展示 `session/model-unavailable: <message>`，并可重试

场景: 失败 provider 列出但不可选
  假设 catalog 的 failures 含 1 条
  当 打开 popup
  那么 该行显示 `目录加载失败：<message>` 且不可选

场景: 只读子会话不提供 model 入口
  假设 会话是寻址的 subagent
  当 打开斜杠菜单
  那么 不含 model 行

Rule: REQ-FR-WEB-W6B-9 — 当前模型读取

场景: 从 live route 读到当前模型
  假设 agent status 答 provider=deepseek model=deepseek-chat
  当 读当前模型
  那么 current 为 {provider:deepseek, model:deepseek-chat}

场景: 读不到时不伪造
  假设 agent status 无 route 字段
  当 读当前模型
  那么 current 为 null，popup 无 active 行

Rule: REQ-FR-WEB-W6B-10 — 输入面接线

场景: 菜单与 popup 互斥
  假设 slash 菜单已开
  当 打开 popup
  那么 slash 菜单关闭

场景: 只读子会话抑制触发
  假设 当前会话为只读子会话
  当 输入 `/` 或 `@`
  那么 不打开菜单

场景: 提交中不弹菜单
  假设 prompting 为 true
  当 输入 `/`
  那么 不打开菜单

## Dependencies

- REQ-FR-WEB-INTERACTION
- REQ-FR-WEB-SESSION
- REQ-FR-WEB-ASSEMBLY
- REQ-FR-COMMANDS
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#11.1（18.5 第 6 项端点映射）、#11.3（commands.list/execute、fileReferences.list、session.modelCatalog/selectModel、sessionReferenceResolver 行）、#10（前端传输与组件真源）
- doc/appendix-web-sample/index.html:526-600（slashMenu + refMenu DOM）, composer.css:17-135（slashMenu 家族）, composer.css:140-198（cmdSelect 家族）
- dsh 检出 687f282e: packages/client/ui-input-trigger/src/{core/detect.ts,core/menu.ts,client/controller.ts,client/MenuView.tsx,types.ts}、packages/client/ui-commands/src/client/{service.ts,presentation.ts,resolution.ts,locales.ts,popup.ts,PopupSelectView.tsx,option-groups.ts,contract.ts}、packages/client/ui-reference/src/client/index.ts、packages/context/file-reference/src/grammar.ts、packages/client/ui-model-selection/src/client/{index.ts,directory.ts,service.ts,locales.ts}、packages/session-query/session-log-export/src/index.ts、packages/session-query/session-log-export/src/client/{index.ts,controller.ts}、packages/client/ui-conversation/src/client/apply.ts:296-307、packages/bundle/web-app/cordis.patch.yml:76
- fr 承载：crates/fr-web-api/src/aux_rpc.rs（commands/goals/fileReferences 适配器）、crates/fr-web-api/src/roster/session_references.rs、crates/fr-web-api/src/session.rs（modelCatalog/selectModel）、crates/fr-commands/src/{builtins/mod.rs,types.rs,execute.rs,plugin_shell.rs}、crates/fr-config/src/bundles/{tui,web}/fr.patch.yml、crates/fr-schema/src/registry.rs
- 2026-11-26 用户三裁：/model 按 dsh 真源落 client contribution（菜单 8 项）；@ 引用菜单本片一并做；单片一个合约
- confidence: high（后端 RPC 面全部已交付；缺口全在前端 + 两处后端增量：/export 内置命令的 bundle 开关、当前模型值读取）
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-W6C title="Web 会话 fork 面 + 会话行菜单 5 项：fork-seed 端口 + agent#create 编排 + workspace 挂靠 + 行菜单/分支钮（M5 W6-c 切片模型）" tags=web,entry,session,fork,menu,m5 source=doc/appendix-web-v3.md#8.1 -->
## Problem

PRD 18.5 的第 8 项「会话 fork」在 fr 只落地了**转发**：`session.fork` 把 `{source, childId, boundary}` 交给 `session-persistence#SESSION_FORK` 就返回一个 id（`crates/fr-web-api/src/session.rs:785-822`），子会话只有持久化句柄、没有 Agent driver，列表里 `agentAvailable:false`，不可续聊。前端则完全没有入口：会话行右侧是 `aria-hidden` 的死按钮（`web/src/components/SessionList.tsx:79-84`），turn 尾的「在新对话中分支」座位（`ChatFlow.tsx:84` `onBranch`）没接任何实现。

dsh 在 **api/session-controller** 这一层做的是完整编排（`packages/api/session-controller/src/commands.ts:227-320`）：`observeSession` 读源（活→冷）→ 算边界（显式 `atSeq`，或 `latestCompletedPrefixBoundary` 取最近完成 turn 的前缀）→ `buildForkSeed` → `agents.create({seed, inheritedEventCount, meta:{cwd,parentSession,isSeeded,agentPreset?}, agentOptions:{provider,model}})` → 把子会话挂靠源所在 workspace（源是子代理时沿 `parentSession` 链回溯祖先）。五件事 fr 一件都没有。

前端入口同样是完整的一套（`packages/client/ui-workspace/src/client/index.ts:224-233,315-321` + `ui-chat/src/client/apply.ts:285-296`）：会话行菜单 5 项（pin / rename / fork / archive / copy-id，order 100/200/300/400/450）+ turn 尾分支钮；fork 的 `increaseTitle` 是 **client 侧**编排（`client/sessions/service.ts:459-483`：fork 成功后 `rename(childId, increasedForkTitle(sourceTitle))`，rename 失败抛错但 child 已创建），不是 host 参数。

## Requirements

- [REQ-FR-WEB-W6C-1] 会话行菜单原语 MUST（组件真源缺失处的逐源移植）：样本页只有 `.menuOpen` 类钩子（`doc/appendix-web-sample/sidebar.css:817-828`），没有菜单 DOM 也没有菜单 CSS；本片按 dsh `packages/client/ui-primitives/src/Menu.tsx`（564 行）+ `MenuSurface.tsx`（46）+ `Menu.module.css`（285）与支撑面（`pointer-grace.ts`、`overlay-top-margin.ts`、`useModalLayer.ts`、`keyboard-composition.ts`、`ShortcutKeys.tsx`、`focus.ts`）逐源移植到 `web/src/components/menu/`，类名语义化转写、CSS 落独立样式表。行为面 MUST 保留：Tab 结算当前高亮行（触发器上 Tab 进入列表）、Escape/Shift+Tab 关闭并把焦点还给触发器、↑↓/Home/End 在可选项间走格并循环、disabled 行跳过、submenu 悬停/跟进焦点打开且父行不触发、portal 定位与视口夹取。**禁止**修改 17 份样本转写样式表的任何字节。

- [REQ-FR-WEB-W6C-2] 会话行菜单 5 项 MUST（dsh `ui-workspace/src/client/session-actions/` 逐源）：顺序固定为 `pin`(100) / `rename`(200) / `fork`(300) / `archive`(400) / `session-id`(450)。`pin`：已置顶显示「取消置顶 / 实心图钉」、未置顶显示「置顶会话 / 空心图钉」，**已归档行不渲染**；行内 hover 按钮同语义（order 200）。`rename`：唤起对话框并带入当前标题，**未改名不阻止提交**（与 Workspace rename 不同）、空名阻止、IME composition 中的 Enter 不提交、失败在对话框内以 `role="alert"` 展示原文。`fork`：仅当该会话的 `session/fork` 访问判定为允许时渲染。`archive`：已归档显示「取消归档」并换图标、未归档显示「归档会话」，行内 hover 按钮同语义（order 100）。`session-id`：关闭菜单后写剪贴板，成功/失败各答 `toast.sessionIdCopied` / `toast.sessionIdCopyFailed`。

- [REQ-FR-WEB-W6C-3] 行内通知 MUST（dsh `session-actions/RowActionToast.tsx` + `toast/register.ts` 逐源）：通知载体是每条通知一个 keyed 呈现，七种 kind 各给文案与色调——`archived`（success，带「撤销」与「或」「筛选已归档会话」两动作）、`stoppedAndArchived`（success，同上两动作）、`forkRequiresOpen`（warning，6000ms，带「打开原会话」动作）、`sessionIdCopied`（success）、`sessionIdCopyFailed`（plain）、`pinFailed`（plain）、`unpinFailed`（plain）。「打开原会话」动作遇源会话已归档时改答 `toast.archivedNotOpenable` 且不打开。文案取 dsh `ui-workspace/src/client/locales.ts` zh 字典逐字。

- [REQ-FR-WEB-W6C-4] fork 后端编排 MUST（dsh `api/session-controller/src/commands.ts:227-320` 对位）：`session.fork` 不再直接转发 `SESSION_FORK`，改为①经 `session-persistence#SESSION_FORK_SEED` 取 `{source, boundary?}` 的 `{seed, inheritedEventCount, cwd, parentSession, agentPreset?}`；②经 `agent#create` 以 `{sessionId, cwd, meta:{cwd,parentSession,isSeeded:true,agentPreset?}, seed, inheritedEventCount, provider, model}` 建子会话（`provider`/`model` 取 `initializeDefaultModel` 的同一「目录首个可路由模型」取法）；③把子会话挂靠源所在 workspace（源是子代理时沿 `parentSession` 链回溯最近持有它的祖先，深度有界）。错误映射：源缺失 → `session/not-found`；无可用边界/边界不存在 → `session/fork-unavailable`（文案逐字 dsh：`session "S" has no completed turn to fork from` / `event N does not exist in session "S" (last seq: L)`）；`atSeq` 非安全非负整数 → `gateway/bad-request`；agent 创建失败 → `gateway/internal`；workspace 挂靠失败 → `session/workspace-attach-failed`（携带 `{sessionId, workspaceId}`，文案逐字 dsh）。**结构性差异（PRD 19.2 登记）**：dsh 的 `allowMigration:false` → `session/migration-required` 臂在 fr 不可达——PRD 19.1 排除 v0–v3 迁移链、v4-only 工件没有 `formatStatus`，故不伪造该码。

- [REQ-FR-WEB-W6C-5] fork-seed 端口 MUST（`fr-session` 新增）：`session-persistence#SESSION_FORK_SEED`（`{source, boundary?}` → `{seed, inheritedEventCount, cwd, parentSession, agentPreset?}`）。源解析必须**先活后冷**：`SESSION_READ` 命中即用（含 `inheritedEventCount`），否则 `PERSISTED_COLD_READ`，两者皆无 → 逐字 `session "S" not found`。缺省边界 = 最近完成 turn 的前缀：取最后一个 `turn/end` 的 seq 作为起点，向后吞并紧随其后、且不是 `turn/start` / `surfaceOp==='append'` 的 `user/message` / `agent/inbox/spliced` 的事件（dsh `commands.ts:80-90` 逐字）；无任何 `turn/end` → 逐字 `no completed turn to fork from`。显式边界必须存在且 seq 连续，否则逐字 `event N does not exist in session "S" (last seq: L)`。seed 由既有 `build_fork_seed` 构造（`session/end-seed` 标记 + 打开 turn/step 的 `forked` closers），`inheritedEventCount = boundary + 1`。**不写任何事件、不改源会话**。

- [REQ-FR-WEB-W6C-6] workspace 挂靠面 MUST：新增 `workspace#METHOD_ATTACH_SESSION`（`{workspaceId, sessionId}` → `{workspace}`），转发到既有 `Registry::attach_session`（幂等；已在该 workspace 的会话不重复插入）。**结构差异（PRD 19.2 登记）**：dsh 的 `attachSession` 是进程内 `Workspace` 对象方法、不在 appendix §11.4 的 10 个 workspace Remote 方法表里；fr 跨 crate 调用必须开 wire 面。

- [REQ-FR-WEB-W6C-7] fork 前端编排 MUST（dsh `client/sessions/service.ts:459-483` + `ui-workspace/index.ts:224-233` 逐源）：会话行 fork = `fork({sessionId, allowMigration:false})` → 成功后 `rename(childId, increasedForkTitle(sourceTitle))`，**rename 失败抛错但 child 已创建**（不撤销、不回滚）。`increasedForkTitle` 逐字：`^(.*?)\((\d+)\)$` 半角括号自增、`^(.*?)（(\d+)）$` 全角括号自增、其余追加 ` (1)`。失败处置照 dsh：`session/migration-required` → `forkRequiresOpen` 通知；**其余失败静默**（`apply.client.spec.ts:788-800` 钉了三种失败形状都不弹通知）。fork 成功后刷新会话列表让子会话行落地，**不切换当前选中**。

- [REQ-FR-WEB-W6C-8] turn 尾分支钮 MUST（dsh `ui-chat/src/client/apply.ts:285-296` 对位）：分支钮按 `turn/end` 事件的 `seq`（不是 message id）发起 fork → 成功后 `openSession(childId)`（切到子会话）；失败静默（dsh 注释「Fork or child-title failure leaves the source view unchanged.」）。分支钮在 `hasLaterChatNode` 或宿主声明 `branchUnavailable` 时禁用（`data-unavailable='true'`，样本 CSS 已备该选择器）。样本 `iconActions` 行里的「复制」保持既有实现不动。

- [REQ-FR-WEB-W6C-9] 归档确认对话框不实现 MUST（结构不可达的如实登记）：dsh 的「停止并归档」确认对话框依据 `workspace/session-active` 的 `details.activity`（`ui-workspace/src/client/index.ts:357-361`）；fr 的 `archive_session`（`crates/fr-workspace/src/registry.rs:512-543`）注释明写「a composition without providers archives freely, so fr's absent provider set never refuses and stopActivity has no providers to ask」——fr 永不返回 `session-active`。因此 `archiveSession` 直接归档 + `archived` 通知；不实现确认对话框与 activity 清单，**不伪造** `session-active` 拒绝。PRD 19.2 登记。

## Scenarios

Rule: REQ-FR-WEB-W6C-1 — 菜单原语

场景: Tab 结算当前高亮行
  假设 菜单打开且高亮在第 2 行
  当 按 Tab
  那么 第 2 行被选中，菜单关闭

场景: 触发器上 Tab 进入列表
  假设 菜单关闭且焦点在触发器
  当 按 Tab
  那么 焦点落到列表首行，菜单不关闭

场景: Escape 关闭并回焦触发器
  假设 菜单打开且焦点在列表
  当 按 Escape
  那么 菜单关闭且焦点回到触发器

场景: 上下走格循环且跳过禁用行
  假设 3 行中第 2 行 disabled，高亮在第 1 行
  当 依次按 ↓ 两次
  那么 高亮先到第 3 行，再回到第 1 行

场景: 子菜单悬停打开且父行不触发
  假设 某行带 submenu
  当 悬停该行
  那么 子菜单打开且该行未被选中

场景: 视口夹取
  假设 菜单在某行底部附近打开
  当 测量定位
  那么 菜单不越出视口下边界

Rule: REQ-FR-WEB-W6C-2 — 行菜单五项

场景: 五项固定顺序
  假设 一个未归档未置顶的会话行
  当 打开行菜单
  那么 顺序为 置顶会话、重命名、分叉会话、归档会话、复制 Session ID

场景: 已归档行不渲染置顶项
  假设 会话已归档
  当 打开行菜单
  那么 无置顶项，归档项显示「取消归档」

场景: 已置顶行显示取消置顶
  假设 会话在 pinnedSessionIds 中
  当 打开行菜单
  那么 置顶项显示「取消置顶」

场景: 未改名不阻止提交
  假设 对话框带入标题 "abc"
  当 不改动直接确认
  那么 发出 session/rename 且标题为 "abc"

场景: 空名阻止提交
  假设 对话框标题被清空
  当 确认
  那么 不发请求且确认按钮不可用

场景: 重命名失败在对话框内展示
  假设 session/rename 答 session/title-invalid
  当 确认
  那么 对话框保留并显示该错误原文

场景: fork 无权限不渲染
  假设 该会话的 session/fork 访问判定为拒绝
  当 打开行菜单
  那么 无分叉项

场景: 复制 ID 成功与失败两支
  假设 剪贴板写入分别成功与抛错
  当 拾取复制 Session ID
  那么 成功答「Session ID 已复制」，失败答「复制失败，请重试」

场景: 菜单项拾取先关闭菜单再执行
  假设 菜单打开
  当 拾取任一项
  那么 菜单先关闭，随后才发出该项的调用

Rule: REQ-FR-WEB-W6C-3 — 行内通知

场景: 归档通知带撤销与筛选两动作
  假设 归档成功
  当 呈交通知
  那么 文案以「会话已归档，可」开头，含「撤销」与「或」「筛选已归档会话」两个动作

场景: 置顶失败答固定文案
  假设 pinSession 抛错
  当 拾取置顶
  那么 呈交通知「置顶失败，请稍后重试」

场景: 打开原会话遇已归档源
  假设 通知 forkRequiresOpen 指向的源会话已归档
  当 点击「打开原会话」
  那么 答「已归档对话暂时无法查看，请取消归档后查看」且不打开

场景: 撤销归档
  假设 归档通知在显
  当 点击「撤销」
  那么 发出 workspace/unarchiveSession

场景: 通知各自超时与色调
  假设 依次呈交五种 kind
  当 读呈现参数
  那么 archived/stoppedAndArchived/forkRequiresOpen 为 6000ms，sessionIdCopied 为 success，sessionIdCopyFailed 与 pinFailed 为 plain

Rule: REQ-FR-WEB-W6C-4 — fork 后端编排

场景: 活源 fork 建出可续聊子会话
  假设 源会话 live 且有完成 turn
  当 session/fork 无 atSeq
  那么 子会话 agentAvailable 为 true，header.parentSession 为源 id，且 inheritedEventCount 为边界加一

场景: 冷源 fork 走冷读
  假设 源会话只在持久化里（非 live）
  当 session/fork
  那么 仍建出子会话且不 resume 源 Agent

场景: 无完成 turn 拒绝
  假设 源会话只有打开的 turn、无 turn/end
  当 session/fork 无 atSeq
  那么 答 session/fork-unavailable 且文案含 "no completed turn to fork from"

场景: 越界边界拒绝
  假设 源最后 seq 为 5
  当 session/fork atSeq 为 999
  那么 答 session/fork-unavailable 且文案含 "does not exist in session"

场景: atSeq 非法拒绝
  假设 atSeq 为 -1
  当 session/fork
  那么 答 gateway/bad-request 且未读取或创建任何会话

场景: 源缺失拒绝
  假设 目标会话在 live 与持久化中都不存在
  当 session/fork
  那么 答 session/not-found

场景: 子会话挂靠源所在 workspace
  假设 源会话属于某 workspace
  当 session/fork
  那么 子会话出现在该 workspace 的 sessionIds 中

场景: 子代理源沿祖先回溯挂靠
  假设 源是子代理会话、其父会话属于某 workspace
  当 session/fork
  那么 子会话挂靠到该祖先 workspace

场景: 无 workspace 时仍建出子会话
  假设 源会话不属于任何 workspace
  当 session/fork
  那么 子会话建成且不答 workspace-attach-failed

场景: 子会话继承源 agentPreset
  假设 源 header 带 agentPreset "reviewer"
  当 session/fork
  那么 子会话 header 的 agentPreset 为 "reviewer"

Rule: REQ-FR-WEB-W6C-5 — fork-seed 端口

场景: 显式边界取前缀并标 end-seed
  假设 源事件 0 到 4，边界为 3
  当 SESSION_FORK_SEED
  那么 seed 末尾带 session/end-seed，inheritedEventCount 为 4

场景: 打开 turn 被 forked closers 关闭
  假设 边界落在打开的 turn 内
  当 SESSION_FORK_SEED
  那么 seed 在 end-seed 之后追加 turn/end 且 reason 为 forked

场景: 缺省边界跳过完成 turn 后的孤立行
  假设 最后一个 turn/end 之后追加了一条 session/title
  当 SESSION_FORK_SEED 无 boundary
  那么 边界含该 session/title，inheritedEventCount 覆盖它

场景: 缺省边界不吞下一个 turn 的起点
  假设 最后 turn/end 之后紧跟 turn/start
  当 SESSION_FORK_SEED 无 boundary
  那么 边界停在 turn/end，inheritedEventCount 不含该 turn/start

场景: 不写源会话
  假设 源会话有 5 条事件
  当 SESSION_FORK_SEED
  那么 源会话事件数仍为 5

场景: 无完成 turn 时拒绝
  假设 源只有打开的 turn、无 turn/end
  当 SESSION_FORK_SEED 无 boundary
  那么 逐字答 no completed turn to fork from

场景: 冷源端口可用
  假设 源仅在持久化中
  当 SESSION_FORK_SEED
  那么 返回 seed 与 inheritedEventCount

Rule: REQ-FR-WEB-W6C-6 — workspace 挂靠面

场景: 挂靠写入 sessionIds
  假设 workspace 存在且会话已知
  当 workspace/attachSession
  那么 该会话出现在返回 workspace 的 sessionIds

场景: 重复挂靠幂等
  假设 会话已在该 workspace
  当 再次 attachSession
  那么 sessionIds 不出现重复项

Rule: REQ-FR-WEB-W6C-7 — fork 前端编排

场景: 标题自增半角括号
  假设 源标题为 "abc (2)"
  当 increasedForkTitle
  那么 结果为 "abc (3)"

场景: 标题自增全角括号
  假设 源标题为 "计划（9）"
  当 increasedForkTitle
  那么 结果为 "计划（10）"

场景: 无编号标题追加后缀
  假设 源标题为 "abc"
  当 increasedForkTitle
  那么 结果为 "abc (1)"

场景: fork 成功后改名子会话
  假设 源标题 "abc" 且 fork 成功返回 child
  当 会话行 fork
  那么 发出 session/rename，目标为 child、标题为 "abc (1)"

场景: 改名失败不回滚子会话
  假设 fork 成功但 rename 失败
  当 会话行 fork
  那么 抛出错误且不再发出第二次 fork

场景: 非迁移失败静默
  假设 fork 答 session/fork-unavailable
  当 会话行 fork
  那么 不呈现任何通知

场景: fork 成功不切换选中
  假设 当前选中源会话
  当 会话行 fork 成功
  那么 选中仍是源会话，列表刷新出子会话行

Rule: REQ-FR-WEB-W6C-8 — 分支钮

场景: 按 turn 结束序号分支
  假设 某 turn 的 turn/end seq 为 17
  当 点击该 turn 的分支钮
  那么 fork 请求带 atSeq 17

场景: 分支成功后切到子会话
  假设 fork 答 child
  当 点击分支钮
  那么 打开 child 会话

场景: 分支失败保持原视图
  假设 fork 答 session/fork-unavailable
  当 点击分支钮
  那么 当前会话不变且无通知

场景: 有后续节点时禁用
  假设 该 turn 之后仍有聊天节点
  当 渲染分支钮
  那么 按钮带 data-unavailable="true"

Rule: REQ-FR-WEB-W6C-9 — 归档不确认

场景: 运行中会话直接归档
  假设 会话 running 为 true
  当 拾取归档
  那么 直接发出 workspace/archiveSession，不弹确认对话框

场景: 不伪造 session-active
  假设 归档目标已 running
  当 调用 workspace/archiveSession
  那么 应答不含 workspace/session-active 错误码

## Dependencies

- REQ-FR-WEB-SESSION
- REQ-FR-WEB-WORKSPACE
- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB
- REQ-FR-SESSION

## Source Trace

- doc/appendix-web-v3.md#8.1（`session.fork` 迁移语义）、#11.1 第 8 项、#11.3（session.fork 行）、#11.4（workspace 十方法表，attachSession 不在其中）
- doc/appendix-web-sample/sidebar.css:808-850（`.rowActions`/`.rowActionButton`/`.menuOpen` 钩子）、chat.css:787-845（`.turnTail`/`.iconAction` 含 `[data-unavailable]`）
- dsh 检出 687f282e: packages/api/session-controller/src/{commands.ts:80-90/227-320/550-560,index.ts:442-456,types.ts:330-338,client/sessions/service.ts:134-146/459-483,client/sessions/manager.ts:556-576}、packages/client/ui-workspace/src/client/{index.ts:150-233/315-321,navigation.ts:307-320,locales.ts:48-106,session-actions/{PinSession,RenameSession,ForkSession,ArchiveSession,SessionId,RowActionToast}.tsx,toast/register.ts}、packages/client/ui-primitives/src/{Menu.tsx,MenuSurface.tsx,Menu.module.css,pointer-grace.ts,overlay-top-margin.ts,useModalLayer.ts,keyboard-composition.ts,ShortcutKeys.tsx,focus.ts,icons/index.tsx}、packages/client/ui-chat/src/client/apply.ts:285-296
- fr 承载：crates/fr-web-api/src/{session.rs:785-822,descriptors.rs:335-345,plugin_shell.rs（INJECTED_SERVICES）}、crates/fr-session/src/{service.rs:758-799/1090-1092,store.rs:663-760,fork.rs:35-70,repair.rs（open_turn_closers）}、crates/fr-workspace/src/{registry.rs:405-420/512-543,plugin_shell.rs:520-620}、crates/fr-wire/src/services.rs（session_persistence/workspace 模块）、crates/fr-tools-builtin/src/session_query.rs:1553-1588
- 2026-11-27 用户两裁：整菜单 5 项 + 分支钮；persistence 出 fork-seed 端口、web-api 编排 agent#create
- 2026-11-27 用户裁：直接修订 REQ-FR-WEB-SESSION-2 与 W2-b 合约的 fork 场景
- confidence: high（后端既有 store.fork/attach_session/open_turn_closers 全部在手；缺的是端口、编排、菜单原语与前端接线）
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-W6E title="Web runtime 旗标面 + URL 行 + 静态 dist 面真装配认领（M5 W6-e 切片模型）" tags=web,entry,runtime,static,m5 source=doc/appendix-web-v3.md#9.3 -->
## Problem

`fr --profile web` 从 W0 起就能装配并服务 `/api`，但三条用户可见面从未存在：

1. **命令行旗标面**：附录 §9.3 的 `--host/--port/--tls-cert/--tls-key/--public-url/--trusted-host/--no-open/--help` 在代码里零解析（`rg '"--host"' crates/` 零命中）。真机 `--port 7788 --host 127.0.0.1` 被当作 app argv 静默丢弃，仍绑 3080；`--help` 挂起到超时（exit 124）且无输出。
2. **URL 行与运行时面**：启动后 stderr 完全为空——没有 `fr web: <url>?token=` 行，没有非 loopback 暴露警告，没有浏览器交接，没有 SSH 抑制，`FR_WEB_URL` 零写入。
3. **静态 dist 面**：`FR_WEB_DIST` 设置后 `GET /` 恒 404。`listener.rs:682` 只在 fallback 席位被认领时提供静态面，而全仓 `claim_fallback` 的唯一调用方是单元测试。

这三个缺口叠加，使附录 §13 第 1 条（浏览器带 token 走通完整 turn）在真机上**结构性不可达**：拿不到 index 就没有 token 交换，没有 token 就没有 cookie，没有 cookie 就没有 `/api`。

dsh 的真源是两处：`packages/bundle/web-app/src/startup.ts`（旗标 → `webStartup` 服务）+ `public-url.ts`（广告根解析）、`packages/bundle/web-app/src/index.ts` 的 `apply()`（dist 挂载、URL 行、浏览器交接、暴露警告）+ `packages/host/frontend-static/src/index.ts`（fallback 认领与 index 渲染）。

## Requirements

- [REQ-FR-WEB-W6E-1] 旗标解析 MUST（dsh `startup.ts` 逐源）：`--host <host>`（一个具体 IPv4/IPv6 字面量；通配地址拒绝且文案逐字含 `unspecified (wildcard) address` 与 `binding every interface would expose remote code execution`）、`--port <port>`（纯数字；非数字答 `--port must be a number, got "..."`）、`--tls-cert <file>` + `--tls-key <file>`（成对；单给答 `--tls-cert and --tls-key must be supplied together`）、`--public-url <url>`、`--trusted-host <authority...>`（变参，可重复，等价）、`--no-open`、`-h/--help`。内联 `=value` 形等价于分离形。未知旗标拒绝。

- [REQ-FR-WEB-W6E-2] 广告根解析 MUST（dsh `public-url.ts` 逐源）：ASCII 空白/控制字符拒、非 `http(s)://` 前缀拒、query/fragment 拒、空 authority 拒、authority 含 `@`（含空 user）拒；pathname 尾斜杠归一。拒绝文案逐字。

- [REQ-FR-WEB-W6E-3] 旗标覆盖行配置 MUST（PRD 19.2 条 77 登记的结构差异）：解析值在 listener 绑定前覆盖到声明行配置之上（旗标胜配置）；未命名的旗标保留声明值。`--help` 是独立结果：打印旗标面并请求进程 exit 0，**不绑端口**。

- [REQ-FR-WEB-W6E-4] URL 行与浏览器交接 MUST（dsh `web-app` `apply()` 逐源）：URL 行 `fr web: <authenticatedUrl>`（广告根 + `?token=`），由 connection 行在 attach 完成后经 `web/runtime/ready` 事件交出的 URL 打印；`open-browser` 且非 SSH 启动时打印 `fr web: opening the default browser; pass --no-open to disable` 并交给平台打开器；打开器失败打印 `web-app: could not open the default browser because <原因>; use the fr web URL printed at startup` 且**不**让进程失败。

- [REQ-FR-WEB-W6E-5] 暴露警告 MUST：只按 listener 协议判——明文 HTTP 且非 loopback 时打印 `fr web: listening on <host> over plain HTTP; restrict this port to a trusted proxy or network`；HTTPS 监听不警告，广告根不豁免。

- [REQ-FR-WEB-W6E-6] SSH 抑制 MUST（dsh `launchedThroughSsh` 逐源）：继承进程层携带非空 `SSH_CONNECTION` 或 `SSH_TTY` 时抑制浏览器交接；URL 行与暴露警告照常打印。

- [REQ-FR-WEB-W6E-7] 静态 dist 面真装配认领 MUST（dsh `frontend-static` `apply()` 对位）：`FR_WEB_DIST`（指向 dist **目录**）存在时认领 fallback 席位；dist 根下的 index 经 index 认证后渲染（追加 `<base href="./">` 与 `__FR_BOOT_READY__` tail，tail **无条件**存在），其余资产公开；`FR_WEB_DIST` 缺席时不认领、不阻启动（该组合下根路径 404）。

- [REQ-FR-WEB-W6E-8] 装配方向不变量 MUST：URL 行由 connection 行宣告，fr-web **不** require connection（descriptor 保持零静态 inject）。在 entry 自身 call 帧内 require 一个正在 attach 的行会闭成 `reentrancy_cycle`（实测 `44 -> 21 -> 44`）；`web/runtime/ready` 是 sanctioned 方向。

- [REQ-FR-WEB-W6E-9] `web/exit` 退出通道 MUST：web 入口经 `web/exit` 事件以 `{"code": N}` 请求进程退出（`headless/exit` 判例的第五入口）；host 的 exit watcher 监听该事件名并把 code 交给 serve loop。
- [REQ-FR-WEB-W6E-10] 浏览器 e2e 门 MUST（附录 §13 第 8 条）：独立门 `scripts/check-web-e2e.sh`（Playwright + 真 Chromium + 真 `fr --profile web` 宿主，不进 Rust 四关）；每个用例的宿主一律 `--port 0`；覆盖 token→cookie→shell 挂载、设置页 describe 渲染、附件座位、roster 四席（terminal、jobs+schedule、settings、session list）、一次 HTTPS 会话（自签证书按未信任被拒 + 显式信任后挂载）、反代部署形态（`--public-url` 广告与监听端口独立 + `--trusted-host` 准入），以及 loopback 绑定不产暴露警告。
- [REQ-FR-WEB-W6E-11] 依赖真实 turn 的 e2e 用例 MUST 显式 `test.fixme` 并指回缺陷报告 `doc/w6f-web-turn-not-driven.md`：`fr --profile web` 下 `session/prompt` 答 `accepted:true` 但 turn 不驱动（W6-f 未修前），既不得以跳过冒充通过，也不得长期红。
- [REQ-FR-WEB-W6E-12] 启动诊断两处可达性提示 MUST（PRD 19.2 条 85 登记，fr 新增于 dsh 之外）：a）listener bind 失败且底层错误为 `AddrInUse` 时，错误文案在原始 `webserver: cannot bind <addr>: <err>` 之后追加一句点名「可能有 fr web 已在服务该地址」并给出停止残留实例（`pkill -f 'fr (--profile )?web'`，该模式同时命中 `--profile web` 与文档化的 `fr web` 简写）或换 `--port` 的处置；非 `AddrInUse` 的失败保持原始文案不加句。b）SSH 启动、`print-url` 打开、绑定地址为 loopback、且**未配置 `public-url`**（广告根即打印根，loopback 绑定不再描述该 URL，提示会自相矛盾）时，URL 行之后打印一行可达性提示，含 `ssh -L <port>:<host>:<port>` 转发与 `--host <可达地址>` 换绑两条出路；其中转发主机名取 `bind_url_host` 的 URL 形（IPv6 loopback 记作 `[::1]`、loopback `%zone` 丢弃），使示例命令可直接粘贴、且绝不把原始 host 文本（可能含 `%` 后缀元字符）插入 shell 命令；无 URL 形时静默不打印。非 SSH 或非 loopback 绑定不打印该提示。两处均不改变既有可观察行为（URL 行、暴露警告、SSH 抑制、退出码全不变）。
- [REQ-FR-WEB-W6E-13] FR_WEB_URL 模型 shell 注册 MUST（PRD 19.2 条 78/143，2026-12-19）：`fr-web` attach payload 携 `surfaceContext=surface-context`；`fr-web-connection` 静态 inject 增 `builtin-tools`，并在 `surfaceContext` 为真且广告根非空时以 `{name:'web-runtime', variables:{FR_WEB_URL:{description:'Advertised URL of the Fly Rafter Web GUI serving this session.'}}, values:{FR_WEB_URL:<advertisedRoot>}}` 调 `builtin-tools#METHOD_REGISTER_ENV_CONTRIBUTOR`(206) 注册；注册拒绝使 attach fail-closed；`fr-web` 仍零静态 inject；模型 shell `fr_env` 含 `FR_WEB_URL`（值=广告根，不含 token），`surface-context:false` 时不注册。

## Scenarios

Rule: REQ-FR-WEB-W6E-1 — 旗标解析

场景: 全部旗标解析到各自的值
  假设 argv 含 --host 10.0.0.7 --port 8080 --no-open --public-url https://app.example/ui --trusted-host app.example --tls-cert chain.pem --tls-key key.pem
  当 解析
  那么 host/port/open_browser/public_url.normalized/trusted_hosts/tls 逐项命中；public_url 尾斜杠归一为 https://app.example/ui/

场景: 通配 host 以逐字文案拒绝
  假设 --host 取值 0.0.0.0 / :: / ::0.0.0.0
  当 解析
  那么 每例拒绝且文案含 unspecified (wildcard) address 与 binding every interface would expose remote code execution

场景: 非数字端口拒绝
  假设 --port 取值 eighty / -1 / 70000
  当 解析
  那么 每例拒绝且文案以 --port 开头

场景: 单给 TLS 一件拒绝
  假设 只给 --tls-cert 或只给 --tls-key
  当 解析
  那么 拒绝且文案为 --tls-cert and --tls-key must be supplied together

场景: 变参 trusted-host 等价于重复形
  假设 --trusted-host a b 与 --trusted-host a --trusted-host b
  当 解析
  那么 两形得到同一 trusted_hosts 顺序

Rule: REQ-FR-WEB-W6E-2 — 广告根解析

场景: 合法根归一尾斜杠
  假设 https://app.example / https://app.example/ / https://app.example/ui / http://127.0.0.1:3080
  当 解析
  那么 依次得带尾斜杠的规范化文本，scheme 为对应值

场景: 六类危险形逐条拒绝
  假设 含 ASCII 空白、非 http(s)、带 query、带 fragment、空 authority、含 userinfo 的取值
  当 解析
  那么 每条按 dsh 对应文案拒绝

Rule: REQ-FR-WEB-W6E-3 — 覆盖与 help

场景: 旗标覆盖声明值且未命名旗标保留声明值
  假设 声明行 port=3080/open-browser=true，argv 给 --port 0 --no-open
  当 应用覆盖
  那么 覆盖后 port=0、open-browser=false，host 保持声明值

场景: 用法拒绝是致命的
  假设 argv 含 --host 0.0.0.0
  当 应用覆盖
  那么 返回含 unspecified (wildcard) address 的错误

场景: help 打印旗标面并请求 exit 0 不绑端口
  假设 argv 为 --help
  当 adopt 且带 host vtable
  那么 发出 web/exit 且 code=0、不发 web/connection/attach、listener 未绑定

Rule: REQ-FR-WEB-W6E-4/5/6 — 运行时宣告

场景: 暴露警告只按监听协议判
  假设 协议 http 且非 loopback / 协议 https 且非 loopback / 协议 http 且 loopback
  当 计算计划
  那么 仅第一例产警告，文案含 restrict this port to a trusted proxy or network

场景: SSH 抑制浏览器交接但保留 URL 行与警告
  假设 open-browser=true、非 loopback 明文、SSH 启动
  当 计算计划
  那么 open_browser=false、print_url=true、暴露警告存在

场景: URL 行在浏览器交接之前
  假设 print-url 与 open-browser 均真
  当 宣告
  那么 记录序中 fr web: <url> 行先于 opening the default browser 提示，提示先于打开器调用

场景: 打开器失败只警告不失败
  假设 打开器返回失败原因
  当 宣告
  那么 返回的警告含 could not open the default browser because 与 use the fr web URL printed at startup

场景: no-open 只打印不启动
  假设 open-browser=false、print-url=true
  当 宣告
  那么 只打印 URL 行，无打开器调用

场景: 暴露谓词与真实 listener 协议值一致
  假设 绑定一个明文 listener
  当 读 Listener::protocol() 并喂入暴露谓词
  那么 协议值为 http:；非 loopback 判为暴露、loopback 判为安静（防 :// 形让警告在生产静默失效）

Rule: REQ-FR-WEB-W6E-7 — 静态 dist 面

场景: dist 目录解析出 index
  假设 FR_WEB_DIST 为某目录
  当 构造 DistConfig
  那么 index 为该目录下的 index.html，root 为该目录

场景: index 无条件带 boot-ready tail
  假设 dist 存在 index.html 且无任何注入行注册
  当 请求根路径
  那么 响应 200 且正文含 __FR_BOOT_READY__ 与 base href

Rule: REQ-FR-WEB-W6E-8/9 — 装配方向与退出通道

场景: descriptor 零静态 inject 且声明 ready 监听
  假设 读 fr-web descriptor
  当 解析
  那么 inject 为空数组，listen 含 web/runtime/ready

场景: ready 宣告不跨行调用
  假设 收到带 authenticatedUrl 与 advertisedRoot 的 ready 载荷
  当 宣告
  那么 接受并打印；缺 authenticatedUrl 的载荷被拒

场景: web/exit 事件名被 host 监听
  假设 读 host exit watcher 的事件名表
  当 对比
  那么 web/exit 在表内且 serve_event 把 code 交给通道

Rule: REQ-FR-WEB-W6E-12 — 启动诊断提示

场景: bind 失败点名残留实例与换端口处置
  假设 listener bind 底层错误为 AddrInUse
  当 生成错误文案
  那么 文案以 webserver: cannot bind <addr> 开头并含「已在服务该地址」与 pkill -f 模式与 --port 处置

场景: 非 AddrInUse 失败保持原始文案
  假设 listener bind 底层错误不是 AddrInUse
  当 生成错误文案
  那么 文案等于原始 webserver: cannot bind <addr>: <err>，不含处置句

场景: SSH 下 loopback 绑定打印可达性提示
  假设 SSH 启动、print-url 打开、绑定地址为 loopback、未设 public-url
  当 计算计划并宣告
  那么 计划带 reachability_hint（含 ssh -L <port>:<host>:<port> 与 --host），提示在 URL 行之后打印

场景: IPv6 loopback 提示用方括号 URL 形
  假设 绑定地址为 ::1（或带 loopback %zone）
  当 生成提示
  那么 ssh -L 示例主机为 [::1]，原始 %zone 文本不出现在提示

场景: 设置了 public-url 时不打印提示
  假设 SSH 启动、loopback 绑定、但 public-url 已设
  当 计算计划
  那么 reachability_hint 缺省（打印根已是可广告的可达地址）

场景: 非 SSH 或非 loopback 绑定不打印提示
  假设 非 SSH 启动但 loopback 绑定，或 SSH 启动但非 loopback 绑定
  当 计算计划
  那么 reachability_hint 缺省

Rule: REQ-FR-WEB-W6E-13 — FR_WEB_URL 模型 shell 注册

场景: attach payload 携带 surfaceContext
  假设 fr-web 默认 surface-context（true）与显式 false
  当 构造 attach_payload
  那么 默认 payload.surfaceContext=true；设为 false 时为 false

场景: web-connection 以广告根注册 FR_WEB_URL
  假设 scripted host 捕获 require 并答 {registered:true}
  当 fr-web-connection 注册 http://127.0.0.1:3080
  那么 调 builtin-tools#METHOD_REGISTER_ENV_CONTRIBUTOR，载荷 name=web-runtime、variables.FR_WEB_URL.description 非空、values.FR_WEB_URL=该广告根；非确认应答失败

场景: builtin-tools contributor 信封注册与去重
  假设 ShellEnvRegistry 空
  当 StaticContributor::from_wire 注册 web-runtime 后 collect
  那么 fr_env 含 FR_WEB_URL=value；重复 name 拒绝；未声明 value 解码拒绝

## Dependencies

- REQ-FR-WEB-ASSEMBLY
- REQ-FR-WEB-FRONTEND

## Source Trace

- doc/appendix-web-v3.md §9.3（CLI 旗标）、§9.4（非容器部署形态）、§10（前端工程/FR_WEB_DIST）、§12 W6、§13 第 1/8 条
- doc/prd.md#18.5（Web 能力清单）、PRD 19.2 条 77/78/143（本切片登记的结构差异与 FR_WEB_URL 接线）
- 参考实现：`packages/bundle/web-app/src/{startup,public-url,index}.ts`、`packages/host/frontend-static/src/index.ts`、`packages/util/launch-environment/src/index.ts`

<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-W6F title="Web 下 turn 不驱动根修：agent-default-model 服务 + 入口迁移 + 会话 realm 路由补齐 + adapter 目录 + $events 源 + 活读快照（M5 W6-f 切片模型）" tags=web,entry,agent-loop,llm,defect,m5 source=doc/w6f-web-turn-not-driven.md -->
## Problem

`fr --profile web` 下 `session/prompt` 答 `accepted:true`，模型永不响应：mock provider 收到 0 个真实 turn 请求，而 `fr headless` 同一 provider 同一 prompt 正常。本切片用 `FR_KERNEL_DEBUG=1` 台账 + 会话日志真机取证，得到一条根因与四处连带缺陷。

**根因（根）**：web 的 `session/create` 从不携带 `provider`/`model`。driver 线程正常启动、收到 followup、开 turn 1 与 step 1，随后在 `prepare_request` 处按设计拒绝（缺少路由即拒绝）；会话日志逐事件为 `turn/start → step/start → step/end → turn/end{reason:error,"has no provider/model"}`，且 ledger 中该会话零 `svc=llm` require。对照 dsh：`agents.create`/`resume` 都传 `agentOptions: this.agentOptions()`，而 `agentOptions()` 读 `ctx.agentDefaultModel.currentSelection()`（`packages/api/session-controller/src/agent.ts`）。fr 此前把这个选择烘成 host 专有 facts（`crates/fr/src/assembly.rs::model_facts`，从 `llm-primary` 行 config 拼），而 dsh 的 `llm-deepseek` 行根本不声明 `provider`/`model`——这是 fr 的发明物，且 headless/TUI 各读一份、web 一份都没有，天然多源。

**连带一**：`session/selectModel` 必失败——`agent#METHOD_SET_OPTIONS`(14) 不在 `session_method_entry()` 的会话 realm 路由表里，`dispatch_routed` 不路由进 realm，落到 parent 本地 session 表并答 `agent "<sid>" is not registered`（会话其实是活的）。

**连带二**：`session/modelCatalog` 恒空——`fr-llm-deepseek::production_dependencies` 从不设 `discover_models`，DeepSeek adapter 的 `list_models` 因此只回空表；dsh 的 `llm-deepseek-api-key` 明确 `discoverModels: () => connection.models.map(catalogModelInfo)`。目录空使 `/model` 菜单无项。

**连带三**：`$events` 流 open 恒答 `gateway/service-unavailable`——hub 的 Host facts（事件源）在生产路径从未注册（`METHOD_REGISTER_EVENTS` 零生产调用者），浏览器整个实时传输（timeline follow、control 流、交互事件）打不开。dsh 由 `api-remotes` 插件 `registerRemoteEvents` 注册。

**连带四**：follow 快照走持久化冷读，其 cursor 落后于活总线并合成开口回合收尾，导致 `session event stream skipped seq N`。dsh 的 `inspect`/`inspectApiSession` 走 `ctx.sessionQuery.observeSession`（活优先）。

## Requirements

- [REQ-FR-WEB-W6F-1] 默认模型服务 MUST（dsh `packages/core/agent-default-model` 逐源）：新增 `fr-agent-default-model` cdylib 插件，provide `agent-default-model`，零静态 inject、零 listen；config 键 `provider`/`model`/`reasoning-effort`；`currentSelection` 答 `{provider, model, reasoningEffort?}`（effort 缺席则无该键）；`provider`/`model` 缺省取 fr-schema rail 默认（`deepseek-official`/`deepseek-flash`，与 dsh base patch 同值）；非字符串或空串拒绝激活并把原因写 stderr（ABI 无拒绝文本通道）。服务只提供读面，不实现 dsh 的 `saveSelection`（fr 无 `configEditor`；沿用 headless 合约既有「写回结构性缺席」备案）。

- [REQ-FR-WEB-W6F-2] 五 bundle 行 MUST：headless/tui/acp/sdk/web 各加 `agent-default-model` 行并携带 `deepseek-official`/`deepseek-flash`（TUI 保留其既有 `reasoning-effort: high`）；`llm-primary` 行去掉 `provider`/`model`/`reasoning-effort`（dsh 的 `llm-deepseek` 行不声明这些键）。

- [REQ-FR-WEB-W6F-3] 入口迁移 MUST：headless runner、TUI、web-api 的 create/resume 改经 `agent-default-model#currentSelection` 读路由（headless/TUI 描述符 inject 该面，web-api inject 该面）；ACP 保持读自身行 `provider`/`model`、SDK 保持读 `initialize` 参数（dsh 对位）。**撤销 host 的 facts 烘 model**（`model_facts`/`entry_facts` 的 `model` 键/`relay_facts` 的 model 段）；`entryConfig`（声明行配置）保留（TUI `show-reasoning` 门读它）。服务缺席或拒绝时入口不伪造路由，driver 自报 `has no provider/model`。

- [REQ-FR-WEB-W6F-4] 会话 realm 路由补齐 MUST：`session_method_entry` 增补 `METHOD_SET_OPTIONS → "set-options"`，使 `selectModel` 落到 realm child（与 `STATUS`/`INBOX_MUTATE`/maintenance 同表）；缺这条的形态是「活会话答 not registered」。

- [REQ-FR-WEB-W6F-5] adapter advisory 目录接线 MUST：`fr-llm-deepseek::production_dependencies` 设 `discover_models`，用既有的 `model_info::catalog_model_info`（dsh `catalogModelInfo` 逐源）把 `connection.models` 投影成 `LlmModelInfo`；`session/modelCatalog` 与 `/model` 菜单因此有项。

- [REQ-FR-WEB-W6F-6] `$events` 事件源注册 MUST：`fr-web-api` 的 `attach` 在注册描述符与路由之后调 `typertGateway#register-events {home}`（dsh `api-remotes` 的 `registerRemoteEvents` 座；`home` 取 `$HOME`，仅用于显示路径缩写，缺席时为空、不作访问判据）。

- [REQ-FR-WEB-W6F-7] follow/page 快照走活优先观察面 MUST：`read_log` 改调 `session-query#observe`（活优先），再把 `{source,header,inheritedEventCount,events}` 重排成既有 `{header,inheritedEventCount,events}` 文档；这消除 `skipped seq N`，因为快照 cursor 现在等于活日志最后 seq。

- [REQ-FR-WEB-W6F-8] 浏览器 e2e turn 用例转真用例 MUST：`web/tests/e2e/chat-turn.spec.ts` 第 1 条断言 `#convScroll` 含 `mocked answer` 且 provider `turnCount()>0`，不得 `test.fixme`；`crates/fr/tests/web_entry.rs` 的护栏钉测反转为「不得是 fixme 且必须断言答案」。

- [REQ-FR-WEB-W6F-9] 协议逐字不变量 MUST：不改任何工具名、工具 schema、提示词文本或会话事件字段；本片全部落点为装配与读取源。`agent-default-model` 的 wire 面是 fr-own（dsh 同进程函数调用，无 wire 对位）。

## Scenarios

Rule: REQ-FR-WEB-W6F-1 — 默认模型服务

场景: 裸行取 rail 默认对
  假设 行 config 为空
  当 currentSelection
  那么 provider=deepseek-official、model=deepseek-flash、无 reasoningEffort 键

场景: 行配置胜默认
  假设 行声明 provider=openai/model=gpt-5/reasoning-effort=high
  当 currentSelection
  那么 三个值原样出现在应答里

场景: 非字符串拒绝激活
  假设 行声明 provider=7
  当 setup 解析配置
  那么 激活拒绝且 stderr 写下 provider must be a string

场景: 描述符零依赖边
  假设 读描述符
  当 检查 inject/listen
  那么 inject=[] 且 listen={}

Rule: REQ-FR-WEB-W6F-2/3 — 入口迁移

场景: headless 读服务取路由
  假设 agent-default-model 答 deepseek-official/deepseek-flash
  当 创建会话
  那么 create 携带 provider/model，run 完成退出 0

场景: web create 携带默认选择
  假设 agent-default-model 答 deepseek-official/deepseek-flash
  当 session/create
  那么 agent#create 携带 provider=deepseek-official、model=deepseek-flash

场景: web fork 携带默认选择含 effort
  假设 agent-default-model 答 p1/m1/high
  当 session/fork
  那么 agent#create 携带三字段

场景: 服务缺席即不伪造路由
  假设 agent-default-model 未挂载
  当 session/fork
  那么 create 不带 provider/model

场景: host 不再烘 model facts
  假设 headless 启动
  当 读回入口 facts
  那么 只有 app.argv，无 model 段

Rule: REQ-FR-WEB-W6F-4 — 会话 realm 路由

场景: SET_OPTIONS 路由进 realm
  假设 父已为 s1 spawn realm 41
  当 dispatch_routed(SET_OPTIONS, {sessionId:s1,...})
  那么 realm_require 打到 realm 41、method 14、原 payload

场景: 未注册会话仍拒绝
  假设 会话 ghost 无 realm
  当 dispatch_routed(send, ghost)
  那么 答 agent "ghost" is not registered

Rule: REQ-FR-WEB-W6F-5 — adapter 目录

场景: 生产目录答声明模型
  假设 production_dependencies 用默认行
  当 discover_models(deepseek-official)
  那么 回两条默认目录项，provider 字段均为路由键

Rule: REQ-FR-WEB-W6F-6 — 事件源

场景: attach 注册事件源
  假设 attach 走完
  当 检查 require 记录
  那么 含对 typertGateway 的 require

Rule: REQ-FR-WEB-W6F-7 — 活读快照

场景: follow 快照走 observe 而非冷读
  假设 observe 答三事件日志
  当 session/follow
  那么 cursor=2 且调用记录里有 session-query#observe、无 session-persistence

Rule: REQ-FR-WEB-W6F-8 — 浏览器端到端

场景: 完整 turn 在浏览器流出答案
  假设 chrome e2e lane 跑 chat-turn
  当 新建会话→填 prompt→发送
  那么 时间线含 mocked answer 且 provider turnCount>0；该 spec 不得是 test.fixme

## Dependencies

- REQ-FR-WEB-ASSEMBLY（入口装配与 CLI 先于本切片的行装配）
- REQ-FR-WEB-SESSION（消费该面的 session create/prompt/fork 契约）
- REQ-FR-AGENT-LOOP（driver 在缺少路由时即拒绝，是本缺陷的显影面）
- REQ-FR-LLM（provider 路由与 listModels 面）
- REQ-FR-WEB-EVENTS（转发事件桥的既有契约，本片补事件源注册座）

## Source Trace

- doc/w6f-web-turn-not-driven.md（缺陷报告与真机取证链）
- doc/prd.md#19.2（本切片登记的偏差，见 PRD 19.2 条 79/80）
- 参考实现：`packages/core/agent-default-model/src/index.ts`、`packages/api/session-controller/src/{agent,commands}.ts`、`packages/bundle/base/cordis.patch.yml`（agent-default-model 行）、`packages/llm/llm-deepseek-api-key/src/index.ts`（discoverModels）、`packages/api/remotes/src/index.ts`（registerRemoteEvents）

<!-- /agent-spec:requirement -->


<!-- agent-spec:requirement id=REQ-FR-WEB-W6D title="Web 设置页真数据面：describe 镜像 + 配置表单族 + 逐行设置节 + 外观本地偏好（M5 W6-d 切片模型）" tags=web,entry,settings,form,m5 source=doc/appendix-web-v3.md#8.4 -->
## Problem

M5 的设置页（`web/src/components/SettingsPage.tsx`）只是 75 行静态壳：三张样本卡（外观/模型/审批）写死文案，加一个插件清单卡座位，**没有任何 describe 读取、表单、写入**。后端端面却已全绿：`settings.describe/update/replace/mutate/openSettingsDocument`（`crates/fr-settings`，W3-a，REQ-FR-WEB-SETTINGS）、`credentials.describe/set/unset` + `llm.listProviders/listConfigurableProviders/remoteDiscoverModels` + `agentPresets.*`（`crates/fr-web-api/src/config_batch.rs`，W3-b）。缺口 100% 在前端。

dsh 的设置真面是十二个包：`ui-settings`（1061 行，describe 镜像 + 配置表单服务 + 节槽契约）、`ui-settings-general`（1286 行 + 418 CSS，壳与 General 行族）、`ui-settings-models`（4560 行 + 916 CSS，provider 卡/API key/模型列表/推理档/发现）、`ui-settings-agent-loop`（218）、`ui-settings-shell`（244）、`ui-settings-subagent`（955 + 189 CSS）、`ui-settings-web-search`（601 + 30 CSS）、`ui-settings-session-log`（164 + 20 CSS）、`ui-settings-plugins`（248 + 108 CSS）、`ui-settings-plugin-inventory`（740 + 488 CSS，fr 已在 W5-e-3 交付只读清单）、`ui-secret-mask`（878 + 62 CSS）、`ui-theme`（1368 + 1145 CSS），外加表单原语 `ui-primitives/src/settings-form/`（816 行 + 251 CSS）。

fr 的载体差异必须如实处置：`settings.describe` 的 ns 是**装配行 id**（`web-entry`/`llm-primary`/`agent-loop`/`shell`/`subagent`/`tools-builtin`/…），不是 dsh 的 profile entry id（`general`/`models`/`bash-sandbox`/`web-search-deepseek`/…）；fr 没有 `ui-theme` 宿主行，也没有 `session-log-deepseek` 行。

## Requirements

- [REQ-FR-WEB-W6D-1] describe 镜像 MUST（dsh `ui-settings/src/client/settings-mirror.ts` 逐源）：`SettingsDescribeMirror` 持 `{status: idle|loading|ready, view: {namespaces, writable, hasDocument}|undefined, error}`；`load()` 在途时只标记一次 rerun（`ensure()` 复用同一在途读，`status==='idle'` 才起读）；`generation` 单调，写应答折入（`acceptView`）使在途读失效；`acceptView` 在无 held view 时不发布部分文档，且有在途读时置 rerun；读失败时无 view 回 idle（下次 ensure 重试）、有 view 保留并只报 error。订阅者每次快照替换被通知。

- [REQ-FR-WEB-W6D-2] 配置表单 MUST（dsh `ui-settings/src/client/config-form.ts` 逐源）：`ConfigFormController` 从镜像派生一份快照 `{status: loading|ready|unavailable, value, base, user, revision, writable}`；`value` 为对象（非对象/数组判不可用）；`mutate(ops, expectedRevision?)` 串行排队（一个失败的订阅者不得截断后续），revision 取 `expectedRevision ?? pendingRevision ?? snapshot.revision`，成功后最新代折入镜像（`acceptView`），被更新代超越时只记录 `pendingRevision`；失败时最新代 `mirror.load()` 恢复；`set`/`unset` 是 `mutate` 的单字段包装；`dispose` 停止派生、停止排队、等在途结算。

- [REQ-FR-WEB-W6D-3] 分阶段表单 MUST（dsh `ui-primitives/src/settings-form/form-model.ts` 逐源）：`SettingsFormModel` 暂存草稿、**只 save 才写**；`field(field)` 答 `{text, overridden, invalid}`——无草稿时 `text=spec.format(sectionValue)`、`overridden=user 层含该键（Object.hasOwn，不是值比较）`、`invalid=false`；有草稿时 `overridden=(write.kind==='set')`、`invalid=(write===undefined)`；`resetField` 暂存 `clear:true` 并把 `baseValue` 格式化后显示；`plan()` 逐字段产 op——`clear` 只在 `stored(field)` 时产 `unset`，草稿等于当前格式化值时不产 op，空白数字草稿=clear；`shell()` 答六态 `{available, writable, dirty, invalid, saving, failed}`；`save()` 在 `invalid`/`saving`/不可写时直接返回，成功后清草稿，失败保留草稿。

- [REQ-FR-WEB-W6D-4] 表单控件 MUST（dsh `fields.tsx` + `SettingsForm.tsx` 逐源）：`SettingsValueField` 渲染 label、覆盖徽标（`overridden`）、重置按钮、hint/invalid 消息（`aria-describedby`）、可选 help 折叠区（`aria-expanded`/`aria-controls`）、`numeric` 只提示键盘不约束草稿、`disabled` 统一关断；`SettingsSecretField` 是 `type=password` + `autocomplete=new-password`，只报「已配置/未配置」状态，空白草稿不写；`SettingsForm` 在命名空间不可用时只渲一行说明，加只读提示条、失败提示条与保存按钮（`disabled = !dirty || invalid || saving`）。

- [REQ-FR-WEB-W6D-5] 写后重启生效提示 MUST（PRD 19.2 条 48 + 2026-11-27 用户裁③）：保存成功后在表单内以 `role="status"` 给出一行「已保存，重启后生效」提示；**不得**暗示或伪造热生效；该提示随下一次编辑或保存清除。

- [REQ-FR-WEB-W6D-6] 设置节 MUST（2026-11-27 用户裁②：按 fr 装配行 id 自建节，不映射 dsh 名）：
  - `WebServiceSection`：`web-entry` 行的全部声明字段（host/port/tls.cert-file/tls.key-file/compression/compression-level/compression-threshold-bytes/open-browser/print-url/public-url/surface-context），字段由行 schema 驱动（JSON Schema 遍历：`anyOf` 取非 loaderExpression 分支、`enum` 出下拉、`minimum`/`maximum` 出数字边界、`default`/`description` 出提示）。
  - `ModelsSection`：`llm-primary`/`llm-openai`/`llm-anthropic` 三行；provider 目录 = `llm.listProviders`（活路由）join `llm.listConfigurableProviders`（声明目录）；每个 provider 的 API key 走 `credentials.describe/set/unset`，ref 为目录行的 `settingsPath` 所指 `api-key-env`，未声明时按 `<ROUTE>_API_KEY` 派生；模型列表与推理档源自行 schema，模型发现走 `llm.remoteDiscoverModels`。
  - `AgentLoopSection`：`agent-loop` 的 `max-parallel-tool-calls`（数字字段）。
  - `ShellSection`：`shell` 的 `timeout-ms` 与 `bash-local.max-output-bytes`（dsh 两执行器合一，字段以 fr 行 schema 为准）。
  - `SubagentSection`：`subagent` 的 `max-depth`（≥0）/`max-active-subagents`（≥1）/`model-selection.*`。
  - `WebSearchSection`：`tools-builtin` 的 `web.search-provider`/`web.fetch-provider`/`web-deepseek-api.*`/`web-search-*` 字段（fr 三组并入一行，nested 前缀保留）。
  - `ApprovalSection`/`SandboxSection`/`CompactionSection`：`approval-policy`/`sandbox`/`compaction` 行，schema 驱动。
  - `PluginsSection`：tabs——「插件清单」tab 复用已交付的 `PluginInventoryCard`（W5-e-3），各配置页 tab 复用上述节。
  - **不存在**的行如实不渲染该节（`session-log-deepseek` 无 fr 对位、`ui-theme` 无宿主行）；不伪造命名空间。

- [REQ-FR-WEB-W6D-7] 外观本地偏好 MUST（fr 无 theme 宿主行的如实处置，PRD 19.2 登记）：`AppearanceSection` 提供三个偏好（light/dark/system）+ 三个字号 + 三个字体族；写入 `localStorage`（键 `fr-theme-preference`/`fr-font-size-*`/`fr-font-family-*`），生效为 `document.body[data-ds-dark-theme]` 属性与 `--dsh-content-font-size`/`--dsh-code-font-size`/`--dsh-terminal-font-size` 变量；首帧由 `theme.ts` 的 boot 装配应用（与样本页 `app.js` 的深色开关同语义）；不写 settings 文档、不调 `settings.*`。

- [REQ-FR-WEB-W6D-8] 设置壳 MUST（dsh `ui-settings-general/src/client/SettingsRoot.tsx` 对位）：左侧节导航（按 `order` 排序，`aria-current` 标当前）、右侧内容列、关闭按钮、Escape/遮罩点击关闭、焦点入面板；节列表由本片的节注册表投影；`openSettingsDocument` 只在 owner principal 显示（读 `__FR_REMOTE_ACCESS__.owner`），失败如实展示后端 `gateway/internal` 文案。

- [REQ-FR-WEB-W6D-9] 失效刷新 MUST：订阅 `settings/document-updated`、`credentials/record-updated`、`credentials/reference-updated`、`llm/adapters-updated` 四条已转发的 live 事件，收到即调镜像 `load()`（且 Models 页只在已加载后才刷新，未打开的页不后台取数）；连接重建同样刷新。

## Scenarios

Rule: REQ-FR-WEB-W6D-1 — describe 镜像

场景: 首次 ensure 起一次读
  假设 镜像 status=idle 且无在途读
  当 调用 ensure 两次
  那么 只发出一次 settings/describe，两次 ensure 复用同一在途结算

场景: 在途失效只排一次重跑
  假设 一次读在途
  当 连续两次 load
  那么 在途读结束后恰好再跑一次，不并发第二次读

场景: 写应答折入
  假设 镜像已 held 一份 view（两行）
  当 acceptView 带来同名行（新 revision）
  那么 该行被替换、其余行保留；无在途读被标记

场景: 无 held view 的折入不发布部分文档
  假设 镜像尚未 hold 任何 view
  当 acceptView 带来一行
  那么 view 仍为 undefined，且若当时有在途读则标记重跑

场景: 读失败保留既有视图
  假设 镜像已 hold 一份 view
  当 下一次读失败
  那么 status 保持 ready、view 不变、error 置为该失败文案

Rule: REQ-FR-WEB-W6D-2 — 配置表单

场景: 值非对象即不可用
  假设 镜像行 value 是数组或 null
  当 派生该行的表单快照
  那么 status=unavailable，不发布 value

场景: 串行排队保留顺序
  假设 连续两次 mutate
  当 第一次未结算
  那么 第二次在第一次结算后才发出，且携带第一次的 revision

场景: 冲突触发恢复读
  假设 mutate 应答 settings/conflict
  当 该写为最新代
  那么 返回 false 且发出一次镜像 load

场景: 被超越的写只记 revision
  假设 写 A 在途时又发出写 B
  当 A 先结算
  那么 A 的结果不折入镜像，只把其 revision 记为 pendingRevision 供 B 取用

Rule: REQ-FR-WEB-W6D-3 — 分阶段表单

场景: 覆盖判据是用户层含键
  假设 user 层含 maxParallelToolCalls=10 且 base 也是 10
  当 读该字段状态
  那么 overridden=true（值相等仍是覆盖）

场景: 草稿等于现值不产写
  假设 字段现值为 10
  当 键入 10 后保存
  那么 不发出任何 op

场景: 空白数字草稿即清除
  假设 用户层含 timeoutMs
  当 清空该字段并保存
  那么 产出一个 unset op

场景: 非法草稿阻塞保存
  假设 数字字段草稿为 "abc"
  当 保存
  那么 shell invalid=true 且不发出任何 mutate

场景: 重置回到组合层基值
  假设 base.timeoutMs=120000 且用户层覆盖为 60000
  当 点重置
  那么 草稿显示 120000 且保存产出 unset

Rule: REQ-FR-WEB-W6D-4 — 表单控件

场景: 不可用命名空间只渲染一行说明
  假设 表单 state.available=false
  当 渲染 SettingsForm
  那么 只出 status 行，不出控件与保存按钮

场景: 只读文档禁写
  假设 state.writable=false 且已有草稿
  当 渲染表单
  那么 显示只读提示且保存按钮 disabled

场景: 秘密字段不回显
  假设 credentials.describe 答 configured=true
  当 渲染 API key 控件
  那么 type=password、初值空白、显示「已配置」；空白草稿不产出写

Rule: REQ-FR-WEB-W6D-5 — 重启生效提示

场景: 保存成功给出重启提示
  假设 一次保存被 Host 接受
  当 保存结算
  那么 表单内出现 role=status 的「已保存，重启后生效」行

场景: 再次编辑清除提示
  假设 重启提示正在显示
  当 用户再次编辑任一字段
  那么 提示消失

Rule: REQ-FR-WEB-W6D-6 — 设置节

场景: web 服务节由行 schema 驱动
  假设 web-entry 行 schema 声明 11 个字段
  当 渲染 WebServiceSection
  那么 渲染 11 个控件；port 是数字（0..65535）；compression 是 enum（none/gzip）

场景: 模型节 join 三个来源
  假设 listProviders 答 deepseek-official，listConfigurableProviders 答同一 provider
  当 渲染 ModelsSection
  那么 该 provider 只出现一行且标为 active，不重复

场景: 模型节派生 API key 引用
  假设 目录行未在 settingsPath 指向处声明 api-key-env
  当 计算该 provider 的凭据引用
  那么 引用为 <PROVIDER>_API_KEY（大写、非字母数字折下划线）

场景: 无宿主行不渲染该节
  假设 设置节注册表含 session-log 条目但 describe 无对应命名空间
  当 渲染导航
  那么 该节不出现（明示空白，不伪造）

场景: 插件节复用只读清单
  假设 describe 含 plugin-inventory 行
  当 打开插件 tab
  那么 渲染既有 PluginInventoryCard 的真实快照（不新增安装入口）

Rule: REQ-FR-WEB-W6D-7 — 外观本地偏好

场景: 偏好落 localStorage
  假设 localStorage 无主题键
  当 选择深色
  那么 localStorage 写入 dark 且 body 带上 data-ds-dark-theme

场景: 外观不写设置文档
  假设 用户切换主题并改字号
  当 观察网络
  那么 不发出任何 settings.* 请求

场景: system 偏好跟随媒体查询
  假设 偏好为 system 且系统为深色
  当 应用 boot 装配
  那么 body 带 data-ds-dark-theme 且 aria/pressed 状态按 system 选中

Rule: REQ-FR-WEB-W6D-8 — 设置壳

场景: 节导航排序与选中
  假设 注册了 order 10/15/20 三个节
  当 打开设置
  那么 导航按 10/15/20 排序，首个节为当前节且带 aria-current

场景: Escape 关闭设置
  假设 设置面板打开
  当 按 Escape
  那么 面板关闭且焦点回到触发器

场景: 打开文档只在 owner 显示
  假设 __FR_REMOTE_ACCESS__.owner=false
  当 渲染设置头
  那么 不出现「打开设置文档」按钮

场景: 打开文档失败如实展示
  假设 openSettingsDocument 答 gateway/internal
  当 点击该按钮
  那么 展示后端文案，不宣称成功

Rule: REQ-FR-WEB-W6D-9 — 失效刷新

场景: document-updated 触发重读
  假设 镜像已 ready
  当 收到 settings/document-updated
  那么 发出一次 settings/describe

场景: 未打开的模型页不后台取数
  假设 模型页从未加载过（status=idle）
  当 收到 llm/adapters-updated
  那么 不发出模型目录读

## Dependencies

- REQ-FR-WEB-SETTINGS
- REQ-FR-WEB-CREDENTIALS
- REQ-FR-WEB-LLM
- REQ-FR-WEB-AGENT-PRESETS
- REQ-FR-WEB-COMPONENTS
- REQ-FR-WEB-FRONTEND
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#8.4（settings / credentials / llm / agentPresets）、#11.3（settings/credentials/llm 端点行）、#13 第 5 条（settings 面验收）
- dsh 检出 687f282e: packages/client/ui-settings/src/client/{index.ts,settings-mirror.ts,config-form.ts,schema.ts,config-form-types.ts,contract/slots.ts}、ui-settings-general/src/client/{SettingsRoot.tsx,GeneralSection.tsx,index.ts,shell-contract.ts}、ui-settings-models/src/client/{store.ts,operations.ts,schema-operations.ts,ModelsSection.tsx,ProviderEditor.tsx,ModelListEditor.tsx,ModelRow.tsx,DeepSeekModelsEditor.tsx,CustomProviderCard.tsx,ModelReasoningEfforts.tsx,ApiKeyInput.tsx,apiKey.ts,EditorFooter.tsx,ModelInputTypes.tsx,WelcomeNotice.tsx,welcome-store.ts,DeepSeekOnboardingDialog.tsx,slot-contract.ts}、ui-settings-agent-loop/src/client/*、ui-settings-shell/src/client/*、ui-settings-subagent/src/client/*、ui-settings-web-search/src/client/*、ui-settings-session-log/src/client/*、ui-settings-plugins/src/client/*、ui-settings-plugin-inventory/src/client/*、ui-theme/src/{index.ts,theme-settings.ts,boot-theme.ts,client/{index.ts,AppearanceRow.tsx,settings-store.ts,FontSizeRow.tsx,FontFamilyRow.tsx,FontSettingsGroup.tsx}}、ui-primitives/src/settings-form/{form-model.ts,SettingsForm.tsx,fields.tsx}、api/settings-controller/src/index.ts
- fr 承载：crates/fr-settings/src/{document.rs,plugin_shell.rs,tests.rs}、crates/fr-web-api/src/{settings.rs,config_batch.rs,descriptors.rs}、crates/fr-wire/src/services.rs（settings/credentials/llm/agent_presets 模块）、web/src/components/{SettingsPage.tsx,PluginInventoryCard.tsx}、web/src/api/{plugins.ts,events.ts,rpc.ts}、web/src/styles/{theme.css,tokens.css}
- 2026-11-27 用户三裁：全量十二包逐源移植；节 id 按 fr 装配行 id 自建；写入如实提示重启生效
- 2026-11-27 用户裁：修 fr-settings 写应答为完整 NamespaceView（对齐 dsh）
- REQ-FR-WEB-SETTINGS-2 的应答分句随该裁决修订
- confidence: high（describe/credentials/llm/agentPresets 端面全绿并有生命周期证据；缺口在表单与节渲染）
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-W6G title="M5 验收取证：§13 九条逐条落测 + web 时间线 reasoning 行 + roster inject 缺口根修（M5 W6-g 收口切片）" tags=web,acceptance,roster,reasoning,m5 source=doc/appendix-web-v3.md#13 -->
## Problem

M5 的五入口实现与 W0–W6-f 各切片已收口，但附录 §13 的九条验收从未逐条落成可复现的测试证据：多条只有能力代码、没有「该能力在真实入口上确实成立」的判据。本片把九条逐条变成测试或证据索引，并在取证过程中修复两处真缺口。

**缺口一（PRD 18.5 第 3 项，真缺陷）**：PRD 18.5 的对话时间线要求「流式 markdown、工具卡、reasoning」，样本页 `app.js` 有 `thinkRow`（`reasoningRoot`/`reasoningTitle`/`reasoningSummary`/`thinkBody`），样式表也已逐字节移植，但 `web/src/components/ChatFlow.tsx` 的 `contentText()` 只拼接 `type==='text'` 块，`reasoning` 块被整块丢弃——只有 reasoning 的 assistant 消息会渲染成空正文。dsh 有专门的 `ui-chat/src/client/chat/ReasoningRow.tsx`。W1-e-3 合约只显式排除了「markdown 富渲染」，从未排除 reasoning。

**缺口二（§13 第 7 条取证逮住，真装配缺陷）**：`fr-web-api` 的 `INJECTED_SERVICES` 缺 `subagents`/`officeToPdf`/`pluginInventory`/`pluginManager` 四项。这四个命名空间的 descriptor 都注册了（`descriptors.rs` 有行），但适配器 `require` 这些服务时因未 inject 被 dougong 的 `undeclared_dependency` 门拒绝，浏览器调用恒答 `undeclared_dependency`（渲染为死面）。这类「descriptor 注册了但服务没注入」正是装配完备性纪律点名的盲区：五道门只验证「写了的写得对」，完备性只有合同全集与真机探点两个来源。

其余七条是取证落测，不是新能力：第 3 条需要一次真实 web 装配下的 turn 会话日志与冻结 dsh golden 同型；第 7 条需要浏览器逐 namespace 真实调用；第 8 条需要 18.5 九项的浏览器证据。

## Requirements

- [REQ-FR-WEB-W6G-1] web 时间线 reasoning 渲染 MUST（PRD 18.5 第 3 项）：`assistant/message` 的内容块里 `type==='reasoning'` 的块必须按样本 `thinkRow` 形状渲染为可折叠思考行——根 `disclosureRoot reasoningRoot`、按钮行 `disclosureRow` 带 think 字形 + hover chevron、`disclosureTitle reasoningTitle`（文案「思考」）、`toolSep` 装饰、`reasoningSummary`（折叠摘要取思考文本首个非空行）、`thinkBody`（展开显全文）。文字按 React 默认转义逐字呈现（不引入 markdown 库，与正文块同语义）。同一消息同时有 reasoning 与 text 块时两者都渲染；纯 reasoning 消息渲染思考行而非空正文；无 reasoning 的消息不渲染思考行（不伪造空壳）。折叠切换镜像样本 `bindDisclosures`（`data-expanded` + `hidden`）。

- [REQ-FR-WEB-W6G-2] web-api roster 域服务注入完备 MUST（§13 第 7 条装配缺口根修）：`fr-web-api` 的 `INJECTED_SERVICES` 必须包含其归属 roster 命名空间适配器实际 `require` 的全部域服务：`subagents`（subagents/prompt+interruptByParent）、`officeToPdf`（officeToPdf/render+getGeneration）、`pluginInventory` 与 `pluginManager`（pluginInventory/list、pluginManager 十二法，两者都由 `fr-plugin-inventory` provide）。缺任一项时该命名空间的每个调用答 `undeclared_dependency`。必须有一等值钉测锁住该集合，防回退。

- [REQ-FR-WEB-W6G-3] web 会话日志与 headless 逐事件同型 MUST（§13 第 3 条）：同一任务经真实 web 装配（真 cdylib 工件 + 网关 `rpc-dispatch` 面上的 `session/create` 与 `session/prompt`）驱动的一轮 bash 往返，其落盘 v4 会话日志必须与冻结 dsh golden 在三维度一致——工具名集、事件类型集、每类事件的字段路径集。Web 入口在 `user/message` 的 `source` 上记录调用方（恒 `rpcId`，可选 `clientTimeZone`/`principal`，dsh `session-controller/src/index.ts:480-486`）是入口差异而非 wire 偏差，这六个路径作为可选路径放行；除此以外不得有多余字段路径。

- [REQ-FR-WEB-W6G-4] roster 逐 namespace 浏览器取证 MUST（§13 第 7 条）：浏览器 e2e 必须经页面同源 cookie 对每个 roster unary 命名空间发一次真实 `/api/<namespace>/<method>` 调用，判据是应答不得为 `gateway/invocation-unavailable`（descriptor 未注册）且不得为 `undeclared_dependency`（服务未注入）；至少一个命名空间（pluginInventory/list）必须答出真实业务值。stream 型 roster 行（job/list、terminal/attach+retain、workspace/follow、workspaceFiles/changes）走 mux，不在 unary 循环内，由 Rust mux 探针覆盖。

- [REQ-FR-WEB-W6G-5] 18.5 九项浏览器证据 MUST（§13 第 8 条）：Playwright 覆盖 18.5 九项——完整 turn 含流式思考渲染（1）、审批无幽灵卡（2）、时间线 reasoning 行（3）、附件座位与草稿（4）、设置页 live describe（5）、斜杠菜单（6）、新建会话行 + 行菜单 + fork 入口（8/2）、plan/goal（7，各切片证）、TLS 一次 https 会话 + 反代部署面（8）。markdown 富渲染不在 M5（PRD 19.2 条 81）。

- [REQ-FR-WEB-W6G-6] 九条验收证据索引 MUST（§13）：落 `doc/m5-acceptance.md`，逐条给出证据载体（测试名/脚本）与复现命令，供 Contract Acceptance 与后续回归直接引用。

## Scenarios

Rule: REQ-FR-WEB-W6G-1 — 时间线 reasoning 行

场景: reasoning 与正文并存都渲染
  假设 assistant/message 含 [reasoning「先确认形状。
再动手实现。」, text「答案正文」]
  当 ChatFlow 渲染该事件
  那么 markup 含 reasoningRoot/reasoningTitle/reasoningSummary/thinkBody 与「思考」，折叠摘要含「先确认形状。」，正文仍含「答案正文」

场景: 纯 reasoning 消息不渲染空正文
  假设 assistant/message 只含 [reasoning「只有思考」]
  当 ChatFlow 渲染
  那么 含 reasoningRoot 与「只有思考」，不因无 text 块而只剩空 assistantBody

场景: 无 reasoning 不伪造思考行
  假设 assistant/message 只含 [text「普通回答」]
  当 ChatFlow 渲染
  那么 不含 reasoningRoot，含「普通回答」

Rule: REQ-FR-WEB-W6G-2 — roster 注入完备

场景: roster 域服务全部注入
  假设 读 fr-web-api 的 INJECTED_SERVICES
  当 逐个核对 subagents/officeToPdf/pluginInventory/pluginManager 及其余 roster 域服务
  那么 每项都在集合内（缺任一项即 undeclared_dependency，浏览器面变死）

Rule: REQ-FR-WEB-W6G-3 — web 日志同型

场景: web turn 会话日志与冻结 golden 同型
  假设 真实 web 装配 + 脚本 provider（bash 工具往返）经网关 RPC 驱动 create+prompt
  当 读回落盘 v4 日志与 golden 比较
  那么 工具名集、事件类型集、每类字段路径集一致（六个入口专属 source 路径可选），且 tool/result 文本为 CLI_TOOL_ROUND_TRIP

Rule: REQ-FR-WEB-W6G-4 — roster 浏览器取证

场景: 每个 roster unary 命名空间应答非 undeclared
  假设 浏览器带 cookie 对每个 unary 命名空间发真实调用
  当 收集应答
  那么 无一答 gateway/invocation-unavailable 或 undeclared_dependency，且 pluginInventory/list 答真实值

场景: deliverables 路由在线
  假设 浏览器 GET /api/present.host
  当 收集状态
  那么 状态为 200（桌面臂）或 409（无桌面打开器），非 404-from-no-route

Rule: REQ-FR-WEB-W6G-5 — 18.5 浏览器面

场景: 真实会话的行与 fork 入口
  假设 浏览器新建会话
  当 会话行出现后打开其行菜单
  那么 行菜单（role=menu）可见且含「分叉会话」

场景: 斜杠菜单可开
  假设 浏览器新建会话后在 composer 输入「/」
  当 斜杠菜单挂载
  那么 .slashMenu 出现

Rule: REQ-FR-WEB-W6G-6 — 验收索引

场景: 九条逐条有证据
  假设 读 doc/m5-acceptance.md
  当 逐条核对九项
  那么 每项都给出至少一个测试名或脚本载体与复现命令

## Dependencies

- REQ-FR-WEB-COMPONENTS（时间线组件本体，本片补 reasoning 行）
- REQ-FR-WEB-API（roster 适配器注入面）
- REQ-FR-WEB-SESSION（session create/prompt 的 wire 面）
- REQ-FR-WEB-W6F（web turn 驱动的前置：默认模型选择 + 事件源 + 活读快照）
- REQ-FR-WEB（§13 九条验收的总需求；其第 9 条款承载前端与验收收口口径）

## Source Trace

- doc/appendix-web-v3.md#13（九条验收标准原文）
- doc/prd.md#18.5（能力清单，第 3 项含 reasoning）、doc/prd.md#19.2 条 81（markdown 富渲染延后 + reasoning 形状）
- 参考实现：`packages/client/ui-chat/src/client/chat/ReasoningRow.tsx`、`ReasoningContent.tsx`（dsh 思考行）、`packages/api/session-controller/src/index.ts:480-486`（user 消息 source）、`doc/appendix-web-sample/app.js` 的 `thinkRow`/`disclosure`
- 样本真源：`doc/appendix-web-sample/app.js`（thinkRow 形状）、`web/src/styles/chat.css`（reasoningRoot/reasoningSummary/thinkBody 样式已移植）

<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEB-W6H title="会话统计投影单元 sessionStats：fr-session-stats 插件 + Activity pill 的 tok/s 与时间弹层（M5 W6-h 切片模型）" tags=web,projection,stats,m5 source=doc/prd.md#18.5 -->
## Problem

fr 的 web 前端逐字移植了 dsh 的统计条（`web/src/components/stats/StatsPills.tsx` 的 Activity/Usage pill），但 dsh 的 **`sessionStats` 投影单元**在 fr 侧从未存在：dsh 由独立包 `@deepseek-ai/dsh-session-stats` 注册（`packages/session/session-stats`，web bundle 行 `session-stats`），而 `rg 'sessionStats' crates/` = 0 命中。

后果：`web/src/components/composer-base/ComposerBase.tsx` 的 `useProjection('sessionStats')` 恒返回 `undefined`，`ActivityPill` 因此**恒走窗口回退** `deriveStats`；而 `App.tsx` 的 `timelineFoldRows` 只填 `kind/turn/outputTokens`，`ttftMs`/`decodeMs` 恒 `null`、无 timing、无 tool-result 行——于是**Active pill 的 tok/s（`decodeSpeed`）与时间弹层（llm/tool/ttft）恒空**。dsh 该投影存在的整个理由=窗口是分页的（`maxMessages` 默认 50、`hasMore`），投影给 **whole-log** 总计；fr 用窗口 fold 顶替，翻旧页/compaction 后计数还会漂。用户要求 fr 准确记录并显示 token 消耗，此缺口使 dsh 统计条的一半读数在 fr 不可达。

## Requirements

- [REQ-FR-WEB-W6H-1] `sessionStats` 投影单元 MUST（dsh `@deepseek-ai/dsh-session-stats` 1:1）：新增 cdylib 插件 `fr-session-stats`（provide `session-stats`、inject `session-projections`、listen 空），setup 先 grant `session-projections` relay 本插件的 fold-call 权（Q110′A′）、再注册单元 `sessionStats`（key `sessionStats`、stateVersion `1`、fold/view 端点）。装配面：workspace member、web bundle 行 `session-stats`（dsh web-app 行 1:1；**不入 manifest**——dsh 只在 web bundle 挂该行）。`fr-wire::services::session_stats` 名字常量入冻结 extension roster。
- [REQ-FR-WEB-W6H-2] fold 语义 MUST（dsh `projection.ts` 逐条）：`step/start` 开 `openStep{turn,step,startTime,firstTokenTime:null}`；`assistant/attempt`（同 turn/step）记录首个非空 delta 时间（首 token 一经记录不再覆盖，跨步内 `llm/retry` 存活）；`assistant/message`（同 turn/step）累加 `llmMs += max(0, time - startTime)` 并清 `openStep`，有首 token 时 `ttftMs += max(0, firstToken - startTime)`、`ttftSteps += 1`，再有 provider output tokens 时 `decodeMs += max(0, time - firstToken)`、`decodeTokens += outputTokens`；`tool/call` 记 `pendingCalls[callId]=time`；`tool/result` 按 message source 的 callId 配对（命中才 `toolMs += max(0, time - dispatched)` 并移除），未配对 result 不计；`step/end` 计 `steps += 1` 且 turn 变化时 `turns += 1`、清 `openStep`；`turn/end` 清空 `pendingCalls`。**计数权威是 `step/end` 而非 `assistant/message`**（completed/failed/cancelled/max-tokens 步都恰落一条）。
- [REQ-FR-WEB-W6H-3] wire view MUST：单元 wire view 裁剪为八 totals（`turns/steps/llmMs/toolMs/ttftMs/ttftSteps/decodeMs/decodeTokens`，camelCase），fold 的边界状态（`lastTurn/openStep/pendingCalls`）绝不下发；fold 端 `{events,...}`→`{state}`、view 端 `{state}`→`{value}`。
- [REQ-FR-WEB-W6H-4] 前端消费 MUST：`ComposerBase` 的 `composerBase.sessionStats` 由 `useProjection('sessionStats')` 供给，`ActivityPill` 取该值优先、未服务时回退窗口 fold（`StatsPills.tsx` 既有注释口径）；前端**零改**即接上（投影到场后 tok/s 与时间弹层恢复）。真机 boot 后 `session/projections` 读必带 `sessionStats` 键。

## Scenarios

Rule: REQ-FR-WEB-W6H-1 — 插件与注册

场景: 注册序列 grant 后注册一个单元
  假设 setup 带 fake host vtable
  当 装配
  那么 grants 含 (`session-projections`, `session-stats`)；requires 恰一条 register，key=`sessionStats`、stateVersion=1、fold/view 指向本服务

场景: descriptor 声明 provide/inject 且 listen 空
  假设 读 fr-session-stats descriptor
  当 解析
  那么 provide=[session-stats]、inject=[session-projections]、listen={}

Rule: REQ-FR-WEB-W6H-2 — fold 语义

场景: step/end 区分 turn 与 step
  假设 两 turn 三步各一条 step/start→assistant/message→step/end
  当 fold
  那么 turns=2、steps=3、llmMs=各步 wall 之和

场景: 首 token 与 decode 折叠
  假设 step/start(100)→attempt 首 token(150)→message(400) 带 12 output
  当 fold
  那么 ttftSteps=1、ttftMs=50、decodeMs=250、decodeTokens=12

场景: 无首 token 的消息不计 ttft/decode
  假设 step/start→message 无 attempt 首 token
  当 fold
  那么 llmMs 照常、ttftSteps=0、decodeMs=0、decodeTokens=0

场景: tool 按 callId 配对
  假设 tool/call c1(10)→tool/result c1(40)、c2(100)→c2(130)
  当 fold
  那么 toolMs=60

场景: 未配对 tool/result 不计
  假设 单个无前置 call 的 tool/result
  当 fold
  那么 toolMs=0

场景: turn/end 丢弃未落 result 的 pending
  假设 tool/call 后 turn/end，再补迟到 result
  当 fold
  那么 toolMs=0

场景: seeded fold 从检查点续算
  假设 一 turn 的 fold 作 seed + 第二 turn 的 tail
  当 fold_from
  那么 turns=2、steps=2、llmMs 为两步之和

Rule: REQ-FR-WEB-W6H-3 — wire view 裁剪

场景: view 只发八 totals
  假设 状态含 totals 与 lastTurn/openStep/pendingCalls
  当 view
  那么 value 八键齐、不含边界状态

Rule: REQ-FR-WEB-W6H-4 — 真机装配与消费

场景: web 装配后投影键可读
  假设 真装 web profile 并创建会话
  当 读 session/projections
  那么 values 含 sessionStats 且为全零八键

## Dependencies

- REQ-FR-WEB-SESSION（session/create 与会话号）
- REQ-FR-SESSION-PROJECTIONS（投影注册 relay 与 fold/view 端点面）
- REQ-FR-WEB（§18.5 能力清单统计条）
- REQ-FR-WEB-COMPONENTS（前端统计条组件本体，本片恢复其数据源）

## Source Trace

- doc/prd.md#18.5（Web 能力清单）、PRD 19.2 条 85（本片相邻切片）；参考实现 `packages/session/session-stats/src/{index,projection,types,client}.ts`、`packages/bundle/web-app/cordis.patch.yml:102`（web bundle 行）
- 客户端真源：`packages/client/ui-chat/src/client/chat/StatsPills.tsx`（`useSessionStats` 的 projection-or-fallback）、`web/src/components/composer-base/ComposerBase.tsx` 的投影读

<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-TIME-CONTEXT title="时间上下文" tags=context,time,time-context,prompt source=doc/prd.md#6.5 -->
## Problem

模型没有内建时钟：它不知道"现在几点"，也无法区分"下周一"属于哪个时区。dsh 的 `@deepseek-ai/dsh-time-context` 在每个合格 step 追加一条持久的、带来源归属的读数，让模型能解释未限定日期与时间。fr 需要同一能力的全量移植。

## Requirements

- [REQ-FR-TIME-CONTEXT-1] 插件形态 MUST 为独立 dylib 工件 `fr-time-context`（provide `time-context`；inject `session-persistence` 与 `session-projections`；listen `agent/pre-step` / `session/event` / `session/created` / `session/disposed`）。激活期 MUST 向 `session-projections` 发放 D31 授权以注册 `timeContext` 投影单元（`stateVersion: 2`、无 view，host-only），任一注册拒绝或配置非法即 fail-closed 拒绝激活并向 stderr 写诊断（dougong 的 setup-null 无拒绝文本通道）。
- [REQ-FR-TIME-CONTEXT-2] 读数 MUST 为三行、逐字（dsh `renderText`）：`Time sampled while preparing turn {turn}, step {step}: {timestamp}`、`Browser time zone for this request: {policy}.`、`Elapsed since the preceding {baseline}: {elapsed}.`；`baseline` 在 step 1 为 `model-visible message`、之后为 `step context`；无基线时 `elapsed` 为 `unavailable`；墙钟倒退 MUST 钳为 `0s`。
- [REQ-FR-TIME-CONTEXT-3] 时间戳 MUST 为 `{year}-{month}-{day}T{hour}:{minute}:{second}{offset}[{timeZone}]`（年四位、其余两位、24 小时制、偏移 `±HH:MM`、方括号内为规范 IANA 名）；显示区 MUST 在插件装载时解析一次并保留（含进程区，`TZ` 后续变更不影响）。
- [REQ-FR-TIME-CONTEXT-4] 浏览器区策略 MUST 由本 turn 已进入与提议的 `user/message` 派生：仅当 source 同时带字符串 `rpcId` 与字符串 `clientTimeZone` 时计入；去重后零个为 `missing`、恰一个为 `resolved`、多个为 `mixed`（排序去重数组）。三段政策文本 MUST 逐字（`Interpret otherwise-unqualified dates and times in this zone.` / `mixed ["A","B"]. Ask the user to clarify otherwise-unqualified dates and times.` / `unavailable. Ask the user to clarify otherwise-unqualified dates and times.`）。
- [REQ-FR-TIME-CONTEXT-5] 浏览器区校验 MUST 依 dsh 的三段顺序拒绝：非 `UTC` 且不匹配 `^[A-Za-z][A-Za-z0-9_+.-]*(?:\/[A-Za-z0-9_+.-]+)+$` → `browser time zone must be canonical UTC or IANA Area/Location: "<v>"`；ICU/CLDR 规范名与拼写不同 → `browser time zone must be canonical: "<v>"`；tzdb 无法服务 → `browser time zone is unsupported: "<v>"`。CLDR 别名表 MUST 由脚本 `scripts/generate-time-context-zones.py` 从 ICU 生成并随产物入库（jiff 与 bundled tzdb 只记录等价偏移，不记录哪个拼写规范）。
- [REQ-FR-TIME-CONTEXT-6] 调度 MUST：`refresh-interval-ms` 缺省 `600000`；`0` 表示每个合格 step 都注入；正值时若距本会话最近一次注入不足该毫秒数则跳过。校验 MUST 为 `Number.isSafeInteger(x) && x >= 0`，拒绝文案逐字 `time-context: refreshIntervalMs must be a non-negative safe integer, got <String(x)>`（负值、小数、超 2^53-1、Infinity、NaN 全覆盖）。跳过判定 MUST 基于持久日志还原的最近注入时间（含被 compaction 遮蔽的读数），使恢复会话的节流仍正确。
- [REQ-FR-TIME-CONTEXT-7] 读数消息 MUST 为 user 角色、`content:[{type:'text',text}]`、`source:{kind:'time-context',form:'snapshot',sections:[{name:'time-context',text}]}`，并以 `append` 面进入日志。它 MUST NOT 触发 session-title 的首提示词选取（仅 `kind:'user'` 计入）、MUST NOT 触发 `agent/user-admitted` 重置链（仅 user 源计入）、MUST NOT 计入 runtime-context 快照的替换逻辑。
- [REQ-FR-TIME-CONTEXT-8] 注入时机 MUST 为下游决定之后：插件先委派 `agent/pre-step` 链并在拿到 `enter` 决策后追加读数（dsh `prepend: true` 的最外层语义）；链返回 `reject`、链失败、或中止（signal aborted）时 MUST NOT 提交读数，下游值逐字透传。链值为 loop 原始 payload（无 `kind`，即未短路）时 MUST 自行构造 `enter` 决定并保留其 batch。
- [REQ-FR-TIME-CONTEXT-9] `timeContext` 投影 MUST 折叠三个读数：`lastMessageTime`（最近 `user/message` / `assistant/message` / `tool/result` 的时间）、`lastInjectionTime`（最近一条本插件读数的来源时间）、`lastTurnInjectionTime`（本 turn 内最近一次读数，`turn/start` 与 `turn/end` 置空）；相同时间戳 MUST 视为不变（dsh 身份比较）。冷读端点 MUST 接受 `{seed?, fromSeq?, events}` 并从 seed 续折。
- [REQ-FR-TIME-CONTEXT-10] 配置行 MUST 为 kebab-case 两键：`time-zone`（可选字符串，省略用进程区）与 `refresh-interval-ms`（数字，默认 600000，下限 0）；fr-schema MUST 声明同一 rail 供装配期校验，插件激活期 MUST 以链接副本再校验。非法 `time-zone` MUST 以 `time-context: invalid IANA timeZone "<v>"` 拒绝激活、进程区不可解析 MUST 以 `time-context: failed to resolve the system time zone` 拒绝激活。
- [REQ-FR-TIME-CONTEXT-11] 五个入口 bundle（headless / tui / acp / sdk / web）MUST 各携带一行 `time-context`，且 web presets 的 `standard` / `ptc` / `cordis` 子清单 MUST 按 dsh 声明该行、`minimal` MUST NOT 声明（子清单为只读元数据，见 19.2 条 52(e)）。

## Scenarios

Rule: REQ-FR-TIME-CONTEXT-2 — 三行读数逐字

场景: 第一步读数测自最近模型可见消息
  假设 turn 1 step 1 且存在先前模型可见消息
  当 生成读数时
  那么 三行依次为时间戳、浏览器区政策、以上述消息为基线的经过时间

场景: 后续 step 测自本 turn 前一次读数
  假设 turn 3 step 2 且本 turn 已有读数
  当 生成读数时
  那么 基线词为 step context 且经过时间为两次读数的差

场景: 无基线与时钟倒退
  假设 首步无先前消息，或采样时间早于基线
  当 生成读数时
  那么 经过时间为 unavailable，或倒退时钳为 0s

Rule: REQ-FR-TIME-CONTEXT-3 — 时间戳形状

场景: 偏移与区名
  假设 显示区为 Asia/Shanghai 且时刻为 2026-07-15T01:01:01Z
  当 格式化时间戳时
  那么 输出 2026-07-15T09:01:01+08:00[Asia/Shanghai]

场景: UTC 与负偏移
  假设 显示区分别为 UTC 与 America/New_York
  当 格式化同一瞬间时
  那么 偏移分别为 +00:00 与 -04:00 且区名随显示区

Rule: REQ-FR-TIME-CONTEXT-4 — 浏览器区派生

场景: 缺省唯一与混合
  假设 本 turn 的用户消息分别不带区、带同一区、带两个不同区
  当 派生浏览器区时
  那么 结果依次为 missing、resolved、mixed（数组排序去重）

场景: 上下文来源不计入
  假设 本 turn 只有 time-context 来源的消息
  当 派生浏览器区时
  那么 结果为 missing

Rule: REQ-FR-TIME-CONTEXT-5 — 区域校验三段

场景: 形态非法先拒
  假设 浏览器区为 +08:00
  当 校验时
  那么 拒绝文案含 must be canonical UTC or IANA Area/Location

场景: 非规范拼写与不可服务
  假设 浏览器区分别为 Etc/UTC 与 Not/A_Real_Zone
  当 校验时
  那么 前者以 must be canonical 拒绝，后者以 is unsupported 拒绝

Rule: REQ-FR-TIME-CONTEXT-6 — 调度与区间校验

场景: 零区间每步注入
  假设 refresh-interval-ms 为 0
  当 判定是否注入时
  那么 每个合格 step 都注入

场景: 正区间按阈值抑制
  假设 相距最近注入分别为 599999ms 与 600000ms
  当 判定是否注入时
  那么 前者跳过、后者注入

场景: 非法区间拒绝激活且文案逐字
  假设 refresh-interval-ms 取 -1、0.5、2^53、Infinity、NaN
  当 激活时
  那么 拒绝文案为 time-context: refreshIntervalMs must be a non-negative safe integer, got <值>

Rule: REQ-FR-TIME-CONTEXT-7 — 读数消息形状与旁路

场景: 读数落盘形状
  假设 一轮 headless 装配跑了带该行的一次 turn
  当 读回会话日志时
  那么 存在一条 source.kind 为 time-context、form 为 snapshot、sections 名为 time-context 的 user 消息，正文为三行读数

场景: 不扰乱标题与插话链
  假设 会话含时钟读数
  当 选取首个标题提示词、或判定用户插话重置
  那么 读数都不计入

Rule: REQ-FR-TIME-CONTEXT-8 — 注入时机

场景: 下游拒绝不落读数
  假设 下游 pre-step 监听器返回 reject 或链路失败
  当 结算该步时
  那么 不提交读数且下游值逐字透传

场景: 链值为原始 payload 时自造 enter
  假设 链上无监听器短路，链值仍为 loop 原始 payload
  当 结算该步时
  那么 构造 enter 决定并保留原 batch，追加读数

Rule: REQ-FR-TIME-CONTEXT-9 — 投影折叠

场景: 三个读数各自推进
  假设 日志依次含用户消息、本插件读数、助手消息与 turn 边界
  当 折叠 timeContext 时
  那么 lastMessageTime/lastInjectionTime/lastTurnInjectionTime 按 dsh 规则推进，turn 边界清空本 turn 项

场景: 重复时间不变
  假设 折叠一条时间与当前 lastMessageTime 相同的事件
  当 折叠时
  那么 状态保持不变

Rule: REQ-FR-TIME-CONTEXT-10 — 配置面

场景: 缺省与显式值
  假设 行配置为空，或显式给出 Asia/Shanghai 与 0
  当 解析行配置时
  那么 缺省为进程区与 600000，显式时采用给定值

场景: 非法区与区间拒绝激活
  假设 time-zone 为 Not/A_Real_Zone 或 refresh-interval-ms 为 -1
  当 激活时
  那么 分别以 invalid IANA timeZone 与 refreshIntervalMs 文案拒绝

Rule: REQ-FR-TIME-CONTEXT-11 — 入口挂载

场景: 五入口行与 preset 声明
  假设 读取五个 entry bundle 与 web presets
  当 检查装配行时
  那么 五个 bundle 各有一行 time-context，standard/ptc/cordis 子清单各有该行，minimal 没有

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-SESSION-PROJECTIONS
- REQ-FR-CONFIG
- REQ-FR-PROMPT

## Source Trace

- dsh 真源：`packages/context/time-context/src/{index,request-zone,timestamp}.ts`（226+81+37 行，全读）
- dsh 测试蓝本：`packages/context/time-context/tests/{time-context.spec,request-zone.spec,time-context.e2e}.ts`（543+64+80 行）
- dsh 挂载位置：`packages/bundle/web-app/presets/{standard,ptc,cordis}.patch.yml`（minimal 无）
- 结构对位：`crates/fr-working-directory`（投影 + D31 授权 + fold 端点判例）、`crates/fr-tools-builtin`（pre-step CPS 与 3A push 折叠判例）、`crates/fr-llm-retry`（deferred 续链判例）
- 差异登记：PRD 19.2 条 82（fr 静态装配下 preset 不决定插件在场；CLDR 别名表由脚本生成）

<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-HOOKS title="Hooks 桥（Claude Code / Codex）" tags=hooks,plugins,events,protocol source=doc/prd.md#19.2 -->
## Problem

dsh 以 `hook-protocol`（共享库）+ `hooks-claude-code` + `hooks-codex` 三包提供用户现有 `hooks.json` 的命令钩子桥：在 `agent/created`、`agent/pre-step`、`tools/pre-execute`、`tools/post-execute`、`agent/turn-stopping` 与子代理起止点运行外部命令，按退出码/结构化 stdout 形成 block、ask、additionalContext 与 continue 决策，并把每次调用以 `hook/invoked` / `hook/result` 写入会话日志。PRD 19.2 条 134 将其移出排除清单并要求行为与协议 1:1；fr 以 `fr-hook-protocol`（纯 rlib）+ `fr-hooks-claude-code` + `fr-hooks-codex` 两休眠 cdylib 插件落地，跨动态通道的回调端点、串行生命周期事件与 shell-job 取消载体按 19.2 条 138 登记结构性偏差。

## Requirements

- [REQ-FR-HOOKS-1] fr-hook-protocol MUST 1:1 移植 dsh hook-protocol 的方言无关面：matcher 校验/匹配（Claude 纯 `[A-Za-z0-9_|]+` 为精确或选择、其余为无锚正则；Codex 一律无锚正则；缺省/空串/`*` 匹配全部；非法正则诊断逐字 `invalid <mode> regex matcher "<pattern>"`）、输出解码（exit 2 为 block 且 trimmed stderr 为 reason；exit 0 且 trimmed stdout 以 `{` 开头时解析顶层 `continue`/`stopReason`/`systemMessage`/legacy `decision`(approve|block)/`reason` 与 `hookSpecificOutput` 的 `hookEventName` 守卫、`permissionDecision`(allow|deny|ask 覆盖 legacy)、`permissionDecisionReason`/`additionalContext`/`updatedInput`；其他退出码非阻塞）、决策归并（rank deny/block > ask > approve/allow > none；同最高 rank 非空 reason 以空行连接；首个 `continue:false` 的 stopReason 保留；context/systemMessage 丢弃空串保序）、事件载荷（`hook/invoked` 与 `hook/result` 字段形与可选省略同 dsh）、runner（timeout 秒→毫秒、缺省 600000；stdin 序列化并可尾换行；基础设施失败转为无 exitCode 的非阻塞 output；durationMs 为整数毫秒）与 stderr 摘要截断（默认 500 字符、超长加 `…`）。
- [REQ-FR-HOOKS-2] fr-hooks-claude-code MUST 是 dougong 插件（插件名/ schema 键 `fr-hooks-claude-code`，provide `hooks-claude-code`，inject `shell`/`jobs`/`session-projections`/`working-directory`/`tools`/`agent`/`session-persistence`，listen 六事件 id 固定为 created=1、pre-step=2、turn-stopping=3、subagent/start=4、subagent/end=5、disposed=6）：config `config-path` 必填，`plugin-root`/`project-dir` 可选替换 `${CLAUDE_PLUGIN_ROOT}`/`${CLAUDE_PROJECT_DIR}` 并以后者导出环境变量（缺省运行时目录），`default-timeout-ms` 默认 600000，`stderr-summary-max-chars` 默认 500 且运行期为正整数；支持七个事件 SessionStart/UserPromptSubmit/PreToolUse/PostToolUse/Stop/SubagentStart/SubagentStop；只运行 command 类型，其他类型告警跳过；UserPromptSubmit/Stop 丢弃 matcher；无效 matcher 使整个配置加载失败且不注册任何 hooks（告警含诊断）；缺文件或 JSON 错误同样 inactive 且循环正常运行；payload 按 dsh `base()`/`turnBase()`/`commandOf()`/`blocksToText()` 逐键构造，stdin 末尾带换行，PreToolUse ask 决策生效，SubagentStart/Stop 仅在活子代理上取会话 cwd。
- [REQ-FR-HOOKS-3] fr-hooks-codex MUST 是 dougong 插件（插件名/ schema 键 `fr-hooks-codex`，provide `hooks-codex`，inject/listen 与 Claude 桥同构）：config `config-path` 必填、`model` 默认空串、`default-timeout-ms` 默认 600000、`stderr-summary-max-chars` 默认 500；仅支持 PreToolUse/PostToolUse/SessionStart/UserPromptSubmit/Stop 五事件子集；`type` 非 command 与 `async:true` 跳过并告警、`timeout`/`timeoutSec` 别名均可；payload 每事件含 `model`/`permission_mode: "default"`/`transcript_path: null` 且 turn 作用域事件含 `turn_id`（Pre/Post/Stop 取 lastTurn，UserPromptSubmit 取事件 turn）、tool_input 为 `{command}` 形；stdin 无尾换行；SessionStart/UserPromptSubmit 纯 stdout 仅在 exit 0 且非 `{` 开头且无 structured additionalContext 时作为 additionalContext；ask 决策被忽略（仅委托/阻断）。
- [REQ-FR-HOOKS-4] 决策与上下文集成 MUST：UserPromptSubmit deny 在模型调用前 rejected turn（事件序 turn/start→hook/invoked→hook/result→turn/end blocked，无 LLM 请求）；additionalContext 以 `source.kind: "hooks-claude-code"|"hooks-codex"` 的 user 消息注入（SessionStart 在首个 pre-step 前置到 claimed 批次并可被 UserPromptSubmit 看到；UserPromptSubmit/PostToolUse 追加到后续批次；PostToolUse block 反馈取 reason 或 `blocked by PostToolUse hook`，additionalContexts 恒存在且 hook context 置顶）；PreToolUse deny 阻止真实工具执行（reason 取 stderr 或 `blocked by PreToolUse hook`，ask 仅 Claude 生效并取 reason）；Stop deny 以 user 消息 steer 继续同 turn（reason 或 `continue: blocked by Stop hook`）；SubagentStart 经 agent inject 非唤醒注入活子会话、SubagentStop 观察并 detached 执行；SessionStart/Subagent 运行失败捕获告警不失败 turn（SessionStart 直跑、Subagent detached 且 teardown 取消/join）；hook/invoked→hook/result 仅在有 session 与 turn 时成对写入且 handlerId 一致，无 turn 点不写。
- [REQ-FR-HOOKS-5] 载体与结构性偏差 MUST 按 PRD 19.2 条 138 对齐：fr-agent-loop 在会话 attach 后以 MODE_SERIAL 发布 `agent/created`（`{sessionId, source}`，create=startup/resume=resume，创建/resume 入口失败时传播）；driver 在 turn 结束前以 MODE_SERIAL 发布 `agent/turn-stopping`（`{sessionId, turn}`）并在 dispatch 后 poll 以处理监听器 steer；tools 回调经 fr-wire `hooks_claude_code`/`hooks_codex` selectors（describe=0、pre-execute=1、post-execute=2）与 grant 完成 enter/exit CPS 帧；钩子命令经 shell 服务 resolve→start（unowned）→jobs wait→shell result→jobs remove，取消探针为 tools abort-state（工具点）/agent STATUS cancelPending（pre-step/Stop）/宿主 activation_alive(self)（处置与 detached），5s 取消收口宽限；matcher 用 fancy-regex；告警前缀为 fr-hooks-*。
- [REQ-FR-HOOKS-6] 装配与配置面 MUST：fr-schema 增 `fr-hooks-claude-code` 与 `fr-hooks-codex` 两行（键 kebab-case、未知键拒、默认值同上，`config-path` 必填）；两插件行在五入口 bundle 默认休眠（不出现），经部署 patch 可装配并完成真实 dylib 链路；config catalog 将两行列入休眠行说明；PRD 19.2 条 138 登记偏差。

## Scenarios

Rule: REQ-FR-HOOKS-1 — 协议共享面

场景: 退出码与结构化输出解码
  假设 输出分别来自 exit 0 空 stdin、exit 2 stderr、exit 1、启动失败与带 hookSpecificOutput 的结构化 stdout
  当 解码输出时
  那么 依次得到中性、block+reason、非阻塞错误、无 exitCode、按 eventName 守卫的 permissionDecision/additionalContext/updatedInput 字段，legacy decision 仅接受 approve/block

场景: 归并优先级与附加信息
  假设 多个 hook 输出分别带 deny、ask、block、continue:false 与上下文
  当 归并输出时
  那么 denial 优先于 ask/allow、reason 以空行连接、首个 stopReason 保留、空上下文丢弃且其余按序收集

场景: matcher 方言与选择
  假设 matcher 分别为 Bash|Edit、正则、`(模式，或配置含空 hook 组
  当 校验与选择分组时
  那么 Claude 纯词模式按字面或匹配、Codex 一律正则、非法正则为精确诊断、匹配全部哨兵通过且空组不执行

场景: hook 事件载荷
  假设 记录一次有 turn 的调用与一次 continue:false 结果
  当 生成事件数据时
  那么 hook/invoked 与 hook/result 的键名/可选字段/decision 别名（stop/pass）与 dsh 一致

场景: runner 帧化与错误降级
  假设 命令带超时与 stdin 载荷运行，或 shell 不可用，或时钟跨 5ms
  当 运行 hook 时
  那么 stdin 按方言尾换行、超时与默认值传递、durationMs 取差值、基础设施错误成为无 exitCode 输出

Rule: REQ-FR-HOOKS-2 — Claude Code 桥

场景: 配置解析与替换
  假设 hooks.json 同时含 command 与非 command 钩子、CLAUDE_PLUGIN_ROOT 与 CLAUDE_PROJECT_DIR 词元、UserPromptSubmit matcher 与非法 matcher 两形
  当 加载配置时
  那么 command 得到替换并保留 timeoutSec、非 command 被跳过告警、UserPromptSubmit matcher 被丢弃、非法 matcher 使配置整体 inactive 且无 hooks 注册

场景: Claude 载荷与决策形状
  假设 SessionStart/UserPromptSubmit/PreToolUse/PostToolUse/Stop/SubagentStart/SubagentStop 各触发一个命令钩子
  当 构造 stdin 与映射结果时
  那么 stdin 以换行结尾、含 hook_event_name 与对应 source/tool_name/tool_input/tool_use_id/tool_response/agent_id/agent_type/cwd、CLAUDE_PROJECT_DIR 导出、ask 返回 final ask decision

场景: 真实装配会话启动与工具拒绝
  假设 headless + patch 装配 fr-hooks-claude-code，SessionStart 输出 additionalContext 且 PreToolUse matcher=bash 退出 2
  当 模型先请求 bash 再给最终答复
  那么 首个模型请求含 SessionStart context、bash 命令未执行、tool_result 含拒绝原因、会话日志含 user/message hooks-claude-code 源与成对 hook 事件

场景: UserPromptSubmit 阻断无模型调用
  假设 headless + patch 装配 fr-hooks-claude-code，UserPromptSubmit 脚本 exit 2
  当 提交任务时
  那么 运行以 blocked 退出、模型请求数为 0、日志顺序为 turn/start→hook/invoked→hook/result→turn/end

Rule: REQ-FR-HOOKS-3 — Codex 桥

场景: Codex 配置子集与跳过规则
  假设 hooks.json 含 async command、prompt 类型、timeoutSec 别名与非法 matcher
  当 加载配置时
  那么 async/非 command 告警跳过、timeoutSec 生效、非法 matcher 拒绝整体配置

场景: Codex 载荷与纯 stdout 上下文
  假设 Codex SessionStart 输出纯 stdout 且事件带 model 配置与 resume source，PreToolUse 带 command 参数
  当 构造 stdin 并注入上下文时
  那么 stdin 无尾换行、含 model/permission_mode/transcript_path:null 与 turn_id、tool_input 为 {command}、纯 stdout 成为 hooks-codex 源 context

场景: 真实装配 Stop 绕行
  假设 headless + patch 装配 fr-hooks-codex，Stop 钩子首次 exit 2 后次次 exit 0
  当 模型给出第一版答复后 turn 将结束
  那么 Stop 理由以 hooks-codex context 注入并触发第二个模型请求，最终答复落地且日志含两次 Stop 调用（block 后 pass）

Rule: REQ-FR-HOOKS-4 — 决策集成

场景: SessionStart 与 UserPromptSubmit 上下文顺序
  假设 桥暂存 SessionStart context 后收到 pre-step 批次与 UserPromptSubmit additionalContext
  当 结算水位线链值时
  那么 首个延迟载荷把 SessionStart context 前置到 claimed 批次、续延决定追加 UserPromptSubmit context、hook/invoked/result 配对落盘

场景: PreToolUse ask/deny 与 PostToolUse 上下文
  假设 工具回调 enter/exit 帧分别触发 ask、exit 2 deny 与 PostToolUse additionalContext
  当 桥服务回调时
  那么 ask 返回 final ask、deny 返回 final deny（空 stderr 用默认原因）、post enter 委托且 exit 决定把 context 置顶到 additionalContexts、stdin 含 tool_name/tool_input/tool_response 与 turn

场景: 子代理钩子 detached 运行
  假设 SubagentStart 输出 additionalContext 且 SubagentStop 退出 0
  当 起止事件到达时
  那么 start 以非唤醒 agent inject 向活子会话注入 hooks-claude-code context，stop 在 detached worker 取子会话 cwd 运行并在 teardown join

场景: 配置加载失败保持透传
  假设 config-path 指向不存在的文件
  当 插件激活并收到 pre-step 与工具回调时
  那么 不注册 tools 回调、不写 hook 事件、无续延与无续延两种 pre-step 分别返回 Deferred(None) 与原始 payload 字节

Rule: REQ-FR-HOOKS-5 — 载体与偏差

场景: agent/created 串行发布
  假设 fr-agent-loop 执行 create 与 resume
  当 会话驱动 attach 后
  那么 分别以 MODE_SERIAL 派发 agent/created（source=startup/resume），派发在插件自有线程执行，失败使生命周期调用失败

场景: turn-stopping 派发后 steer 可续步
  假设 driver 在 turn 收尾前发布 agent/turn-stopping 且监听器通过 agent steer 写入消息
  当 driver 完成 dispatch 并 poll 时
  那么 next-step 非空时循环继续而不结束 turn

场景: shell 任务取消载体
  假设 钩子命令运行中 tool abort-state 或 agent cancelPending 或 activation_alive 翻转
  当 桥的等待切片轮询到取消时
  那么 发出 jobs kill 并等待进程收口，超 5s 宽限返回非阻塞错误；任务完成后 jobs remove

Rule: REQ-FR-HOOKS-6 — 装配与配置面

场景: schema 行形状
  假设 fr-schema 注册表已构建
  当 校验两桥行配置时
  那么 键为 kebab-case、config-path 必填、未知键拒绝、Claude 两数值默认 600000/500、Codex model 默认空串

场景: 休眠挂载与真装配
  假设 五入口 bundle 与部署 patch
  当 枚举默认行或 patch 启用桥行时
  那么 默认不出现两桥行；patch 启用后真实 dylib 装配可运行为 headless 会话并写 hooks 事件；config catalog 休眠说明包含两行

## Dependencies

- REQ-FR-TOOLS
- REQ-FR-AGENT-LOOP
- REQ-FR-SUBAGENT
- REQ-FR-CONFIG

## Source Trace

- doc/prd.md 19.2 条 134、138
- dsh packages/experimental/hook-protocol/src/{types,matcher,codec,merge,events,runner,detached}.ts
- dsh packages/experimental/hooks-claude-code/src/{config,index}.ts（490 行）与 tests/bridge.spec.ts、coverage-cases.ts
- dsh packages/experimental/hooks-codex/src/{config,index}.ts（416 行）与 tests/bridge.spec.ts
- dsh docs/config-catalog.md（hooks-claude-code / hooks-codex Config）
- confidence: high（源码级行为移植；结构性偏差已登记 19.2 条 138）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WEBHOOK title="Webhook 规则运行时与 GitHub 适配器" tags=webhook,plugins,http,protocol source=doc/prd.md#19.2 -->
## Problem

dsh 以 `packages/experimental/webhook`（`webhookRuntime` 服务：规则注册、fire-and-forget 分发、以 Workspace 为载体的 Session 创建）与 `packages/experimental/webhook-github`（精确 HTTP 路由的签名 GitHub 适配器）两包把经认证的外部事件转为可选的新根会话。PRD 19.2 条 134 将 webhook 移出 19.1 排除清单并要求行为与协议 1:1；fr 以 `fr-webhook` + `fr-webhook-github` 两个休眠 cdylib 插件落地，规则回调的跨插件端点化、取消载体、静态 preset 注册表、workspace detach 与 webServer 路由上限/注销等结构性偏差按 19.2 条 139 登记。

## Requirements

- [REQ-FR-WEBHOOK-1] fr-webhook MUST 是 dougong 插件（插件名/ schema 键 `fr-webhook`，provide `webhookRuntime`，inject `agent`/`agent-default-model`/`agentPresets`/`permission-presets`/`session-title`/`workspace`）：服务方法 describe=0、register=1、dispatch=2、release-by-owner=3；register 载荷 `{id, kind, run:{service, method}}` 校验非空 id/trimmed kind/唯一 id 与合法端点并记录 `caller_activation` 为 owner；关闭后 register/dispatch 以 `webhook runtime is closing` 拒绝；dispatch 同步校验 delivery（`kind`/`source`/`deliveryId` 非空且 trimmed、`receivedAt` 非负安全整数、`event` 存在，错误文案逐字 `webhook delivery kind must be a non-empty string` / `webhook delivery source must be a non-empty string` / `webhook delivery id must be a non-empty string` / `webhook delivery receivedAt must be a non-negative safe integer` / `webhook delivery must be lossless JSON`），随后对每个 kind 匹配规则独立启动调用并立即返回；单规则失败只告警不阻断同批其它规则，重复 delivery 再次运行规则（无去重/队列/重试/完成状态/状态监听/`whenIdle`）；release-by-owner 载荷 `{owner}`（非内核投递且 caller_activation 不等于 owner 时拒绝）隐藏并移除该 owner 的规则、置取消标志并 drain 其活跃调用；运行时 teardown 关闭并取消/join 全部活跃调用。
- [REQ-FR-WEBHOOK-2] 规则调用与会话创建 MUST：worker 调规则端点（载荷 `{"delivery": <VerifiedWebhookDelivery>}`）并解析 reply 为 `null` 或 Session request；reply 非对象/数组报 `webhook rule result must be null or a Session request object`；请求字段校验逐字——`workspacePath`/`title`/`prompt`/`agentPreset`/`permissionPreset` 非空字符串（错误 `webhook Session request <field> must be a non-empty string`）、`workspacePath` 绝对路径（`webhook Session request workspacePath must be absolute, got <JSON>`）、`model` 为对象（`webhook Session request model must be an object`）、`model.provider`/`model.model` 非空（`webhook Session request provider must be a non-empty string` / `... model must be a non-empty string`）、`model.maxTokens` 正安全整数（`webhook Session request model.maxTokens must be a positive safe integer`）；无 `model` 时读 `agent-default-model#currentSelection` 快照（provider/model/reasoningEffort），显式 `model` 不读默认且不传 reasoningEffort；调用顺序为 default-model（仅缺省）→ permission-presets resolve → agentPresets resolve（存在 broken 即拒绝）→ workspace create → agent create（sessionId=`webhook-<uuid>`、cwd=Workspace canonical path、meta 含 cwd/agentPreset、路由字段）→ agentPresets select（durable `agent-preset/selected` 并应用 plan）→ workspace attach → permission-presets set（无 notice 的领域 set）→ session-title rename → agent followup；每个异步等价边界检查取消；followup 为提交点（不等待 idle/结果）；消息为 user/role、uuid id、单文本块、source `{kind:"webhook", provider, source, deliveryId, ruleId, form:"notice", summary}`，summary 按 120 单元裁剪并追加 `…`。失败回滚：attach 前失败仅 dispose agent；attach 后失败（permission/title/followup）detach workspace + dispose agent；原错误保留，回滚失败告警 `webhook: Workspace detach for Session "<id>" rollback failed: <err>` / `webhook: Agent disposal for Session "<id>" rollback failed: <err>`；Workspace 创建不回滚；取消在 workspace/agent/attach 后按同规则回滚且不 prompt。
- [REQ-FR-WEBHOOK-3] fr-webhook-github MUST 是 dougong 插件（插件名/ schema 键 `fr-webhook-github`，provide `webhook-github`，inject `webServer`/`webhookRuntime`/`credentials`，listen `web/api/attach` 为事件 id 1）：服务方法 describe=0、handle=1；config 键 kebab-case 且全部必填 `source`/`path`/`secret-env`/`max-body-bytes`；`source` 必须 non-empty trimmed（`webhook-github source must be a non-empty trimmed string`），`path` 必须绝对非根 pathname 且无尾斜杠/query/fragment（`webhook-github path must be an absolute non-root pathname without a trailing slash, query, or fragment`），`secret-env` 必须满足 credential ref 语法 `^[A-Za-z_][A-Za-z0-9_]*$`，`max-body-bytes` 必须为正安全整数；setup 校验失败拒绝激活且不注册路由；成功后 grant `webServer` 调用 `webhook-github` 端点，路由注册延迟到 `web/api/attach` 事件（fr 载体在 web 入口 adopt 后才绑定监听器；attach 幂等一次）向 `webServer#register-route` 注册 `{kind:"exact", path, handler:{service:"webhook-github", method:1}, maxBodyBytes}`；teardown 对已注册路由调 `webServer#unregister-route` 注销。
- [REQ-FR-WEBHOOK-4] GitHub HTTP 契约 MUST：仅接受 POST（否则 405 + `allow: POST` + 文本 `method not allowed`）；`content-type` 仅接受 `application/json`（可带单个 `charset=utf-8`，大小写不敏感）否则 415 `content type must be application/json`；原始 body 以 `max-body-bytes` 限制（超限 413 `request body is too large`）、UTF-8 非法 400 `request body is not valid UTF-8`、读取失败/aborted 400 `request body was aborted`；要求 `x-hub-signature-256`/`x-github-delivery`/`x-github-event` 各恰一个非空值（缺失/重复/空值 400 `missing <name> header`）；每请求经 credentials resolve 读取 `secret-env`（缺值/空值 503 `GitHub webhook secret is unavailable`；解析异常/异常路径告警常量 `webhook-github: request failed` 并 503 `webhook ingress is unavailable`）；先对原始 body 做 HMAC-SHA256 常量时间校验（签名必须精确等于 `sha256=<小写 hex>`，空 payload/非法签名 401 `invalid webhook signature`）再解析 JSON（非法 JSON 400 `request body is not valid JSON`、非对象/数组 400 `GitHub webhook payload must be a JSON object`、非 lossless 数值 400 `GitHub webhook payload is not lossless JSON`）；成功构造 `{kind:"github", source, deliveryId, event:{name, payload}, receivedAt}` 并调用 `webhookRuntime#dispatch`，分发失败告警 `webhook-github: dispatch unavailable` 并 503 `webhook runtime is unavailable`，成功 202 空 body；任何告警/诊断不得包含 secret、signature 或 payload；文本响应内容类型为 `text/plain; charset=utf-8`。
- [REQ-FR-WEBHOOK-5] 载体与配置配套 MUST 按 PRD 19.2 条 139：fr-web 路由注册支持可选 `maxBodyBytes`（匹配路由的请求体上限覆盖默认 1 MiB 缓冲帽；超限 413 响应体为 `request body is too large` 且 `content-type: text/plain; charset=utf-8`），并提供 `webServer#unregister-route`（23）移除已注册路由；fr-wire 增 `webhookRuntime`/`webhook-github` 服务面常量、`webServer#METHOD_UNREGISTER_ROUTE`、`permission-presets#METHOD_RESOLVE/SET`（5/6）与 `workspace#METHOD_DETACH_SESSION`（15）；fr-permission-presets 的 resolve/set 与同会话 pin/command 串行化；fr-workspace detach_session 幂等移除会话账户且无变化不写；fr-schema 增 `fr-webhook` 空对象行与 `fr-webhook-github` 四必填行（键 kebab-case、未知键拒、`max-body-bytes` 正数上界 MAX_SAFE_INTEGER），两行在五入口 bundle 默认休眠不出现，经部署 patch 可真实装配，config catalog 休眠行说明与挂载指南更新。

## Scenarios

Rule: REQ-FR-WEBHOOK-1 — 运行时

场景: dispatch 快照返回且规则独立执行
  假设 注册一个延迟完成的 fixture 规则与一个会失败的规则及一个其它 kind 规则
  当 dispatch 一个 delivery 并立即返回后重复 dispatch
  那么 规则收到隔离的 delivery 快照、返回前不等待规则完成、失败不阻断同批、其它 kind 不调用、重复 delivery 再次调用

场景: 规则注册与 delivery 校验
  假设 以空 id/空 kind/非法 run/重复 id 注册，并以空字段或负 receivedAt 或缺失 event 分发
  当 调用 register/dispatch 时
  那么 逐字拒绝文案与 dsh 一致，关闭后 register/dispatch 报 webhook runtime is closing

场景: release-by-owner 隐藏取消并 drain
  假设 一个活动规则调用阻塞在规则端点
  当 以 owner 调 release-by-owner 后再次 dispatch
  那么 释放调用等待该调用收口、新 dispatch 不再命中被释放规则、非 owner 调用拒绝、重复释放幂等

Rule: REQ-FR-WEBHOOK-2 — 会话创建

场景: 预检与创建顺序
  假设 规则返回完整 Session request，默认选择含 reasoningEffort
  当 运行时创建会话
  那么 调用顺序为 default-model→permission-resolve→preset-resolve→workspace-create→agent-create→preset-select→attach→permission-set→title→followup，followup 消息 source/summary 与 dsh 一致

场景: 显式模型与缺省模型
  假设 规则分别省略与显式提供 model
  当 运行时解析模型选择
  那么 缺省读 currentSelection 并携带 reasoningEffort，显式不读默认、不传 reasoningEffort 且透传 maxTokens

场景: 请求与 reply 畸形拒绝
  假设 规则返回 null/数组/缺字段/相对 workspacePath/空文本/非法 model/maxTokens
  当 运行时校验
  那么 在产生任何副作用调用前按逐字文案拒绝

场景: 失败回滚与取消
  假设 permission/title/followup 失败，或取消发生在 workspace/agent/attach 之后
  当 运行时收口
  那么 attach 前只 dispose agent、attach 后 detach+dispose、原错误保留且无 followup，workspace 创建保留，回滚失败告警

Rule: REQ-FR-WEBHOOK-3 — GitHub 适配器插件

场景: 配置校验与路由注册注销
  假设 配置依次含空/带空格 source、非法 path、非法 secret-env、非法 max-body-bytes 与合法配置
  当 插件激活
  那么 非法配置拒绝且不注册路由；合法配置 grant webServer 并注册 exact 路由含 maxBodyBytes；teardown 注销路由

Rule: REQ-FR-WEBHOOK-4 — HTTP 契约

场景: 签名请求验证分发 202
  假设 凭据可用且 runtime 可用，请求为合法 POST application/json 与正确 HMAC 签名
  当 适配器处理请求
  那么 返回 202 空 body 且 dispatch 收到 kind=github/source/deliveryId/event/receivedAt

场景: 凭据逐请求解析与签名校验
  假设 secret 轮换且请求签名分别为旧/新密钥生成，或签名错误/空 body
  当 适配器处理请求
  那么 旧签名 401、新签名 202；secret 缺失/空 503；验证在 JSON 解析前发生

场景: 请求方法/内容类型/头/载荷拒绝
  假设 非 POST、非 application/json（含非法参数）、缺/重复/空必需头、签名后的非法 JSON/数组/1e400
  当 适配器处理请求
  那么 分别返回 405(+allow:POST)/415/400/413 与逐字文本，不调用 dispatch

场景: body 上限与运输错误
  假设 body 超 max-body-bytes、非法 UTF-8、凭据解析失败或 runtime dispatch 失败
  当 适配器处理请求
  那么 413/400/503 文案逐字，告警常量不泄漏 secret/signature/payload

Rule: REQ-FR-WEBHOOK-5 — 载体与配置

场景: 载体路由上限与注销
  假设 fr-web 注册带 maxBodyBytes 的精确路由
  当 发送超出上限的请求体并随后注销路由
  那么 超限响应 413 且正文 request body is too large、注销后该路径 404

场景: schema 与休眠装配
  假设 fr-schema 注册表与五入口 bundle
  当 校验两行配置并枚举默认行或部署 patch 启用
  那么 键/必填/上界正确、默认 bundle 不出现两行、patch 启用后真实 web 装配可注册路由并响应签名请求；config catalog 说明包含两行

场景: permission 与 workspace 支撑面
  假设 permission-presets 与 workspace 服务激活
  当 调用 resolve/set 与 detach_session
  那么 resolve 返回规格、set 写无 notice 事件且与初始 pin 串行；detach_session 幂等移除并可再次 attach

## Dependencies

- REQ-FR-AGENT-LOOP
- REQ-FR-WEB-WORKSPACE
- REQ-FR-WEB-SETTINGS
- REQ-FR-CREDENTIALS
- REQ-FR-PROMPT

## Source Trace

- doc/prd.md 19.2 条 134、139
- dsh packages/experimental/webhook/src/{types,brand,index,session}.ts 与 tests/{runtime,session,loader-composition}.spec.ts
- dsh packages/experimental/webhook-github/src/{types,body,handler,index}.ts 与 tests/{handler,body,config,loader-composition}.spec.ts
- dsh packages/experimental/webhook-github/README.md、docs/subsystems/webhook.md、docs/user/guide/github-review.md
- confidence: high（逐项行为移植；结构偏差登记 19.2 条 139）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-WORKFLOW title="Workflow 编排引擎与工具" tags=workflow,plugins,subagents,protocol source=doc/prd.md#19.2 -->
## Problem

dsh 以 `packages/workflow` 三包提供 workflow 编排能力：`workflow`（服务缝类型/事件/结果校验与错误码）、`workflow-ptc`（经共享 Node PTC 运行时执行脚本并扇出子代理的 `workflowEngine` 服务）与 `tool-workflow`（模型可见 `workflow` 工具、持久记录与后台作业镜像）。PRD 19.2 条 134 将 workflow 移出 19.1 排除清单并要求行为与协议 1:1；fr 以 `fr-workflow`（纯 rlib）、`fr-workflow-ptc` 与 `fr-tool-workflow` 两个 cdylib 插件落地，跨 dylib 的 Promise/回调/作业闭包/子代理句柄载体与 `ptcRuntime` 服务面按 19.2 条 140 登记结构性偏差。

## Requirements

- [REQ-FR-WORKFLOW-1] fr-workflow MUST 1:1 提供 dsh workflow 缝词汇与宿主侧校验：`WorkflowError` 十一码（`SCRIPT_PARSE`/`META_INVALID`/`INVALID_ARGUMENT`/`UNSUPPORTED_OPTION`/`UNSUPPORTED_SCHEMA`/`AGENT_CAP`/`ITEM_CAP`/`AGENT_START`/`AGENT_RESULT`/`RESULT_UNSERIALIZABLE`/`CANCELLED`，默认 fatal）与 `{name:"WorkflowError", code, message, fatal}` 载体；`validateMeta` 对对象、未知字段（报 `meta.<key> is not a recognized field (name/description/whenToUse/phases)`）、name/description 非空字符串、whenToUse/phase 字段类型逐项收集违规并一次报 `META_INVALID`；meta 语句探测 `^\s*export\s+const\s+meta\b`；provider 解析（override 优先，空/带空白报 `workflow subagentProvider must be a non-empty normalized string`，未注册报 `no subagent provider registered for "<provider>"`）；maxTotalAgents 解析（缺省取 ceiling，非正安全整数报 `workflow maxTotalAgents must be a positive safe integer`，超 ceiling 报 `workflow maxTotalAgents <n> exceeds the engine ceiling <m>`）；guest 结果形状校验（stopReason 闭集、value 必须存在、agentsStarted 非负整数）与结果渲染信封 `workflow "<name>" completed (<n> agents).\nReturn value:\n<pretty JSON>`（单数 `1 agent`、按 UTF-16 字符上限截断并追加 `\n… [truncated: <n> more characters]`）。
- [REQ-FR-WORKFLOW-2] fr-workflow-ptc MUST 是 dougong 插件（插件名/schema 键 `fr-workflow-ptc`，provide `workflowEngine`，inject `subagents`/`ptcRuntime`/`sandbox-policy`/`working-directory`/`session-persistence`/`jobs`，listen 空）：服务方法 describe=0、start=1、poll=2、cancel=3、dispose=4 与 guest 回调端点 100 begin、101 start-child、102 child-result、103 dispose-child、104 progress（载荷 `{runTag, args}`，wait 端点返回 `{"pending":true}` 直至结算）；配置键 kebab-case：`provider` 默认 `spawn`、`max-concurrent-agents` 默认 0（自动 `min(16,max(1,cores-2))`）、`max-total-agents` 默认 1000 最小 1、`max-items-per-call` 默认 4096 最小 1、`sync-timeout-ms` 默认 5000 最小 1；setup 校验 schema 与值、经 `ptcRuntime#describe` 确认 language=typescript、经 `session-persistence` 声明四个记录类型并 grant `ptcRuntime` 与 `jobs` 调用 `workflowEngine`（前者用于 PTC 绑定回调，后者用于后台 job kill 的 cancel 端点转发）；start 在发布前同步拒绝关闭态（`workflow engine is closing`）、非字符串 script、meta 校验失败、脚本含 meta 语句（`SCRIPT_PARSE` 固定文案）、`ptcRuntime#parse` 解析失败（前缀 `workflow script does not parse: `）、provider/cap 失败、缺父会话、policy 解析失败与运行时语言不符（`workflow-ptc requires the Node TypeScript PTC runtime`）；成功后发布 `workflow/start`（`{id, meta}`）并写 `tool-workflow/run-start`（`{runId, name}`）、后台调用额外登记 external job（kind `workflow`、label=meta.name、owner=父会话、cancel 指向引擎 cancel 并带 `reason:"background workflow job killed"`）；运行线程经 `working-directory#ensure` 解析 cwd、以 `ptcRuntime#start` 启动脚本、10ms 轮询取结果并产出事件 `workflow/phase`（`{info,title}`）、`workflow/log`（`{info,message}`）、`workflow/agent-start|end`（`{info,agent}`）与 `workflow/end`（`{info,result}`）；持久记录 `tool-workflow/agent-start`（runId/seq/label/childId/可选 phase）、`tool-workflow/agent-end`（runId/seq/outcome）与 `tool-workflow/run-end`（runId/stopReason），仅顶层调用且首个 append 失败后禁用后续记录并告警 `tool-workflow: disabled durable record after <type> append failed: <err>`；后台作业镜像 phase 更新 progress、phase 行追加 `▸ <title>\n`、log 行追加 `<message>\n`、agent 行追加 `agent #<seq> <label> started\n` / `agent #<seq> <outcome>\n`，结算映射 completed→status completed+detail `<n> agent(s)`+result 渲染文本、cancelled→killed、error→failed+detail 错误消息；`agent()` 子调用以 subagents `delivery:"caller"` 启动（label `<meta.name> child <callId>`，透传 prompt/cwd/outputSchema/routeProvider/routeModel），取结果轮询 activation-result 并在结束后 dispose，支持 schema/结构化输出；取消首个原因生效（默认 `workflow cancelled` / `workflow disposed`），经 `ptcRuntime#cancel` 传播，取消结果 `workflow run cancelled: <reason>`，dispose 幂等移除已结算 run，teardown 取消全部活 run 并 join 线程；host 侧 policy 来自 `sandbox-policy#resolve`（mode/workspace_root/session_id）。
- [REQ-FR-WORKFLOW-3] fr-tool-workflow MUST 是 dougong 插件（插件名/schema 键 `fr-tool-workflow`，provide `workflow-tool`，inject `tools`/`workflowEngine`/`system-prompt`）：配置键 kebab-case：`tool-name` 默认 `workflow` 非空、`max-result-chars` 默认 50000 最小 1、`enable-run-in-background` 默认 true；setup 注册模型工具（名称=tool-name，描述与参数由 `scripts/generate-tool-catalog.py` 从 dsh tool-catalog 抽取，参数 script/meta/args/run_in_background，关闭后台时同时隐藏 run_in_background 并拒绝 `run_in_background: true` 报 `run_in_background is disabled for this tool`）、output schema oneOf background/foreground 两臂（foreground 的 result 为无类型 required 属性）、execute/render/presentCall 端点（workflow-tool 方法 0/1/2）、order 2600 且 `requiresTool`=tool-name 的 `tool:<name>` prompt section（文本 `Use the <name> tool ONLY when ...` 模板由目录生成），并 grant `workflow-tool` 给 tools；execute 缺调用 agent 报 `workflow tool requires a calling agent (exec.agent was undefined)`；前台调用 start→poll 循环（10ms）并在调用 abort token 翻转时发送 cancel reason `parent step aborted`，结束时 dispose，completed 映射 `{kind:"foreground", runId, agentsStarted, result}`，cancelled 报 `workflow run was cancelled`（有 error 时 `... (<error>)`），error 报 `workflow run failed: <error>`，未知 reason 报 `workflow run ended abnormally (<reason>)`，start/poll 失败以工具错误返回且失败路径 dispose；后台调用把 tool call `callId`/`rootCallId` 与 maxResultChars 传给引擎并立即返回 `{kind:"background", jobId, runId}`；render 后台文案 `workflow "<name>" started in the background as job <id>. Its return value arrives with the completion notice; check on it with job_output, stop it with job_kill.`，前台以 `render_result` 渲染文本块数组；presentCall 返回 `{card:"generic", title:"workflow: <name>", rawInput:<script>}`；teardown 注销 section 与工具，处置后调用返回 `workflow tool disposed`。
- [REQ-FR-WORKFLOW-4] 载体与结构性偏差 MUST 按 PRD 19.2 条 140 对齐：fr-ptc 增 provide `ptcRuntime`（方法 100 describe/101 start/102 poll/103 cancel/104 parse），`start` 以 binding 端点命名空间承载 guest 回调（wait 端点 10ms 轮询 `{"pending":true}`，runTag 包装），policy 失效（sandbox mode 变化）取消同会话运行；`parse` 在非内嵌 launch 下以 Node `--input-type=module --eval` 对 `new vm.Script('(async () => {\n'+body+'\n})()')` 做纯解析检查，内嵌 launch 跳过宿主解析由 guest 异步报告；fr-subagent 增显式交付模式 `delivery: "parent"|"caller"`（caller 不向父会话发 `subagent-settled` 通知与返回指引，结果留存至 dispose）及方法 22 `provider-exists`、23 `activation-result`（`pending` 或含 output/stopReason/structured 的 done 结果）、24 `activation-dispose`；fr-shell jobs 增外部生产者方法 1014 `register-external`（登记 cancel 端点并在 kill 时转发）、1015 `append`（log 通道）、1016 `progress`、1017 `settle`，使 workflow 后台运行与 job 输出环/结算完整联动；由于 dougong 实例锁阻塞监听器，持久记录与后台 job 镜像/结算合入引擎线程；fr-wire 增 `workflow`/`ptc_runtime`/`workflow_tool` 常量及 jobs/subagents 新方法；fr-tools 原始 schema 以无类型 `result` 承载 dsh `type:"json"` 输出契约。
- [REQ-FR-WORKFLOW-5] 装配、配置与目录 MUST：fr-schema 增 `fr-workflow-ptc`（五键默认值与上下界同上）与 `fr-tool-workflow`（三键默认值与约束同上）两行，未知键拒；两行加入 headless/tui/acp/sdk/web 五入口默认 bundle（dsh base bundle 同含两行）；web presets 按 dsh 对齐 standard/cordis 启用、ptc disabled，fr-agent-preset managed allow 表纳入 `workflow` 且 ptc/minimal 屏蔽，standard/cordis 暴露 workflow；`scripts/generate-tool-catalog.py` 增 workflow 抽出与冻结常量；config catalog 由生成器包含两行；PRD 19.2 条 140 登记；scope 负向枚举移除已实现的 workflow/create_worktree/present；真实 cdylib 装配 e2e 运行 foreground 工作流（两个 spawn 子代理、脚本返回值透传、父日志持久记录序列 run-start→agent-start/end×2→run-end、工具结果渲染 completed 信封且无子代理结算通知）。

## Scenarios

Rule: REQ-FR-WORKFLOW-1 — 服务缝词汇与校验

场景: meta 校验收集全部违规
  假设 meta 为非对象、含未知键、缺 name/description、字段类型错误与 phase 形状错误
  当 调用 validate_meta
  那么 返回 META_INVALID 且消息一次列出全部违规字段与 dsh 文案

场景: meta 语句与 provider/cap 解析
  假设 脚本分别以空白开头导出 meta、普通 `export const metadata` 与普通 return
  当 探测 meta 语句并解析 provider 与 maxTotalAgents
  那么 仅 `export const meta` 判定为语句；非法 provider/上限与超 ceiling 按逐字文案拒绝，合法值返回解析结果

场景: guest 结果校验与信封渲染
  假设 guest 返回合法 completed 结果与多种畸形结果
  当 解析并渲染结果
  那么 畸形形状按 dsh 文案拒绝；渲染包含 workflow 名称/代理数/Return value 与 UTF-16 截断后缀

Rule: REQ-FR-WORKFLOW-2 — 引擎插件

场景: 引擎启动校验与同步拒绝
  假设 分别以关闭态、非字符串脚本、非法 meta、带 meta 语句脚本、解析失败脚本、非法 provider/cap、缺父会话与非 typescript 运行时调用 start
  当 引擎处理 start
  那么 在发布任何事件/记录/作业前按逐字文案同步拒绝

场景: 引擎配置与描述
  假设 行 config 为空、kebab 全键与越界值
  当 解析配置并 describe
  那么 默认值/provider/上限正确，非法键或越界拒绝，describe 回显 provider 与 maxTotalAgents

场景: guest 回调与进度事件
  假设 guest 依次回调 begin/start-child/child-result/dispose-child/progress 并传入合法与畸形进度事件
  当 引擎处理回调
  那么 begin 返回 meta/body/limits（含 args），start-child 启动 caller 子代理并回 callId/childId，child-result 以 pending/done 轮询返回 output/stopReason/structured，progress 校验后发 workflow 事件与记录并镜像到后台 job

场景: 引擎取消与处置
  假设 运行中的 run 收到 cancel（带/不带 reason）并再次 cancel 与 dispose
  当 引擎处理取消与 dispose
  那么 首个取消原因生效并传播到 ptcRuntime、结果标 cancelled、重复 cancel/dispose 幂等、teardown 取消全部并 join 线程

场景: 后台作业结算映射
  假设 completed/cancelled/error 三种 stopReason 的 WorkflowResult
  当 引擎映射 job outcome
  那么 completed 带 agent 数 detail 与渲染 result，cancelled 为 killed，error 为 failed 且 detail 为错误消息

场景: 引擎持久记录与告警
  假设 顶层调用与嵌套调用分别发起，且 append 首次成功/后续失败
  当 引擎写 run/agent 记录
  那么 只有顶层记录 run-start/agent-start/agent-end/run-end，字段与 dsh 一致，首个失败后停写并输出固定告警

Rule: REQ-FR-WORKFLOW-3 — 工具插件

场景: 工具注册与后台配置门控
  假设 RowConfig 为默认与 enable-run-in-background=false 两形
  当 构造工具注册与 section 文本
  那么 默认参数含 script/meta/args/run_in_background、输出 schema 两臂与 result 无类型 required，关闭后台隐藏参数；section 文本由模板拼出 tool-name

场景: 工具结果映射三态
  假设 completed/cancelled/error 结果 JSON
  当 调用结果映射
  那么 completed 返回 foreground 值，cancel/error 返回逐字错误文案

场景: 工具渲染与调用呈现
  假设 前台 completed 值与后台返回值、脚本与 meta.name 参数
  当 调用 render 与 presentCall
  那么 前台输出 text 块含 completed 信封与截断，后台输出固定后台提示，presentCall 返回 generic 卡片标题与 rawInput

Rule: REQ-FR-WORKFLOW-4 — 载体与偏差

场景: ptcRuntime 服务面与解析
  假设 policy 必填字段缺失/完整与内嵌/非内嵌 launch
  当 调用 ptcRuntime parse 与解析 policy
  那么 缺 mode/root 拒绝、完整 policy 回显、内嵌跳过解析、非内嵌 Node 解析失败返回 stderr/stdout 细节

场景: 子代理 caller 交付
  假设 以 caller 模式启动一个完成子代理
  当 子代理结算并读取 activation-result 后 dispose
  那么 父会话无 subagent-settled 通知与返回指引、activation-result 先 pending 后 done 含输出与 stopReason、dispose 后结果清除

场景: jobs 外部生产者联动
  假设 通过 register-external 登记带取消端点的 job 并追加日志/进度/结算
  当 kill 该 job 或读取 job
  那么 取消经端点转发、append/progress 进入输出环、settle 产生 completed/failed/killed 结果

Rule: REQ-FR-WORKFLOW-5 — 装配与端到端

场景: schema 两行与默认 bundle
  假设 fr-schema 注册表与五入口 bundle
  当 校验两行配置并枚举默认行
  那么 键/默认值/上下界正确且默认装配包含 workflow-ptc 与 tool-workflow（位于 ptc 之后）

场景: 真实装配运行 foreground workflow
  假设 真实 fr 二进制以 headless 装配加载 workflow 两插件，mock 模型先调用 workflow 工具（脚本顺序调用两个子代理并返回二者结果）再给最终答复
  当 运行会话
  那么 退出码 0、父日志记录序列为 run-start/agent-start/agent-end/agent-start/agent-end/run-end、工具结果含 completed 信封与两子结果、父会话无 subagent-settled 源且请求数为 4

场景: workflow 装配行与 preset 掩码
  假设 standard/cordis/ptc/minimal preset 与五入口默认 bundle
  当 计算可观察工具集与插件行
  那么 standard/cordis 暴露 workflow、ptc/minimal 屏蔽，preset 行启用/禁用状态与 dsh 对齐

## Dependencies

- REQ-FR-SUBAGENT
- REQ-FR-PTC
- REQ-FR-TOOLS
- REQ-FR-PROMPT
- REQ-FR-SESSION

## Source Trace

- doc/prd.md 19.2 条 134、140
- dsh packages/workflow/workflow/src/{index,types,result}.ts 与 packages/workflow/workflow-ptc/src/{index,host,meta,realm,types}.ts 及其 guest-source 抽取物
- dsh packages/workflow/tool-workflow/src/{index,record,types}.ts 与 packages/workflow/README.md
- dsh docs/subsystems/workflow.md、docs/tool-catalog.md、docs/config-catalog.md
- fr carrier extensions: crates/fr-ptc/src/ptc_runtime.rs、crates/fr-subagent/src/manager.rs、crates/fr-shell/src/{jobs_local,service}.rs、crates/fr-wire/src/services.rs
- confidence: high（行为与协议逐项对齐；载体偏差登记 19.2 条 140）

## Open Questions

None.
<!-- /agent-spec:requirement -->

<!-- agent-spec:requirement id=REQ-FR-SSH title="SSH 远程执行提供者族" tags=ssh,plugins,providers,protocol source=doc/prd.md#19.2 -->
## Problem

dsh 以 `packages/ssh` 五包（`ssh`、`fs-ssh`、`sandbox-ssh`、`subprocess-ssh`、`ssh-helper-runtime`）提供 POSIX 远程执行面：宿主本地保留会话/模型/日志，远程主机经部署拥有的 OpenSSH 连接与已校验私有 helper 提供远端文件身份/原子变更、受管子进程/终端与 file-effect confinement。PRD 19.2 条 134 将该域纳入实现且要求行为与协议 1:1；fr 以 `fr-ssh`、`fr-ssh-helper-runtime`、`fr-fs-ssh`、`fr-sandbox-ssh`、`fr-subprocess-ssh` 五 crate 落地，并把跨 dylib / 单占服务槽 / 无 TLS-PSK 的结构差异登记于 19.2 条 141。

## Requirements

- [REQ-FR-SSH-1] fr-ssh MUST 提供 dsh `packages/ssh/ssh` 1:1 行为：cdylib 插件名/schema 键 `fr-ssh`，provide `ssh`，inject 空；Config kebab-case 键 `host`/`launch`（`kind: node-script|executable`，node-script 可带成对 `bootstrap-path`+`bootstrap-hash`）/`helper`/`helper-hash`/`workspace`/`request-timeout-ms`（默认 30000，1..=2147483647）/`max-frame-bytes`（默认 64MiB，上限 64MiB）/`max-pending`（默认 128，上限 128）/`lease-ms`（默认 30000，3000..=600000），启动前拒绝非法 host 别名（含 `-` 开头/空白/shell 元字符）、相对路径、非法 64 位小写 SHA-256 与越界值；launch 命令逐字 shell 单引号引用（node-script `'<node>' '--disable-sigusr1' '<helper>'`，executable `NODE_OPTIONS='--disable-sigusr1' '<helper>'`）；OpenSSH master argv 含 `-T -M -S <control> -o ControlPersist=no -o BatchMode=yes -o StrictHostKeyChecking=yes -o ForwardAgent=no -o ClearAllForwardings=yes -o ServerAliveInterval=10 -o ServerAliveCountMax=3 <host> <remote-command>`；握手请求 `{protocol:2,workspace,leaseMs,bootstrapPath?}` 后校验 protocol/hash/kind/bootstrapHash 失配文案（digest differs/launch kind/Invalid）；`ptcLaunch` executable→`{kind:"embedded",executable}`，node-script 缺 verified bootstrap 报 `SSH PTC requires a verified bootstrapPath and bootstrapHash`；心跳按 leaseMs/3 只保留单个在途请求且与普通请求分容量；请求含 4 字节大端长度+JSON 帧、50 类容量、取消/超时`SSH operation cancelled; a completed remote mutation is not rolled back`、EOF/断连 unknown-outcome、非法帧长与写队列上限逐字拒绝；服务方法 0 describe/1 hello/2 ptcLaunch/3 requestStart/4 requestPoll/5 requestCancel/6 streamAddress/7 streamRelease，处理器不在自身实例锁内等待远端；流 capability 由认证管理 RPC 独占下发，经 capability 派生 HKDF-SHA256 双方随机数 HMAC 握手 + AES-256-GCM 认证记录承载逐流认证与双向半关闭（原始字节约不能进记录层、错误 capability 失败但不影响后续合法连接）。
- [REQ-FR-SSH-2] fr-ssh-helper-runtime MUST 提供 `fr-ssh-helper` 可执行体与 rlib 工作面（dsh `ssh-helper-runtime` + `helper.ts`/`helper-processes.ts` 行为）：严格首请求 `hello`（二次报 already completed，未初始化/关闭报 not accepting；校验 protocol 2/绝对 workspace/leaseMs 3000..=600000；executable 拒绝外部 bootstrap 报 `embedded PTC bootstrap`；返回 hello 的 hash/kind/platform/nodeVersion/executable/root/workspace/bootstrapHash，workspace 规范化而进程 cwd 不变）；租约过期与 SIGTERM/SIGHUP/SIGINT/EOF 触发幂等清理（关闭 128 text stream、终止受管进程、删除 root 与进程目录）；文件面 `fs.resolve/lstat/stat/list/readText/stream/next/streamClose/readBytes/readRange/write/edit` 与 fr 扩展 `fs.mkdir`，whole-text/单窗口 8MiB 帽（FS_TOO_LARGE）、最多 128 text stream（`SSH text stream limit reached`）、pull 流在子线程迭代并按取消关闭、严格 target/timeline/policy schema、写/编辑按每调用 policy fence 并保留 13 码 FsError；进程面 `process.prepare/start/done/wait/terminate` 与 `terminal.environment/write/resize/inspect/activity/signal`，容量 128（`SSH process capacity unavailable`）、每进程 0700 目录与 0600 Unix socket、每流 256-bit capability、start 仅接受一次（`SSH process launch was already requested`/未知过期 `Unknown or expired SSH process handle`）、`stdio.control:"pipe"` 拒绝 `Remote subprocess provider did not establish fd 7`、collect 通过每流 socket 发 `snapshot` RPC `{tail:base64,totalBytes}` 并以 done 的最终快照/spills 为准、pipe/inherit 原始字节流与 stdin 流、fallback 清理聚合失败 `SSH remote process cleanup failed`；sandbox 面拒绝 `danger-full-access`（`does not need`）并返回 enforcement/denialSignatures/runnerFailureRules；executable 面相对路径含 `relative`、缺失报 code `SUBPROCESS_EXECUTABLE_NOT_FOUND` 并保留消息；terminal.environment 返回 `{platform:"posix",defaultShell?}`。
- [REQ-FR-SSH-3] fr-fs-ssh MUST 是 dougong 插件（插件名/schema 键 `fr-fs-ssh`，provide `fs-ssh`，inject `ssh`，配置空对象；setup grant `builtin-tools` 调 `fs-ssh`）：服务方法 0 describe/1 resolve/2 stat/3 lstat/4 readText/5 streamOpen/6 streamNext/7 streamClose/8 readBytes/9 readByteRange/10 listDir/11 writeText/12 editText/13 mkdir/14 watch；把 fr FsTarget（snake_case）/sandbox policy（snake workspace_root）/kebab-case 写 intent 与编辑请求转为 helper dsh camelCase schema，并把 helper 的 type camelCase 往返映射为 fr FsKind/PathKind 与 FsTarget；13 码 FsError 经结构化错误 code 无损往返（未知码降级 FS_IO_ERROR）；watch 不发 RPC，直接拒绝 `Filesystem watching is not supported by this provider.`；streamText 以 open/next/close 拉取并跳过空非终止块、结束不额外 close；写入/编辑缺失 policy 时由本地 standing-policy 解析后随调用发送。
- [REQ-FR-SSH-4] fr-sandbox-ssh MUST 是 dougong 插件（插件名/schema 键 `fr-sandbox-ssh`，provide `sandbox-ssh`，inject `ssh`，配置空对象；setup grant `sandbox-policy` 调 `sandbox-ssh`）：服务方法 0 describe/1 confine；把 fr SandboxPolicy（snake workspace_root/session_id）转为 helper camelCase policy 并调用 `sandbox {argv,policy}`；校验 facts（argv 非空、enforcement full|partial、规则 fatalSignatures 非空）并映射 `leading_line_only = allowed_exit_codes.is_none()`；任何 helper 失败或畸形 facts 由 fr-sandbox 调用方 fail-closed 为 `SANDBOX_UNAVAILABLE: ` 前缀，无本地回退/重试；fr-sandbox 行新增 kebab-case 键 `backend: local|ssh`（默认 local）并只在 ssh 时经 `sandbox-ssh` 转发 CONFINE（DESCRIBE 仍本地面）。
- [REQ-FR-SSH-5] fr-subprocess-ssh MUST 是 dougong 插件（插件名/schema 键 `fr-subprocess-ssh`，provide `subprocess-ssh`，inject `ssh`，配置空对象；setup grant `shell` 调 `subprocess-ssh`）：服务方法 0 describe/1 spawn/2 read/3 wait/4 terminate/5 resolveExecutable/6 write/7 closeStdin/8 waitOutput/9 dispose/10 hostExit 与 terminal 段 100 environment/101 spawn/102 write/103 resize/104 inspect/105 activity/106 signal/107 terminate/108 done/109 read；spawn 按 fr WireSpawnSpec 形（stdio stdin ignore/data/stream、stdout/stderr inherit|collect{max_bytes,spill}、env map null tombstone、grace_ms）转 helper dsh spawn schema，准备/连接/启动失败释放 forwarding token；collect 通道以 snapshot RPC 更新带 base/total 的本地镜像，拒绝非法坐标 `SSH helper returned invalid collected output coordinates` 与回退 `SSH helper rewound collected output`，done 缺失/多余 collected 报 `SSH helper returned mismatched output collection modes`，read 保留绝对字节偏移与 UTF-8 替换解码，wait 超时切片、waitOutput 有界等增长、terminate 幂等且完成后不重复发送、dispose 释放 token、hostExit 尽力终止全部；stdin 流在 spawn 返回后经通道排队写入并关闭、非流 handle 写入拒绝 `subprocess handle has no streamed stdin`；terminal 方法覆盖 spawn 参数校验/PTY 输出保留 4MiB 尾/写入/调整/查询/信号/终止/结果等待/读取；resolveExecutable 透传 SUBPROCESS_EXECUTABLE_NOT_FOUND 码；fr-shell 行新增 kebab-case 键 `execution-backend: local|ssh`（默认 local），ssh 时 subprocess 服务 1–10 转发 `subprocess-ssh`，bash/pwsh SandboxExecutor 经 ManagedProcess/OutputSource 与远程 spawn 镜像执行（保留命令/超时/取消/沙箱分类语义），连接丢失/清理失败 fail-closed 而非静默重试。
- [REQ-FR-SSH-6] 装配、schema、目录与文档 MUST：fr-wire `services` 增 `ssh`/`fs_ssh`/`subprocess_ssh`/`sandbox_ssh` 服务名与方法常量，fr-schema 增 `fr-ssh` 完整行（launch union 与全部约束/默认值）、三提供者空对象行，并为 `fr-tools-builtin` 增 `fs-backend: local|ssh`、`fr-shell` 增 `execution-backend: local|ssh`、`fr-sandbox` 增 `backend: local|ssh`（默认均 local）；fr-tools-builtin 的 FsDomain 经 `RemoteFs` trait + WireRemoteFs 接入 `fs-ssh`（远端起 `processPathFromHostPath` 返回 null，fs 面 1016 mkdir 纳入 dispatch 与 describe），fr-shell 增 `ShellService::new_with_remote` 与 `remote.rs` 镜像，fr-sandbox 经 `sandbox-ssh` 转发 CONFINE；五入口 shipped 默认 bundle 不加载 SSH 行（经部署补丁插入并按 grant 目标已提交顺序摆放）；fr-ssh/helper/三提供者 crate 以 `plugin` feature 隔离 DSO 导出符号以便单进程多 rlib 链接；PRD 19.2 条 141 登记全部结构偏差（流认证替代 TLS-PSK、无 fd7 control、同步 spawn 语义、内部 provider 服务面、fr 本地 helper 实现与无嵌入 PTC、并发简化；fr-shell 终端后端已于 2026-12-19 决策 145 切换，见 REQ-FR-SSH-7）；工具/配置目录与各 crate AGENTS 卡随生成器与切片更新。
- [REQ-FR-SSH-7] SSH 远端终端后端 MUST（PRD 19.2 条 141(g)/145，2026-12-19）：fr-shell 在 `execution-backend: ssh` 且 terminal-backend 挂载时注册 `RemoteTerminalBackend`（实现 TerminalBackend）经 `subprocess-ssh` terminal 方法 100–109 驱动远端 PTY；`LocalPtySession` 经 `TerminalSessionHandle` 统一本地 `TerminalHandle` 与 `RemoteTerminalHandle`（pid/take_reader/write/resize/inspect_foreground/signal_foreground/terminate/terminate_for_host_exit/done/wait_termination）；spawn 用 `confined_argv`+`child_environment` 形成远端 argv/env/rows/cols/grace_ms，`terminal_spawn` 返回 handle/pid，复用 `startup_session`（bash initialize / pwsh bootstrap），close 走 `terminal_terminate` 与终止结果；远端 handle monitor 轮询 `terminal_done`/`terminal_read` 供 reader/pump，写入/调整/inspect/signal 透传对应方法（inspect 解析 camelCase `processGroupId`/`inputWaiting`）；覆盖 terminal_* 工具、persistent bash/pwsh 与 TUI /terminal。
## Scenarios
Rule: REQ-FR-SSH-1 — 连接、协议与流认证

场景: 配置校验与默认值
  假设 最小合法 ssh 配置与各类非法 host/哈希/路径/上下界值
  当 解析 Config
  那么 合法值落入默认 request-timeout-ms=30000、max-frame-bytes=64MiB、max-pending=128、lease-ms=30000，非法值全部拒绝

场景: node-script bootstrap 配对
  假设 node-script launch 只给 bootstrap-path、同时给路径与哈希、相对 node 或未知键
  当 解析 Config
  那么 缺配对与未知键拒绝并提示 paired/字段名，成对合法值与哈希通过

场景: 远端 launch 与 master argv 引用
  假设 node-script 路径含空格与单引号
  当 构造 launch 命令与 ssh master argv
  那么 路径逐字单引号转义且 argv 含 BatchMode/StrictHostKeyChecking/ForwardAgent/ClearAllForwardings 与末尾 launch 命令

场景: capability 流水线认证
  假设 服务端监听并以 capability A 握手，客户端分别以错误 capability 与 A 连接
  当 执行双方握手与加密回声
  那么 错误 capability 失败后合法连接仍成功、双向记录加密往返一致

场景: 原始未认证字节拒绝
  假设 客户端向数据 socket 发送 forged JSON 请求帧后关闭
  当 服务端执行 capability 握手
  那么 握手拒绝且不会把原始字节当作 helper RPC 处理

场景: 协议帧往返
  假设 客户端与服务端 RpcPeer 带 echo/fail handler
  当 发送 request 帧并接收 result/error 帧
  那么 正常载荷往返、远程错误保留 code 与 message

场景: 非法帧长与断开关闭待决调用
  假设 对端写入零长度帧头，或在对端干净 EOF 后再次请求
  当 客户端 peer 读取帧与发起新调用
  那么 首次以 invalid frame length 关闭、EOF 以 disconnected/outcome 文案关闭且后续调用立即失败

场景: ssh 插件描述符
  假设 静态 DESCRIPTOR
  当 解析 JSON
  那么 插件名 fr-ssh、provide 仅 ssh、inject 空

Rule: REQ-FR-SSH-2 — helper 可执行体与本地操作

场景: helper 直连握手与 PTC 形状
  假设 以真实 fr-ssh-helper 可执行体直连并传入匹配的 helper-hash 与 workspace
  当 连接完成 hello 校验并调用 ptcLaunch 与未知操作
  那么 hello kind=executable/protocol=2、workspace 规范化、ptcLaunch 为 embedded，未知操作拒绝 Unknown SSH helper operation

场景: 远程文件操作与策略围栏
  假设 helper 已握手且工作区可写
  当 通过 fr-fs-ssh 执行 resolve/write/read/range/edit/list/stream/mkdir 与陈旧版本/read-only 写入
  那么 写编辑返回版本与 before/after、reads/range/stream 精确、陈旧与 read-only 分别带 FS_STALE_VERSION/FS_SANDBOX_DENIED 码、mkdir 创建目录

场景: 远程进程收集与流式 stdin
  假设 通过 fr-subprocess-ssh 启动 printf 普通进程、cat 流式 stdin 进程与 sleep 长进程
  当 读取 stdout/stderr、写入关闭 stdin、解析 sh、终止 sleep
  那么 collect 输出与退出码精确、stdin 回声完整、resolveExecutable 返回 sh 路径且缺失命令报 SUBPROCESS_EXECUTABLE_NOT_FOUND、terminate 使 sleep 结算

场景: 远端终端环境与 PTY
  假设 通过 fr-subprocess-ssh 查询 terminal.environment 并尝试分配 PTY shell
  当 查询环境、调整尺寸、写入 exit 命令并等待结果（若宿主禁止 openpty 则按权限拒绝跳过 PTY 细节）
  那么 environment.platform=posix，PTY 可用时 exit_code=0 且输出含命令回显

场景: 远程 sandbox 查询
  假设 通过 fr-sandbox-ssh 对 danger-full-access 与 read-only policy 请求 confine
  当 helper 调用本地沙箱 provider
  那么 danger-full-access 报 does not need，read-only 返回合法 argv/enforcement/runner_failure_rules 或不可用错误

Rule: REQ-FR-SSH-3 — fs-ssh 提供者插件

场景: fs-ssh 插件描述符
  假设 静态 fr-fs-ssh DESCRIPTOR
  当 解析 JSON
  那么 插件名 fr-fs-ssh、provide fs-ssh、inject ssh

Rule: REQ-FR-SSH-4 — sandbox-ssh 提供者插件

场景: sandbox-ssh 插件描述符
  假设 静态 fr-sandbox-ssh DESCRIPTOR
  当 解析 JSON
  那么 插件名 fr-sandbox-ssh、provide sandbox-ssh、inject ssh

Rule: REQ-FR-SSH-5 — subprocess-ssh 提供者插件

场景: subprocess-ssh 插件描述符
  假设 静态 fr-subprocess-ssh DESCRIPTOR
  当 解析 JSON
  那么 插件名 fr-subprocess-ssh、provide subprocess-ssh、inject ssh

Rule: REQ-FR-SSH-7 — 远端终端后端

场景: execution-backend ssh 驱动远端 PTY
  假设 fake subprocess-ssh 应答 terminal_spawn(handle,pid=4242)/read(提示符)/inspect(processGroupId=4242)/write/resize/signal/terminate/done；DangerPolicy
  当 fr-shell RemoteTerminalBackend spawn 后 write_input、signal SIGINT、read 与 close
  那么 spawn 载荷 argv=[/bin/bash,...]/cwd/terminal_type=dumb/env 含 FR_SESSION_ID 与 FR_PTY_SESSION_ID；写入与信号各命中 terminal_write/terminal_signal；读回提示符；close 命中 terminal_terminate 并完成

## Dependencies

- REQ-FR-CONFIG
- REQ-FR-SANDBOX
- REQ-FR-BUILTIN-TOOLS
- REQ-FR-QUALITY

## Source Trace

- doc/prd.md 19.2 条 134、141、145
- dsh packages/ssh/{ssh,fs-ssh,sandbox-ssh,subprocess-ssh,ssh-helper-runtime}/src/*.ts 与 docs/subsystems/ssh.md
- fr carrier extensions: crates/fr-wire/src/services.rs、crates/fr-schema/src/registry.rs、crates/fr-tools-builtin/src/{fs_domain,plugin_shell}.rs、crates/fr-shell/src/{executors,remote,service,plugin_shell}.rs、crates/fr-sandbox/src/plugin_shell.rs
- confidence: high（行为与错误文案对齐；结构性偏差登记 19.2 条 141）

## Open Questions

None.
<!-- /agent-spec:requirement -->
