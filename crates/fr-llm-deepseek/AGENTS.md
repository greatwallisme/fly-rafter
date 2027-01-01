# fr-llm-deepseek（crates/fr-llm-deepseek/）

DeepSeek provider：Anthropic Messages wire 协议适配（序列化、SSE 翻译、replay、凭证与 Files）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）+ rlib 行为库。
- provide：`llm-deepseek`（自有 generation 面）。
- inject：`llm`, `attachments`, `fs`。
- listen：无。
- `setup` 把 `deepseek-official` 路由注册进 `llm` 运行时。激活行 `base-url`/`api-key-env` 优先于 `$DEEPSEEK_BASE_URL`/`DEEPSEEK_API_KEY`；键缺席即沿用环境链。

## 关键文件

- `src/adapter.rs` — `DeepSeekAdapter` 入口/公共 re-export：协议执行壳 + host 首次出现告警协调。子模块：`adapter/options.rs`（路由定价/图片访问选项）、`adapter/translate.rs`（消息/工具/流翻译与扩展准备）、`adapter/transport.rs`（HTTP/SSE、attempt 循环与失败分类）、`adapter/tests.rs`。
- `src/serialize.rs` — system 快照/工具变更/对话轮次 → Messages。
- `src/sse.rs` — WHATWG SSE 帧解析；心跳注释作为活动脉冲。
- `src/translate.rs` — Messages 事件 → harness 流（保持块序与累计 usage）。
- `src/transport.rs` — HTTP/带内错误 → provider 中立失败；`response_identity` 读 `x-ds-request-id`→`request-id`→`x-request-id`→`x-deepseek-request-id` 与 `x-ds-trace-id`（dsh `2026-12-21-response-identifiers`），失败与成功路径（`consume_response` 传头、`Translator::with_identity` 盖到 finish chunk）均带标识。
- `src/replay.rs` — 原生 thinking 元数据的 replay 信封。
- `src/auth.rs` / `src/messages_api.rs` — 每请求 key 解析与 header 策略（不发 dsh 品牌头）。
- `src/files_api.rs` / `src/file_store.rs` / `src/request_files.rs` — Files API、上传索引、失效恢复（最多一次 stale-id 重试）。
- `src/images.rs` / `src/image_tokens.rs` / `src/request_pricing.rs` — 图片准备、vision token 计费、请求图片定价。
- `src/models.rs` / `src/defaults.rs` / `src/model_info.rs` — 模型目录与共享限制（逐字）。
- `src/plugin_shell.rs` — dylib 壳（唯一 dougong-abi 消费者）。

## 数据流与状态机

- 请求：route profile 解析 → 内容投影 → Messages 序列化（含 Files 引用/内联图片）→ HTTP → SSE 解码 → 翻译为流 → 结算。
- Files：上传/复用 → 用户级 durable file-id 索引 → 过期失效恢复（至多一次重试）。
- replay：durable stream 内存放 envelope，重建 thinking 元数据。

## 失败路径与不变量

- Files 请求拒绝重定向，凭证不得离开配置 origin。
- 每个保留图片出现位置按路由定价；缺少恢复地址时退化为 no-path 文本，不抛错。
- `production_dependencies` 必须同时安装 `image_access`、`file_read_path` 与 `attachments` 三个 seam；`attachments` 为 `WireAttachmentRead`（dsh `ctx.get('attachments')`）。缺它时，即使 route 声明 `[text,image]`，`prepareImages` 仍以 `UNSUPPORTED_CONTENT`（`requires a vision model and attachment service`）拒绝图片（2026-12-11 TUI read_image 缺陷根因）。
- SSE 解析必须保留块顺序与累计 usage；心跳不得被当作内容。
- dsh 品牌 harness 头一律不发（fr provider 规则）。
- 错误分类为 dsh `transport.ts` 链（status + 共享 dsh-llm pattern 族），诊断逐字；无 pi-ai 层。

## 测试与合约

- `cargo test -p fr-llm-deepseek`。
- e2e：`cargo test -p fr --test headless_run`（本地 SSE mock 驱动真实 provider 链）。
- 主合约：`task-req-fr-llm-provider.spec.md`（REQ-FR-LLM）。

## 0.4 对齐（Phase 10 切片 2a）
- `listing.rs`：解析 `client_metadata[APP_IDENTITY.product].badge`（`fly-rafter` 产品键；文本字符串或含 `en` 的语言映射，trim 后 1–12 字素、可见非空白、无 Cc/Zl/Zp/Bidi 控制字符；tone 缺省/未知为 neutral）；非法徽标记 `ListedBadge::Invalid` 且不隐藏模型。`CatalogModel.badge` + `resolve_listed_catalog` 仅对 listing 可用条目层叠徽标；`catalog_model_info` 投影 `LlmModelInfo.badge`。

## 0.4 对齐（Phase 9 切片 2）
- `listing.rs` / `listing_cache.rs` / `listed_catalog.rs`：`/models` 列表解析、凭据作用域缓存（首次等待、过期后台刷新、失败保留）、列表层叠内置目录；配置 `models-timeout-ms`（5000）/`models-max-age-ms`（600000），`wire_listing_cache` 接入 `options`/`connect`/`discover_models`；缓存 `changed` 回调经 `wire_listing_cache` 发射 `llm/models-updated`（payload `{args:["deepseek-official"]}`，dsh 参数形状）；`ModelListingCache::dispose` 等待在途 load 与 changed 回调完成（`active_loads`），保证 teardown 后不再触碰 host vtable。
- `models.rs`：目录字段 `imageTargetBytes`（默认 2 MiB、硬上限 32 MiB）；`request_pricing.rs` 返回 `max_image_bytes=32 MiB` 与 `image_target_bytes`。
- `translate.rs`：完成工具参数非 JSON 对象以 `INVALID_TOOL_ARGUMENTS` 拒绝（非 max-tokens）；附件失败以 `LlmError::from_static` 保留 `AttachmentError` code。
