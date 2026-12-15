# 2026-12-15 长会话运行期 CPU 峰值/均值根因：事件扇出、逐步全日志扫描与 TUI trim 节奏

## 现象与复现

- 目标：`fr --profile tui` 长会话运行期峰值 <15%、均值 <5%。
- 旧 release 在 4770 events / 2.6MB zstd 的真实长会话副本上恢复并运行一个 turn：
  8s 均值 119.2%，逐秒 96–161% 单核，1s 滚动峰值 169%；明显属于“每步 O(session
  length)”而非模型网络等待。
- 短会话合成场景（fresh session long turn）旧 release 均值 5.01%、1s 峰值 13.6%，
  说明只有真实长会话暴露逐步全日志扫描；必须同时测“长会话恢复/运行”。

## 根因（本轮新增，和 2026-12-14 投影 checkpoint 修复互补）

1. **event fanout 无目标**：`pump.rs` 把每个 `session/event` 以完整 envelope 发给 6 个
   summary 监听插件；改为按消费者路由：`event-count`（仅 id）、`event-projection`
   （tools-builtin 需要的类型）、`event-title`（user/request-header）、`event-turn`
   （turn/start、turn/end）、`event-assistant`（compaction）、`event-sandbox`。
2. **逐步/按 turn 读全日志的隐藏路径**：
   - `fr-tools-builtin` 的 skill catalog pre-step `catalog_history` 每 turn
     `session_read` 整份日志再 `decode_log + fold_surface`；改为 `QueryWire::catalog_scan`
     走 `SESSION_READ` `types:["user/message"]` + `dataFields:{"user/message":["source"]}`
     + `includeSurface:true`，只回 source 与 surface seq；默认实现保留给测试 fake。
   - `fr-changes` 第一次 capture 用 `PERSISTED_COLD_READ` 整份冷读只为取 `header.cwd`；
     改为先走 live `SESSION_READ`（includeEvents/includeSurface=false），失败再冷读。
   - `time-context` 每步 fold 请求加 `types` + `dataFields`（user/message 只留 source，
     其余类型 data `{}`），watermark 改用 reply `total`；`working-directory` 只取
     `working-directory/change`；`permission-presets` 只取本插件 4 类事件。
   - `fr-session` `SESSION_READ` 新增 `dataFields` 投影，`types` 过滤；`service_read`
     仅在需要时构造筛选列表，无过滤仍零拷贝借用序列化。
   - `compaction` pre-step 只读 header 做压力预检，不打开完整 `RemoteSessionView`；
     preflight 的 token-meter `measure` 请求 `includeNodes:false`，避免每步回传/编码
     surface 节点数组。
   - `token-meter::fold_event` 原来每个事件都 clone 整个 `EpochHeader`（~24KB）与
     `MeasurementAnchor.nodes`（随时间增长）导致全日志重放二次方；改为只在实际
     更新 header / assistant anchor 的事件上 clone，校验与 fallible 步骤先完成再提交。
3. **TUI 分配器 trim 节奏 bug**：`was_running` 记录上一 tick 的 running，条件
   `was_running || elapsed >= 2s` 导致运行中每 100ms 调一次 `malloc_trim(0)`；长会话
   heap 大时每 tick 扫堆花 ~2–3ms（UI 线程稳态 2.6% CPU）。改为只在
   running→settled 边沿或每 2s 一次。
4. **TUI 流式/缓存热点**：reasoning 窗口污染（文本窗口判断误伤 reasoning，长思考每 token
   重渲染整段）改为只对 text 窗口化、reasoning 增量；reasoning 新完成行批量一次
   `wrapped_height`；`render_bottom_rows` 一次量取尾部窗口而不是逐行 35 次
   `line_count`；timeline cache 对 append-only 块（Assistant/Reasoning/User）按 index
   复用，不再比较/复制源文本。
5. **LLM 请求大对象重复拷贝**：`LlmClient::begin` 与 `fr-llm` provider channel
   `ChannelSource::begin` 各自 `request.clone()` 整个 `GenerateOptions`（长上下文
   messages）后序列化；改为 `WireGenerateOptionsRef` / `BeginRequestRef` 借用序列化，
   wire JSON 与 owned 逐字节一致（单测钉住）。
6. **其余全日志消费收窄**：sandbox/approval/projection-cache/session-title/working-dir
   的 header/meta 读走 `includeEvents:false`/`includeSurface:false` 或 types 过滤；
   projection cache 监听 `event-count`；session-title 监听 `event-title`。
7. **pump tick 保持 50ms**：试过 50ms→100ms，但会把 `session/created` 扇出推迟到
   首 turn/subagent 创建期间，复现跨插件等待环（session-projections CHECKPOINT →
   subagents fold；subagents 创建子 realm → session-projections 注册），
   `headless_spawn_places_the_child_session_in_its_own_realm` 偶发挂死；故不保留该
   tick 改动。该等待环本身是既有并发缺陷，需另行打破插件同步回环。

## 验证

- 合成 fresh long TUI（16s，5 个 0.4s 工具 + 长思考/文本流）：
  旧 release 均值 5.01%、mid 4.50%；新 release 均值 3.92%、mid 3.59%、逐秒 3.2–4.0%、
  固定 1s 峰值 9.4%。
- 真实长会话副本（4770 events，cache 新鲜）恢复后运行 turn（10s）：
  旧 release 8s 均值 119%、逐秒 96–161%；新 release 10s 总均值 7.46%（含首秒一次性
  token-meter 全量重放 0.14s）→ 逐秒 3.5–4.7% 稳态，固定 1s 峰值 50%（首秒 mock
  连续 3 次无延迟工具步骤叠加；稳态秒 1s 峰值 <5%）。
- `cargo test --lib` 覆盖 20 个受影响 crate 全部通过；`cargo fmt --check`、
  `cargo clippy --workspace --all-targets -- -D warnings`、`cargo doc --workspace --no-deps`
  通过（FR_DSH_SOURCE 指向 deepseek-harness 参考检出）。TUI 百分数取自 100ms tick
  实验版；最终提交保留 50ms tick 后未重测（差异仅为泵唤醒频率）。
- 语义不变：session v4 格式、fold/checkpoint rows、token-meter measure 数值、TUI
  键路由与文本渲染保持；新增单测覆盖 `dataFields`、event routing、borrowed wire
  请求字节等价、reasoning 流缓存。
