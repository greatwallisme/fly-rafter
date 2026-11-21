# 配置子系统代码质量审核（fr-config）

- 审核对象：`crates/fr-config`（6532 行：`stack.rs` 1509 / `patch.rs` 1129 / `env.rs` 1250 / `cond.rs` 627 / `dump.rs` 1810 / `source.rs` 124 / `error.rs` 44 / `lib.rs` 39）
- 审核方式：源码全量阅读 + **实证探针**（`join_lexical` 复刻跑、`set_var` panic 复现、`serde_json::From<f64>` 源码核对、`!!js` 嵌套深度端到端）；探针文件在 `/tmp/fr-review/m02/`，未触碰生产文件
- 审核日期：2026-11-15
- 强度：`high`（7 角度 + 2 finder + 内联验证 + sweep）
- 结论：**P0 为 1，P1 8 项，P2 5 项**。分层语义、`.env` 方言、`!!js` 结构感知解析三块骨架扎实，且 `cond.rs` 严格不做任意 JS 求值是正确裁决。问题集中在四处：(1) `join_lexical` 的 `..` 无根底线，把「锚定到补丁目录」反转成「相对 CWD」；(2) 三处用户输入能直接把进程打崩（`set_var` 空键/NUL、`!!js` 深嵌套栈溢出、`.env` 非 UTF-8 整层静默丢弃）；(3) `compose` 的 warnings 在 boot 路径被丢弃，用户补丁静默失效；(4) `cond.rs` 的 `==` 与惰性语义两处偏离 JS，且 `disabled` 键根本不走 `!!js`。

> **修复状态（2026-11-19 收口）**：P0（`join_lexical` 越根）已修（Phase 1）；**P1 八条已全部修复**（Phase 15，
> 每条带会变红的钉测 + 变异校验）。其中 P1-4（`disabled` 不接受 `!!js`）是合约与实现不一致，
> 按项目纪律修码：`patch.rs` 的 `disabled` 现先走 `convert_config` 再 `as_bool`。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件模型 | 4 | 纯 rlib 支撑件定位正确；`dump` 与 boot 共用 `apply_entry_patches`/`join_lexical`（同一路径，这一点做对了）；`builtin` 源从不产出 |
| 2 错误处理与鲁棒性 | 1 | 三条用户输入可直接崩溃/静默丢数据；`compose` warnings 在 boot 路径丢弃；`.env` 非 UTF-8 整层静默跳过 |
| 3 并发与资源 | 2 | `cond.rs` 递归下降无深度上限，深嵌套 `!!js` 直接栈溢出 abort |
| 4 语义正确性（vs dsh） | 2 | `==` 实现成 `===`；`??`/三元求值两侧；`resolve_home_from` 用 `absolute` 而非 `resolve`（不折叠 `..`）；`.env` 首错变量名顺序与 node 的 `std::map` 排序不同 |
| 5 API 与类型建模 | 3 | `PatchLine`/`FlatRow`/`EnvLayer` 形状清晰；但 `disabled` 字段绕开 `convert_config`，是「同一语义两条路径」的根源 |
| 6 可测试性 | 3 | 单测密度高（`cond.rs`/`env.rs` 都带 dsh 对照用例）；但 `join_lexical` 越根、`set_var` 空键、深嵌套均无测试 |
| 7 文档与一致性 | 3 | 模块文档与 dsh 行号引用精确；`env.rs:161` 的「file-order parity」注释与 node 行为相反，`join_lexical` 的「same shape as path.resolve」注释与实现不符 |

---

## 问题清单 · fr-config

### P0

1. **`join_lexical` 的 `..` 无根底线：锚定路径越根后退化为相对 CWD** — `crates/fr-config/src/stack.rs:297-308`

   ```rust
   for component in rel.components() {
       match component {
           std::path::Component::CurDir => {}
           std::path::Component::ParentDir => { parts.pop(); }   // 没有根底线
           other => parts.push(other.as_os_str().to_owned()),
       }
   }
   ```

   `parts.pop()` 在 `parts` 已空时静默返回 `None`，后续组件继续 `push`，最终 `collect()` 出一个**相对**路径。

   实证（复刻实现逐字符对照源码）：

   ```
   base=/tmp/p rel=../../../../../../../../srv/evil.so -> "srv/evil.so"   absolute=false
   base=/tmp/p rel=../../lib/x.so                      -> "/lib/x.so"      absolute=true
   base=/tmp/p rel=../x.so                             -> "/tmp/x.so"      absolute=true
   ```

   dsh 的 `path.resolve` 在根处封顶，同一输入得 `/srv/evil.so`。对照行为：**插件名越根越多次后，loader 看到的是相对字面量，按进程 CWD 解析**——「锚定到补丁文件所在目录」这条 PRD 6.2 契约被完整反转成「由启动目录决定加载哪个 .so」。

   可达性：`anchor_insert_names`（`:270-288`）只在名字以 `./` 或 `../` 开头时调用，用户写多深的 `../` 由自己决定；`dump.rs` 的 `anchor_insert_names_raw` 走同一 helper，因此 dump 与 boot 会一致地给出错误答案（一致性是好的，答案是错的）。

   建议：`parts` 里保留根组件（`Component::RootDir` / `Prefix`）并禁止 pop 越过它；即 `ParentDir` 分支先判「是否已到根」。同时补一条越根钉测，断言输出仍为绝对路径。

### P1

2. **`.env` 的空键与 NUL 值能直接 panic 启动路径** — `crates/fr-config/src/env.rs:180`（解析）+ `crates/fr/src/main.rs:242`（`set_var`）

   `parse_env_entries` 在 `content.is_empty() || content.starts_with('\n')` 时**先 push 再 continue**（`:179-181`），空键检查 `if key.is_empty() { continue; }` 在 `:184-186`，位于那条 `continue` 之后——覆盖不到这一分支。

   实证：

   ```
   input "=\n"  -> parsed entry: ("", "")   empty_key=true
   set_var("", "")  -> panicked: Invalid argument (os error 22)
   set_var("A", "va\0lue") -> panicked: file name contained an unexpected NUL byte
   ```

   `ProcessSink::set` 直接 `unsafe { std::env::set_var(name, value) }`（`crates/fr/src/main.rs:242`），没有校验。**一份随仓库分发的 `.env` 就能让 `fr` 在启动期 panic**。node 侧 `process.env[""] = ""` 是静默容忍的，所以这不是「对齐 dsh」，是 fr 独有的崩溃面。

   建议：解析期拒绝空键（或按 node 语义静默丢弃）；`set` 前校验 `name` 非空、`name`/`value` 不含 NUL，违规时按 fail-closed 报 `EnvBootstrap` 风格的可读错误而不是 panic。

3. **深嵌套 `!!js` 表达式栈溢出 abort，绕过全部 fail-closed 诊断** — `crates/fr-config/src/cond.rs:194`

   `parse_operand` 遇到 `(` 递归调用 `parse_ternary`（`:193-199`），无深度或 token 上限。finder 端到端实测：1000 层返回干净的 `unbalanced '('` 错误，20000 层打印 `thread 'main' has overflowed its stack / fatal runtime error: stack overflow` 并 SIGABRT。

   后果不止「少一条错误提示」：栈溢出是 abort，**没有任何 `Error::PatchLine` 诊断，没有退出码 1**，stderr 只有 Rust 运行时的一行。PRD 的 fail-closed 承诺在这里完全失效。

   建议：给解析器加显式深度计数（如 64 层即报 `expression nesting too deep`），或把递归改成显式栈。加一条「深嵌套返回 Err 而非 abort」的钉测。

4. **`disabled` 键不接受 `!!js`，而契约场景明确要求它接受** — `crates/fr-config/src/patch.rs:136-141`

   ```rust
   "disabled" => {
       let flag = item.as_bool()
           .ok_or_else(|| fail("disabled must be a boolean".to_owned()))?;
   ```

   `convert_config`（`:46-98`）只作用于 `config` 键。而 `specs/generated/task-req-fr-config-requirement.spec.md` 的 `profile_context_boolean_with_negation` 场景要求的正是 `disabled: !!js "!profile-context"`，dsh 的 base bundle 对 `bash-sandbox`/`tool-bash` 也用这个形状。

   两个 finder 独立实测：该行被拒为 `invalid patch row 1: disabled must be a boolean`。**契约声明的能力无法通过真实补丁文件表达**，整份文档被 fail-closed 拒绝（方向安全，但功能缺失）。

   建议：`disabled` 走 `convert_config` 后再 `as_bool`；非布尔结果报错。这样 `!!js` 与字面量两条路径统一。

5. **`==` 被实现成 `===`，JS 松比较语义丢失** — `crates/fr-config/src/cond.rs:181-188`

   ```rust
   if self.eat("===") { ... strict_eq(&lhs, &rhs) }
   if self.eat("==")  { ... strict_eq(&lhs, &rhs) }   // 完全相同
   ```

   模块文档说「Precedence matches JS (dsh `!!js` expressions run under real JS)」，但 JS 的 `==` 与 `===` 在跨类型时不同。最实际的失败：**环境变量永远是字符串**，`env.FR_PORT == 8080` 在 JS 里是 `"8080" == 8080` → `true`，在 fr 里是 `false`，且**没有任何诊断**——配置悄悄走了 false 分支。

   建议：要么实现真正的松比较（`"8080" == 8080`、`null == undefined`、`false == 0`），要么在文档里声明「`==` 与 `===` 同义」并对 `==` 加一条 lint 级警告。当前「声称对齐 JS 但实现不等价」是最坏的中间态。

6. **`??` 与三元求值两侧，JS 的惰性求值丢失** — `crates/fr-config/src/cond.rs:171`（`??`）、`:143-155`（三元）

   `parse_coalesce` 无条件先算 `rhs`（`:174`），三元先算两个分支（`:151`、`:155`）。JS 里 `a ?? f()` 在 `a` 非空时不求 `f()`；三元同理。

   实测影响：`env.FR_X ?? jsonParse(env.FR_BAD)` 在 `FR_X` 已设置、`FR_BAD` 不是合法 JSON 时，fr 返回 `Err` 并**拒绝整份文档**；dsh 下这是完全合法且成功的表达式。`platform === 'linux' ? '/usr/bin' : jsonParse(env.FR_X)` 在 linux 上同理。

   由于求值器是纯函数且无副作用，「两侧都求值」只影响**错误传播**，不影响结果值。但错误传播正是 fail-closed 的全部意义所在：不该失败的地方失败了。

   建议：`??` 在 `lhs != Null` 时跳过 `rhs` 求值；三元只求被选中的分支。这需要把 `parse_*` 从「立即求值」改成「解析 + 惰性求值」，或至少对 `??`/三元做一次 lookahead 短路。

7. **`resolve_home_from` 用 `std::path::absolute` 而非 `resolve`：`..` 不折叠，home 身份判等失效** — `crates/fr-config/src/env.rs:594`

   ```rust
   std::path::absolute(&expand_home_path(&selected)?)
   ```

   `std::path::absolute` 在 Rust 文档里明确「does not resolve `..` and does not touch the filesystem」。dsh 的 `resolveDshHome` → `path.resolve` 会折叠 `..`。

   两个后果，finder 各自实测：

   - `load_layered_env_into`（`:543-547`）用 `cwd == home` 决定是否跳过 home 层；`FR_HOME=/home/u/.fly-rafter/x/..` 且 cwd=`/home/u/.fly-rafter` 时判等失败，**home `.env` 被读两次**。
   - `read_env_layer`（`:279`）用 `dir == home` 决定 `HTTPS_PROXY` 等 home 层豁免；同一输入下豁免失效，home `.env` 里的 `HTTPS_PROXY` 触发 `EnvBootstrap`，**启动失败**。

   建议：改用「`absolute` + 词法折叠 `..`」的组合（与第 1 条修好后的 `join_lexical` 共用），或直接 `std::fs::canonicalize` 的失败回退到词法折叠。

8. **`compose` 的 warnings 在 boot 路径被整段丢弃** — `crates/fr-config/src/patch.rs:431` → `crates/fr/src/assembly.rs:252-253`

   ```rust
   let composed = compose(&outcome.layers);
   let mut rows = composed.rows;      // composed.warnings 直接丢弃
   ```

   `compose` 文档（`:436-438`）承诺「unmatched or mismatched overrides warn and skip」。dump 路径（`dump.rs:144-147`、`:227-243`）确实把 warnings 收集并输出；boot 路径没有。

  用户后果：在 `<home>/fr.patch.yml` 里写 `- id: llm-primry`（打错一个字），boot 静默使用未打补丁的默认值，stderr 一个字都没有。用户会认为补丁已生效。

   建议：`assembly.rs` 把 `composed.warnings` 与既有的 `warn_startup` 汇合输出。

9. **`.env` 含任何非 UTF-8 字节时整层静默丢弃** — `crates/fr-config/src/env.rs:268`

   `std::fs::read_to_string` 遇非 UTF-8 返回 `InvalidData`，落到 `Err(err) => { warn(...); return Ok(None); }`——整层被当成「文件不可读」跳过。

   dsh 用 node 的 `readFileSync(path,'utf8')`，非法字节替换为 U+FFFD 后**正常解析**。finder 实测：`/tmp/fh/.env` 含 `API_KEY=secret-value` 与一条 Latin-1 注释 `# café`，node 产出 `{"API_KEY":"secret-value"}`，fr 产出空层。

   用户后果：`fr` 读取不到 API key，下游凭证/模型路径失败，而 stderr 只有一行与「文件不存在」无法区分的 warn。

   注意：CLAUDE.md 把「`.env` 读错误跳层继续」列为**已声明例外**——本项不是该例外。读错误（EACCES/ENOENT）跳层是裁决；**编码问题不是读错误**，它是一层可解析内容的丢失。

   建议：用 `read` 拿字节后 `String::from_utf8_lossy`，与 node 的替换语义一致。

### P2

10. `crates/fr-config/src/dump.rs:297` — `lines.push(format!("# == {label}"))` 不转义，label 是原始路径。路径含换行时，dump 文本会多出一行看起来像真实 YAML 行的内容，破坏「dump 输出可再解析回同一装配」的不变量。实际可达性低（需要路径含 `\n`，Linux 允许但罕见）。建议对 label 做换行剥离或 `#` 前缀续行。

   > **已修（Phase 9）** label 在进注释前 `replace('\n', "\\n")` 转义（显示文本语义）；钉测 `dump_label_newline_is_escaped_not_injected`（注释单行 + dump 可再解析），变异删转义→红。

11. `crates/fr-config/src/env.rs:281` — bootstrap 违规诊断报的变量名取**文件顺序**首个，而 node 的 `util.parseEnv` 内部是 `std::map`（按名排序），所以 `VISUAL=vim` + `PATH=/evil` 时 node 报 `PATH`、fr 报 `VISUAL`。错误文案因此与 dsh 不一致。同一函数的 `:161` 注释还写着「file-order parity」，与事实相反。建议按名字排序后再挑首个，并修正注释。

   > **已修（Phase 9）** 违规循环改排序迭代（offenders 收集后 `sort_unstable`），拒绝文案报排序首个；注释与钉测同步改写（`bootstrap_refusal_names_the_sorted_first_offender` 报 `BASH_FUNC_*`，`bootstrap_violation_names_first_in_sorted_order` 两序均报 `PATH`），变异回退文件序→红。node 行为已实测确认（`util.parseEnv('VISUAL=vim\nPATH=/evil')` 迭代 PATH 先）。

12. `crates/fr-config/src/patch.rs:474-490` — `profile.yml` 的 `bundles` 列表不查重。写 `bundles: [tui, tui]` 会加载两次同一个 bundle，产出重复 id，最终由 `dougong_loader::Config::parse` 报 `invalid_config: duplicate plugin name "llm-primary"`。finder 用真实二进制复现：错误信息里**不含 profile 名、不含 profile.yml 路径、不含 id 来源**，运维无从回溯。建议在 `read_profile_manifest` 去重或报 `Error::Profile("<path>: duplicate bundle <name>")`。

   > **已修（Phase 9）** `read_profile_manifest` 查重：重复即 `Error::Profile("<profile.yml 路径>: duplicate bundle \"<name>\" in bundles")`（路径+名字都在）；钉测并入 `manifest_schema_is_strict`，变异删查重→红。

13. `crates/fr-config/src/env.rs:294-303` — `Error::EnvBootstrap` 的文本已经自带 `{bin}: ` 前缀（镜像 dsh 的 thrown line），而 `crates/fr/src/main.rs:186` 又 `eprintln!("fr: {error}")`，实际打印出 `fr: fr: .../.env sets "PATH"...`。finder 用真实二进制复现。`:416` 处的另一条 `eprintln!("{error}")` 没有前缀——同一文件两种约定。建议统一：由调用方加前缀，或由错误类型加。

   > **已修（Phase 9，按「调用方统一」方向）** `run_boot_invocation` 的 Err 臂改 `eprintln!("{error}")`（与 `run_dump` 同一约定：错误自带前缀，调用方不再加）；注释写明两处约定一致。

14. `crates/fr-config/src/patch.rs:74-76` — `serde_json::to_value(serde_yaml_ng::Number)` 对 `.nan`/`.inf`/`-.inf` 产出 `Value::Null`（`serde_json` 的 `From<f64>` 就是 `Number::from_f64(f).map_or(Value::Null, Value::Number)`，已核对 `serde_json-1.0.154` 源码 `src/value/from.rs:59-61`）。因此 `config:\n  timeout-ms: .inf` 变成一个合法的 `null`，插件按「未设置」启动，而编译期零失败。这是 fail-closed 的反面：**畸形数值被静默降级成合法值**。建议对非有限浮点在 `convert_config` 直接报错。

   > **已修（Phase 9，按建议直接报错）** `convert_config` 的 Number 臂检测「serde_json 归 null 而 YAML 侧非 null」即报 `<whereami>: non-finite number <值> has no JSON form; use a finite value`；钉测三拼写（.inf/-.inf/.nan）拒绝 + 有限数照常转换，变异删检测→红。

## 值得记录的驳回项

- 未出现需要驳回的 finder 候选；18 条候选全部经源码复核保留（其中 2 条在 P2 降级说明：第 10 条可达性低、第 14 条属「语义完整性问题」而非可达缺陷）。
- 两个 finder 独立命中了同三条（`join_lexical` 越根、`disabled` 拒绝 `!!js`、`profile.yml` 重复 bundle），交叉验证强度高。

## 未覆盖项

- `dump.rs`（1810 行）只审了 `flush_group`、`apply_entry_patches` 的 warning 路径与 `anchor_insert_names_raw` 的共用点；该文件的主体是 dump 文本的逐行重排与 `!!js` 标签去/回填，未逐行与 dsh 的 dump 输出对拍（属 binding-audit 范围）。
- `source.rs`（124 行）与 4 个 bundle 模板只做了「不产出 builtin 源」与「profile 模板为空列表」的点检，未逐行核对 49 个插件的 source 声明。

## 建议的修复顺序

1. 第 1 条（`join_lexical` 越根）—— 唯一把配置锚定反转成 CWD 依赖的缺陷，安全面最高。
2. 第 2、3 条（`set_var` panic、`!!js` abort）—— 两条「用户输入直接打崩进程」，且都绕过 fail-closed 诊断。
3. 第 8 条（boot 丢弃 warnings）—— 一行改动，直接决定用户补丁是否可见。
4. 第 9、7 条（`.env` 编码、`..` 折叠）—— 都影响凭证与代理这类启动期关键值。
5. 第 4、5、6 条（`disabled` 走 `!!js`、`==` 松比较、惰性求值）—— 语义对齐，需要一次设计确认（松比较是否值得完整实现）。
6. 第 10-14 条 —— 诊断与文档。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

5 条未修项全部处置完毕（Phase 0 盘点前已有 9 条修完、0 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P2-10 dump 的 # == label 不转义换行 | 已修（Phase 9） | `dump_label_newline_is_escaped_not_injected` |
| P2-11 bootstrap 违规变量名取文件顺序而非 dsh 的排序顺序 | 已修（Phase 9） | `bootstrap_violation_names_first_in_sorted_order` |
| P2-12 profile.yml 的 bundles 列表不查重 | 已修（Phase 9） | `manifest_schema_is_strict` |
| P2-13 EnvBootstrap 文本自带 fr: 前缀又被调用方再加一次 | 已修（Phase 9） | 结构性/文档类修复（无行为钉测） |
| P2-14 非有限浮点经 serde_json 变成合法 null | 已修（Phase 9） | `non_finite_config_numbers_refuse_instead_of_becoming_null` |

<!-- review-status:end -->
