# review.md 修复实施记录（2026-12-20）

## M3 质量与健壮性

- **M3-1**：`fr-schedule/occurrences.rs` 的 `time_parts` 与 daily/weekly/next/latest 链改为 `Result`，
  新增损坏时间不 panic 回归测试（fr-schedule 27 tests）；`fr-compaction/session_view.rs` 的 refold 改为 `Result`；
  `fr-mcp`/`fr-config` 两处 panic 复核为 `#[cfg(test)]` 内测试代码；生产 `.lock().expect` 329 处改为
  `PoisonError::into_inner` 恢复。
- **M3-2**：新增 rlib `fr-host-link`：集中 `Vtable(pub HostExports)` + `HostLink`（唯一 `unsafe impl Send/Sync`）
  与 `read_host_slice`；29 个 HostLink crate 全部迁移（含 fr-sdk/fr-acp 保留 `Link` trait），
  fr-web-gateway Vtable / fr-web VtableCaller / fr-subagent-acp / fr-mcp-core 同步收敛；
  所有 shell 的 `std::slice::from_raw_parts` 复写改为 `fr_host_link::read_host_slice`（98 文件）。
- **M3-3**：`fr-timeout` 新增 `WaitToken`/`WaitOutcome`/`wait_until`/`wait_for`（Condvar + AtomicBool，
  信号/取消即时唤醒，超时返回 TimedOut，正常 signal 返回 Ready），新增 3 个行为测试；
  生产 `thread::sleep` 全部替换为 `WaitToken::new().wait_for(...)`（当前生产 sleep=0，测试夹具保留）。
  **阻塞调用审计**：当前生产 `block_on` 共 3 处——
  `fr-tui/plugin_shell/ui_loop.rs:312`（TUI 插件线程探针）、`ui_loop.rs:346`（TUI 插件线程事件循环）、
  `fr/src/main.rs:330`（宿主主线程启动 `boot_and_serve`）；均不在核实例锁持有期、不在外部回调线程，
  无 `futures::executor` 生产调用。其余 34 处 `block_on` 均位于 `#[cfg(test)]` 测试代码/测试夹具（llm
  adapter 测试 helper、fr tests/* 等），登记为测试专用、不进入生产等待路径。
- **M3-4**：新增纯 std rlib `fr-fs-util`（`read_to_string_bounded`/`read_bounded`/`BoundedReadError`，
  分级上限：配置/设置 8 MiB（`CONFIG_LIMIT`/`SETTINGS_LIMIT`），工具/compaction/快照 64 MiB，
  session 单行 `SESSION_LINE_LIMIT`）；生产 47 处 `fs::read`/`read_to_string` 全部迁移（其余为测试夹具），
  `fr-session` JSONL 扫描器加入单行上限并映射 `PersistError::Corruption`；新增超限/缺失/非 UTF-8/
  目录/符号链接测试。
- **M3-5**：新增 `scripts/audit-unwraps.py`（生产代码按文件计数 + `doc/unwrap-baseline.json` ratchet）与
  `doc/unwrap-baseline.json`（当前 398 处/137 文件）；按入口路径逐点清除 A 级 panic：fr-tools-builtin
  activation/goal_service/goal_tools/tools/sre_tools/wsd_tools/skill_filesystem/user_questions，
  fr-web-api roster/session，fr-subagent catalog/projection，fr-tui aux worker spawn，fr-hooks 扩展错误路径；
  其余固定常量/断言保持 B 级并由基线约束。
- **M3-6**：新增 `scripts/check-size.py`（阈值 1500/2500/800/1000 + 基线 + ratchet：
  include!/internal-test/unsafe Send-Sync/production sleep/mount）、`scripts/check-deps.py`
  （`cargo tree -d --workspace --locked` + `doc/dependency-baseline.json` allowlist，不升级/不 patch）
  并接入 `scripts/check.sh`；基线文件 `doc/size-baseline.json`（M4 后移除 App.tsx/TrajectoryTable.tsx 条目）。

## M4 Web 前端

- `web/src/App.tsx` → 27 行组合根；新增 `web/src/app/use-session-stream.ts`（client/stream/follow/control/
  refreshSessions）、`use-session-actions.ts`（预设/行操作/上传草稿/发送/取消/目标/导出/命令）、
  `use-workspace-shell.ts`（侧栏/dock/settings/welcome/presets/shortcuts）、
  `use-approval-question-bridge.ts`（审批/问题 bridge/等待）、`use-session-surface.tsx`（时间线/滚动/slash/
  composer/intake）、`AppView.tsx`（纯展示）；`web/src/session/timeline-view-model.ts` 纯 selector
  （`deriveTimelineView`/`deriveConversationPhase`/`deriveHeaderTitles`/`readOnlyReasonOf`）。
- `TrajectoryTable.tsx` → 23 行入口；拆出 `trajectory/model.ts`（789 行纯模型）、`media.tsx`（603）、
  `icons.tsx`（76）、`inspector-panels.tsx`（532）、`controller.ts`（675）、
  `TrajectoryVirtualList.tsx`（361）、`TrajectoryInspector.tsx`（601）；导出类型/行为不变。
- 新增 `web/src/api/errors.ts` 判别联合（`TransportError | DomainError | ValidationError | UnavailableError`，
  保留 `Error` 子类/用户可见文案/cause）；web/src 111 处泛型 `throw new Error` 全部替换并补
  `web/tests/api/errors.test.ts`；当前 `rg 'throw new Error' web/src` 为 0。
- 验证：`cd web && npm run typecheck`、`npm run test`（36 files / 501 tests 全绿）、`scripts/check-web.sh`。

## M5 环境事实与文档

- 新增 `crates/fr-config/src/process.rs` 启动期环境快照；`fr` main 安装快照；50 文件/83 处生产
  env 读取从 `std::env::var*` 收敛到 `fr_config::process::*`；`doc/env-inventory.md` 记录全部 `FR_*` 清单。
- 根 `AGENTS.md` crate map 更新为 83 workspace members / 12 rlib 支撑件（新增 `fr-host-link`、`fr-fs-util`），
  补新 crate `AGENTS.md` 与 crates/fr-config、fr-timeout、fr-session 契约卡说明；新增
  `doc/env-inventory.md`、`doc/review-remediation-2026-12-20.md`。

## 提交与回执

- M4 Web 提交：`edac156`；M3 质量修复 + M5 环境收口提交：`e5d2176`。
- `FR_DSH_SOURCE=... ./scripts/check.sh` 最终回执 exit 0（`all gates passed`，日志 `/tmp/review_m5_check_sh3.log`），含 build/fmt/ratchets/clippy/test/doc/知识三门。
- `scripts/check-web.sh` exit 0（typecheck + vitest 36 files / 501 tests + vite build）。

## 结构债务预防补全（2026-12-21）

- `scripts/check-size.py`：新增软阈值预警（Rust 生产 800/测试 1500、TSX 500、TS 600）；结构 ratchet（`parts/`、编号文件、深层 tests 目录、逐文件内联测试模块 526 初始基线）；生产直接访问 ratchet（插件直接 `env::var*`、裸 `fs::read*`、`from_raw_parts`、`.lock().expect(` 均清零）；基线 stale 失败；`--write-baseline` 仅允许下降，增长必须 `--allow-growth "<reason>"` 并写入 `growth_approvals`。
- `scripts/audit-unwraps.py`：A 级边界路径增长即使带 `--allow-growth` 也拒绝（当前 48 站点/28 文件）；逐文件精确基线，下降后不更新基线也会 stale 失败；增长写入 `growth_approvals`。
- `scripts/check-deps.py`：新增/版本变化/清洁 stale 均失败；增长必须 `--allow-growth "<reason>"` 并记录批准账本；支持 `--json`。
- `scripts/debt-report.py` + `doc/debt-trend.jsonl`：周期债务报告与趋势 delta；`scripts/check.sh` 已接入只读报告。
- 文档/流程：`doc/quality-gates.md`、`doc/commit-template.txt`、根 `AGENTS.md` 增补结构与 6 问评审规则；新增 `.github/workflows/quality.yml` 在 CI 复用固定 dsh commit + `scripts/check.sh` + `scripts/check-web.sh`。

## 验收命令

```bash
FR_DSH_SOURCE="$HOME/project/reference/cordis/deepseek-harness" ./scripts/check.sh
python3 scripts/check-size.py --summary
python3 scripts/check-deps.py
python3 scripts/audit-unwraps.py
cd web && npm run typecheck && npm run test && npm run build
```
