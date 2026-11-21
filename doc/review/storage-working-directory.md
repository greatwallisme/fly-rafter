# 存储与工作目录子系统代码质量审核（fr-storage / fr-working-directory）

- 审核对象：`crates/fr-storage`（3784 行：`unit.rs` 949 / `domain.rs` 911 / `service.rs` 538 / `facility.rs` 511 / `format.rs` 300 / `plugin_shell.rs` 299 / `atomic.rs` 126 / `error.rs` 85 / `tests/residue.rs` 32）、`crates/fr-working-directory`（2155 行：`core.rs` 1039 / `plugin_shell.rs` 713 / `outbound.rs` 318 / `wire.rs` 19 / `export.rs` 26）
- 审核方式：源码全量阅读 + 对位 dsh 源码逐条比对（`~/project/reference/cordis/deepseek-harness`：`packages/storage/storage-domain/src/{domain,index,spec}.ts`、`packages/storage/storage-json/src/{format,atomic,single-unit,per-record-unit}.ts`、`packages/session/working-directory/src/index.ts`、`packages/fs/fs-local/src/fsio.ts`、`packages/llm/llm/src/message.ts`）+ 可执行探针
  - `atomic.rs` 的 `libc::open` 非 NUL 终止探针（`/tmp/fr-review/m05/nulprobe{,3,4}.rs`）：24 个合法目录名里 3 个 `open` 失败（ENOENT），证明 C 侧越界读
  - `lexical_resolve` 的 POSIX 反斜杠探针（`/tmp/fr-review/m05/bkslash.rs`）：`/tmp/.../a\b`（合法 POSIX 目录名）被解析成 `a/b`，目标不存在
  - `fr-storage` 真实 `StorageDomainService` 集成探针（临时测试，已删除）：`METHOD_LOAD_ALL` 对 `hasGlobal:false` 的域返回 `missing-key`；未 settle 的 prepared open 使同名重开永久 `already-open`
- 审核日期：2026-11-16
- 强度：`high`（7 角度 + 2 finder + 内联验证）
- 结论：**P0 一条，P1 四条，P2 五条，P3 二条**

  子系统骨架质量高：`fr-storage` 的写链（后端持久化先于内存变更、失败回滚、worker join）、原子发布（temp→fsync→rename→父目录 fsync）、单开强制与两阶段 open 的骨架，以及 `fr-working-directory` 的 dsh 移植（fold 内核、ensure/set/commit、notice 对、per-session 串行）都与 dsh 逐条对齐，端口化（`SessionLog`/`AgentInject`/`DirectoryLeg`）的切分也干净。

  问题集中在四类：**(1)** `atomic.rs` 的目录 fsync 把 `as_encoded_bytes()` 直接当 C 字符串传给 `libc::open`——`OsStr` 的字节视图没有 NUL 终止，C 侧会继续读下去，**目录 fsync 在部分路径上静默失活**（已实证）；**(2)** 两阶段 open 的 `PreparedDomain` 没有 `Drop`，消费方一旦漏掉 commit/refuse（或 require 失败），域名 reservation + `pending` 条目永久泄漏，同名重开与同进程再激活都撞 `already-open`（已实证）；**(3)** `METHOD_LOAD_ALL` 无条件 `global_get()`，对声明 `hasGlobal:false` 的域整条读取失败（fr 当前两个真实域都是 `hasGlobal:false`，已实证）；**(4)** `fr-system-prompt` 的 owner 键控释放只覆盖 section，不覆盖 context——四个注册 context 的插件（sandbox/approval/working-directory/subagent）都没注册对应 watch，同进程重激活会撞 duplicate-name 而拒绝激活。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | 两 crate 边界清楚：`fr-storage` 只有 facility/domain/unit/atomic/format/service 六面，`fr-working-directory` 用三个 trait 端口把日志、注入、目录腿与 dsh 的 in-process 依赖隔开；跨插件一律走 `require`，无共享内存偷渡；`LocalDirectoryLeg` 为何不走 `'fs'` 服务的注释解释到位（线程守卫重入/跨线程死锁） |
| 2 错误处理与鲁棒性 | 2 | 写链失败回滚、单条 per-record 坏文件不 brick 整个 unit 都做对了；扣分于 `atomic.rs` 的 C 字符串越界让目录 fsync 静默失活（探针 3/24 失败）、`PreparedDomain` 无 `Drop` 导致 reservation 泄漏、`load_all` 对无 global 域整条失败、context 注册的 owner 释放缺口 |
| 3 并发与资源 | 3 | 每域单 worker + FIFO 链 + `disposing`/`closed` 两级闸 + close 幂等 + teardown join 整体正确；扣分于 `gates: HashMap` 永不收缩（dsh 用以 Session 为键的 `WeakMap`，会话结束即回收），长驻 ACP 多会话会单调增长；`width` 只按 key 分配 |
| 4 协议/序列化正确性 | 4 | `single` 布局的 header/version/tables 三处校验与 dsh `format.ts` 对齐（含「tables 必须是对象否则下一次 publish 覆盖掉看不见的记录」这条注释）；`per-record` 的 `SAFE_KEY_RE`、accepted-stamps、foreign-doc-reads-as-absent 与 dsh 逐条对应；`unit_name_ok` 与 `UNIT_NAME_RE` 一致 |
| 5 API 与类型建模 | 3 | 服务面 12 方法 + 两阶段 open 的 wire 契约清晰，`fr_wire::services::storage_domain` 单一来源；扣分于 `load_all` 的契约与「有/无 global 两种域」不自洽，且 `KvTable` 缺 dsh 的 `update`（原子读改写），让消费方只能 read-modify-put |
| 6 可测试性 | 3 | 单测密度高（facility 的两阶段/拒绝/close_all、domain 的 FIFO/删除/幂等、unit 的两种布局与坏文件、wd 的 fold/ensure 恢复/set/notice 变体）；但 `load_all` 无任何测试（三处引用全在 dispatch/describe）、`PreparedDomain` 泄漏路径无测试、`atomic.rs` 的目录 fsync 无测试——本清单的 P0/P1 全部落在这些空白上 |
| 7 文档与一致性 | 3 | crate 契约卡与实现基本一致，dsh 出处引用准确；扣分于 `atomic.rs` 注释断言「父目录 fsync 已做」而实际会静默跳过，`fr-working-directory` 的 `default-directory` 在 fr-schema 里声明为可选字符串、`setup` 校验后从不读取（`plugin_shell.rs:13` 只说「无 dylib 运行时通道」，与 schema 声明的配置面脱节） |

---

## 问题清单

### P0

1. **目录 fsync 把非 NUL 终止的 `OsStr` 字节传给 `libc::open`（已实证静默失活）** — `crates/fr-storage/src/atomic.rs:74`

   ```rust
   let fd = unsafe { libc::open(path.as_os_str().as_encoded_bytes().as_ptr().cast(), flags) };
   ```

   `OsStr::as_encoded_bytes()` 的契约是「自同步编码、无终止符」——返回切片不带 `\0`，而 `libc::open` 要求 C 字符串，会一直读到第一个 0 字节。C 侧看到的路径因此取决于切片之后那块内存的内容。

   探针（`/tmp/fr-review/m05/nulprobe4.rs`，用与生产代码逐字相同的表达式）：

   ```
   name_len=24 -> open FAILED errno=No such file or directory
   name_len=40 -> open FAILED errno=No such file or directory
   name_len=41 -> open FAILED errno=No such file or directory
   failures 3/24 (a failure means the dir fsync is silently skipped)
   ```

   `fd < 0` 后函数注释「Some filesystems refuse directory fsync」直接 `return`，把「路径根本没打开」误判成「文件系统不支持」。后果：这条路径上 rename 留下的目录项没有真落盘，崩溃后可能丢文件——正是 `write_atomic` 声称提供、且 `fr-storage` 契约卡列为不变量的那条保证（「temp → fsync → rename → fsync 父目录」）。触发概率随路径长度/分配器状态变化（24 个里 3 个），不是理论边角。

   修法：`std::fs::File::open(directory)` 后 `sync_all()`（标准库保证 C 字符串正确），或 `CString::new(path.as_os_str().as_bytes())` 显式失败。同时补一条能变红的测试：建一个目录、`write_atomic` 后断言目录项可读，并单独钉 `fsync_directory` 不吞错。

### P1

2. **`PreparedDomain` 没有 `Drop`：漏掉 commit/refuse 的 prepared open 永久占住域名（已实证）** — `crates/fr-storage/src/facility.rs:114`

   > **已修（2026-11-19 review-leftover-remediation Phase 4）**：`PreparedDomain.unit` 改 `Option<JsonUnit>` 并实现 `Drop`（未消费即摘 pending、释放 reservation、关 unit）；`commit`/`refuse` 先消费再清理；`close_all` 锁外 drain pending。钉测 ×2，变异校验红→绿。

   `prepare` 在 reservation 之外还往 `pending` 塞一份 `PreparedDomain`（`facility.rs:113-117`）；`PreparedDomain` 既无 `Drop`，`release` 也只清 `reserved`、不清 `pending`。所以只要消费方拿到快照后没走 `METHOD_COMMIT`/`METHOD_REFUSE`（require 失败、进程内 panic、调用方提前返回），该域名的 `reserved` + `pending` 条目就永久留在 facility 里。

   真实 `StorageDomainService` 探针（临时测试，已删除）：

   ```
   retry after a lost commit                      => Err("already-open: domain 'schedule' is already open")
   prepare after close of a prepared-only name    => Err("already-open: domain 'schedule' is already open")
   ```

   第二条尤其要紧：即使真的发了一次关闭（`METHOD_CLOSE` 对未 settled 的域名本身也会 `not open`，因为 `domains` 里没有它），名字依然不放。这直接复现 M04 那类「同进程再激活撞 already-open」的形状，只是位置换到了 storage：`fr-tools-builtin` 的 `open_schedule_domain`（`plugin_shell.rs:2753`）在 `require(METHOD_OPEN)` 成功后若后续 `require` 失败或 `setup` 返回 `None`，`watch` 机制只释放 system-prompt/projections/tools 的注册，不释放 storage 的 prepared open。

   修法：`PreparedDomain` 实现 `Drop`（未提交则 `unit.close()` + 释放 reservation + 从 `pending` 摘除），或让 `prepare` 不把 `PreparedDomain` 常驻在 facility、改为一次性交接。

3. **`METHOD_LOAD_ALL` 对 `hasGlobal:false` 的域整条失败（已实证）** — `crates/fr-storage/src/service.rs:185`

   ```rust
   fn load_all(&self, request: &Value) -> Result<Value, String> {
       let domain = self.open_domain(request)?;
       let tables = domain_snapshot(&domain)?;
       let global = domain.global_get().map_err(|error| error.to_string())?;   // 无 global 即整条 Err
       Ok(json!({ "tables": tables, "global": global }))
   }
   ```

   `Domain::global_get`（`domain.rs:520`）先 `require_global_slot()`，无 global 槽返回 `MissingKey`。探针（真实 `StorageDomainService`）：

   ```
   LOAD_ALL on hasGlobal:false => Err("missing-key: domain 'schedule' declares no global")
   ```

   `fr` 当前的两个真实域都声明 `hasGlobal:false`（`fr-tools-builtin/src/plugin_shell.rs:2758` 与 `fr-session-projection-cache/src/plugin_shell.rs:301`），所以这条「读取整个域」的方法对任何现存域都不可用。今天没有生产调用者（`METHOD_LOAD_ALL` 只在 `fr-wire` 与 `fr-storage` 自身出现），因此尚未造成现网事故，但它把 `docs`/契约里宣称的「reads the validated full snapshot」变成一句假话，且任何按文档接入的消费方第一次调用就会失败。

   修法：`hasGlobal` 为假时返回 `"global": null`（`global_get` 的 `MissingKey` 与「读到空」区分开），或对 `global_get` 的 `MissingKey` 做特殊处理。

4. **`fr-system-prompt` 的 owner 键控释放漏掉 context：重激活必撞 duplicate-name** — `crates/fr-system-prompt/src/service.rs:375`（`owners` 只存 section）、`crates/fr-system-prompt/src/registry.rs:511`（context 重复即拒绝）

   > **已修（2026-11-19 review-leftover-remediation Phase 4）**：`owners` 记录带 `OwnedKind` 判别（context/section），`register_context` 成功即按 `caller_activation()` 记账，release/forget/prune 按 kind 分派；fr-sandbox / fr-approval / fr-working-directory / fr-subagent 四消费方均在 context 注册后补 `watch(system-prompt, METHOD_RELEASE_BY_OWNER)`。钉测 ×4 + wiring/outbound 钉测 ×6，变异校验红→绿。

   `owners: HashMap<u64, Vec<(String, Option<String>)>>` 只在 `register_section_call`（`service.rs:554-576`）里写入；`METHOD_REGISTER_CONTEXT` 走 `register_call`（`service.rs:467`），注册后**不做任何 owner 记账**。`release_by_owner_call`（`service.rs:581`）因此只 `unregister_section_scoped`，context 不动。

   而四个插件注册 context：`fr-sandbox`（`plugin_shell.rs:244`）、`fr-approval`（`plugin_shell.rs:306`）、`fr-working-directory`（`outbound.rs:260` → `plugin_shell.rs:234`）、`fr-subagent`（`outbound.rs:530`，两个 context）。这四个 crate **全都没有注册 system-prompt 的 `watch`**（`rg '\.watch\('` 对四 crate 均无命中），所以 kernel teardown 根本不会投递 `RELEASE_BY_OWNER` 给它们，即便投递也清不掉 context。

   后果：`Registry::register_context` 在重名时返回 `"prompt context \"...\" is already registered"`（`registry.rs:518-523`），而各插件的 `setup` 对注册失败一律 fail-closed（`working-directory/src/plugin_shell.rs:234-237`、`subagent/src/outbound.rs:447`）。因此同一进程里任一上述插件被拆掉再激活（或 realm 子/父共享一个 system-prompt 服务），第二次激活必被拒。这正是 Phase 39 对 storage 域修掉的形状（`task_plan.md:425`「同进程再激活可重开」），在 prompt context 这一面尚未补上。

   修法：`register_call` 在 context 注册成功后同样按 `caller_activation()` 记账（与 section 的 `(name, session_id)` 形状并列，context 无 session 维度就存 `None`），`release_by_owner_call` 同时清 context；四个消费方补 `host.watch(system-prompt, METHOD_RELEASE_BY_OWNER)`（`fr-tools-builtin` 的 `watch_release_targets` 是现成判例）。

### P2

5. **`WorkingDirectories::get` 每次都全量读日志** — `crates/fr-working-directory/src/core.rs:408`

   > **已修（Phase 12）**：审核提议的 `stateOf` 在本插件上会自环——本插件注册的是 fold 型投影，无 cell 时 relay 回调本激活的 fold 端点，同线程重入 = `STATUS_REENTRANCY`（fr-sandbox 已有「never a reentrant stateOf」判例）。改用等价修法：`SessionLog::read_from(id, from)` 让 owner 只读自己水位之后的日志尾，`SessionSlot` 记 `folded` 水位；首次读全量、其后只读增量。钉测 `committed_read_walks_the_tail_only`（断言 reads == [0,2,2]），变异（`from` 恒 0）即红。

   `get` → `fold_self`（`core.rs:561`）→ `self.log.read(agent)`，即一次跨插件 `SESSION_READ` 返回该会话**全部**事件（`fr-session/src/service.rs:823-831` 的 `events: slice` 是 `from..to` 默认全量），再在本地 `fold` 一遍。而 `get` 的文档明写「without filesystem I/O」——只是没有文件系统 I/O，仍是整份日志的网络/序列化开销。调用面很宽：`ensure` 内部、`set` 内部、`commit` 内部、`context_text`、以及 `fr-tools-builtin` 的 fs/search/skill/terminal/persistent 各工具每次 `working_directory_ensure`。

   dsh 的 `get` 是 `this.ctx.sessionProjections.stateOf(session, 'workingDirectory')`——纯内存 O(1)。后果：长会话里每个文件系统工具都按日志长度线性放大延迟与内存。

   修法：`get` 走 `session-projections` 的 `METHOD_STATE_OF`（该投影已注册，`outbound.rs:301`），只在 cold/hydrate 时读日志。

6. **`lexical_resolve` 在 POSIX 上按 `\\` 切分，合法目录名被改写（已实证）** — `crates/fr-working-directory/src/core.rs:202`、`:213`

   > **已修（Phase 12）**：`is_separator` 按 `cfg!(windows)` 选集合（unix 只认 `/`），`lexical_resolve`/`has_parent_segment`/`basename_of`/`dirname_of` 四处对称改动。钉测 `a_backslash_is_an_ordinary_name_byte_on_unix` 用**生产** `LocalDirectoryLeg`（不是 std-fs 替身，替身绕过 lexical 代数会让变异不红），变异（`is_separator` 收回反斜杠）即红。

   `joined.split(['/', '\\'])` 与 `has_parent_segment`（`:240`）、`basename_of`（`:271`）、`dirname_of`（`:280`）一律把反斜杠当分隔符。POSIX 上反斜杠是普通文件名字节。探针（`/tmp/fr-review/m05/bkslash.rs`）：

   ```
   real target      = /tmp/fr-bslash-probe/a\b
   fr resolves to   = /tmp/fr-bslash-probe/a/b
   real target exists = true
   resolved exists    = false
   => DIVERGES: a legal POSIX directory is unreachable / mis-targeted
   ```

   dsh 用 Node `path.resolve`/`basename`/`dirname`，POSIX 分支只认 `/`（Windows 才认两种）。后果：工作目录名含反斜杠时 `set`/`ensure` 解析到不存在的路径并拒绝（`working-directory: directory does not exist`），即便目录真实存在。`lexical_resolve` 自己的注释写「a leading `..` … matching Node」，但这个双分隔符行为不 match Node。

   修法：按 `cfg!(windows)` 选分隔符集合，或在 unix 上只用 `/`。

7. **`gates` 表永不收缩：每会话一条 `Arc<Mutex<()>>` 常驻** — `crates/fr-working-directory/src/core.rs:364`、`:432`、`:481`

   > **已修（Phase 12）**：`gates` 与 P2-5 的水位合并为 `sessions: Mutex<HashMap<String, Arc<Mutex<SessionSlot>>>>`；descriptor 新增 `session/disposed` 监听（`EV_SESSION_DISPOSED=1`），`forget_session` 摘除条目，表的规模由活跃会话数界定。钉测 `forget_session_drops_the_entry` + `session_disposed_forgets_the_entry`（经真实 `on_event` 走一遍），变异（`forget_session` 空实现）双红。

   dsh 的 `pending` 是以 `Session` 为键的 `WeakMap`（`index.ts:71`），会话对象被回收时条目随之消失。fr 用 `Mutex<HashMap<String, Arc<Mutex<()>>>>`，`ensure`/`set`/`commit` 只 `.entry(agent).or_default()`，**从不 remove**。长驻 ACP 进程跑成百上千个会话后，这张表单调增长。

   另外 `get`（`core.rs:408`）不取 gate，所以 `set` 与并发的 `get`/`context_text` 之间没有串行保证；dsh 的 `get` 也是纯读、但读的是投影状态因此不存在「读到 commit 前/后」的窗口差异。fr 的 `get` 读日志，窗口内可能观察到 `append` 之后、`inject` 之前的中间态。

   修法：会话结束（`session/disposed`）时摘除 gate 条目；`get` 若保留日志读，应说明其非串行语义或改为投影读。

8. **`create_dir_all` 后无条件 `set_permissions(0700)`，且 `set_permissions` 跟随符号链接** — `crates/fr-storage/src/unit.rs:577-581`

   > **已修（Phase 12）**：改 `create_dir_all_owner_only`——`DirBuilder` + `DirBuilderExt::mode(0o700)`，模式交给 `mkdir` 自身一步生效，删除后置 chmod；`EEXIST` 容忍双 racer。钉测 `per_record_tables_are_created_owner_only`（对真实 `put_record` 建出的两层目录查 0700），变异（删 mode）即红。

   ```rust
   std::fs::create_dir_all(parent)...?;
   let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
   ```

   `create_dir_all` 用默认权限（`0777 & ~umask`）建每个缺失层级，随后才收紧——umask 为 0 的共享根上，`<root>/<name>/<table>` 在建与 chmod 之间对同机其他用户可读。更糟的是 `set_permissions` 会穿过一个被换成的符号链接作用到链接目标。dsh 用 `mkdir(dir, { recursive: true, mode: 0o700 })`（`per-record-unit.ts` 的 `writeDocument`），把模式交给 mkdir 原子生效。与 M04 的 `create_dir_all_mode` 是同一族缺陷（`fr-session/src/persist/io.rs`）。

   修法：`DirBuilder::new().recursive(true).mode(0o700)`，或建完用 `symlink_metadata` 拒绝被替换的链接。

9. **`atomic.rs` 的 `set_owner_only` 在开放窗口内是 0600 之前的一瞬** — `crates/fr-storage/src/atomic.rs:41-47`

   > **已修（Phase 12）**：改 `create_owner_only`——`OpenOptionsExt::mode(0o600)` 在 `open` 同一系统调用里定模式（dsh `open(tmp,'wx',0o600)` 对位），删除后置 `set_owner_only`。钉测 `the_atomic_temp_file_is_created_owner_only`（驱动真实 `write_atomic`，断言发布文件 0600），变异（删 mode）即红。

   temp 文件用 `create_new(true)` 默认权限打开（`0666 & ~umask`），随后 `set_owner_only` 才收紧到 0600。umask 为 0 时，写入与 chmod 之间其他用户可读该 temp 文件；`write_atomic` 的注释写「The dsh temp file opens with mode 0o600」，但 dsh 是 `open(tmp, 'wx', 0o600)` 一步到位。

   修法：`OpenOptionsExt::mode(0o600)`。

### P3

10. **`fr-storage` 的 `teardown` 静默吞掉 `close_all` 失败** — `crates/fr-storage/src/plugin_shell.rs:284`：`let _ = state.facility.close_all();`。`close_all` 只在锁毒化时失败，但那时整个 store 的域名都不释放且无诊断。

   > **已修（Phase 12）**：抽出 `close_facility(facility, warn)`，teardown 传入 stderr 接收端，写一行 `fr: storage: teardown: {error}`（fr-session 同形）。接收端做成注入参数，钉测无需重定向进程 stderr：`a_teardown_close_failure_reaches_the_warning_sink`（毒化 domains 锁→close_all 报错→sink 收 1 行）+ `a_clean_teardown_reports_nothing`；变异（回 `let _ =`）即红。

11. **`fr-working-directory` 的 `default-directory` 声明了却从不读取** — `crates/fr-schema/src/registry.rs:744-749` 声明可选字符串键，`crates/fr-working-directory/src/plugin_shell.rs:197-201` 只做校验、`:238` 恒取 `std::env::current_dir()`。`manifest.rs:89` 传 `config: {}`，所以默认部署下无害；但用户若经 `fr.patch.yml` 为该行设 `default-directory`，schema 接受、运行期静默忽略，且 dsh 对相对路径会抛（fr 不校验绝对性）。要么接线，要么从 schema 移除该键并在契约卡写明。

   > **已修（Phase 12）**：选「接线」。`setup` 从 config row 读 `default-directory`，`default_directory_from`（新纯函数）实现 dsh `config.defaultDirectory ?? process.cwd()`；相对路径在 setup 即 fail-closed 拒绝（dsh 构造器 `isAbsolute` 检查，`index.ts:78`）。钉测 `default_directory_reads_the_row_then_the_launch_directory`；变异（忽略 row）即红。

---

## 审核方法说明

- 派了两个 finder（A=fr-storage，B=fr-working-directory）。**两者都未按协议交付**：A 在 62 轮 / 67 次工具调用后停止，B 在 99 轮 / 122 次工具调用后停止，都没有调用 `report_findings`（A 的推理文本里出现了「consolidate the findings」但随后继续开探针）。按 `findings.md` 2026-11-16 记录的纪律（schema 失败/finder 未交付不等于没产出，先扫 transcript），我从 `.shadow/sessions/<id>/subagents/*.jsonl` 取了它们的最后一段分析：
  - A 独立得出了与主审一致的第一条（`atomic.rs:74` 的非 NUL 终止，其探针结论与我的 `/tmp/fr-review/m05/nulprobe4.rs` 同源）。
  - B 独立得出了 `default-directory` 声明而不读（本清单第 11 条），并复核了 `fold_from` 的 seq 过滤与 seed 语义（结论：与 dsh 一致，不报）。
  - 两个 finder 的其余候选（`put_record` 回滚、`fold_from` 的 `from_seq=-1`、`inheritedEventCount` 忽略）经本轮逐条复核后**驳回**：单写者由 `disposing` 闸与每域单 worker 保证；`fold_from` 的 `seq <= from` 跳过语义与 dsh `restore` 一致；`workingDirectory` 的 `init` 本来就不消费 `inheritedEventCount`。
- 主审独立通读两个 crate 的全部源码，并对四条结论做了可执行验证（`atomic.rs` 的 NUL 探针、`lexical_resolve` 的反斜杠探针、`StorageDomainService` 的 `load_all`/prepared-open 泄漏探针）。`PreparedDomain` 泄漏与 `load_all` 的 `MissingKey` 是用真实 `StorageDomainService` 跑出来的，不是静态推断。
- 生产树未改：临时集成测试 `crates/fr-storage/tests/m05_probe.rs` 验证后删除，`git status --porcelain crates/` 为空。探针源码留在 `/tmp/fr-review/m05/`。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

9 条未修项全部处置完毕（Phase 0 盘点前已有 2 条修完、0 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P1-2 PreparedDomain 没有 Drop：漏掉 commit/refuse 的 prepared open 永久占住域名 | 已修（Phase 4） | `a_never_taken_prepared_open_releases_the_name_on_drop`、`an_unconsumed_prepared_open_releases_the_name_on_drop` |
| P1-4 fr-system-prompt 的 owner 键控释放漏掉 context | 已修（Phase 4） | `release_by_owner_also_releases_the_owners_contexts` |
| P2-5 WorkingDirectories::get 每次都全量读日志 | 已修（Phase 12） | `committed_read_walks_the_tail_only` |
| P2-6 lexical_resolve 在 POSIX 上按反斜杠切分 | 已修（Phase 12） | `a_backslash_is_an_ordinary_name_byte_on_unix` |
| P2-7 gates 表永不收缩：每会话一条 Arc<Mutex<()>> 常驻 | 已修（Phase 12） | `session_disposed_forgets_the_entry` |
| P2-8 create_dir_all 后无条件 set_permissions(0700) 且跟随符号链接 | 已修（Phase 12） | `create_dir_all_owner_only` |
| P2-9 atomic.rs 的 set_owner_only 在开放窗口内是 0600 之前的一瞬 | 已修（Phase 12） | `the_atomic_temp_file_is_created_owner_only` |
| P3-10 fr-storage 的 teardown 静默吞掉 close_all 失败 | 已修（Phase 12） | `a_teardown_close_failure_reaches_the_warning_sink` |
| P3-11 fr-working-directory 的 default-directory 声明了却从不读取 | 已修（Phase 12） | `default_directory_reads_the_row_then_the_launch_directory` |

<!-- review-status:end -->
