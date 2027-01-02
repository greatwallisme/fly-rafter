# AGENTS.md

This file provides guidance to AI coding agents when working with code in this repository.

## 项目

Fly Rafter（飞椽，命令 `fr`）：以 Dougong 为基座的 Rust 版 agent harness 系统，行为与协议 1:1 对标 deepseek-harness（下称 dsh）。全部组件均为 Dougong 插件（agent 主循环也是插件）；宿主二进制只做装配器 + 事件泵 + 入口分发。

基座与参照：
- dougong：crates.io https://crates.io/crates/dougong ，本机 `~/project/dougong`（内核设计裁决见其 `doc/research/dougong-design.md`）
- deepseek-harness：https://github.com/deepseek-ai/deepseek-harness.git ，本机 `~/project/reference/cordis/deepseek-harness`（行为权威规格：其 `docs/architecture.md`、`docs/tool-catalog.md`、`docs/config-catalog.md`）

## 当前阶段（2026-12-18）

M1-M5 已交付（headless / TUI / ACP / SDK / web 五入口，`fr --profile web`）；2026-12-20 已按 `review.md` 完成 M2 生产拆分、M3 质量修复、M4 Web 拆分与 M5 环境收口（证据见 `.planning/2026-12-20-review-full-remediation/task_plan.md`）；PRD v1.3（2026-12-17）已纳入 SSH 远程、Hooks 桥、workflow、create-worktree、webhook 与 terminal/persistent-shell/LSP 工具族。各切片账见 `.planning/2026-10-21-agent-spec-contracts-from-prd/task_plan.md`。质量基线：workspace 四关全绿（`FR_DSH_SOURCE` 硬依赖），合约 lifecycle 除既定队列外 0 fail；guard 余项=既定裁决队列（config time-context 2、session-v4 1）。合约绑定回放：`python3 scripts/specs/spec-tools.py bind-session` / `bind-config` / `bind-prompt` / `bind-tui`（draft-specs 全量重生成后按需重放，其余切片的绑定随各切片提交内联维护；非目标 spec 可 HEAD 恢复+脚本幂等复放验证）。注意：workspace 测试门与 PROMPT lifecycle 需 `FR_DSH_SOURCE=<本机 dsh checkout>`（缺席时 `sync-from-dsh.py ... --check` 钉测按设计 fail）；长测试任务按「全量落盘 /tmp、单实例、只跑一次」纪律。门禁以本地执行回执为准（提交前必须本地跑通 `scripts/checks/check.sh` 并写入提交说明）；`.github/workflows/quality.yml` 在 CI 中拉取固定 dsh commit 镜像同一 `scripts/checks/check.sh` + `scripts/checks/check-web.sh`。入口顺序 headless → TUI → ACP → SDK → web（PRD 第 20 节里程碑 M1-M5）。

SSH 远程域已按 19.2 条 141 落地：`fr-ssh`（连接/协议/流认证/ssh 服务）、`fr-ssh-helper-runtime`（`fr-ssh-helper` 可执行体）、`fr-fs-ssh`/`fr-sandbox-ssh`/`fr-subprocess-ssh`（provider 面）以及既有 `fr-tools-builtin`（`fs-backend`）/`fr-shell`（`execution-backend`）/`fr-sandbox`（`backend`）行的 ssh 委托模式；SSH 行不进入 shipped 默认 bundle，经部署 patch 插入。

## 开发纪律与分支（强制，2026-12-21）

- **所有后续开发必须在 `develop` 分支上进行**；`master` 只接受经 `develop` 验证的发布/里程碑合并，禁止直接向 `master` 提交日常改动。
- 完整开发纪律见 [`doc/develop.md`](doc/develop.md)（含结构红线/阈值与基线更新纪律）；提交回执模板见 [`doc/commit-template.txt`](doc/commit-template.txt)。
- 标准流程：`git switch develop` → `git pull --ff-only github develop` → 开发 → 运行 `FR_DSH_SOURCE=... ./scripts/checks/check.sh`（Web 改动加 `./scripts/checks/check-web.sh`） → 按提交模板提交 → `git push github develop` → CI（`.github/workflows/quality.yml`）全绿后才可合并到 `master`。
- 禁止 `--no-verify`、放宽 lint、删测试/断言、`--test-threads=1` 掩盖失败；禁止用 `--write-baseline` 无理由增加基线；基线增长必须 `--allow-growth "<reason>"` 并写入提交/评审。
- 仓库不安装 pre-commit 钩子；本地门禁回执和 CI 结果共同构成验收证据。

## 文档地图（真源优先级）

0. `doc/develop.md` —— 开发纪律与 `develop` 分支强制规则（分支、门禁、结构红线/阈值、基线更新纪律、提交/推送、CI；所有开发先读）

1. `doc/prd.md` —— 唯一需求真源（含决策记录、偏差治理规则）
2. `doc/requirements-intake.md` —— KLL 导入源（`<!-- agent-spec:requirement id=... -->` 标记块；`requirements-deferred-web.md` 存档已于 2026-12-22 清理删除）
3. `knowledge/requirements/` —— 需求文件（由 intake 导入生成的派生物；不要手改）
4. `specs/generated/` —— 任务合约（`satisfies: [REQ-*]`；`pending_*` 测试选择器待对应里程碑绑定真实测试）
5. `doc/catalog/` —— 生成式目录文档（tool-catalog 真实装配快照 / config-catalog profile 合并），`--check` 门随 quality 合约
6. `doc/dsh-web-reference/` —— Web 真机 dsh 参照（`shots/` 31 张截图 + `dom/` + `LEDGER.md` 102 条台账；Web 结构/交互真源）
7. `doc/dsh-source-notes.md` —— dsh 源码技术关键点笔记（file:line 证据，合约回灌依据）
8. `doc/tui_opt.md` —— TUI parity 审计与剩余项索引（`.planning/2026-12-17-tui-parity-opt/` 输入）
9. `doc/experience/` —— 历史故障排查与经验判例集
10. `doc/web-serving-runbook.md` —— Web 启动、端口、TLS 与远程访问运维规程
11. `doc/commit-template.txt` —— 提交回执/结构检查模板（可使用 git config commit.template）
12. `doc/size-baseline.json` / `doc/unwrap-baseline.json` / `doc/dependency-baseline.json` —— ratchet 基线（由 `scripts/checks/` 读取，只降不升）

## 常用命令

合约体系门禁（agent-spec CLI，任何需求或合约改动后必须全绿）：

```bash
agent-spec lint-knowledge --knowledge knowledge --gate                          # 0 errors 才算通过；warning 是 advisory
agent-spec requirements graph --knowledge knowledge --format json --gate
agent-spec requirements plan --knowledge knowledge --specs specs/generated --format json --gate
```

修改需求后的再生成序列（需求真源在 intake；KLL 与草稿是派生物，不要手改）：

```bash
# import 是全量再生（每个知识文件都被重写）：必须先过漂移闸，否则手工维护的正文会被
# 机械覆盖。闸脚本在临时目录跑 import，与在仓副本逐文件比对（status 行除外），意外
# 漂移即失败；--apply 在检查通过后落盘。有意修订某需求时才 --expect-drift <file> 点名。
python3 scripts/specs/spec-tools.py import-drift --apply
# import 会把 status 重置为 proposed，需重新核准（依据用户确认）：
agent-spec requirements transition REQ-FR-<ID> --to accepted
# draft-specs 是全量再生（无作用域参数），落盘必须过再生漂移闸（2026-11-25 事故闸，
# import-drift 闸同级）：--allow-new 点名本切片新草稿；NEVER 直接 rm -rf 后全量落盘
# （会把 39 份已实现合约重写回 pending_* 草稿形）。DRIFT 清单是信息性（落盘须 --land 逐份
# 点名，且 --land 只拷点名文件）；STALE/未点名 NEW/点名未发生=闸红。
python3 scripts/specs/spec-tools.py draft-specs-drift --allow-new <本切片新草稿文件名>
# 需要落盘新草稿时，闸点名放行后用 --land 拷入（只拷点名文件，其余 39 份在仓为准）：
python3 scripts/specs/spec-tools.py draft-specs-drift --allow-new <同上> --land <同上>
agent-spec requirements questions --knowledge knowledge --specs specs/generated --format json   # 反向访谈问题（blocking 才需处理）
agent-spec trace REQ-FR-<ID> --specs specs/generated --code .                                   # satisfies 追溯与 liveness
```

Rust 质量门四关（PRD 第 21 节定义，实现开始后生效；零警告零错误，禁止放宽 lint 或断言换绿灯）：

```bash
FR_DSH_SOURCE=<dsh checkout> ./scripts/checks/check.sh   # 全量门：构建前置+四关+知识三门（提交前必跑）
cargo fmt --check && cargo clippy -- -D warnings && cargo test && cargo doc
cargo test -p <crate> <test_name>   # 运行单个测试
```

全量门要点（2026-11-13 P0-2 可复现性裁决）：

- `FR_DSH_SOURCE` 为硬依赖：提示词/工具目录/CLI help 由脚本从 dsh 源抽取生成，其缺席时对应钉测按设计失败。固定参考检出：deepseek-ai/deepseek-harness，抽取面验证基于 commit `a27af8b2726eccfcbdbffc1c79b5100248bb81bc`（v0.4.0-rc.1，本机 `~/project/reference/cordis/deepseek-harness`）。
- 必须先 `cargo build --workspace` 再跑测试：e2e 套件加载真实 cdylib 插件工件（check.sh 已固化该顺序）。
- 全量并行存在已知负载型 flake 族（headless_run/provider_wiring/host_boot/sdk_flow 等）；判例形状=全量门 + 隔离复跑回执，第一嫌疑永远是自己代码，禁止 `--test-threads=1` 掩盖。
- `agent-spec guard` 按判例（结构性不可过）不纳入 check.sh：单独跑并人工分类既有队列项。
- **不得装回 pre-commit 钩子**（2026-11-16 用户裁定）。`agent-spec install-hooks` 会写入 `.git/hooks/pre-commit` 强制每次提交跑 guard，但 guard 按上述判例结构性不可过，钩子的硬门禁与「人工分类既有队列项」的执行方式直接冲突，且实测在 `detected N staged change(s)` 后不再返回、阻塞全部提交。该钩子已删除；需要跑守卫时按第 5 步手动执行。若某次操作把它装回来，先删掉再提交。

### 构建目标与 musl 动态全套件纪律（2026-12-18 用户裁定，方案 A）

`rust-toolchain.toml` 的 `targets = ["wasm32-wasip2", "x86_64-unknown-linux-musl"]` 只让 rustup 预装对应 std 组件，**不是**设置 cargo 默认构建目标（`[toolchain]` 没有默认 target 键）。不带 `--target` 的 `cargo build` 仍按 host `x86_64-unknown-linux-gnu` 构建：产物动态链接 glibc（`file` 显示 `interpreter /lib64/ld-linux-x86-64.so.2`，`ldd` 依赖 `libc.so.6` / `libm.so.6` / `libgcc_s.so.1`）。

musl 发货统一用**方案 A：显式 `--target x86_64-unknown-linux-musl` 的动态 musl 全套件**（宿主 + 66 个 cdylib 插件同 target；不写 `.cargo/config.toml` 全局默认 target，也不在 `rust-toolchain.toml` 里伪造默认目标）。插件是运行时 `dlopen` 的 `.so`，所以必须关掉 musl target 默认的 `crt-static`（否则 rustc 报 `dropping unsupported crate type`、不产出插件），并用仓内链接器包装器处理 `-lgcc_s`（Debian `musl-gcc` 没有 musl 版 libgcc_s；包装器映射到 sysroot 自带 `self-contained/libunwind.a`）：

```bash
# 宿主 + 全部插件 cdylib（实测 2026-12-18：debug workspace 1m06s，66 个 .so）
RUSTFLAGS="-C target-feature=-crt-static -C linker=$PWD/scripts/build/musl-linker.sh" \
  cargo build --workspace --release --target x86_64-unknown-linux-musl
# 产物在 target/x86_64-unknown-linux-musl/release/；核对应只依赖 musl libc：
file target/x86_64-unknown-linux-musl/release/fr   # 期望: interpreter /lib/ld-musl-x86_64.so.1
readelf -d target/x86_64-unknown-linux-musl/release/fr | grep NEEDED  # 期望仅 libc.so
readelf -d target/x86_64-unknown-linux-musl/release/libfr_headless.so | grep NEEDED  # 期望仅 libc.so
```

- **不得**出现 `libc.so.6` / `ld-linux-x86-64.so.2`（glibc），也不得出现 `libgcc_s.so.1` / `libssl` / `libcrypto`；宿主与插件的 `NEEDED` 只允许 `libc.so`（musl）。
- 运行面：目标机需有 `/lib/ld-musl-x86_64.so.1` 与 musl `libc.so`（Alpine 原生；Debian `musl` 包也提供；纯 glibc 主机需随包携带 musl runtime 或跑容器）。这是动态 musl 发布包，不是单文件纯静态（纯静态单文件需走 builtin 内嵌插件，另立 PRD 裁决）。
- 静态 musl（`crt-static` 默认）下 `cdylib` 会被 rustc 丢弃且静态 PIE 宿主无法 `dlopen` 插件——**不要**用不带上述 `RUSTFLAGS` 的 `--workspace --target musl` 冒充可运行全套件。
- 常规开发/测试仍走默认 host gnu 构建（`scripts/checks/check.sh` 不变）；musl 只作为显式 `--target` 的发布构建。
- `scripts/build/deploy-fr.sh` 默认按方案 A 构建并安装 musl 全套件；`--gnu` 改走 host gnu release；`--skip-build` 复用所选 target 的既有 release 产物。

**静态链接红线**（新增依赖、改 build.rs 或引入原生代码时逐条核对）：

- 禁止引入 `openssl-sys` / `native-tls` 等链接系统 TLS 或系统动态库的依赖；TLS 一律走 `rustls`（`aws-lc-rs` / `ring`）。
- 禁止 `#[link(...)]`、`cargo:rustc-link-lib=`、`pkg-config` 等链接系统库；确需原生代码只允许源码 vendored 静态编译（当前如 `aws-lc-sys` / `zstd-sys` / `libwebp-sys`）。
- 核对命令（应无匹配）：`cargo tree --workspace --target x86_64-unknown-linux-musl -i openssl-sys`、`-i native-tls`。注意 lock 中的 `openssl-probe` 只是 `rustls-native-certs` 的证书路径探测（当前仅在 dev-dependency `jsonschema→reqwest` 链上），**不链接 OpenSSL**，不是违约。
- glibc 专属 libc 调用（`mallopt` / `malloc_trim` 等）必须 `cfg(all(target_os = "linux", target_env = "gnu"))` 门控并提供非 gnu 空实现（`fr` / `fr-tui` 已如此）；其余平台差异走 syscall/`libc` 常量，不引入系统库依赖。

## 长时间测试任务纪律（2026-11-13 用户裁定，违反=执行错误）

适用于 `agent-spec guard` / `cargo test --workspace` / `cargo doc --workspace` / tmux 冒烟等单次耗时数分钟以上的任务。**核心：单实例、全量留盘、只跑一次、解析脚本与测试运行解耦。**

1. **全量输出落盘 /tmp**：任何长测试命令必须用 `> /tmp/<任务>.log 2>&1` 把**完整 stdout+stderr** 写进 /tmp 日志文件（禁止只留 `| tail` 截断、禁止只看退出码）。写解析脚本读该日志即可，**解析写错只需重写解析脚本，绝不再重跑测试**。
2. **单实例**：同一长任务同时只允许一个在跑。发起新实例前必须 `ps` 确认旧实例已退出；已完成/被杀掉的不再重跑，直接读它的 /tmp 日志。
3. **不许无脑重跑**：一条命令按 1 落盘跑完后，后续需求一律通过新写/改解析脚本消费已有日志；测试本身只跑那一次。
4. **前台等待不轮询**：用 `run_in_background` + 完成通知等待结果，不用前台 sleep 轮询。
5. flake 复现：先同日志路径重跑 3 次（每次一个新日志文件，不覆盖），按并发 flake 第一嫌疑=自己代码排查；不得用 `--test-threads=1` 掩盖，不得放宽断言。

## 开发工作流（agent-spec 七步合约流，2026-10-22 起强制）

需求层三开关（`lint-knowledge` / `requirements graph` / `requirements plan`，见上文）之外，每个实现任务必须按七步合约流闭环：

| 步 | 所有者 | 命令 | 要点 |
| ---- | ---- | ---- | ---- |
| 1 写合同 | 人 | `agent-spec init` 后手写四要素 | 异常场景 ≥ 正常场景 |
| 2 质量门 | 机器 | `agent-spec lint <spec> --min-score 0.7` | 对合同做代码审查 |
| 3 读合同 | agent | `agent-spec contract <spec>` | 决策、边界、完成条件三重约束 |
| 4 自检循环 | agent | `agent-spec lifecycle <spec> --code . --format json` | fail → 读证据 → 修码 → 重跑，不许改合同 |
| 5 守卫 | 机器 | `agent-spec guard --spec-dir specs/generated --code . --min-score 0.7` | 全仓合同一次验证；**手动执行，不做 pre-commit 阻断**（守卫结构性不可过，见「常用命令」节的裁定；守卫非递归扫描，必须直指 specs/generated；skipped 计 not passing；质量分阈值与第 2 步同为 0.7，不用工具默认 0.6） |
| 6 验收 | 人 | `agent-spec explain <spec> --format markdown` | 读合同级摘要，不读 diff |
| 7 盖章归档 | 机器 | `agent-spec stamp <spec> --dry-run` / `agent-spec archive` | Git trailer 建立合同↔提交溯源 |

**第 4 步纪律**：lifecycle 失败时，义务是修代码，不是改合同——改合同让验证变绿是谄媚（sycophancy）不是修复；确需修改合同（合同本身错误或场景缺失）必须先与用户沟通裁决后才可改动。

## 架构要点（需要跨文件理解的部分）

- **1:1 口径 = 行为与协议对齐**：工具名、提示词文本、会话格式、SDK/ACP wire 逐字对齐 dsh；内部结构按 dougong 插件模型重造，不镜像 dsh 的 TypeScript 模块划分
- **crate 地图**：109 个 workspace member = 宿主 `crates/fr`（`src/main.rs`：装配器+事件泵+入口分发）+ 92 个 cdylib 插件 crate（入口插件 `fr-headless` / `fr-tui` / `fr-acp` / `fr-sdk` / `fr-sdk-answerer` / `fr-web`；主循环 `fr-agent-loop`；IDE 选区感知 `fr-ide`；会话存储插件 `fr-session-store` 与投影 `fr-session-projections`、纯折叠端点激活 `fr-session-folds`；workflow 引擎 `fr-workflow-ptc`、脚本库 `fr-workflow-library`、TUI Studio `fr-workflow-studio` 与工具 `fr-tool-workflow`；SSH 连接 `fr-ssh` 与 `fr-fs-ssh`/`fr-subprocess-ssh`/`fr-sandbox-ssh` 提供者等）+ 16 个 rlib 支撑件（`fr-config`（分层/patch）/`fr-schema`（rail 声明）/`fr-timeout`/`fr-wire`（跨插件契约常量）/`fr-credentials`/`fr-mcp-core`/`fr-session`（会话库 + v4 JSONL 物理层）/`fr-session-data`（数据层与 State Map）/`fr-session-data-persisted`（持久化 provider：v4 JSONL+zstd 与 SQLite 后端）/`fr-session-title-llm`/`fr-hook-protocol`/`fr-workflow`/`fr-ssh-helper-runtime`/`fr-host-link`（集中 HostLink/Vtable 与 send-sync 论证）/`fr-fs-util`（有界文件读取）/`fr-fs-domain`（共享文件系统域与策略围栏，fr-tools-builtin 与 fr-ssh-helper-runtime 共用））。每个 crate 目录的 `AGENTS.md` 是该 crate 的局部契约卡（provide/inject/listen、关键文件、数据流、失败面、测试与合约；`CLAUDE.md` 仅为 `@AGENTS.md` 导入替身）。
- **环境事实与门禁（2026-12-20）**：入口 `fr` 在 `main` 首行安装 `fr_config::process` 启动期环境快照；插件/rlib 不得直接 `std::env::var`，统一经 `fr_config::process::{var,var_os,vars}`（测试未装快照时回退实时环境）；`FR_*` 清单见 `doc/prd.md` §5 环境适配总表与 `fr-config` 源码。`scripts/checks/check.sh` 已接入 `scripts/checks/check-size.py`、`scripts/checks/check-deps.py`、`scripts/checks/check_unwraps.py`（`doc/*-baseline.json` 为 ratchet 基线，不得绕过基线放宽阈值）。
- **结构与债务预防规则（2026-12-21 补全）**：详见 `doc/develop.md` §3 与 `doc/commit-template.txt`。硬阈值/软阈值、`parts/`/编号文件/深层 tests/内联测试 ratchet、`crates/<crate>/src` 下最多 1 层模块目录（只允许 `src/<module>/<file>.rs`，`deep_module_files=0`）、禁止普通模块使用 `#[path = "..."]` 伪装模块路径（仅既有 `fr-wire/src/services.rs` 与 `crates/fr/tests/web_entry.rs` 白名单，越界 hard fail）、直接 env/fs/from_raw_parts/lock-expect 清零 ratchet、A 级 unwrap 禁增长、`fr-wire` 依赖白名单（仅 `dougong-abi`/`serde`/`serde_json`）、`--allow-growth` 记录理由均已自动化；提交前按 `doc/commit-template.txt` 打勾。基线只能下降，任何增长必须 `--allow-growth "<reason>"` 并在评审中解释；A 级边界路径的 unwrap/expect 增长即使带理由也拒绝。
- **装配完备性纪律**（2026-11-12 /plan 缺陷判例，全文见 `doc/experience/2026-11-12-why-assembly-wiring-gaps-cross-every-gate.md`）：wire 架构下接线义务没有对象引用强制，装配错误表现为运行时 `None` 而非构造期崩溃——必须主动补载体：
  1. 勘察义务=读 dsh 对位包 `index.ts` 的**激活期 effect 全集**（register/grant/declare/listen/provide/setFactory），不是只读要移植的函数；
  2. 合同场景凡消费服务 X 的投影/状态，必须携带「提供方激活期注册 X」场景——消费方存在即注册义务存在；
  3. 跨插件接线的测试判例=**真实 setup + fake vtable** 钉测（可以 stub 服务应答，不许 stub setup 本身）；命令面 EXECUTE 走真装配链探点（tmux 冒烟）；
  4. 五道门全是合同的投影：门验证「写了的写得对」，完备性只有合同全集与真机探点两个来源——两者缺一即是盲区。
- **命名硬约束**：Rust 标识符 snake_case（禁 camelCase）；自有用户可见命名（CLI flag、配置键、crate 名）kebab-case；环境变量 `FR_` 前缀 SCREAMING_SNAKE；dsh 的 camelCase 配置键转 kebab-case；协议 wire 层（会话事件字段、工具 schema、SDK/ACP 参数）豁免、保持逐字
- **协议即会话日志**：会话只实现 v4（追加式 JSONL + 可选 zstd，世代命名永不改名）；每次 LLM 请求由 deriveMessages 从日志确定性重建并冻结（逐字节可重现，对照测试锚点）；`tool/ptc-dispatch*` 子调用不进模型历史
- **fail-closed**：审批应答链缺席或失败 → `'unavailable'`（唯一授予值 `'allowed-once'`，无持久 allow-list）；沙箱后端缺失 → `sandbox-unavailable`；绝不静默放行
- **dougong 事实**：loader 只接受整份 JSON 文档（无分层/行覆盖/YAML）——`fr.patch.yml` 分层语义由 fr-config 重建后编译为 loader JSON 再 reconcile；wasm 插件零能力 WASI（fuel/epoch/内存帽）；Invoker 消费统一 `ctx.require`，禁 `ctx.get`
- **依赖方向**（PRD 4.5）：`fr` 只依赖 fr-config 与入口插件；任何领域 crate 不得依赖入口 crate；全部插件 crate 依赖 dougong
- **范围红线**：PRD 19.1 排除清单一律不实现（语音输入、Agent Teams、浏览器、遥测、插件市场、Python SDK、会话 v0-v3 迁移链等）；发现新的不可避免偏差先记录到 PRD 19.2 并经用户确认后才可落地
- **提示词文本**：除身份句（`You are an AI agent powered by Fly Rafter.`）外全部逐字取自 dsh，且必须由脚本从 dsh 源文件抽取生成常量，禁止手抄

## 技能

most important skill: `dougong-plugin-dev`（任何 dougong 插件、ABI、WIT、loader 相关工作必用）

其他项目技能：合约工作流 `agent-spec-tool-first` / `agent-spec-intent-compiler` / `agent-spec-authoring`；文件规划 `planning-with-files`（当前计划 PLAN_ID=2026-10-21-agent-spec-contracts-from-prd，位于 `.planning/`）
