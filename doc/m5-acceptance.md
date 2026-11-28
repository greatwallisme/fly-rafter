# M5 验收记录（Web 入口）

> 记录日期：2026-11-29
> 验收基线：PRD 18.5 + `doc/appendix-web-v3.md` §13 九条；附录 v3 地位见 PRD 18.5 段。
> 本文件是 M5 验收证据索引与复现命令的落盘面；日常门禁仍以 `scripts/check.sh`、
> `scripts/check-web.sh`、`scripts/check-web-e2e.sh` 与各合约 lifecycle 为准。

## 1. 九条验收标准与证据

| # | 验收标准（附录 §13） | 证据载体（测试名 / 脚本） |
|---|---|---|
| 1 | `fr --profile web` 启动，浏览器访问默认地址带 token 走通完整 turn（含流式渲染） | `web/tests/e2e/chat-turn.spec.ts` 的 `item 1: a full turn streams in the browser`（真 Chromium + 脚本 provider：`#convScroll` 收到 `mocked answer`、`.reasoningRoot`/`.reasoningTitle`/`.reasoningSummary` 渲染出思考行、provider `turnCount>0`）；token→cookie→shell 由 `boot-smoke.spec.ts` 钉住 |
| 2 | 审批与问题 fail-closed：应答链断裂 → `'unavailable'`；continued 路径超时 → `ASK_TIMED_OUT` 同语义 | `fr-approval` 的 `request_without_answerers_fails_closed_with_audit_pair`（零 answerer → `unavailable` + 审计对）、`an_exhausted_delegating_chain_fails_closed_with_the_audit_pair`（web answerer 的形态：注册但全 delegate → `unavailable`）、`throwing_and_rogue_answerers_fail_the_question_closed`；`fr-web-answerer` 的 `an_expired_answerer_wait_delegates_and_reports_the_exit` + `a_late_event_result_is_not_silently_dropped`（预算到期 delegate + 迟到结果诊断）；`fr-tools-builtin` 的 `timed_expiry_maps_to_pending`（`ask_timed` 的 `ASK_TIMED_OUT` → Pending）；前端 `web/tests/components/components.test.ts` 的 `renders the unavailable settled state (fail-closed presentation)`（`data-settled="unavailable"`）；浏览器侧 `chat-turn.spec.ts` 的 `item 2`（无幽灵审批卡：`#composerSeat .qcFrame` 计数为 0） |
| 3 | 同一任务会话日志与 headless 逐事件同型 | `crates/fr/tests/web_entry.rs` 的 `web_turn_session_log_matches_the_frozen_dsh_structure`：经真实 web 装配（真 cdylib + 网关 RPC `session/create`+`session/prompt`）跑同一 bash 往返，把落盘 v4 日志与冻结 dsh golden 逐维比较（事件类型集、每类字段路径集、工具名集；6 条入口专属 source 路径作为可选，见下方 §3 勘注）；headless 同型判例 `crates/fr/tests/golden_session.rs` 的 `headless_session_log_matches_the_frozen_dsh_structure` |
| 4 | 安全面钉测全绿：令牌/CSRF/路径穿越/通配拒绝/心跳断死/413 双帽/303/CL+TE/超长 header | `fr-web-connection`：`token_is_consumed_only_at_root_and_connect`、`cookie_round_trips_and_scheme_isolation`、`api_cookie_is_v2_and_browser_cookie_is_v1_only`（令牌/CSRF/cookie scheme 隔离）、`trust_failure_is_403_and_unauthenticated_is_401`、`origin_and_fetch_site_fence_is_same_authority_only`（CSRF 同源栅栏）、`host_fence_accepts_loopback_bind_literal_and_trusted_only`（rebinding）、`buffered_cap_precheck_and_accumulation_both_answer_413`（300 MiB 双帽）；`fr-web`：`static_traversal_is_403_and_missing_is_404`（路径穿越）、`a_wildcard_host_is_refused_with_the_dsh_text` + `rejects_domains_and_wildcards_with_verbatim_text`（通配拒绝）、`two_pings_then_terminate_without_activity`（心跳断死）、`body_mode.rs::buffered_route_dual_cap_answers_413_and_closes`（双帽 413+close）、`rejects_conflicting_length_framing`（CL+TE）、`rejects_oversized_request_line_and_headers`（超长 header）、`index_token_mints_cookie_and_303_with_attributes`（303）、`enforces_websocket_frame_limits` |
| 5 | settings 面：`describe/update/replace/mutate/openSettingsDocument` + `settings/document-updated` + credentials/llm 全绿 | `fr-web-api`：`describe_forwards_to_the_list_namespaces_selector`、`update_forwards_the_payload_verbatim`、`the_structured_refusal_rides_verbatim`（replace）、`an_unexported_settings_method_refuses_and_other_namespaces_pass`、`a_transport_failure_is_gateway_internal`（openSettingsDocument 臂）；`fr-settings`：`replace_rebuilds_the_user_section_without_the_bundle_base`、`mutate_sets_paths_creates_intermediates_and_unsets_array_items`、`a_write_answers_the_full_namespace_view_with_the_bumped_revision`、`open_document_refuses_without_a_desktop_and_on_spawn_failure`；`settings/document-updated` 发射在 `fr-settings/src/plugin_shell.rs::emit_document_updated`（每次写后），前端白名单 `settings/document-updated` 归 `EventRoute.Timeline`，浏览器 `web/tests/e2e/chat-turn.spec.ts` 的 `item 5`（设置页读到 live describe 命名空间）；`fr-web-api/src/config_batch.rs`：`describe_projects_masked_facts_per_reference`（credentials）、`the_llm_faces_forward_the_three_methods`、`a_discovery_refusal_maps_to_model_discovery_rejected`、`the_agent_preset_faces_forward_the_three_methods` |
| 6 | 附件面：`/api/session/uploadFileBinary` streaming + `fileUploads.upload` + `/api/file` + `session.attachment` 读；200 MiB 聚合图片/300 MiB body 帽 | `fr-web-api/src/upload.rs`：`upload_unary_persists_and_mints_receipt`（`fileUploads.upload`）、`upload_binary_route_success_envelope_200` / `upload_binary_route_error_still_answers_200`（`/api/session/uploadFileBinary` streaming 两臂）、`upload_prompt_claim_resolves_staged_receipt_into_attachment`；`fr-web-api/src/routes.rs`：`file_route_success_carries_security_headers_and_head_drops_body`（`/api/file` HEAD）、`file_route_reports_too_large_with_the_cap`（单文件帽 413）、`file_route_maps_fs_error_codes_to_statuses`；`fr-web-api/src/session/tests.rs`：`attachment_reads_an_image_the_log_references`、`attachment_rejects_an_unreferenced_id`（`session.attachment` 读）；帽值：`crates/fr/tests/web_entry.rs::web_assembly_serves_the_image_limits_read`（`maxMessageImageBytes=209_715_200` 即 200 MiB、`maxImageBytes=20_971_520`）、`fr-web-connection/src/bridge.rs::buffered_cap_precheck_and_accumulation_both_answer_413`（`DEFAULT_MAX_REQUEST_BODY_BYTES=314_572_800` 即 300 MiB）；浏览器 `chat-turn.spec.ts` 的 `item 6`（附件座位 + composer 接受草稿） |
| 7 | roster 面逐个 e2e：terminal/job/workspace/files/schedule/subagents/directoryPicker/feedback/sessionReference/office/pdf/pluginManager/deliverables；plugin install/remove 按 19.2 条 26 结构化拒绝 | `web/tests/e2e/roster.spec.ts` 的 `item 7: every roster namespace answers over /api (not invocation-unavailable)`：浏览器页面内经同源 cookie 逐个调用真实 unary 端点（workspace/baseline、workspaceFiles/list、schedule/list+catalog、terminal/environment+list、job/kill、directoryPicker/list+pick、messageFeedback/list、sessionFeedback/record、sessionReferenceResolver/remoteExportCandidates、officeToPdf/getGeneration、pluginInventory/list、pluginManager/listBundles+registries），判据＝应答不得为 `gateway/invocation-unavailable` 且 `pluginInventory/list` 答真实值；`item 7: deliverables routes answer through /api`（present.host 200/409）；UI 席位四例（terminal 面板、jobs+schedule 菜单、settings 页、会话列表）。本片逮住并修复一处真装配缺口：`fr-web-api` 的 `INJECTED_SERVICES` 缺 `subagents`/`officeToPdf`/`pluginInventory`/`pluginManager`，四个 descriptor 注册了但调用恒 `undeclared_dependency`（钉测 `every_roster_domain_service_is_injected`）；stream 型 roster 行（job/list、terminal/retain+attach、workspace/follow、workspaceFiles/changes）走 mux，由 Rust mux 探针覆盖 |
| 8 | Playwright 覆盖 18.5 九项 + roster + TLS 一次 https 会话 + 反代部署面 | `web/tests/e2e/`（16 passed）：`boot-smoke.spec.ts`（token→cookie→shell）、`chat-turn.spec.ts`（九项 1/5/6 + 审批无幽灵卡）、`roster.spec.ts`（roster 全量 + 九项 2/6/8：新建会话行/行菜单/fork 入口、`/` 斜杠菜单）、`tls-proxy.spec.ts`（九项 + 部署面：自签证书未信任被拒后显式信任挂载、`--public-url` 反代广告与监听端口独立、loopback 不产暴露警告）；九项 3（时间线 reasoning）由 `chat-turn.spec.ts` 的 item 1 断言（markdown 富渲染按 19.2 条 81 延后）；九项 4（附件）item 6；九项 7（plan/goal）与 9（设置）见各切片证据 |
| 9 | 四关全绿 + code-review high 收口 | `scripts/check.sh`（构建前置 + fmt/clippy/test/doc + 知识三门，`FR_DSH_SOURCE` 必需）全绿；`scripts/check-web.sh`（typecheck + vitest + vite build）；`scripts/check-web-e2e.sh`（Playwright）。最近回执见 `.planning/2026-11-22-m5-web-entry/progress.md` 与交付提交说明 |

## 2. 复现

```sh
# Rust 四关 + 合约/知识门禁（需 dsh 检出）
FR_DSH_SOURCE=~/project/reference/cordis/deepseek-harness ./scripts/check.sh

# 前端工程门（typecheck + vitest + build）
./scripts/check-web.sh

# 浏览器 e2e 门（真 Chromium + 真 `fr --profile web`）
# 前置：cargo build --workspace && ./scripts/check-web.sh && npx playwright install chromium
./scripts/check-web-e2e.sh

# 单条 M5 核心判例
cargo test -p fr --test web_entry web_turn_session_log_matches_the_frozen_dsh_structure
cargo test -p fr-approval an_exhausted_delegating_chain_fails_closed_with_the_audit_pair
cargo test -p fr-web-api every_roster_domain_service_is_injected
```

## 3. 勘注（证据链中的判定口径）

- **第 3 条的金标准与入口差异**：冻结 golden 由 headless 入口生成。Web 入口按 dsh
  `session-controller/src/index.ts:480-486` 在 `user/message` 的 `source` 上记录调用方
  （恒有 `rpcId`，可选 `clientTimeZone`/`principal`），headless 不记。该任务下两条日志
  的事件类型集、每类字段路径集（除这三个入口专属 source 路径）与工具名集完全一致，
  故 `web_turn_session_log_matches_the_frozen_dsh_structure` 把这三个路径列为可选；这是
  入口差异，不是 wire 偏差。
- **第 7 条的 stream 面**：`job/list`、`terminal/attach`/`retain`、`workspace/follow`、
  `workspaceFiles/changes` 是 stream 端点，不经 `/api` unary，由 `fr-web-gateway` /
  `fr-web-api` 的 mux 探针覆盖，故不在浏览器 `/api` 循环内。
- **第 8 条的 markdown**：时间线文本块按 React 默认转义渲染（样本 `escapeHtml` 等价语义）；
  markdown 富渲染不在 M5，已在 PRD 19.2 条 81 登记。reasoning 块按样本 `thinkRow`
  形状渲染（纯文本，展开显全文），本片补齐。
