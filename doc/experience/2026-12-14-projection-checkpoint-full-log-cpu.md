# 2026-12-14 TUI/长会话思考期 CPU 峰值根因：投影 checkpoint 全量日志重传

## 现象与复现

- 进程：`fr --profile tui`（单进程多插件，TUI 会话）。
- 用户在模型思考/流式期间看到单核 >50%。此前两轮 TUI 渲染/内存优化未解决。
- 采样 `/proc/<pid>/task/*/stat`（50ms，75s）显示周期性爆发：每次持续约 1.5–2s，
  进程合计约 1.7 CPU-s/s；单线程 `dougong-lane-3` 在爆发内连续 ~85–100% 单核，
  其余约 14 个 `dougong-lane-*` 线程逐个各跑 ~0.1–0.3s；`fr-tui:ui` 仅 ~8% 均值
  （稳态渲染 release bench 0.2–0.5ms/帧）。不是 TUI draw/markdown/reasoning cache。
- 同窗口 session log 的 `step/end` / `tool/result` 事件后约 5s（模型开始下一段
  长时间思考时）出现爆发；`session_projcache` 记录文件 mtime 恰好落在该 5s
  定时点（如 step/end 23:29:12.143 → 缓存写入 23:29:17.307）。
- 代码链：`fr-session-projection-cache` 5s write-behind worker →
  `session-projections#CHECKPOINT` → `SpColdRead::cold_read` 读整份 live log →
  对每个已注册 fold 单元（TUI 装配 15 个：agent 3 + token-meter 3 + subagent 4 +
  session-title 2 + permission-presets 1 + sandbox 1 + time-context 1）调用 fold；
  `WireFoldCaller` 无论 `fromSeq` 都把完整 `events` 数组 JSON 序列化发送；
  各 fold 端点再整段解析 JSON 后才按 `fromSeq` 跳过已折叠行。
- 微基准（当前会话 raw JSONL 7,888,786B / 2168 events）：15 个完整 payload 共
  118,334,040B，编码 483ms + 解码 473ms ≈ 0.96s 单核，还不含 15 个接收端与
  cold read 的 JSON 解析/分配。会话越长，每次 checkpoint 越重；timer 在思考期
  触发，因此表现为“边思考 CPU 飙高”。

## 修复

1. `ColdLogRead::cold_read_from(id, from_seq)`：live `SESSION_READ` 已有
   `from`/`to` 切片；checkpoint 按所有 fold 单元最小 `observedSeq+1` 只读尾部
   （无 cell 的首次加载仍从 0 全量；detached persisted 冷读保持全量回落）。
   `STATE_OF` 对已有 cell 也从 `observedSeq+1` 续读。
2. `WireFoldCaller`：`fromSeq` 存在时只发送 `seq > fromSeq` 的事件（`seed` 已含
   历史状态，全部端点本来跳过 `seq <= fromSeq`）；改用借用 `FoldRequest` 结构，
   不再构造中间 `serde_json::Value` 树/克隆整个 events。
3. `SpColdRead` 用 typed serde struct 直接反序列化 live/cold reply，去掉
   “整份 Value 解析 + events 深拷贝”。

可观察语义不变：checkpoint rows、state-of 值、六个投影方法与 `SESSION_READ`
协议都不改。回归钉测：`checkpoint_resumes_from_the_folded_watermark_and_only_folds_new_rows`、
`fold_request_events_drops_the_seeded_prefix`、`state_of_reuses_the_folded_cell_and_requests_only_the_tail`、
`wire_fold_caller_sends_only_rows_past_from_seq`；投影 contract/scenarios 与 bind
脚本同步，lifecycle 10/10。门禁：`cargo test -p fr-session-projections` 43/43、
`cargo clippy -p fr-session-projections --all-targets -D warnings`、`cargo doc`、
`cargo fmt --check` 全绿。
