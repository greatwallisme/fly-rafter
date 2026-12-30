# fr-attachment（crates/fr-attachment/）

附件设施插件：`AttachmentRead` 契约、`RequestImageAttachment` 与请求图片归一化管线（dsh `dsh-attachment` 单一归属）。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`attachments`。
- inject：无。
- listen：无。
- 契约面自持在插件 rlib；dylib 工件经动态通道提供 `attachments` 服务（limits 快照、图片 save/read、文件 save/read；二进制走共享 base64）。

## 关键文件

- `src/attachment_read.rs` — 附件存储 seam（Q71-B / Q78-A 契约归属）。
- `src/store.rs` — 内容寻址、owner-private 存储：staged write → fsync → hard-link → digest 去重。
- `src/local.rs` — 持久内容寻址本地存储与请求图片缓存根。
- `src/normalize.rs` — 确定性、provider 无关的图片归一化（单帧 8-bit sRGB）。
- `src/request_image.rs` / `src/request_image_pipeline.rs` — 请求图片版本与确定性缓存。
- `src/admission.rs` / `limits.rs` — 准入光栅检查与限制/配置。
- `src/file_store.rs` — 逐字内容寻址文件存储。
- `src/error.rs` — 失败码族。
- `src/plugin_shell.rs` — dylib 壳与存储装配：激活行 `home`/限额键优先，键缺席时 `FR_HOME` → `~/.fly-rafter`。

## 数据流与状态机

- 准入：解码预检 → 限制检查 → 归一化 → digest 命名 → staged write/fsync/hard-link 发布。
- 请求图片：按（附件、目标路由、变体）确定性生成并缓存；同一输入恒得同一字节。
- provider 适配器经 `attachments` wire `METHOD_READ_IMAGE_REQUEST`=10（`{ref,target}` → `variantId`/`attachment`/base64 `data`/`mediaType`/`bytes`/`width`/`height`/`hasAlpha`）获取请求版本；适配器只解码，不在 provider 侧重跑归一化。
- 读取：`AttachmentRead` 按引用解析；持久化附件是后续所有模型请求复用的形态。

## 失败路径与不变量

- 归一化必须 provider 无关且确定性；不得依赖运行时环境差异。
- 发布协议：staged → fsync → hard-link → digest 校验去重；失败清理只移除 staging 名，hard-link 之后的权限/目录 fsync 失败会留下已发布对象（0600、目录未同步）。
- 存储 owner-private；附件路径不得越出存储根。
- 错误码族与 dsh 对齐；请求图片缓存不得因失败写入而污染。

## 测试与合约

- `cargo test -p fr-attachment`。
- 图片/存储链：`cargo test -p fr-attachment`；`cargo test -p fr --test headless_run` 仅验证工件装载，不断言附件链。
- 服务面钉测：`read_image_round_trips_the_stored_bytes`（图片回读）、`read_file_round_trips_the_stored_bytes`（文件回读，`READ_FILE`=8）、`read_file_refuses_a_missing_object`（缺对象拒绝为 `ATTACHMENT_NOT_FOUND`，不回空字节——导出侧依赖该失败）。
- 主合约：`task-req-fr-builtin-tools-requirement.spec.md`（read_image 消费面 + attachments 面文件回读两场景）。

## 0.4 对齐（Phase 9 切片 2）
- `request_image_pipeline.rs`：transform v7；`ImageRequestTarget` 双字节目标（`max_image_bytes`/`image_target_bytes`）+ `RequestImageResizePolicy`（`min_shrink_factor` 1.1 / `byte_headroom` 0.95）；超过硬上限按 divisor 收缩，1x1 仍超限报 `IMAGE_REQUEST_TOO_LARGE`。
- `limits.rs`/`plugin_shell.rs`：配置键 `request-image-min-shrink-factor`、`request-image-byte-headroom`；线协议目标字段 `maxImageBytes`/`imageTargetBytes`。
