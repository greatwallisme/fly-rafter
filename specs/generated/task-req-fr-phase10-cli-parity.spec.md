spec: task
name: "Phase 10（CLI）：headless 权限/审批/额外可写目录 flags 与 0.4 help 文本"
tags: [requirements, cli, headless, phase10]
satisfies: [REQ-FR-HEADLESS]
---

## Intent

对齐 dsh 0.4.0-rc.1 的 headless CLI：解析 `--permission-mode <preset>`、`--approval-policy <ask|never>`、`--add-dir <path>`（可重复），按 dsh 的错误文案与校验顺序拒绝非法值；在创建/采纳 Agent 并等到 idle（含 resume 复查）之后、本次运行区间开始之前应用权限预设与审批策略，`--add-dir` 目录经 `sandbox-policy` 行配置级 `additional-writable-roots` 生效（配置缺失时在读取任务前按 dsh 文案拒绝）；`--help` 输出 0.4.0-rc.1 的 branded help 文本；`--json` 的原始扫描跳过所有取值选项的操作数。

## Decisions

- `startup` 解析 MUST 支持 `--permission-mode <preset>`（必填值；空白值拒绝 `error: --permission-mode requires a non-empty preset name`；交付前 trim）、`--approval-policy <policy>`（choices 仅 `ask`/`never`，非法值按 commander 文案 `error: option '--approval-policy <policy>' argument '<v>' is invalid. Allowed choices are ask, never.`）、`--add-dir <path>`（必填值、可重复；拼接/去重后拒绝非绝对路径或含 NUL 的值，文案 `error: --add-dir requires an absolute directory path in the execution environment`；去重保留首次出现顺序）。
- 解析 MUST 支持长选项 `--flag=value` 附加形式（含 `--permission-mode=` 空值走 action 空白校验、`--approval-policy=` 空值走 choices 拒绝）；缺值错误按 dsh 文案 `error: option '--<flag> <name>' argument missing` 并在循环内立即拒绝；未知长选项建议候选包含全部可见长 flag。
- action 校验顺序 MUST 与 dsh 一致：裸 `-` 唯一性 → 非空任务 → TTY 任务必需 → `--session-id` 空白 → `--permission-mode` 空白 → `--add-dir` 绝对性；`--json` 原始扫描 MUST 在 `--` 停止并跳过 `--session-id`/`--permission-mode`/`--approval-policy`/`--add-dir` 的操作数。
- `--help` 输出 MUST 是 dsh 0.4.0-rc.1 `docs/cli-help.md` 的 headless 块经品牌映射（`dsh --profile headless` → `fr headless`，残余 `dsh` → `fr`）后的逐字文本：Phase 10.8 已将抽取 anchor 升到 0.4.0-rc.1，`help_text.rs` 由脚本从 0.4 checkout 生成（`help_text_v4.rs` 已删除）。
- runner MUST 在读取/解析任务文本之前验证并预解析权限预设与 `--add-dir` 配置：`permission-presets#resolve {name}` 失败 MUST 原样作为运行错误返回（非 TTY/`--json` 面按其约定输出）且不创建 Agent；`--add-dir` 非空时经 `sandbox-policy#resolve {}` 校验每个请求目录都在配置级 `additional_writable_roots` 中，缺失 MUST 返回 `headless --add-dir requires the sandbox-policy row to include headlessStartup.additionalWritableRoots; check the profile overlays` 且不读取任务/不创建 Agent；`--approval-policy` 与 `--add-dir` 依赖的服务在 Phase 10.3 已迁 descriptor `optional`，缺服务时按下方 Phase 10.3 更新条目返回 dsh 运行期错误文案。
- runner MUST 在 Agent 创建/采纳、首次 whenIdle 与 resume 复查之后，且在读取运行区间起始 seq 之前应用：`--permission-mode` 经 `permission-presets#set {session,name}` 写持久预设与 knob；`--approval-policy` 先经 `approval#override-of {session_id}` 读取会话 override，与请求不同时经 `session-persistence#session-append` 追加 `{type:"approval/policy",data:{policy}}`（无用户通知，等同 dsh `setApprovalPolicy`；相同则 no-op）；`--add-dir` 不再做会话级 `register-writable-root` 注册（Phase 10.1：配置级 `additional-writable-roots` 经 `!!js ctx.headlessStartup.additionalWritableRoots` 在编译期写入 `sandbox-policy` 行，因此子代理子会话继承）；任一写入失败 MUST 使本次运行失败。
- 已知偏差（更新·Phase 10.3）：`fr-headless` descriptor 将 `permission-presets`/`approval`/`sandbox-policy` 迁 optional；缺服务时 `--permission-mode`/`--approval-policy`/`--add-dir` 在预检分别返回 dsh 运行期缺服务错误文案（`headless --permission-mode requires the permissionPresets service` / `headless --approval-policy requires the approval service` / `headless --add-dir requires the sandbox-policy row ...`），无 flag 照常运行；`fr-config` 的受限条件子集新增 `ctx.headlessStartup.additionalWritableRoots` 操作数并由 host 以保守 argv 扫描提供 facts。

## Boundaries

### Allowed Changes
- crates/fr-headless/**
- crates/fr/tests/headless_run.rs
- crates/fr/tests/quality_scope_gates.rs
- crates/fr-headless/AGENTS.md
- doc/size-baseline.json
- specs/generated/task-req-fr-phase10-cli-parity.spec.md

### Forbidden
- 不得弱化或删除既有测试/断言/源码需求条款
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得放宽 lint、删除测试或断言、使用 `--test-threads=1` 掩盖失败
- 不得把 sdk-preset profile、goal-round-driver、session-auto-resume、workspaceFiles/search 或其他后续切片混入
- 不得新增跨 crate 直接依赖、`#[path]` 模块或新的内联 `#[cfg(test)] mod`
- 不得让 `doc/size-baseline.json` 中已登记文件增长

## Completion Criteria

Scenario: permission-mode 与 approval-policy 解析并 trim
  Test:
    Package: fr-headless
    Filter: startup::tests::permission_mode_and_approval_policy_parse_and_trim
  假设 argv 同时给出 `--permission-mode` 带空白值与合法的 `--approval-policy never`
  当 解析 invocation
  那么 StartupValues 携带 trim 后的 permission_mode、approval_policy 为 never、缺省时两者皆空

Scenario: approval-policy 只接受 ask/never
  Test:
    Package: fr-headless
    Filter: startup::tests::approval_policy_choices_reject_other_words
  假设 argv 给出 `--approval-policy other`、`--approval-policy=` 与 `--approval-policy ask`
  当 解析 invocation
  那么 前两者分别以 commander choices 文案拒绝（含选项 flags 与允许值列表），ask 通过

Scenario: add-dir 必须为绝对路径且去重
  Test:
    Package: fr-headless
    Filter: startup::tests::add_dir_requires_absolute_paths_and_deduplicates
  假设 argv 重复给出同一绝对目录与另一绝对目录，另给出相对路径与含 NUL 路径
  当 解析 invocation
  那么 合法调用去重且保留首次出现顺序；非法值以 dsh 文案拒绝

Scenario: 空白 permission-mode 与非空校验顺序
  Test:
    Package: fr-headless
    Filter: startup::tests::blank_permission_mode_reports_the_domain_error
  假设 argv 给出空白 `--permission-mode` 且任务非空，或缺失任务且 stdin 为 TTY
  当 解析 invocation
  那么 非空任务时报告 `--permission-mode requires a non-empty preset name`，TTY 缺任务时仍先报告任务必需

Scenario: 缺值选项报告选项 flags
  Test:
    Package: fr-headless
    Filter: startup::tests::missing_option_values_report_the_option_flags
  假设 argv 以 `--permission-mode`、`--approval-policy`、`--add-dir` 结尾且无值
  当 解析 invocation
  那么 各自以 `error: option '--<flag> <name>' argument missing` 立即拒绝

Scenario: json 原始扫描跳过全部取值选项操作数
  Test:
    Package: fr-headless
    Filter: startup::tests::json_scan_skips_every_value_option_operand
  假设 `--json` 作为 `--permission-mode`、`--approval-policy`、`--add-dir` 的值出现
  当 解析 invocation
  那么 json_requested 为 false（不被当作真实 `--json` flag），而真实 `--json` 仍生效

Scenario: help 输出 0.4 branded 文本
  Test:
    Package: fr-headless
    Filter: startup::tests::help_text_is_the_branded_zero_four_block
  假设 读取编译期 HEADLESS_HELP 常量
  当 检查帮助文本
  那么 包含 0.4 新增的三个 flags 与示例，`fr headless` 开头，且不含未映射的 `dsh`

Scenario: headless 权限 flags 在运行区间前生效
  Test:
    Package: fr-headless
    Filter: runner::tests::headless_permission_flags_apply_before_the_run_interval
  假设 脚本化 host 记录每次 require，任务给出 `--permission-mode read-only --approval-policy never --add-dir /tmp/extra` 且会话 override 为 ask
  当 run_values 执行一次完成运行
  那么 permission-presets resolve 与 sandbox-policy resolve 先于 agent create（后者 payload 为空并返回包含 `/tmp/extra` 的配置级根），set 在首次 idle 之后、followup 之前以 `{session,name}` 调用，approval override-of 后追加 `approval/policy never`，且不调用 register-writable-root

Scenario: approval-policy 与会话 override 相同时不追加
  Test:
    Package: fr-headless
    Filter: runner::tests::headless_approval_policy_skips_an_unchanged_override
  假设 脚本化 host 的 approval override-of 返回 `{policy:"never"}`，任务给出 `--approval-policy never`
  当 run_values 执行一次完成运行
  那么 不调用 session-persistence append，运行正常完成

Scenario: 未知权限预设先于 Agent 创建失败
  Test:
    Package: fr-headless
    Filter: runner::tests::headless_unknown_permission_preset_fails_before_agent_creation
  假设 permission-presets resolve 拒绝 `permission: unknown preset "nope" (known: read-only)`
  当 run_values 以 `--permission-mode nope` 执行
  那么 返回该错误文本且未调用 agent create/resume

Scenario: 额外可写目录缺失配置校验失败使运行失败
  Test:
    Package: fr-headless
    Filter: runner::tests::headless_add_dir_missing_from_sandbox_config_fails_the_run
  假设 sandbox-policy resolve 返回不含 `/tmp/extra` 的 additional_writable_roots
  当 run_values 以 `--add-dir /tmp/extra` 执行
  那么 返回 `headless --add-dir requires the sandbox-policy row to include headlessStartup.additionalWritableRoots; check the profile overlays` 且不读取 stdin/不创建 Agent
