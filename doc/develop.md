# 开发纪律（develop 分支强制规则）

本文件是 Fly Rafter 的日常开发行为规范，与 `AGENTS.md`、`doc/quality-gates.md`、`doc/commit-template.txt` 配套生效。**所有后续开发必须在 `develop` 分支上进行**；`master` 只作为已验收的发布/里程碑快照，禁止直接向 `master` 提交日常开发改动。

## 1. 分支与推送规则

- 当前集成开发分支：`develop`（从 `master` 的验收点创建）。
- 默认流程：
  ```bash
  git switch develop
  git pull --ff-only github develop   # 首次创建后先建立跟踪
  # 开发、验证、提交
  git push github develop
  ```
- 允许为大型任务从 `develop` 切短生命周期主题分支，但必须**回流合并到 `develop` 后**才进入下一阶段验证，最终合入/推送 `develop`；不得绕过 `develop` 直接向 `master` 合并。
- `master` 仅接受经过 `develop` 验证的合并/发布提交；发布前确认 `develop` 的 CI 全绿，再合并。
- 禁止强推已共享的 `master`；`develop` 也禁止 `push --force` 覆盖他人提交。
- 禁止用 `--no-verify` 等方式跳过本地门禁；仓库不安装 pre-commit 钩子，靠强制检查与提交回执保证纪律。

## 2. 开工前必读

1. 根 `AGENTS.md`（项目约束、文档地图、构建/测试命令）。
2. `doc/quality-gates.md`（硬/软阈值、结构红线、基线更新纪律、评审 6 问）。
3. 目标 crate 的 `AGENTS.md`（provide/inject/listen、关键文件、失败面、测试约定）。
4. 涉及 Web 时读 `web/AGENTS.md`；涉及需求/合约时读 `doc/prd.md` 与 `specs/generated/`。
5. 大改动先用 `/planning-with-files` 在 `.planning/` 落计划，逐项验收，不跳过条目。

## 3. 开发纪律硬规则

### 3.1 结构与拆分

- 生产 Rust `.rs` ≤1500 行、测试 `.rs` ≤2500 行、Web `.tsx` ≤800 行、控制器 `.ts` ≤1000 行；超过软阈值（800/1500/500/600）必须在继续加功能前拆分。
- 禁止 `parts/`、编号文件、`src/**/tests/` 深层目录、`include!`、`internal-test` feature。
- 测试不写新内联 `#[cfg(test)] mod`；使用同目录 `foo/tests.rs` / `tests_<theme>.rs` / 单层 `test_support.rs`。
- 拆分保留入口文件路径、公共 API 路径与 `pub use`/re-export；同步更新 crate `AGENTS.md` 与根 `AGENTS.md` crate map。

### 3.2 单一机制只允许一个实现

- 宿主 vtable/HostLink/`read_host_slice` → `fr-host-link`，新 crate 不得复制 `HostLink`/`Vtable`/`unsafe impl Send/Sync`。
- 可取消等待 → `fr-timeout::WaitToken`；生产代码禁止新增 `thread::sleep`。
- 有界文件读取 → `fr-fs-util`（选择明确上限级别：`CONFIG_LIMIT`/`SETTINGS_LIMIT`/`TOOL_READ_LIMIT`/`SESSION_*`/`ARTIFACT_READ_LIMIT`）；禁止裸 `fs::read*` 整读外部输入。
- 进程环境 → 入口 `fr` 启动期 `fr_config::process::install_process_snapshot()`；插件/rlib 禁止直接 `std::env::var*`，统一 `fr_config::process::{var,var_os,vars}`；新增 `FR_*` 同步 `doc/env-inventory.md`。
- 锁中毒统一 `PoisonError::into_inner` 恢复；生产禁止 `.lock().expect(...)`。

### 3.3 错误与 panic

- A 级边界路径（反序列化/持久化/文件/网络输入、服务 RPC `call`/`dispatch`、插件 activation）禁止新增 `unwrap/expect/panic!/unreachable!`；改为 `Result` 并补错误路径测试。
- `scripts/checks/check_unwraps.py` 逐文件精确 ratchet；A 级路径增长即使带 `--allow-growth` 也被拒绝。
- B 级固定常量构造/不可恢复配置断言可保留，但必须同步基线并在评审说明；不得用批量替换掩盖语义。

### 3.4 依赖与构建红线

- 不强制升级、不新增 `[patch]`、不违反 AGENTS 的版本 pin（portable-pty 0.9 / ratatui 0.29 等）和静态链接红线（禁 openssl-sys/native-tls/系统链接库）。
- 依赖命令使用 `--locked`；新重复依赖族或版本变化必须更新 `doc/dependency-baseline.json` 并写 `--allow-growth "<reason>"`。
- 静态 musl 发货遵循 AGENTS 方案 A（显式 `--target x86_64-unknown-linux-musl` + 禁用 crt-static + 链接器包装器）。

### 3.5 测试与验收

- 每个提交前必须：
  ```bash
  FR_DSH_SOURCE="$HOME/project/reference/cordis/deepseek-harness" ./scripts/checks/check.sh
  # 涉及 Web 时：
  ./scripts/checks/check-web.sh
  # 结构门槛（check.sh 已包含）：
  python3 scripts/checks/check-size.py
  python3 scripts/checks/check-deps.py
  python3 scripts/checks/check_unwraps.py
  ```
- 全量测试失败先按 AGENTS 的 flake 判例隔离复跑，第一嫌疑永远是自己代码；禁止 `--test-threads=1`、删断言、放宽 lint 或 `#[allow]` 掩盖。
- 长测试任务遵守「单实例、全量落盘 `/tmp`、只跑一次、解析脚本与运行解耦」；测试数不得无故减少。
- 新增行为/错误路径必须补对应测试；修改 `specs/generated`/需求时跑知识三门与生命周期门。

### 3.6 基线与门禁

- 默认禁止任何基线增长；`--write-baseline` 只允许下降/清理。
- 确需增加/变化时使用：
  ```bash
  python3 scripts/checks/check-size.py --write-baseline --allow-growth "<为什么必须增加、能否拆分>"
  python3 scripts/checks/check_unwraps.py --write-baseline --allow-growth "<为什么是 B 级；A 级会被拒绝>"
  python3 scripts/checks/check-deps.py --write-baseline --allow-growth "<上游来源与升级条件>"
  ```
  理由进入基线 `growth_approvals` 并必须在评审中解释；stale 基线必须同步下调，不能留下增长空间。
- 不允许通过修改脚本阈值/删除检查/放宽 lint 来让门禁变绿；阈值和规则变更属于基础设施变更，需单独说明与验证。

### 3.7 回归与运行健康原则

- 禁止以局部单测通过、`cargo test` 全绿或质量脚本退出 0 作为完成标准；必须在真实入口、真实插件装配和真实输出边界上验证行为。
- 回归验证必须覆盖真实生产链，不得用直接注入内部状态或绕过装配的 mock 冒充端到端。
- 每个缺陷修复必须附带能在修复被回退时失败的回归守卫；不满足该条件的测试不计入回归覆盖。
- 真实运行日志是验收输入：新增的 `[error]`、新的错误签名、同类错误风暴、未处理的重入或死锁、重试风暴都视为回归，不得留待后续处理。
- 禁止通过抬高日志级别、过滤日志、改文案、放宽断言、删除测试或随手更新快照来让门禁变绿。
- 性能与自旋问题必须覆盖失败分支和空转路径，并用可重复的 liveness/资源计数预算验证；墙钟 CPU 只能作为趋势证据，不能替代可重复断言。
- 跨插件协议、事件与持久化 schema、服务调用关系、超大回复和资源生命周期必须在结构上保证一致或可预期降级，不得依赖运行期错误日志兜底。
- 同一类问题再次出现时，必须修复结构性根因，不得继续叠加局部补丁或单点测试。
- 一个提交只处理一个主题；行为修改与重构分开；修改共享缝时必须验证受影响的相关场景。

## 4. 提交与评审

- 提交前使用 `doc/commit-template.txt` 的自查项，提交信息写明验证回执（例如 `check.sh: all gates passed`、`check-web.sh: passed`）以及任何 `--allow-growth` 理由。
  - 修复类提交还必须写明：复现场景、外层守卫、回退验证结果（移除修复后测试确实失败）、受影响共享缝/回放场景、日志错误签名变化（必须为空）。
  - 禁止把「多个不相关修复」或「行为修复 + 大重构」塞进同一提交；每个缺陷独立提交，保证可 revert、可 bisect。
- 提交后推送 `develop`：
  ```bash
  git push github develop
  ```
- CI（`.github/workflows/quality.yml`）对 `push`/`pull_request` 运行 `scripts/checks/check.sh` + `scripts/checks/check-web.sh`；**CI 未全绿前不得合并到 `master`**。
- 评审固定回答 `doc/quality-gates.md` 的 6 问，并追加回归评审：
  1. 这个测试走的是真实装配/真实事件来源，还是手工注入内部状态？
  2. 失败分支、空数据、缺服务、旧日志、超限回复、超时/自旋是否覆盖？
  3. 修复 revert 后守卫会不会红？
  4. 真实回放日志是否为零新 `[error]`、无新错误签名、无重复风暴？
  5. 是否把多个不相关改动捆在同一提交里？
  6. 若同类问题再次出现，是否应升级为结构性修复而非继续补丁？
- 发现新结构债必须当次修复或登记基线增长理由，不能口头遗留；发现新运行错误签名必须当次回退/修复，不能留到下一轮。

## 5. 周期性纪律

- 每轮/每个里程碑结束必须做一次真实运行日志审计：从 `~/.fly-rafter/logs/`（以及 Web/headless 等入口日志）提取错误签名、次数和趋势；把新签名与允许基线对比，任何未解释的新错误/错误风暴/性能回退都作为阻塞项。审计结论和相关修复/守卫写入提交或评审记录。
- 定期处理软阈值预警、inline test 基线、A 级 unwrap 存量和重复依赖；优先拆高行数文件、补齐错误路径测试。
- 定期清理 `scripts/`：核对每个脚本的真实调用方、是否在 `check.sh`/CI 阻断，淘汰已无调用方的维护脚本；禁止只增不减。
- 临时环境/调试开关不得进入 `master` 或长期停留在 `develop`；测试夹具不读取生产环境变量。

## 6. 快速检查清单

```text
[ ] 当前在 develop 分支，工作基于最新 develop
[ ] 读 AGENTS.md / doc/quality-gates.md / 目标 crate AGENTS.md
[ ] 新文件/新模块满足硬阈值与测试位置规则
[ ] 无复制 HostLink/env/fs/WaitToken/锁恢复实现
[ ] 无新增直接 env/sleep/裸 fs::read/A 级 unwrap
[ ] 只修一个主题；行为改动与重构分离
[ ] 真实装配回放通过；日志无不可解释的新 [error]/错误签名/重复风暴
[ ] 新守卫放在外层生产缝，且回退修复后会失败
[ ] 性能/liveness 计数预算不倒退（无新增自旋、重试风暴、超限回复）
[ ] check.sh 与 check-web.sh（如改 Web）全绿，回执写入提交
[ ] 基线只降不升；任何增长带 --allow-growth 理由
[ ] 未把维护/生成/手动脚本误报为测试门；脚本有真实调用方
[ ] 提交信息/文档/AGENTS/crate map/测试已同步
[ ] 推送 develop；CI quality workflow 全绿后才合并 master
```
