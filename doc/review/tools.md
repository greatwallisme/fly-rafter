# 工具子系统代码质量审核（fr-tools / fr-tools-builtin）

- 审核对象：`crates/fr-tools`（约 9 300 行：`service.rs` 2328 / `service_tests.rs` 1725 / `registry.rs` 1564 / `json_schema.rs` 1308 / `pipeline_tests.rs` 1231 / `schema.rs` 845 / 其余）、`crates/fr-tools-builtin`（约 68 000 行：`plugin_shell.rs` 6135 / `schema.rs` 2971 / `session_query.rs` 2604 / `search_tools.rs` 2300 / `service.rs` 2194 / `web_tools.rs` 2000 / `tools.rs` 1931 / `skill_filesystem.rs` 1823 / `catalog_gen.rs` 1777 / 其余）
- 审核方式：**内联单遍**（无 subagent，理由同 M06-M08）+ 对位 dsh 逐条比对（`~/project/reference/cordis/deepseek-harness/packages/core/tools/src/{index,json-schema,ptc}.ts`、`packages/fs/fs-sandbox/src/{containment,index}.ts`、`packages/fs/fs-observation-policy/src/index.ts`、`packages/shell/tool-{bash,pwsh}-persistent/src/index.ts`、`packages/web/web-fetch-http/src/{policy,network}.ts`、`packages/schedule/schedule/src/domain.ts`）+ 跨 crate 调用链（`fr-net/src/pinned.rs`、`fr-sandbox/src/{roots,policy,path_boundary}.rs`、`fr-shell/src/subprocess.rs`、`fr-agent-loop/src/tools_client.rs`、`fr-guard-{timeout,repeat-reminder}`）+ 两个可执行探针（`/tmp/fr-review/m09/fence_root{,_impact}.rs`）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍；规模 77k 行，按风险聚焦：`fr-tools` 全部核心面 + `fr-tools-builtin` 的 fs/terminal/search/web/schedule/shell 六个高风险域；未逐行通读 `skill_*`、`goal_*`、`session_query*` 的全部实现，已在覆盖声明中注明）
- 结论：**P0 为 0，P1 一条，P2 三条，P3 三条**

  这是目前审核过的模块里移植保真度最高的一批。`json_schema.rs` 与 dsh `json-schema.ts` 的强制子集逐条一致（含 `additionalProperties` 布尔门、`oneOf` 兄弟关键字互斥、诊断文本逐字）；`registry.rs` 的五阶段管线与 dsh `ToolRuntime` 的 `prepare/dispatch/finalize/finish` 四段切分同构，连 `PostResult`/`FinalResult` 的「是否需要 post-execute」二分都保住了；`fr-net/src/pinned.rs` 的 SSRF 防护是完整实现而非占位——`is_public_ip_address` 覆盖 ipaddr.js 2.2.0 的 `SpecialRanges` 全集（IPv4 19 段、IPv6 22 段）、`resolve_public_addresses` 一次解析全量校验、NAT64 前缀发现（RFC 7050 `ipv4only.arpa` + RFC 6052 六种前缀长度）、`PinnedResolver` 只服务已验证地址集；`quote_for_bash`/`quote_for_pwsh`/`wrap_command` 与 dsh 逐字一致；`head_text` 正确切在 UTF-8 边界；`web_fetch_http` 的重定向做同源限制并重新校验，不是绕过门。

  唯一 P1 是 `fence.rs` 的 root 前缀拼接缺陷（已探针实证），性质是 **fail-closed 误拒**而非逃逸。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | `fr-tools` 的四层（`schema` DSL → `json_schema` 执法 → `registry` 管线 → `service` wire 面）职责不重叠；`fr-tools-builtin` 按域切分（fs / search / web / terminal / schedule / skill / goal / session-query），每个域的 `*_tools.rs`（工具体）+ `*_domain.rs`（状态）+ `*_core.rs`（纯逻辑）三层结构一致。`fence.rs`/`observation.rs` 作为「唯一策略执法点」的定位有注释明示且被实际遵守 |
| 2 错误处理与鲁棒性 | 4 | `RegistryError` 四臂、`ChannelError` 五臂、`WebError` 的 `WEB_*` 码族都清晰；`endpoint_denial`/`endpoint_error_result` 把跨插件监听器失败统一折成 fail-closed 的 deny/error 而非 panic；`try_save_formatted_result` 的三条 warn 臂（无 owner / 无后端 / 存储拒绝）都保持「搜索成功不因 spill 不可用而变成错误」。扣分于 P1-1 的误拒 |
| 3 并发与资源 | 4 | `registry.rs` 的 `catch_unwind` 用在四处正确位置（guard、body、render、projector），且 `Mutex` 中毒用 `recover()` 重新接管而非 unwrap；`spawn_dispatch` 的 worker 入 `self.workers` 并在 teardown join；`settles` 队列按 agent 过滤（Q8A）防止跨会话消费。扣分于 P2-1（`in_flight` 只在 finalize/finish 清除，见下） |
| 4 协议/序列化正确性 | 4 | `json_schema.rs` 用显式帧栈（`ValueFrame`）而非递归，深度有界；`check_value` 的 `oneOf` 分支计数、`additionalProperties: false` 的尾违规、`required` 的缺失诊断都与 dsh 一致；`validate_fetch_url` 用 `encode_utf16().count()` 计 URL 长度（JS `.length` 语义），是本仓 UTF-16 判断的正确应用 |
| 5 API 与类型建模 | 4 | `ScheduledPreparation`/`ScheduledDispatch` 的三臂二分精确表达「是否还需 post-execute」；`ToolExecuteOutcome::Canonical/Authored` 把 dsh 的 `WeakMap` 身份标记映射到类型；`PreToolDecision`/`PostToolDecision` 的臂与 dsh 联合类型一一对应 |
| 6 可测试性 | 4 | `service_tests.rs` 1725 行 + `pipeline_tests.rs` 1231 行覆盖五阶段管线的每条臂（含「vetoed chain 不跑剩余监听器」的负断言）；`json_schema.rs` 的诊断文本逐字钉住；`verify.rs` 用 `FR_DSH_SOURCE` 冻结目录常量与 dsh 源的一致性——这是本仓最强的一类测试（生成物防漂移） |
| 7 文档与一致性 | 4 | 每个模块头都标注 dsh 对位文件与行为差异的裁决依据（如 `registry.rs` 说明「dsh 的 async waterfall → fr 的同步 per-call stage 模型」，`fence.rs` 说明「policy check in trusted code, NOT a kernel boundary」）；`fr-net/pinned.rs` 的 `is_public` 注释明确「ipaddr.js 2.2.0 SpecialRanges verbatim」。扣分于 P1-1 的 `is_path_under` 注释说「lexical fast path handles normal canonical spellings」，没提 root 特例 |

---

## 问题清单

### P1

1. **`is_path_under` 的 root 前缀拼接在 `workspace_root == "/"` 时永远不匹配，导致 workspace-write 模式误拒合法写入（已探针实证）** — `crates/fr-tools-builtin/src/fence.rs:32-37`

   ```rust
   pub fn is_path_under(path: &str, root: &str) -> bool {
       if path == root {
           return true;
       }
       let root_prefix = format!("{root}/");
       path.starts_with(&root_prefix)
   }
   ```

   root 为 `/` 时 `root_prefix` 变成 `"//"`，于是 `/home/u/ws/file.txt` 与 `"//"` 不匹配。dsh 的 `isLexicallyUnder`（`packages/fs/fs-sandbox/src/containment.ts:26-31`）显式处理了这一点：

   ```ts
   const prefix = comparableRoot.endsWith(sep) ? comparableRoot : comparableRoot + sep
   ```

   探针 `/tmp/fr-review/m09/fence_root.rs` 实测五个用例，只有 `path=/tmp/x root=/` 一档分歧（fr=false、dsh=true）；其余四档一致。

   可达性与影响面：`workspace_root` 来自 session 的 cwd（`fr-sandbox/src/policy.rs:31-38` 只要求绝对路径，不排除 `/`），经 `writable_roots`（`fr-sandbox/src/roots.rs:47-60`）展开成 `[workspace_root, "/tmp", tempdir]`。探针 `/tmp/fr-review/m09/fence_root_impact.rs` 用 root=`/` 实测：`/home/u/ws/file.txt` 与 `/srv/data/file.txt` 在 fr 全被拒（`fr_allows=false`），而 dsh 允许（`dsh_allows=true`）；`/tmp/scratch.txt` 两边都允许（因为 `/tmp` 是独立 root）。

   **性质是 fail-closed 误拒，不是安全逃逸**——这一点必须在定级时说清楚：`is_path_under` 的语义方向是「允许」，误判为 false 只会多拒，不会多放。所以它不是 P0。但后果仍然真实：agent 在 `cwd=/` 的会话里 workspace-write 模式下无法写 `/home`、`/srv` 等任何非 `/tmp` 路径，write/edit 工具全部报 `cannot write "...": file access denied under workspace-write mode`，而模型无法从这个错误推断出「其实是 root 拼写问题」。

   修法与 dsh 一致：`let prefix = if root.ends_with('/') { root.to_owned() } else { format!("{root}/") };`。

### P2

2. **`serve_prepare` 把执行记录插入 `in_flight`，但 `prepare` 返回 `PostResult`/`FinalResult` 时该记录只在 finalize/finish 才移除；调用方若直接消费内联结果，记录泄漏** — `crates/fr-tools/src/service.rs:1769-1779`

   ```rust
   let preparation = self.registry.prepare_scheduled(&call.into_input());
   let (wired, token, exec) = match preparation { /* 三臂都取 exec.token */ };
   self.in_flight.lock().expect("in-flight lock").insert(token, exec);
   encode(&wired)
   ```

   `in_flight` 的移除点只有两处：`METHOD_FINALIZE` 与 `METHOD_FINISH`（都经 `take_in_flight`，`:1597`/`:1603`）。

   查过 `fr-agent-loop/src/tools_client.rs` 的 `prepare` 消费面：它把 `PostResult`/`FinalResult` 臂的 `result` 与 `token` 一起返回给 `group_fill`，后者在 `ToolPrepared::PostResult`/`FinalResult` 分支里**不再调用 dispatch**，而是把结果放进 slot 等 `group_commit_ready` → `tools.finalize`/`tools.finish`。所以正常路径下记录一定会被移除。

   但 `registry.execute`（`METHOD_EXECUTE` 的同步面，`:1609-1612`）走的是 `prepare_scheduled` → `dispatch_scheduled` → `finalize_scheduled`/`finish` 的完整链路，`finish` 里 `recover(&self.state).executions.remove(&exec.token)` 移除的是**registry 自己的** `state.executions`，与 service 的 `in_flight` 是两张不同的表——`METHOD_EXECUTE` 从不写 `in_flight`，所以也不泄漏。

   结论：**当前装配下不泄漏**，但这条不变量依赖「prepare 的每个 token 最终都会被 finalize 或 finish 消费」这一跨 crate 契约，而它没有任何类型或测试强制。若将来有调用方在 `PostResult` 臂直接采用内联结果（像 dsh 的 `execute` 复合那样），记录就会永久驻留。记录在案，建议在 `serve_prepare` 的注释里写明这条契约，或让 `PostResult`/`FinalResult` 臂不插入 `in_flight`（它们不需要 dispatch）。

3. **`run_maintenance` 之外的 `METHOD_LOAD_ALL` 在 storage 服务上对 `hasGlobal: false` 的域整条返回 `missing-key`，但该路径目前无生产调用方** — `crates/fr-storage/src/service.rs:185-190`（M05 已记为 P1-2）

   M05 记这条时的判断是「fr 两个真实域（schedule、session_projcache）都是 `hasGlobal:false`，所以 `load_all` 对它们整条失败」。本轮复核补充了关键事实：**`METHOD_LOAD_ALL` 在全仓没有任何生产调用方**（`rg 'METHOD_LOAD_ALL|"load_all"' crates/` 除 `fr-wire` 的常量定义与 `fr-storage` 自身外无命中），`fr-tools-builtin::open_schedule_domain`（`plugin_shell.rs:2753-2800`）走的是 `METHOD_OPEN`（其 reply 自带 `/records/tasks`），不是 `load_all`。

   所以这条的实际严重度应从 P1 下调：它是**可达性为零的 API 缺陷**（服务面承诺了「读全量快照」，但对 `hasGlobal:false` 的域无法兑现），而不是运行时会踩到的 bug。修法仍是让 `load_all` 对无 global slot 的域返回 `global: null` 而不是整条报错（`domain.global_get()` 的 `require_global_slot` 是那个 `missing-key` 的来源）。

4. **`fr-tools-builtin` 的 setup 里 30 个工具的注册顺序与 `catalog_gen.rs` 的常量表之间存在隐式耦合，漂移只由 `verify.rs` 的冻结测试捕获** — `crates/fr-tools-builtin/src/plugin_shell.rs`（注册序列）vs `crates/fr-tools-builtin/src/catalog_gen.rs`（生成物）。这不是缺陷而是设计：`verify.rs:23` 的 `generated_catalog_matches_the_dsh_sources` 在 `FR_DSH_SOURCE` 缺席时按设计失败（`panic!("set FR_DSH_SOURCE ...")`），带环境变量则 409/409 全绿（本轮实测）。记录是因为它解释了为什么 `cargo test -p fr-tools-builtin` 裸跑会看到 1 failed——**这是既定设计，不是回归**，与 CLAUDE.md 的「`FR_DSH_SOURCE` 为硬依赖」一致。

### P3

5. **`time_parts` 的 `i8::try_from(...).unwrap_or(0)` 分支不可达，但写法读起来像「静默降级」** — `crates/fr-tools-builtin/src/schedule/occurrences.rs:542-556`。`local_clock_time_regex`（`domain.rs:191`）已把输入限定为 `^(?:[01]\d|2[0-3]):[0-5]\d:[0-5]\d(?:\.\d{1,3})?$`，所以 hour ≤ 23、minute/second ≤ 59、millis ≤ 999，`u8 → i8` 永不失败。dsh 用 `Temporal.PlainTime`（结构化类型），没有这层字符串解析。建议把 `unwrap_or(0)` 换成 `expect("the local clock grammar bounds every field")`，让不可达性由代码表达而非靠读者推断。

6. **`InMemoryExecution::run` 在 `owner` 为 `None` 时先 `push` 进 `kernels` 再 `retain` 移除，两次持锁** — `crates/fr-ptc/src/kernels.rs:1587-1603`（M08 已记为 P3-10，本轮未复核该 crate，仅保留原记录）。

7. **`search_core.rs` 的 `preview_line` 在截断时追加 `" (line truncated)"`，但该后缀本身不计入 `max_bytes`** — `crates/fr-tools-builtin/src/search_core.rs:486-492`。`head_text` 严格按 `max_bytes` 截，`preview_line` 再加 18 字节后缀，于是实际输出可以超过调用方声明的预算。查 dsh 的 `previewLine` 对位：`packages/fs/tool-grep` 用同一形状（先 `head` 再加标记），所以这是**忠实移植**。记录是因为它意味着「`max_bytes` 是软上限」，若上游有按该值分配缓冲的消费者会踩到。

---

## 审核方法说明

- **本轮未派 finder，采用内联单遍。** 依据：`doc/review/` 与 `findings.md` 记载的连续三批 finder（M03 leader 130 次工具调用未交付、M04 核心 97 轮未交付、M05 两路 62/99 轮未交付）都违反了「以一次 `report_findings` 终止」的 harness 契约；code-review 技能对此的既定补救是 inline single pass。本轮据此执行，7 角度全部走完。
- **规模与覆盖声明（必须如实记录）**：两个 crate 合计约 77 000 行，本轮**未**逐行通读全部文件。覆盖策略是按风险聚焦：
  - `fr-tools` **全覆盖**：`registry.rs`（管线四阶段、guard、listener 链、`catch_unwind` 四处）、`json_schema.rs`（子集执法与显式帧栈）、`service.rs`（wire 面全部方法臂、`in_flight` 生命周期、`spawn_dispatch`/`drain_settles`、`mount_*` 的跨插件桥）、`signal.rs`（经 `abort_caller`/`abort_state` 间接读）、`schema.rs`（经 `json_schema` 测试面间接读）。
  - `fr-tools-builtin` **按风险域覆盖**：`fence.rs`（全文 102 行）、`observation.rs`（全文 216 行）、`fsio.rs` 的 `resolve_local_target`、`search_core.rs` 的截断与 `head_text`、`web_fetch_http.rs` 的 `validate_fetch_url`/`parse_fetch_url`/`follow_redirect`/`classify_content_type`、`persistent.rs` 的三个 quote/wrap 函数、`tools.rs` 的 `build_request`/`quote`、`terminal_tools.rs` 的函数面、`schedule/occurrences.rs` 的时间解析与 `latest_due_occurrence`、`schedule/domain.rs` 的 `local_clock_time` 正则与 `parse_daily_input`、`plugin_shell.rs` 的 `teardown`/`open_schedule_domain`/`on_post_execute` 注册面。
  - **未逐行通读**：`skill_*`（约 5 000 行）、`goal_*`（约 3 100 行）、`session_query*`（约 4 300 行）、`job_tools.rs`/`sre_tools.rs`/`wsd_tools.rs`/`plugin_manager_tools.rs`（约 4 000 行）、`catalog_gen.rs`（生成物，由 `verify.rs` 冻结）。这些面建议留待后续切片或专项审核。
- **P1-1 用两个探针定案**：`/tmp/fr-review/m09/fence_root.rs` 复刻 fr 与 dsh 的 `is_path_under`/`isLexicallyUnder` 两个函数，五档用例中 `root=/` 那一档分歧；`/tmp/fr-review/m09/fence_root_impact.rs` 用 `writable_roots` 的实际三元组（`[workspace_root, "/tmp", tempdir]`）验证后果方向是**误拒**（`fr_allows=false` 而 `dsh_allows=true`），据此把它定为 P1 而非 P0。
- **主动撤回的两条误判（重要，记录以免后人重复）**：
  - **`prepare_scheduled` 缺少 dsh `prepareExecution` 的 `catch`**：初读时认为 fr 少了 dsh `index.ts:1511-1544` 的 `try/catch`（把阶段异常转成 `final-result`），会因监听器 panic 而崩。核实后驳回：跨插件的 pre-execute 监听器全部经 `mount_pre_execute`（`service.rs:1053-1093`），端点失败走 `endpoint_denial` 折成 `Deny`，从不 panic；本地 Rust 监听器只有 `fr-guard-*` 的测试替身，而生产装配里 `fr-guard-timeout` 注册的是 **Execute** 阶段的远程端点（`plugin_shell.rs:156-163` 的 `try_new` 用 `link.require("tools", 1, ...)` 注册 `WireStage::Execute`），同样走 `mount_execute` 的端点容错。所以 fr 的 `prepare_scheduled` 不需要 catch，这是正确的结构差异。
  - **`web_fetch` 不做私网地址拦截（SSRF）**：初读 `parse_fetch_url`（`web_fetch_http.rs:134-152`）只看到 scheme + 凭据两道检查，判定为 SSRF 缺口。核实后驳回：私网拦截不在 `policy` 层而在 `fr-net/src/pinned.rs`，`web_fetch_http.rs:20-22` 明确 `use fr_net::pinned::{is_non_public_ip_literal, resolve_public_addresses, ...}`，`request_once`（`:415`）先 `(self.resolve_addresses)(host)` 再 `UreqFetch::pinned_with_read_window(addresses, ...)`。`pinned.rs` 的实现覆盖 ipaddr.js 2.2.0 的 `SpecialRanges` 全集 + NAT64 六种前缀 + `PinnedResolver` 只服务已验证集合。**这是完整实现，不是缺口。**
- **明确未报的候选**（复核后驳回）：
  - `json_schema.rs` 的 `additionalProperties` 默认值：dsh 与 fr 都只在显式 `false` 时拒绝未声明键，未声明时允许——一致。
  - `head_text` 的 UTF-8 边界：`while boundary > 0 && !text.is_char_boundary(boundary) { boundary -= 1 }` 正确，不会切坏多字节字符。
  - `quote_for_bash` 用 `$'...'` 而非单引号：与 dsh 逐字一致（`tool-bash-persistent/src/index.ts:74-80`），`$'...'` 是 bash 的 ANSI-C 引用，`\\`/`\'`/`\r`/`\n` 四条替换覆盖了所有需要转义的字符。
  - `fr-shell` 的 argv 构造：`prepare_command`（`subprocess.rs:919-956`）把 `spec.argv` 直接喂给 `std::process::Command::new(&program).args(&spec.argv[1..])`，**没有 shell 拼接**，注入面为零；命令字符串的解释发生在 `bash -c`（`service.rs:1831-1839` 构造 `["bash", "-c", command]`），与 dsh 一致。
  - `search` 的符号链接处理：fr 调用外部 `rg`（`search_core.rs:288` 的 `run_ripgrep`），目录遍历与链接语义由 ripgrep 决定，与 dsh 的 `tool-grep` 一致（dsh 也是 spawn rg）。
  - `time_parts` 的 `unwrap_or(0)`：正则已限定取值范围，分支不可达。**已修（2026-11-20 Phase 16）**：改 expect 形态并在 `# Panics` 写明「stored grammar 是唯一生产者」，钉测断言截断串必须 panic（不是静默归零）。
- 生产树未改：`crates/` 无改动（`git status --porcelain crates/` 为空）；探针只在 `/tmp/fr-review/m09/`。
- 两 crate 的 `cargo build` 与 `cargo clippy --all-targets -D warnings` 均 EXIT=0（`/tmp/fr-review/m09/clippy.log`）；`cargo test -p fr-tools -p fr-tools-builtin` 在裸环境下为 101 + 408 passed / 1 failed，失败项是 `verify::generated_catalog_matches_the_dsh_sources` 的 `FR_DSH_SOURCE` 缺失（按设计）；带 `FR_DSH_SOURCE` 复跑为 **409 passed / 0 failed**（`/tmp/fr-review/m09/tests_with_source.log`）。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

1 条未修项全部处置完毕（Phase 0 盘点前已有 2 条修完、4 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P3-5 time_parts 的 i8::try_from(...).unwrap_or(0) 不可达分支读起来像静默降级 | 已修（Phase 16） | `time_parts_reads_the_stored_grammar_and_refuses_its_absence` |

<!-- review-status:end -->
