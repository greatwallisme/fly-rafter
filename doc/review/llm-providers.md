# LLM Provider 子系统代码质量审核（fr-llm-deepseek / fr-llm-openai / fr-llm-anthropic）

- 审核对象：`crates/fr-llm-deepseek`（14111 行：`adapter.rs` 1691 / `serialize.rs` 1368 / `file_store.rs` 1327 / `translate.rs` 1118 / `files_api.rs` 926 / `request_files.rs` 910 / `plugin_shell.rs` 879 / `upload_index.rs` 778 / `config.rs` 726 / `images.rs` 675 / 其余）、`crates/fr-llm-openai`（15263 行：`adapter.rs` 3055 / `compat.rs` 1264 / `responses.rs` 1239 / `responses_stream.rs` 1231 / `params.rs` 1037 / `config.rs` 925 / `plugin_shell.rs` 807 / `translate.rs` 766 / `json_parse.rs` 741 / 其余）、`crates/fr-llm-anthropic`（10584 行：`adapter.rs` 2384 / `translate.rs` 1034 / `config.rs` 924 / `convert.rs` 839 / `plugin_shell.rs` 807 / `json_parse.rs` 741 / `history_transform.rs` 738 / `params.rs` 625 / 其余）
- 审核方式：**内联单遍全文阅读**（无 subagent，理由同 M06）+ 对位 dsh 与 vendor 源逐条比对（`~/project/reference/cordis/deepseek-harness/packages/llm/{llm-deepseek,llm-pi-ai}`、`~/project/reference/vendor/{earendil-pi-ai-1.1.0,partial-json-0.1.7,anthropic-sdk-0.129.0,openai-npm-7.19.0}`）+ 跨 crate 调用链（`fr-net/src/http.rs`、`fr-llm/src/error.rs`）+ 一个可执行探针（`/tmp/fr-review/m07/truncate_probe.rs`，JS `slice/text.length` 的 UTF-16 计数与 Rust `chars()` 的标量计数差集）
- 审核日期：2026-11-16
- 强度：`high`（7 角度，单遍）
- 结论：**P0 为 0，P1 二项（同一机制），P2 三项，P3 三项**

  三个 provider 的整体移植质量高：`json_parse.rs` 与 npm `partial-json` 0.1.7 **逐行同构**（我对照了 vendor 的 `dist/index.js` 全部五个模式：`parseAny`/`parseStr`/`parseObj`/`parseArr`/`parseNum`，含 `lastIndexOf("e")` 整串怪癖、`substring(start, -1)` 交换语义、`Allow` 位掩码组合），且两个 crate 的副本字节相同；`overflow.rs` 的 25 条溢出正则与 3 条排除正则与 pi-ai `utils/overflow.js` 字面逐条一致；`prompt_cache.rs` 正确地用 `chars()`（注释明确说明 JS `Array.from` 走码点）；`error_body.rs` 的 4000 上限与截断摘要格式与 pi-ai `utils/error-body.js` 一致；三个 SSE 解码器**各自与其上游一致且互不相同**（deepseek = WHATWG via `eventsource-parser`、anthropic = pi-ai 的 `consumeLine`、openai = npm SDK 的 `LineDecoder`），这是正确做法而非重复实现。

  问题集中在一个反复出现的模式：**JS `String.length`/`slice` 按 UTF-16 code unit 计数，而 Rust `chars()` 按 Unicode 标量计数**。本仓已在 `hash.rs`、`estimate.rs`、`prompt_cache.rs` 建立了"要 JS 语义就用 UTF-16 计数"的正确先例，但 `error_body.rs` 与两个 `history_transform.rs` 漏掉了这条判断。

## 评分表

| 维度 | 分 | 理由 |
| --- | --- | --- |
| 1 架构与插件分层 | 4 | 三个 provider 的结构对称（`adapter`/`config`/`compat`/`params`/`translate`/`convert`/`history_transform`/`sse`/`settle`/`overflow`/`estimate`），行为库与 dylib 壳分离彻底；deepseek 的 Files 三件套（`files_api`/`file_store`/`upload_index`）单独立面，职责清楚 |
| 2 错误处理与鲁棒性 | 3 | `error_body.rs` 的 4000 字符上限与截断摘要、`json_parse.rs` 的五段流水线（strict → repair → repaired-strict → partial → repaired-partial → `{}`）、`overflow.rs` 的排除族都做对了；扣分于 UTF-16/标量计数的两处偏差（见 P1），以及 `truncate_error_text` 可能切在代理对中间而产出不同的展示文本 |
| 3 并发与资源 | 3 | `SharedUpload` 的 waiter 计数 + condvar + abandoned 标记把 dsh 的 promise 竞态映射到阻塞面，`file_store.rs` 的一次 stale-id 重试上限正确；扣分于 `upload_index.rs` 的 `ensure_parent` 权限时序（见 P2-3） |
| 4 协议/序列化正确性 | 4 | `messages_api_root` 的 `/v1` 去重、`request_betas` 的条件 beta 集合、anthropic `build_headers` 的键面（x-api-key/Bearer/HeaderAuth 三臂 + `x-app: cli` 只在 OAuth）都与 pi-ai 一致；`sanitizeSurrogates` 被判为恒等并注明理由（`String` 不可能含孤立代理）是正确的 Rust 化 |
| 5 API 与类型建模 | 3 | `KeyFace` 三臂、`IdNormalization` 两臂、`SseError` 两臂的建模都清晰；扣分于 `truncate_error_text` 的签名（`max_chars` 这个名字在 JS 里是 code unit、在 Rust 里成了标量，调用方无从分辨） |
| 6 可测试性 | 3 | `json_parse.rs` 有五组差分测试钉住 npm 语料（含截断到每个扫描位置、`lastIndexOf("e")` 怪癖）；`overflow.rs`/`prompt_cache.rs`/`upload_index.rs` 都有反例；但 UTF-16 计数的两处**没有任何跨码点测试**——`prompt_cache.rs` 有 `astral` 反例而 `error_body.rs`/`history_transform.rs` 没有，正是覆盖差集 |
| 7 文档与一致性 | 3 | 注释的 dsh/vendor 出处精确到文件与行；扣分于 `json_parse.rs` 头注释写 `reference/vendor/partial-json-0.1.7`（仓内不存在，实际在 `~/project/reference/vendor/`），以及 `error_body.rs` 的注释说"truncated to the cap"未说明 cap 的单位 |

---

## 问题清单

### P1

1. **`truncate_error_text` 按 Unicode 标量截断，pi-ai 按 UTF-16 code unit 截断（已探针实证）** — `crates/fr-llm-openai/src/error_body.rs:90-96`

   ```rust
   pub fn truncate_error_text(text: &str, max_chars: usize) -> String {
       if text.chars().count() <= max_chars { return text.to_owned(); }
       let kept: String = text.chars().take(max_chars).collect();
       let total = text.chars().count();
       format!("{kept}... [truncated {} chars]", total - max_chars)
   }
   ```

   对位（`~/project/reference/vendor/earendil-pi-ai-1.1.0/package/dist/utils/error-body.js:119-123`）：

   ```js
   export function truncateErrorText(text, maxChars) {
       if (text.length <= maxChars) return text;
       return `${text.slice(0, maxChars)}... [truncated ${text.length - maxChars} chars]`;
   }
   ```

   JS 的 `text.length` 与 `slice(0, n)` 都以 UTF-16 code unit 计。对 BMP 文本两者相同；对星平面字符（emoji、CJK Ext-B、部分数学符号）每个字符占 2 个 code unit，于是 fr 保留的文本是 dsh 的两倍，且摘要里的"truncated N chars"差一倍。

   探针（`/tmp/fr-review/m07/truncate_probe.rs`，4000 个 U+1F600 后接 `TAIL`）：

   ```
   scalar_len=4004 js_utf16_len=8004
   kept scalars: fr=4000 js=2000
   truncated counts: fr=4 js=4004
   ```

   后果：provider 错误体里带 emoji（不少网关的 JSON 错误体含 emoji 或非 BMP 语言文本）时，fr 的展示文本与 dsh 不同——这不只是"多截了几个字"，而是 `[truncated N chars]` 这个告诉用户"还有多少没显示"的计数错了一个数量级。本仓的正确先例就在同目录 `hash.rs:4-15`（`utf16_units` + 注释"JS `charCodeAt` walks UTF-16 code units"）与 `prompt_cache.rs:14`（注释明确 `Array.from` 走码点，因此这里用 `chars()` 才是对的）。

   修法：改用 `text.encode_utf16().count()` 与 `String::from_utf16_lossy(&units[..n])`，或在 `#[expect]` 里说明为何接受偏差。补一条含星平面字符的反例测试（`prompt_cache.rs` 已有同类，照抄即可）。

2. **两个 `history_transform.rs` 的工具调用 id 归一化同样按标量计数，pi-ai 按 UTF-16 计数** — `crates/fr-llm-openai/src/history_transform.rs:115`、`:127`、`:164`、`:174`；`crates/fr-llm-anthropic/src/history_transform.rs:133`、`:145`、`:186`、`:196`

   ```rust
   if combined.chars().count() <= 40 { return combined; }
   ...
   return id.chars().take(40).collect();
   ...
   let capped: String = sanitized.chars().take(64).collect();
   ```

   对位（`~/project/reference/vendor/earendil-pi-ai-1.1.0/package/dist/api/openai-completions.js:894-894` 与 `:876-893`）：

   ```js
   if (combinedId.length <= 40) return combinedId;
   ...
   return id.length > 40 ? id.slice(0, 40) : id;
   ```

   `normalizeIdPart`（responses-shared.ts，`take(64)` 那段）同理。JS 的 40/64 是 UTF-16 code unit 上限，而 OpenAI/Anthropic 服务端的 id 长度限制本身也是按 UTF-16 计的（provider 侧的 JS/Python SDK 都按 `len()`/`.length` 校验）。fr 用标量计数会**超额**：一个由 40 个星平面字符组成的 id 在 fr 看来是 40（不截断），实际是 80 个 code unit，超限。

   后果分两档：
   - 展示/一致性：同一个会话在 dsh 与 fr 里归一化出不同的 tool-call id，跨实现重放历史时 id 对不上。
   - 协议：id 带着超限的字节数发给 provider，服务端可能拒绝或改写，而 fr 以为自己在限额内。这条与 P1-1 不同——P1-1 只是展示文本，这一条影响请求的可用性。

   修法同 P1-1（UTF-16 单位计数与截断）；两处 `history_transform.rs` 是逐字副本，一次改动应对称落地，并各补一条星平面 id 的反例。

### P2

3. **`upload_index.rs` 的 `ensure_parent` 先 `create_dir_all` 后 `set_permissions(0700)`，且 `set_permissions` 跟随符号链接** — `crates/fr-llm-deepseek/src/upload_index.rs:268-274`

   ```rust
   std::fs::create_dir_all(parent)?;
   std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
   ```

   这是上传索引的父目录（`<home>/llm-deepseek/`），而索引本身 `0600`（`:296-300` 的 `OpenOptions::mode(0o600)` 是正确的）。父目录在 `create_dir_all` 与 `chmod` 之间按 umask 开放，umask 为 0 时该窗口内其他用户可进入目录读取 `files-v3.json`（该文件含 provider file-id 与 attachment-id 映射）。dsh 的 `writeFileAtomic` 把 `dirMode` 交给 `mkdir({recursive:true, mode})`（`atomic-write/src/index.ts:81-84`），模式在创建时原子生效。

   与 M05 的 `fr-storage/src/unit.rs:577` 与 M04 的 `fr-session/src/persist/io.rs` 是同一族，说明这是仓内**反复出现**的模式而非单点疏忽——建议一次性把所有 `create_dir_all` + `set_permissions` 的配对改掉。

4. **`json_parse.rs` 头注释引用的 vendor 路径在仓内不存在** — `crates/fr-llm-openai/src/json_parse.rs:14`（`fr-llm-anthropic/src/json_parse.rs:14` 同）

   注释写"vendored under `reference/vendor/partial-json-0.1.7`, tarball sha256 `30eafeed…`"，实测 `ls -d reference` 返回"NO reference/ dir"，全仓 `rg 'reference/vendor'` 只命中这两行注释与 spec 的一行。真实位置是 `~/project/reference/vendor/partial-json-0.1.7`（仓外）。注释指向一个不存在的路径，意味着"可复核性"这条承诺（差分测试要能对照源）依赖于操作者知道那个仓外目录——本审核能完成正是因为我先找到了 `~/project/reference/`。

   `specs/generated/task-req-fr-llm-provider.spec.md:40` 同样把 `~/project/reference/vendor/earendil-pi-ai-1.1.0` 记成有 sha256，但仓内无副本。修法：注释里写绝对或环境变量路径（`$FR_VENDOR_SOURCE`），或把 vendor 目录纳入仓内（体积大）+ `.gitignore` 之外的显式登记。

5. **三个 provider 的 `plugin_shell.rs` 各自重复 `quiet_realm_spawn`/`realm_retire`/`realm_require` 测试替身** — 例如 `fr-llm-deepseek`/`fr-llm-openai`/`fr-llm-anthropic` 的 `plugin_shell.rs` 尾部，以及 `fr-token-meter`、`fr-approval`、`fr-working-directory` 的同名函数。这些是 `#[cfg(test)]` 的 vtable 填空，`fr-wire/src/vtable.rs` 已有 `inert_host_exports()`，但 realm 三臂的测试替身仍未收敛到一处。属可维护性债务：任何 ABI 变更要改 N 个副本。

### P3

6. **`attribution_headers()` 在 deepseek/anthropic 两处被 `find` 出来再拼** — `crates/fr-llm-anthropic/src/adapter.rs:1204-1213` 用 `attribution_headers().iter().find(|(name, _)| name.eq_ignore_ascii_case("user-agent"))` 取 UA。函数只返回一项且键恒为 `"user-agent"`，所以 `find` 恒命中；但 `unwrap_or_default()` 让"取不到"退化成空 UA 而不是失败，与 `fr-llm/src/attribution.rs:5-6` 声称的"不可抑制"略有张力。属防御性代码，建议改成解构或 `expect`。

7. **`fr-llm-deepseek/src/upload_index.rs` 的 `Backoff`/`reusable` 用 `i64::try_from` 兜底** — `:84-95` 的 `reusable` 在溢出时返回 `false`（永不重用）。这是保守的正确选择，但注释说"经 `parse_index` 不可达"，而 `parse_index` 的校验我在本轮未逐行核（属 M07 边界外的深度），建议下轮或修复切片时补一条"越界 records 被 parse_index 拒绝"的钉测。

8. **`fr-llm-openai/src/error_body.rs` 的 `message_carries_body` 恒为 `false`** — `:47` 的 `normalize` 里硬写 `message_carries_body: false`，而 pi-ai 的同名字段是"body 已含在 message 里则不重复打印"的判据。fr 无 SDK 层，`message` 恒等于 body 或状态文本，所以 `false` 在 fr 的四个 display 臂里不会导致重复；但字段保留却恒假，读者会以为它在起作用。建议删字段或在注释里说明它只服务于 display 组合。

---

## 审核方法说明

- **本轮未派 finder，采用内联单遍**（M06 已确立此为本项目的补救形状：连续四批 finder 未按 `report_findings` 终止契约交付；code-review 技能对「finder 不交付」的既定补救即 inline single pass）。
- **P1 用可执行探针定案**：`/tmp/fr-review/m07/truncate_probe.rs` 跑出 `scalar_len=4004 / js_utf16_len=8004`、`kept scalars: fr=4000 js=2000`、`truncated counts: fr=4 js=4004`，直接证明 fr 与 pi-ai 在星平面文本上的截断分歧；再由 `history_transform.rs` 的 `.length`/`.slice` 对位确认同一机制在 id 归一化上同样成立。
- **逐行对照 vendor 源确认「不报」的部分**（这是本轮工作量的大头，必须记录）：`partial-json` 0.1.7 五个函数全部同构；`error-body.js` 的 4000 上限与摘要格式一致；`overflow.js` 的 25+3 条正则字面一致；`openai-prompt-cache.js` 的 `Array.from` 语义被正确识别为码点；`openai-completions.js:876-894` 的 id 归一化逻辑同构（差异仅在计数单位，即 P1-2）；`anthropic-messages.js:269-293` 的 `consumeLine` 与 fr anthropic 解码器语义一致；deepseek 走 `eventsource-parser`（WHATWG）因此其 `\r` 处理与 pi-ai 不同是正确的——三个 SSE 解码器各自对位各自上游，**不报为重复实现**。
- **专门查过并驳回的候选**：`sanitizeSurrogates` 恒等（Rust `&str` 不可能含孤立代理，注释已说明）；`build_headers` 的 route header 覆盖（不含 `user-agent`，且 `authorization`/`x-api-key` 由 `KeyFace` 决定，route 头不覆盖认证）；Files 的 `redirect: 'error'`（`fr-net` 的 `max_redirects(0)` + `is_refused_redirect` 双层，正确）；`shared` 上传的 waiter 计数（与 dsh promise 皮同构）。
- 生产树未改：`crates/` 无改动；探针只在 `/tmp/fr-review/m07/`。

<!-- review-status:start -->

## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）

6 条未修项全部处置完毕（Phase 0 盘点前已有 2 条修完、0 条自驳不进清单）。

| 条目 | 处置 | 钉测 / 证据 |
| --- | --- | --- |
| P2-3 upload_index 的 ensure_parent 先 create_dir_all 后 set_permissions(0700) | 已修（Phase 13） | `persistence_pins_layout_and_recovery` |
| P2-4 json_parse.rs 头注释引用的 vendor 路径在仓内不存在 | 已修（Phase 13） | 结构性/文档类修复（无行为钉测） |
| P2-5 多个 provider/服务 crate 各自重复 quiet_realm_spawn/realm_retire/realm_require 测试替身 | 已修（Phase 13） | 结构性/文档类修复（无行为钉测） |
| P3-6 attribution_headers() 在 anthropic 处被 find 出来再拼 | 已修（Phase 13） | 结构性/文档类修复（无行为钉测） |
| P3-7 upload_index 的 reusable 用 i64::try_from 兜底且缺越界钉测 | 已修（Phase 13） | `parse_index_validates_and_names` |
| P3-8 error_body.rs 的 message_carries_body 恒为 false | 已修（Phase 13） | `normalize_drops_blank_bodies_and_pins_the_no_status_text` |

<!-- review-status:end -->
