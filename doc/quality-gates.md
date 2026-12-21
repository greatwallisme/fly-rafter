# 结构红线与债务预防规则（M5 补全）

目标：**新增即合规，存量只降不升**；所有规则尽量变成 `scripts/check.sh` 的自动门禁，评审只处理例外。

## 1. 体量与结构红线

| 对象 | 硬阈值（失败） | 软阈值（预警） |
| --- | ---: | ---: |
| 生产 Rust `.rs` | 1500 行 | 800 行 |
| 测试 Rust `.rs` | 2500 行 | 1500 行 |
| Web 组件 `.tsx` | 800 行 | 500 行 |
| Web 控制器 `.ts` | 1000 行 | 600 行 |

- 新文件超过硬阈值会直接失败；生产/测试文件超过软阈值会在 `check-size.py --summary` 与债务报告中预警，应在继续加功能前先拆职责。
- 禁止：`parts/` 目录、编号文件（`1-...`/`01_...`）、`src/**/tests/**` 深层测试目录、新内联 `#[cfg(test)] mod <name> { ... }`。测试放同目录 `foo/tests.rs`、`tests_<theme>.rs` 或单层 `test_support.rs`。
- 共享机制只允许一个实现：HostLink/Vtable → `fr-host-link`；有界读取 → `fr-fs-util`；文件系统域与策略围栏 → `fr-fs-domain`；可取消等待 → `fr-timeout::WaitToken`；环境读取 → `fr-config::process`。新增 crate 不得复制这些包装。

## 2. 自动 ratchet 清单

`scripts/check-size.py` 检查并 ratchet：

- `include!`、`internal-test` feature、`unsafe impl Send/Sync`、`unsafe impl ... HostLink`、生产 `thread::sleep`、`.mount(`；
- 结构红线：`parts/`、编号文件、深层 tests 目录、内联测试模块数及逐文件计数；
- 生产直接访问：插件内直接 `env::var*`、裸 `fs::read*`、`from_raw_parts`（`fr-host-link` 外）、生产 `.lock().expect(`；
- `LoopDriver` 所有权边界：`loop_driver_pub_fields` 与 `loop_driver_impls_outside_engine` 基线归零，禁止在 `driver/loop_engine*` 外实现 `LoopDriver` 或暴露公共字段。

`scripts/audit-unwraps.py` 检查并 ratchet 生产 `unwrap/expect/panic!/unreachable!/todo!/unimplemented!`：

- 逐文件精确基线：任何增加或新文件失败；减少后必须同步降低基线（stale 失败）。
- A 级边界路径（`plugin_shell`、`service`、`persist`、`transport`、`adapter`、`runner`、`web-api`、`dispatch`、`lifecycle`、`read/io/backend`、`provider`、`manager_impl`、`main.rs`、`host.rs`、`link.rs`、`wire_seams`、`config.rs`）**永远不允许增长**，即使 `--allow-growth` 也会拒绝；必须改返回 `Result` 并补错误路径测试。
- B 级固定常量/不变量增长只能通过 `--write-baseline --allow-growth "<理由>"`，理由写入基线 `growth_approvals` 并进入 diff 评审。

`scripts/check-deps.py` 检查 `cargo tree -d --workspace --locked`：

- 新重复依赖族、版本集合变化、或基线中已消失的旧项（stale）都会失败；
- 新增/变化必须 `--write-baseline --allow-growth "<理由>"`，保持不强制升级、不加 `[patch]`、不破坏静态链接红线。

## 3. 基线更新纪律

```bash
# 只减不增（清理/下降）直接写：
python3 scripts/check-size.py --write-baseline
python3 scripts/audit-unwraps.py --write-baseline
python3 scripts/check-deps.py --write-baseline

# 确需增加/变化（必须有评审理由，写入 growth_approvals）：
python3 scripts/check-size.py --write-baseline --allow-growth "<为什么必须增加、能否拆分/消除>"
python3 scripts/audit-unwraps.py --write-baseline --allow-growth "<同上；A 级路径仍会被拒绝>"
python3 scripts/check-deps.py --write-baseline --allow-growth "<来源 crate 与升级条件>"
```

- 禁止用 `--write-baseline` 把新债静默正常化；`--allow-growth` 的 diff 必须审阅理由与条目。
- 禁止用 `#[allow]`、放宽 lint、删测试、`--test-threads=1` 绕过门禁。

## 4. 评审 6 问（提交前逐项确认）

1. 是否复制了已有跨 crate 机制（HostLink、env、bounded read、WaitToken、锁恢复）？
2. 是否新增直接 `std::env::var`、生产 `thread::sleep`、裸 `fs::read`、A 级 `unwrap/expect`？
3. 是否新增超限文件/让超限文件变大？测试是否放错目录或新增内联测试模块？
4. 是否新增重复依赖版本、改变版本集合或绕过 `--locked`？
5. 是否改变公共 API 路径/入口文件路径？若拆分，是否保留 `pub use`/路径兼容？
6. 是否同步错误路径测试、`AGENTS.md`、crate map、基线理由和 `review.md`/计划记录？

## 5. 周期债务报告与趋势

```bash
python3 scripts/debt-report.py            # 只读报告 + 与上次快照差异
python3 scripts/debt-report.py --record   # 追加 doc/debt-trend.jsonl（随债务治理提交或周期归档）
```

报告包含：超限文件数、软阈值预警数、ratchet 事件数、内联测试模块数、生产 sleep、unsafe Send/Sync、unwrap 总数/A 级站点数、重复依赖族数。`scripts/check.sh` 已内置只读报告；每轮迭代应审阅趋势，指标只允许下降。

## 6. 门禁与限制

- 正式门禁是本地 `FR_DSH_SOURCE=... ./scripts/check.sh` 与 `cd web && ./scripts/check-web.sh`，提交说明必须带验证回执（模板见 `doc/commit-template.txt`）。仓库同时提供 `.github/workflows/quality.yml`，在 CI 中拉取固定 commit 的 deepseek-harness/dougong 并原样复用 `scripts/check.sh` + `scripts/check-web.sh`，不另建阈值；既有规则仍禁止安装 pre-commit 钩子。CI 对 AGENTS 已登记的负载敏感 e2e flake 族（`host_boot`/`provider_wiring`/`headless_run`/`sdk_flow`/`acp_delegate`/`tui_smoke`）在测试失败时自动整门重试一次；永久失败重试后仍失败，lint/build 错误不重试。
- 软阈值只是预警，不阻塞；硬阈值、结构和 ratchet 失败必须修复或按上面的 `--allow-growth` 评审流程更新基线。
