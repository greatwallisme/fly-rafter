# M1 验收记录（headless）

> 记录日期：2026-11-14
> 验收基线：PRD v1.2 第 20 节 M1 六条；workspace 版本 0.1.0；Rust 工具链 1.99.1。
> 本文件是验收证据索引与基准数字的落盘面；日常门禁仍以 `scripts/check.sh` 与合约 lifecycle 为准。

## 1. 六条验收标准与证据

| # | 验收标准（PRD 20） | 证据载体 |
|---|---|---|
| 1 | `fr headless "任务"` 走通完整 turn 周期并产出 v4 会话文件 | 合约 `specs/generated/task-req-fr-headless-headless.spec.md`（lifecycle 33/33，2026-11-14 回执）；`crates/fr/tests/headless_run.rs`；会话 v4 契约 `task-req-fr-session-v4.spec.md` |
| 2 | `--json` 事件流通过 schema 校验 | `json_run_completes_with_the_first_and_last_frames_pinned`；quality 合约「wire 一致性三面」 |
| 3 | 与 dsh 会话日志逐事件同型（工具名/事件类型/字段名 diff 为空） | `golden_dsh_log_rebuilds_the_frozen_request_messages`、`headless_session_log_matches_the_frozen_dsh_structure`；fixture 由 `scripts/gen-golden-session.py` 物化 |
| 4 | 审批 fail-closed、`--session-id` 续用、abort 补偿各有集成测试 | `request_without_answerers_fails_closed_with_audit_pair`、`missing_channel_or_agent_fail_closed`（审批）；`resume_path_adopts_and_rechecks`（续用）；`sigint_mid_run_repairs_the_orphan_on_resume`（abort 补偿） |
| 5 | `fr dump-config` / `dump-config-schema` 可用 | `crates/fr/tests/dump_cli.rs`（dump、schema、complete 与诊断三族） |
| 6 | 质量门四关全绿 | `scripts/check.sh`（构建前置 + fmt/clippy/test/doc + 知识三门）；最近全量回执见 `.planning/2026-10-21-agent-spec-contracts-from-prd/progress.md` 2026-11-14「36h 收口回执」 |

M1 的插件形态验收（全部组件以 dylib 工件经真实装载走通）由
`headless_assembly_boots_real_dylibs` 与 `provider_wiring` e2e 承载；宿主仅做装配、
事件泵与入口分发。

## 2. 基准数字

环境：Linux 6.12.113+deb13-amd64；cargo 1.99.1；`bench` profile（优化构建）；
2026-11-14 实测。criterion 报告写入 `target/criterion/`（不入库）。

| 基准 | 路径 | 时间（中位） | 吞吐 |
|---|---|---|---|
| `assistant_stream/dispatch_100k` | listener 注册表 + 批量 wire mirror，100,000 帧 | 15.97 ms | 6.26 M 帧/s（约 160 ns/帧） |
| `derive_messages/cold_1k` | 1,000 消息日志的冷投影 | 59.65 µs | 16.76 M 消息/s |
| `derive_messages/tail_growth_1k` | 预热缓存后追加 1 条并投影 1,001 条消息 | 67.02 µs | 14.92 M 消息/s |

对照 PRD 22 的验收下限：`stream_dispatch_meets_the_m1_benchmark_floor` 断言 100k 帧
在 5 s 内完成；实测 15.97 ms，余量约 313 倍，满足「批量分发为硬性要求」的验收口径。
`derive_messages` 的尾增长路径仍物化全部投影消息（缓存消除的是节点重扫，不是输出
构建），因此两条路径同量级；这是 dsh `deriveMessages` 的返回形态所决定的行为。

## 3. 复现

```sh
cargo bench -p fr-agent-loop --bench stream_dispatch -- --noplot
cargo bench -p fr-session --bench derive_messages -- --noplot
```

基准夹具与生产装配同路：stream 侧使用 `AgentEvents` 的 listener 注册表与批量 mirror；
derive 侧使用 `Session::append_surface` + `derive_messages` 的公共 API。
