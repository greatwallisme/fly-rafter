# Task Plan: 基于 doc/prd.md 生成 agent-spec 合约 → M1 headless 实现

## Goal
将 doc/prd.md（fly-rafter 唯一需求真源）转化为 agent-spec 合约体系（已完成，1193 场景门禁全绿）；随后按 PRD 第 20 节实现 M1（headless）：约 20 个 crate、六条验收标准，质量门四关全绿。

## Phases（M1-M4 完成，M5 Web 延后；Phase 36 收尾）

### Phase 18b d — runner 集成
**Status:** complete（commit fb10a2e:lifecycle 32/32 全过 0 败 0 跳 quality 1.0;四关 receipt=0;e2e 进程级 5 场景全绿）

1. fr-schema registry 增 fr-llm-deepseek rail 声明（provider 默认 deepseek-official/model 默认 deepseek-flash/reasoning-effort 候选 off-low-high-max/base-url；additional_properties=true）+ 字符串默认读取助手
2. fr 宿主：compile_stage 烘 facts "model" 段（组合后 llm 行 config + 声明默认）；exit_watcher in-process 监听插件（听 headless/exit {code}→通道）；serve_until_shutdown select 信号 vs 退出通道；Cargo += fr-schema
3. fr-headless plugin_shell：descriptor inject [agent,session-persistence,session-query]+listen 四事件；on_event 解码入 RunnerBus；ShellState 扩展；ADOPT_FACTS 臂一次性 spawn runner 线程
4. fr-headless runner.rs：run() 移植（trim 判空/task/stdin、resolveAgent 双检+四拒+live 拒+re-check、whenIdle 事件镜像等待、followup、waitForChildren 抑制循环、flush 追平判定、summarize、exit 映射、fail 双流）；Cargo += uuid
5. 测试：runner 单测（scripted fake host）+壳监听/spawn 钉测
6. mock e2e（crates/fr/tests 进程级：TcpListener SSE+patch base-url+DEEPSEEK_API_KEY+fr bin）
7. 四关全绿 → spec 场景绑定（含新建 uncured_agent_error_fails_the_run）→ lifecycle/guard/explain/stamp 七步收口

### Phase 18 尾-22 切片队列（2026-11-05 裁决定稿：Q1A/Q2B/Q3A/Q4A/Q5 无修订）

| 切片 | 内容 | 状态 |
|---|---|---|
| 18c | fr-llm-retry 新 crate（决策 47-2A）+偿还 provider_retry | complete（lifecycle 29/31：29 过 0 败 2 skip=fiber_realm/header_reason 旧欠；四关 62 组 0 败；e2e 7/7） |
| 18d | fr-working-directory 抽移+装配行兑现（47-3A） | complete（四关 63 组 2027 过；lifecycle builtin-tools 357/0/53skip、prompt 47/47；顺带根因修复 fr-llm 代理丢唤醒+rearm 双 setup；待提交） |
|  | （Q3A：permission-presets 竞窗排查随 18e 同期） | |
| 18e | fiber_realm+竞窗排查（47-1A+Q3A） | complete（fiber_realm：lifecycle 33/34、stamp 33/34、四关全绿、commit 29a21b3；Q3A：竞窗排除=on_event 回复协议确定性缺陷，两壳修复+钉测、四关全绿待提交） |
| 18f | M1 小账清零片（header_reason+孤儿批核对+abort 补偿集成场景；Q1A） | complete（dougong 0.6.1 修复发布+词表 declare 接线+两处真实装配缺口根修；e2e 8/8；stamp：headless 33/33、agent-loop 34/34、session 99/108（9 旧欠 skip）、builtin-tools 358/410（52 队列项 skip）、compaction 26/26） |
| 19 | fr-subagent | complete（commit 61704bb+e78e2e3：clippy 128 清零+跨 crate 五件+D31 grants 根修+manager 20 测+e2e 子 realm 隔离全链；七处真 bug 根修；四关全绿 2108 测；lifecycle 五 spec 全绿；stamp 干跑+提交收官） |
| 20 | fr-mcp | complete（commit 50207e3：lifecycle 25/25 全过 quality 1.0；四关全绿；e2e 2/2） |
| 21 | fr-ptc | complete（commits 3bb3333→fd4e911→bb5e259→fc7e3fb：21a 骨架纯核/21b JS 资产+宿主 execute/21c 桥+Kernel+e2e；ptc_run 8/8、lifecycle 37/37 quality 1.0、四关全绿、用户裁 A 落地） |
| 22 | M1 收官片（对拍+批绑+标题治理 Q4A+文档评审+清零核验） | complete（22a-22h；四关全绿；16 M1 lifecycle 0 fail；guard 0 fail；pending 183 全为裁决队列；commit 2e6b611） |

### Phase 21 — fr-ptc
**Status:** complete（commit fc7e3fb：21c 下——推送路由撞号根修/JSON 注释语义/缓冲常量集中（fr-wire outbound 模块两常量）/wd 本地腿；ptc_run e2e 8/8、lifecycle 37/37 quality 1.0、四关全绿；用户裁 A=无升级不询问钉入套件）

1. 勘察 ✓（dsh 侧全读 18 文件+宿主桥四件+escalation+控制 fd+clampTimeout；fr 缝位十一锚+三执法点抽核：ptc_transport 缝 registry.rs:216/352、坍缩内建 487-556/1195、fr-sandbox escalation.rs:245）
2. 合同 ✓（本条上）
3. 实现✓（21a 骨架纯核 3bb3333；21b JS 资产八件+宿主 execute+wire 编解码+spawn 缝 fd4e911；21c 桥+声明+Kernel+e2e bb5e259→fc7e3fb；期间根修 ready 臂漏发 boot/会话壳 UPDATE 撞号 1002/wd 跨激活重入→本地腿/缓冲常量集中 fr-wire outbound 两常量）
4. 测试✓（fr-ptc 61 测+e2e 8/8 全绿；用户裁 A：无升级请求不询问=approval/asked 仅升级审计产出，负断言钉入 subdispatch_reruns_pipeline）
5. 收口✓（lifecycle ptc 37/37 quality 1.0；guard 零 fail；explain/stamp 干跑；四关全绿；commit fc7e3fb）

### Phase 22 — M1 收官片（对拍+批绑+标题治理 Q4A+文档评审+清零核验）
**Status:** complete（22a-22h；22g 清零核验：fmt/clippy/workspace test/doc 四关全绿；16 M1 lifecycle 0 fail（builtin 37/config 20/subagent 2 为既定队列 skip）；guard 0 fail（7 spec 仅 skipped 183=裁决队列）；knowledge 三门 0 errors；quality 13/13 Spec-Passing true；pending 全账 183=裁决队列；commit 2e6b611）

- **22a Q4A 标题治理** ✓ complete（commit d5f2032：intake 撤标题场景 7 枚+regen 全管线+绑定脚本图补全 39 枚+文本编辑回植；lifecycle prompt 47/47、session 100/106、config 139/314；pending session 8→6/config 180→175）
- **22b 跨切片批绑** ✓ complete（commits 93264c0 裁决 A+5e4313f 批绑：session ptc 事件 6 枚绑真测（bind-session 图 106）；bt 15 枚内联绑+5 测试扩展+_17 新测+SECTION_ROWS 钉；Phase 19 虚假绑定根修 37 枚回退 pending（ACP 五工具族=M3 队列）；lifecycle session 106/106 全过、bt 373/410 quality 1.0；fmt/clippy/test 769 全绿）
- **22c quality/scope 26 批绑** ✓ complete（未提交：quality_scope_gates.rs 12 测+register_tools_never_registers_the_excluded_names+26 枚绑定；golden+逐事件同型留 22e 钉 pending；lifecycle quality 11/2skip、scope 13/13 quality 1.0；根修 3 处=extract-session-texts.py 生成漂移/PRD 19.2 条 2/4 补引证/kebab 扫描定位声明面；详见 progress.md 2026-11-08 22c 条目）
- **2026-11-09 复核（只读）**：fr 自评审“openai/anthropic 未接线”为真——两壳 provide []、setup 不注册 adapter/route（openai/anthropic plugin_shell.rs:35-39/148-164），默认 bundle 仅 deepseek（fr.patch.yml:5-11），schema/模型轨仅 deepseek；PRD 20:720 要求 M1 三 provider 且全部插件真实 dylib 装载。旧记录 progress.md:2434 已承认“壳为桩”但未排期。**2026-11-09 用户裁 选项1：纳入 M1 收口，新增 22h；先做 22h（合同扩展+接线），再 22d→22e→22f→22g。**
- **22h provider/skills 生产接线** ✓ complete（用户裁 1A/2A/3A；单提交已入）：openai/anthropic 壳补 config 解析 + adapter/route/grant（descriptor provide llm-openai/llm-anthropic、inject llm/attachments/fs）；默认 bundle 两行 dormant（providers:{}）；fr-schema 两 rail；宿主 model facts 改读 llm-primary；skills 破环最终机制=agent-loop descriptor 声明 skills + agent-loop grant agent→builtin-tools/working-directory/approval，删 tools-builtin/working-directory/approval 的 agent inject 与 shell 的无用 agent inject；`production_deps.skills`=Some。**关键根因：grant 只授权父激活，子 realm 驱动 require skills 仍 undeclared；单边 tools-builtin→agent grant 不够，必须按上述反向后置。** 验证：LLM lifecycle 50/50 quality 1.0；agent-loop lifecycle 全过 quality 1.0；provider_wiring 6 e2e 全绿（openai/anthropic 真实装配、skills 目录到首请求、grant 破环、bundle/dump）；四关 fmt/clippy/test/doc 全绿。config/builtin lifecycle 仍被 22d/22e 既有 pending 队列阻断（非 22h 回归）。
- **22d config 默认值批绑**：pending 175 逐枚三分类——M1 已落地→绑真测；M2+/M3 面（tui/acp/sdk/commands 约 104）→保持 pending 记队列；其余默认值绑 fr-schema rail 钉测/e2e
  - **2026-11-09 用户裁 1A/2A/3A + Q4 双载体全实现**：1A=fr-session 增可选 `root` 键（显式值优先，缺省烘焙链，场景改写「可选+缺省」，dsh 必填偏离记 19.2）；2A=fr-tools-builtin rail 增必填 `sample-over-cap-glob-results`（bundle 设 false）；3A=fr-subagent rail 增必填 `provider`（spawn|fork，bundle 设 spawn，作为 subagent 工具缺省绑定，19.2 记单行双 provider 近似）；Q4=A/B 均为简化方案均不接受 → 完整实现 dsh `launch?: {kind: node-script|embedded, executable, bootstrap-path?}` 双载体（node-script 支持显式 bootstrapPath 与本地内嵌 source 载波；embedded 以 `[exe, maxMessageBytes]` + `DSH_PTC_RUNTIME_NODE=1`/`NODE_OPTIONS` 启动；persistent 仅 node-script，嵌入态在加载期拒 `Persistent PTC requires a node-script launch`）。projection-cache 默认场景由 Phase 24 已解决（rail+测试）。
  - **22d 实现与批绑已完成（待收口）**：fr-schema 新增/扩展 rail 19 组（agent-loop/system-prompt/tools/attachment/permission-presets/sandbox/session/repeat-reminder/storage + bash-local 组、compaction pruner/spill、builtin promote/sample-over-cap、subagent provider/tool-name、deepseek api-key-env、ptc launch）；bundle 修 compaction `max-inline-tokens: 12500`、tools 行去 `max-parallel-tool-calls`、tools-builtin sample-over-cap false、subagent provider spawn；fr-session/fr-subagent/fr-compaction 的 setup 接 ABI v7 config；fr-ptc launch 全链；002：fr-schema `validate_plugin_config` + 20 rail 插件 setup 激活期再校验；003/013 复合默认值测试（fr-shell/fr-session 各一）；012 profile 选择缩写 e2e；017 unchanged reconcile 测试；172/173 启动策略实现（required-id 审计 + 非必需待定容忍）+ 两 e2e；018 合同勘误（场景改为冻结 M1 名单）+ 19.2 条 45 差集清单 + dump 冻结名单测试；001/007/016 记 19.2 条 42-44 结构 N-A。bind-config-tests.py 增至 153 对。**config lifecycle：298 passed / 0 failed / 20 skipped**（17 个已定 M2+/M3 队列项 + 001/007/016 三个已记 19.2 的结构 N-A）。
- **22e 验收 3 对拍**：golden session 结构对拍测试（同任务 fr 会话日志 vs 冻结 golden：工具名/事件类型/字段名 diff 为空；6A 基准 fr 侧天然无标题面）；绑 quality spec golden_session+逐事件同型两场景。
  - **✓ complete（2026-11-09，commit 2e6b611）**：探针逮出并根修五处真缺陷——request/context holder 包装（改直接 RequestContextData）+ SystemPromptUpdate `in-history` 值；job 事件 snake_case（改 camelCase+读侧 alias）；tool 消息 isError 缺失/false 不可读（Option<bool> 恒写，连带修 --json 状态）；runtime-context 全缺（三 context-text 端点由只读 agent 改 sessionId 回退，等价 dsh `context.agent.session`）。golden 物化脚本 `scripts/gen-golden-session.py`（--check）生成 24 行 fixture+README；两测试 `golden_dsh_log_rebuilds_the_frozen_request_messages`（fr-session replay）与 `headless_session_log_matches_the_frozen_dsh_structure`（fr 二进制结构对拍）已绑定并通过。**四关全绿**：fmt/clippy --workspace --all-targets -D warnings/`FR_DSH_SOURCE` workspace test EXIT=0/`RUSTDOCFLAGS=-D warnings` doc EXIT=0；quality lifecycle **13/13 quality 1.0**。quality spec Allowed 增 `scripts/**`（物化脚本）。
- **22f 生成式文档 diff 评审** ✓ complete（2026-11-09）：五脚本 --check 全绿；真实 35 工具 schema vs dsh tool-catalog：29 逐字节一致、5 条组合/品牌差（bash/pwsh 的 FR_ 前缀+升级对、edit/write 升级对、glob false 变体）、1 alias（subagent_fork）；**评审逮出并根修** subagent 五+一工具输入根 `additionalProperties:false`（dsh 开根；删六处+回归测 `parameter_roots_are_open`）；config-catalog 15+3 行逐键评审，差异逐条归入 19.2 条 3/25/40/41/45 与 22d 裁决；详见 findings「2026-11-09 — Phase 22f」。fr-subagent 60 测绿。
- **22g 清零核验** ✓ complete（2026-11-09，commit 2e6b611）：四关全绿（fmt/clippy --workspace --all-targets -D warnings/`FR_DSH_SOURCE` workspace test EXIT=0（77 测试二进制）/doc EXIT=0）；16 M1 spec lifecycle 12 全过+builtin-tools 374/37skip+config 298/20skip+subagent 21/2skip+ptc 37/37（首扫一次 boot join_timeout 负载 flake，隔离复跑与 guard 复跑均全过）；guard 0 failed，7 spec 仅 skipped 合计 183；knowledge 三门 0 errors；pending 全账 183=tui 53+commands 12+acp 30+sdk 29+builtin ACP 37+subagent ACP 2+config 17 queue+3 结构 N-A；quality explain/stamp 干跑 13/13 Spec-Passing true。

### Phase 24 — fr-session-projection-cache（2026-11-09 用户裁：新开功能切片）
**Status:** complete（REQ-FR-SESSION-23；session lifecycle 118/118 quality 1.0；stamp 118/118；四关全绿；workspace FR_DSH_SOURCE 全绿；e2e headless 10/10、host_boot 6/6、mcp 2/2、ptc 8/8）

1. 合同 ✓：intake SESSION 块新增 REQ-FR-SESSION-23 + 11 场景 → import/accepted/三门/draft-specs/refine；非 session spec 从 HEAD 恢复（regen 冲内联绑定旧账），session spec 手工回植 18f/ensure 文本 + 23 条款/场景。
2. 实现 ✓：fr-storage 增 per-record 布局（`{version,record}` 文档、safe-key、compatibleVersions、foreign 读 absent）+ storage 根修正为 PRD 口径 `storages`；fr-session 投影注册表改 per-session cells（id+key+observedSeq），新增 checkpoint/hydrate/view（1006-1008），fold 契约扩 seed/fromSeq（permission-presets/working-directory/sandbox/subagent/token-meter 六族接 seed 尾折）；新 crate fr-session-projection-cache（config/identity/core/worker/plugin_shell，storage-domain 开户 per-record v7、写后 worker、created/event/disposed 监听、flush-all）；builtin 增 inject/listen、push 带 id/seq、created 播种、seed-pull、turn/end 生产者 checkpoint；bundle 行（200/5000）+ fr-schema rail；fr-subagent 补 session-projections grant；宿主 shutdown final_drain + cache flush-all。
3. 测试 ✓：fr-storage 34、fr-session 190、cache 15、builtin 406、各 fold 端点 seeded 测试；workspace 全测绿；e2e 26/26。
4. 收口 ✓：session lifecycle 118/118（0 skip）、stamp 118/118、explain 全 pass；知识三门绿；fmt/clippy/test/doc 四关全绿。

### Phase 25 — M2 TUI（用户裁 1A/2A/3A/4A/5A/6A：fr-commands + user-questions answerer + fr-tui + `fr tui` 入口 + tmux 脚本）
**Status:** complete（25a-25f；TUI lifecycle 67/67、commands 21/21 全过 0 skip；四关全绿；guard 0 failed；explain/stamp 干跑 Spec-Passing true；2026-11-09 用户裁 A 审批 subject DTO）

- 25b ✓：fr-commands crate（commands 服务 LIST/EXECUTE + 五内置命令逐字 + 事件声明/广播；14 测）
- 25c ✓：fr-wire（commands/goal 服务面、user-questions 注册 1202/1203、command/executed 事件）；fr-tools-builtin（answerer 注册链与 ask/timed 派发、goal 服务 1600-1606、plan-mode 控制器 + pre-step flush + narration、descriptor provide += goal）；fr-session 无需改（fr-commands ENSURE 声明）
- 25d ✓：fr-tui 投影层（markdown/diff/complete/env 四模块带出处头移植 + stderr 口径；model/ui/keys/theme 新写；64 测；clippy 零警告）
- 25e ✓：fr-tui shell（tui-startup/tui-interaction、grants、answerer 端点、事件总线、crossterm 轮询 + tokio select 主循环、非 TTY 拒绝、tui/exit）；EntryKind::Tui + tui bundle + 宿主入口选择/facts relay/exit 双监听；e2e 3/3（help/non-TTY/dump 选 tui bundle）
- 25f 剩余（2026-11-09 恢复勘察后细化）：**本轮未提交。**
  - **f1 实现缺口根修**（合同场景要求，lifecycle 纪律=修码不改合同）：① 行尾 `\`+Enter 换行（现仅 Ctrl/Alt+Enter、Ctrl+J）；② ↑/↓ 仅首/末行翻历史；③ Shift+Tab running 忽略；④ 审批卡超长改为保留尾部+顶部 `… +N more lines`（现保留头部，违反“尾部必须可见”）；⑤ running 工具卡闪烁 glyph（现静态 ●）；⑥ `/` 与 `@` 补全 120ms debounce + 候选菜单 + fuzzy 排序（现完全未接线）；⑦ kitty CSI u 探测接线（`probe_keyboard_enhancement` 现未调用）；⑧ 子代理视图（Ctrl+R 现为占位 notice，改为折叠 `subagent/catalog` 的 docked 面板）；⑨ plan-review intent 拒绝语义（非 approve 选项/Esc → `{cancelled:true}`）；⑩ 队列 discard 折叠（`agent/inbox/discarded`）。
  - **f2 测试**：① 53 个 tui 场景逐项测试（TestBackend/keys/model/env；共享场景 ≤2 绑定）；② commands 12 场景经 fake host 的内置命令 handler 测试；③ answerer serve 回环（fake HostExports：grant/register → ask park → UI reply → teardown unregister/join）；④ `crates/fr/tests/tui_smoke.rs` 驱动 tmux 脚本。
  - **f3 脚本**：`scripts/tui-smoke.sh` + Python mock SSE server（y/a/n、问题 1-9、流式 markdown holdback、双击 Ctrl+C 退出、stdout 零字节、终端恢复）。
  - **f4 收口**：选择器绑定 → lifecycle/guard/explain/stamp + workspace fmt/clippy/test/doc 四关 → 提交。**✓ 全部完成**（bind-tui-tests.py 67+21；TUI 67/67、commands 21/21；四关 EXIT=0；guard 0 failed；explain/stamp Spec-Passing true；合同 Allowed 扩 fr-approval/** + 新场景 subject；goals 服务名勘误回 dsh 逐字）。

1. 勘察 ✓（fr 侧 + dsh commands/user-questions/历史 TUI + shadow render 四份调研全落 findings）
2. 合同 ✓（裁决 Q1A/Q2A/Q3A/Q4A/Q5A/Q6A；intake→PRD→regen→三 spec；`m2-tui-contract-draft.md` 落盘；tui/commands/config lint 100%）
3. 实现：25b fr-commands → 25c 服务面（fr-wire user-questions/goal + fr-tools-builtin answerer/goal/plan-mode + fr-session 词表）→ 25d fr-tui 投影层 → 25e fr-tui 入口/宿主/tui bundle → 25f 测试与收口
4. 测试：TestBackend 键位逐项 + 审批/问题对话框 + markdown/holdback + answerer 回环 + 命令五件 + tmux capture-pane 脚本
5. 收口：四关全绿 → lifecycle/guard/explain/stamp 七步收口 → 提交

### Phase 36 — review.md 清单全批（2026-11-13 用户裁：全量清账，按建议序）

**Status:** complete（36a-36i 全收口；2026-11-14 36i 收口回执见 progress）

**批源**：根 review.md（2026-11-13 评估@79fcda0，已裁移 .planning/ 卷宗）。**执行序：36a→36b→36c→36d→36e→36f→36g→36h→36i**。

| 子片 | 内容 | 状态 |
|---|---|---|
| 36a | 文件处置：bug.md 删（fix 已入 0776da5）；review.md 移 .planning/ 卷宗+.gitignore 回退忽略行；README.md 重写现状版（M1-M4/构建/运行/限制） | complete（四裁执行：bug.md 删、review.md→.planning/review-2026-11-13.md、.gitignore 已 revert、README 重写 44 crate/M1-M4 现状/已知限制含 lsp 空壳声明） |
| 36b | P0-2 门禁可复现：重建 scripts/check.sh（原版已失；构建前置+四关+知识门禁）；CLAUDE.md 质量门段同步+FR_DSH_SOURCE 固定 commit 获取说明；干净检出端到端验证（全量落盘 /tmp、后台单实例） | complete（check.sh+CLAUDE.md/README 同步；干净 worktree@76c8dba 全门 EXIT=0；一处 headless_run 负载败隔离 11/11 绿=判例形状） |
| 36c | P0-1 pending 清账：SESSION 陈旧 1 枚核实=2026-11-11 既有裁决（review「只需重绑」与代码证据冲突，不强行重绑）→PRD 19.2 条 53 补登记；PROJECTIONS serial≥6 连绿自动化=streak e2e 已绑真测；CONFIG 10 枚随 36e/f/g 兑现后绑定（time-context 2 枚已裁延后保持 pending） | complete（commits af6ac0f/184d9b3/89a00f0：streak 自动化+绑定；系统性调试逮出 closing-message 竞态双臂全根修——臂一 runner 栅栏正能力锁存、臂二 driver 出队→提交手递窗 in-flight 计数；grantrace 证据否定 grant 竞态（dougong 无改动不发布，临时插桩/patch 已撤）；修复后 30/30 负载战役绿+四关全绿+stamp 6/6 Spec-Passing true） |
| 36d | P1-1 fr-attachment 测试隔离：ShellState 可注入 home 构造器+TempDir 化+「ambient FR_HOME 不可写也绿」隔离钉测 | complete（commit a63a2d5：with_config 构造缝+9 调用点注入临时 home+image_host_path 隐式共享真实 home 形态根修+隔离钉测；36 测全绿 clippy 零；套件对用户 home 零接触） |
| 36e | 28c F1 agents 全量（开机创建/恢复；carrier 勘察后定） | complete（commit c1821e5：用户五裁 Q1b/Q2a/Q3a/Q4a/Q5a；REQ-FR-AGENT-LOOP-12+11 场景；rail agents 行+configured-agent-identities 宿主注入键；启动三臂+drain-wait+失败包容事件+teardown join；agent lifecycle 53/53 q1.0、config 312/0/8（agents 2 枚兑现）；四关 GATES_EXIT=0；guard 2 线=既定队列；stamp 53/53 Spec-Passing true） |
| 36f | 28d F2 credentials-local 全量+TUI 仅装配层扩展（bundle 挂行+解析链经 store，无 UI 命令面） | complete（commit d82b53f：fr-credentials rlib+fr-credentials-local 插件（0600 门/watch settle/flock 写路径/CAS/dispose）+宿主 .env 分层装载根修+三 provider store 优先+TUI 装配行；credentials lifecycle 13/13 q1.0；config 316/0/4（credentials 4 枚兑现，余 lsp-stdio 2=36g+time-context 2=F4）；四关 EXIT=0；guard 零新增失败线；watch ready 竞窗与 ptc 假绿两处根修） |
| 36g | 28e/P1-2 F3 lsp 三包全量（fr-lsp/fr-lsp-stdio/fr-tool-lsp+fr-wire lsp 缝）+PRD 19.2 账本 | complete（dougong 0.10.0 发布；三 crate+abort 探针+rail+生成器分流+e2e 全落；lifecycle lsp 20/20 q1.0、tools 21/21、builtin 411/411、config 318/0/2=F4 队列；guard 零新增失败线；stamp lsp/tools/builtin Spec-Passing true） |
| 36h | P1-3 负载 flake 定位：已知族 10 连复现，第一嫌疑=自己代码排查，结论落盘（修复或文档判例） | complete（用户三裁 Q1①/Q2全项/Q3压力钉落地：**根因=dougong `Fiber::cache_state` 发布次序窗**——mirror 置 Active+wake wait_active 先于 mark_active，strict 解析查 active set ⇒ boot facts relay 伪 undeclared；实证 heal 168.871µs/467.976µs、修前 ~12%/boot。dougong 0.10.1 发布（commit 0a1b762，push+tag+crates.io 五件；CHANGELOG+release-handoff-0.10.1+压力钉 wait_active_implies_strict_resolution 500 轮）。fr 升 0.10.1+测试三加固（per-test FR_HOME gate、event_pump 全条件等待、sigint turn/start 条件等待）。验证：boot 160/160、sigint 24/24、套件 9×12/12；check.sh all gates passed；lifecycle headless 33/33、projections 6/6、config 318/0/2（既定 F4 队列）；guard=config 2 skip+session-v4 1 skip（零新增）；stamp headless true、config false（既定）、projections false（并发三验证负载下 streak 单例，隔离 3/3 绿=负载族）。commit 见下方回执） |
| 36i | P2 批：文档真源漂移（PRD 头/task_plan 头/CLAUDE.md 当前阶段/crate 描述）；criterion 基准（stream 分发+deriveMessages）；生成式目录文档纳入 --check；知识层 weak-then 告警分批收紧；首启 parked 噪音抑制；无 CI 声明入 CLAUDE.md/README | complete（用户四裁 Q1 升 v1.2+基座注记 / Q2 criterion 双基准+验收记录 / Q3 真实装配双源目录 / Q4 weak-then 全量清零：**1106→0**（生成器模板+720 处映射+逐文件手写收紧；23 需求 re-accept；draft-specs 派生验证到 /tmp 后保留精炼合约）；doc/catalog 双文档 + gen-config-catalog.py--check；doc/m1-acceptance.md；首启噪音零复现记录；无 CI 声明；**插片 release 链接根修**——fr-tool-lsp 因链入 fr-working-directory rlib 撞 DOUGONG_PLUGIN_EXPORTS，wire 词表迁 fr-wire+四消费方去插件 rlib 依赖，release 全量 EXIT=0+ABI 8 装载零 stderr；连带 FR_HOME 测试竞态修复；check.sh **all gates passed**、lifecycle quality EXIT=0、stamp 13/13 true、guard 2+2 线=既定队列+隔离复跑绿） |

**坑账**：review 记载的原 check.sh 与 README 重写版均不在树=源会话改动被回退的实证——本片所有产出当场提交，不留未入账树态；长任务全量落盘 /tmp+单实例+后台等待。

## Next Step
**2026-11-16（模块级审核进行中）**：M01 foundation、M02 config、M03 host+headless、M04 session、M05 storage+working-directory、M06 llm-core、M07 llm-providers、M08 agent-loop+ptc、M09 tools+tools-builtin 九份已落 `doc/review/`。M03 结论必读：**P0 一条已实证**——`run_stdio` 把 TTY 判定取反（`crates/fr-headless/src/runner.rs:1136`），管道喂任务被拒、真 TTY 反而挂死，而唯一真实入口零测试覆盖。另有 P1 六条（final_drain 空操作/assistant-stream 缺会话标识/信号启动窗/`--json` error 前缀/静止闸 fail-open/关机期 require 失败）、P2 五条、P3 一条。**M04 session 结论**（`doc/review/session.md`）：P0 一条已用真实 `SessionService` 实证——`SessionStore::detach`（唯一发 `session/disposed` 的入口）与 `SessionService::teardown` 在生产装配里零调用者，同进程 `create`→`resume` 必得 `AlreadyOwned`，ACP `session/close`→`session/resume` 不可用；P1 七条（`version: 5.5` 绕过 v4 拒绝门已实证/写入侧 admission 缺 developer-only tool-change/`read_first_zstd_line` 读全量/`run_bounded` 丢失唤醒/zstd 解压无界/`0700` 后置窗/普通 resume 缺 untagged `end-seed`）、P2 六条、P3 三条。**M05 storage+working-directory 结论**（`doc/review/storage-working-directory.md`）：P0 一条已实证——`crates/fr-storage/src/atomic.rs:74` 把 `OsStr::as_encoded_bytes()`（无 NUL 终止）直传 `libc::open`，24 个合法目录名中 3 个 open 失败，目录 fsync 被静默跳过（崩溃可丢文件）；P1 四条（`PreparedDomain` 无 `Drop` → 漏 commit 的 prepared open 永久占名，已用真实服务实证/`METHOD_LOAD_ALL` 对 `hasGlobal:false` 域整条 `missing-key`（fr 两个真实域都是 false）/`fr-system-prompt` 的 owner 释放漏掉 context，四插件重激活必撞 duplicate-name/`fr-working-directory` 的 `get` 每次全量读日志）、P2 五条、P3 二条。**M06 llm-core 结论**（`doc/review/llm-core.md`，内联单遍）：P0 为 0，P1 三条全部同源——dsh 靠 GC、fr 需显式回收，而回收点只设在 shutdown：`GenerationService::prepare_call` 的 `prepared` 表只插不删（`generation.rs:1484`，每步一次，全仓无 remove）/ 被中止的 generation 永不被 drain 到 `done` 因而连同 FIFO 留在 hub（`driver.rs:2237` + `generation.rs:1266` 的 abort 只置标志）/ `retired` JoinHandle 攒到进程退出才 join（`generation.rs:1253`）；P2 四条（`from_wire_retry_policy` 的 `unwrap_or_default()` 把缺省 retryableCodes 降成空表，与 `resolve_retry_policy` 的默认集相反/`normalize_api_key` 的 `str::trim()` 与 JS `String.trim()` 在 U+FEFF 分歧，已用 rustc+node 探针实证/`Generation.session` 随 P1-2 常驻/`pump_generation` 取消点触发面说明）、P3 三条。行为库质量本轮最高：`assembler.rs`/`error.rs` 正则/`retry_policy.rs` 八条文本/`meter.rs` fold 均与 dsh 逐行同构。**M07 llm-providers 结论**（`doc/review/llm-providers.md`，内联单遍）：P0 为 0，P1 两项同一机制——JS `String.length`/`slice` 按 UTF-16 code unit 计数而 Rust `chars()` 按 Unicode 标量，`error_body.rs:90` 的 `truncate_error_text`（探针实证：4000 个 emoji 输入 fr 保留 4000 标量、pi-ai 保留 2000，摘要计数 4 vs 4004）与两个 `history_transform.rs` 的 tool-call id 40/64 上限（同目录 `hash.rs`/`prompt_cache.rs` 已建立正确先例，此二处漏判）；P2 三项（`upload_index.rs:268` 的 `create_dir_all`+`set_permissions` 权限时序，与 M04/M05 同族、仓内第三次出现/`json_parse.rs` 头注释指向仓外不存在的 vendor 路径/realm 测试替身在 6 个 crate 重复）、P3 三项。移植质量高：`json_parse.rs` 与 npm `partial-json` 0.1.7 五个函数逐行同构、`overflow.rs` 25+3 条正则字面一致、三个 SSE 解码器各自对位各自上游（deepseek=WHATWG、anthropic=pi-ai、openai=npm SDK）均正确。**M08 agent-loop+ptc 结论**（`doc/review/agent-loop-ptc.md`，内联单遍）：P0 为 0，P1 三条全部有可执行证据——(1) `crates/fr-ptc/src/local.rs:151` 的 `dup2(child_raw_fd, 7)` 在 socketpair child 端恰好落在 fd 7 时是 POSIX no-op，CLOEXEC 保持置位、exec 关掉控制管道（探针 `fd7b.rs`：该档 `/proc/self/fd/7` 为 CLOSED，其余档 OPEN；`man 2 dup2` 是判据）；(2) `crates/fr-agent-loop/src/plugin_shell.rs:613` 的 `enqueue` 只对 `wakeup:true`/cancel/maintenance-end 调 `notify_all`，而 `METHOD_INJECT` 用 `wakeup:false`，已停在 `Condvar::wait` 的空闲 driver 永不消费该命令、`METHOD_STATUS` 又把 `has_commands()` 折进 Running，headless `agent_settled` 永不解除（临时集成测试实证：先 park 再 inject，300ms 后仍等待，无关唤醒立刻放行）；(3) `session_reads.rs:239` 的 `fail_read` 与 `tools_client.rs:333` 的 `fail_loud` 把全部读/写臂的传输失败翻成 `-> !` panic，driver 线程死亡而会话不复活（临时测试实证 catch_unwind 得 Err；另用 `abort.rs` 界定 `extern "C"` 逃逸是 exit 134，从而定位爆炸半径为「driver 线程+该会话」）；P2 五条（`dispatch_routed` 的 realm 缺失 fail-closed 差异仅记录/`run_maintenance` 生产零调用者/`NO_ADAPTER` 回退丢 retryPolicy 是忠实移植但易误判/`SessionReads` trait 注释需随 P1-3 同步改/`ChannelError::Closed` 死变体）、P3 三条。质量亮点：`inbox.rs` 的 `plan_splice`/`fold_inbox` 与 dsh `inbox.ts` 逐行同构（JS splice 负索引/钳位/跨队列唯一性/no-op 不落盘）、`runtime_context.rs` 用 `Retention` 枚举精确表达 dsh 的 `undefined|null|{seq,text}` 三态、`json_text.rs` 的 `code_point_bytes` 六条成本分支与 `js_number_string` 的 ES2024 `(-6,21]` 窗口均逐字段对齐、`ledger.rs` 的 `limit` 算术与 `output-ledger.ts` 逐字节一致。**M09 tools+tools-builtin 结论**（`doc/review/tools.md`，内联单遍）：P0 为 0，P1 一条，P2 三条，P3 三条。P1 已双探针实证——`crates/fr-tools-builtin/src/fence.rs:36` 的 `format!("{root}/")` 在 `workspace_root == "/"` 时得到 `"//"`，于是 `is_path_under` 对 `/home/...`、`/srv/...` 全部返回 false（dsh `isLexicallyUnder` 用 `root.endsWith(sep) ? root : root + sep` 正确处理）；`/tmp/fr-review/m09/fence_root.rs` 五档用例中 root=/ 一档分歧，`fence_root_impact.rs` 用 `writable_roots` 实际三元组验证后果方向是**误拒**（`fr_allows=false` 而 `dsh_allows=true`），故定 P1 而非 P0。P2 三条（`serve_prepare` 的 `in_flight` 记录依赖跨 crate 消费契约但当前不泄漏/`METHOD_LOAD_ALL` 对 `hasGlobal:false` 域整条 `missing-key` 但全仓零生产调用方，M05 的 P1 据此下调/`catalog_gen` 与注册序列的漂移由 `verify.rs` 冻结测试捕获，裸跑 1 failed 是 `FR_DSH_SOURCE` 硬依赖的既定设计）、P3 三条。**本轮主动撤回两条初读误判**：(a) `prepare_scheduled` 缺 dsh `prepareExecution` 的 catch——跨插件监听器全经 `mount_pre_execute` 折成 `Deny`，生产装配的 `fr-guard-timeout` 注册的是 Execute 阶段远程端点，从不 panic，fr 无 catch 是正确结构差异；(b) `web_fetch` 不做 SSRF 拦截——私网拦截在 `fr-net/src/pinned.rs`（ipaddr.js 2.2.0 SpecialRanges 全集 + NAT64 六前缀 + PinnedResolver），`web_fetch_http.rs:20-22` 明确引用，是完整实现。移植保真度本轮最高：`json_schema.rs` 子集逐条一致且用显式帧栈（深度有界）、`registry.rs` 五阶段与 dsh `ToolRuntime` 同构、`quote_for_bash`/`quote_for_pwsh`/`wrap_command` 逐字、`head_text` 正确切 UTF-8 边界、`web_fetch` 重定向同源限制+重新校验、`fr-shell` 的 argv 直传无 shell 拼接（注入面为零）。覆盖声明已如实记录：77k 行按风险聚焦，`fr-tools` 全覆盖，`fr-tools-builtin` 覆盖 fs/terminal/search/web/schedule/shell 六域，`skill_*`/`goal_*`/`session_query*` 未逐行通读。下一步=用户裁决按序修 M03/M04/M05 的 P0+P1、M06/M07/M08 的 P1 与 M09 的 P1（七步合约流），还是先继续 M10+ 审核。

**M10 权限与沙箱（fr-approval / fr-sandbox / fr-permission-presets / fr-guard-timeout / fr-guard-repeat-reminder）结论**（`doc/review/permissions-sandbox.md`，内联单遍）：P0 1 / P1 4 / P2 6 / P3 3。**P0 为配置投递的系统性缺口，已用真实 FFI 探针实证**：dougong ABI v7 起 `setup` 确实收到 loader 行 config（`dougong-dylib/src/lib.rs:2820-2827`），但 `fr-sandbox`/`fr-approval`/`fr-permission-presets` 校验后丢弃、改读 `FR_PERMISSION_MODE` 烘焙；探针经 `DOUGONG_PLUGIN_EXPORTS.setup(&host, br#"{"mode":"read-only"}"#)` 后 `call(METHOD_SANDBOX_MODE)` 得 `{"mode":"workspace-write"}`。后果是安全方向的：用户 patch 收窄沙箱为 `read-only` 后实际仍以 `workspace-write` 运行；`workspace-root` 行键完全无效、`presets` 表恒为内置三项（`/permission` 与 TUI 菜单的唯一数据源）。**测试盲区**：9 条壳钉测全部经 `ShellState::try_new` 直接构造，无一条执行 `extern "C" fn setup`，故非默认 config 从未被喂入。P1 四条：`Approval::request` 无取消通道（answerer 阻塞即留悬挂 `approval/asked`）、`PinLane` worker 的 shutdown 依赖内核未承诺的行为且失败只进 stderr、`guard-timeout` 的 `budgets` 表在 `ExecReply::Final`（enter 终局不发 exit 帧）时泄漏、`classify_runner_failure` 的非门控签名把「命令自己打印 bwrap 字样」误升级为 `sandbox_unavailable`（文案诱导放宽到 danger-full-access）。P2/P3 见文档（`workspace-root` 无效、两层默认值注释、四处 FFI 栈内 `expect`、`catalog()` 忽略 `default_preset`、`context_text` 键回退、`argumentsPreviewChars` 与 schema kebab 键不一致等）。撤回四条初读误判（answerer token 漂移/破折号/`custom` 可切换/`runner_command` fail-open）。生产树未改；`cargo test -p fr-approval -p fr-permission-presets` 25 passed。跨模块记录：`fr-llm-deepseek` 的 `base-url`/`api-key-env` 行键同样无效（只读环境变量），但 `provider`/`model`/`reasoning-effort` 经入口 facts 生效，未计入 P0。**M11 上下文装配（fr-system-prompt / fr-attachment / fr-compaction）结论**（`doc/review/context-assembly.md`，内联单遍）：P0 1 / P1 4 / P2 5 / P3 3。**P1 为生产默认死锁，已实证**：`crates/fr-attachment/src/local.rs:76-96` 的 `CompressionLimiter::run` 在持有 `state` 守卫时 `wait_turn` 阻塞，而 `release_next` 需同一把锁才能唤醒下一个；`DEFAULT_IMAGE_COMPRESSION_CONCURRENCY = 2` + 三线程 → 2.0s 通道超时 panic，「一条消息三张图」即命中。**P0 与 M10 同源并扩到五 crate**：`fr-system-prompt`/`fr-attachment` 的 `setup` 校验行 config 后丢弃（探针喂 `include-harness-identity:false` 后 identity 仍组装），完整名单=sandbox/approval/permission-presets/system-prompt/attachment，另 `fr-llm-deepseek` 半丢弃。P1 其余三条：`compact-now` 的 `MaintenanceWindow` 无 `Drop`（panic 后空闲准入永久占用且无错误可见，dsh 由 `agent.runMaintenance` 的 try/finally 保证）、`pending_spill` 与 M10 的 `budgets` 同构但泄漏完整 `Vec<ContentBlock>`、三处 per-session 表只增不减（`overflow_sessions` 全仓零 remove；两 crate descriptor 均未订阅 `session/disposed`）。「dsh WeakMap → fr 显式回收」已累积到第四处，建议单独立清账切片。生产树未改；五条撤回已记录（含 `ensure_durable_directory` 权限时序与 `file_store` 路径穿越两条伪缺陷）。下一步=用户裁决：按序修 M03/M04/M05 的 P0+P1 与 M06-M11 的 P1（七步合约流），还是继续 M12+ 审核。
**2026-11-16（模块级审核全景收口，M01-M15 全部完成，49/49 crate 零盲区）**：`doc/review/` 现 17 份文档覆盖全部 49 个 crate（逐 crate 反查归属确认零 UNREVIEWED）。本轮新增四份：**M12 shell**（`doc/review/shell.md`，P0 1 / P1 5 / P2 6 / P3 3）——**P0 已双探针实证的符号反转**：`crates/fr-shell/src/subprocess.rs:559` 的 `linux_group_has_live_members` 比较 `/proc` 的正值 `pgrp`，但 `:766`/`:1209` 两个调用点传 `-group_pid` 故恒 false；`/tmp/fr-review/m12/pgrp_probe.rs` 证同组同时刻 `(-pid)→false` 而 `(+pid)→true`，`tests/m12_chain.rs` 两条断言均 FAIL（`terminate()` 首行短路 ⇒ 阶梯线程不启动 ⇒ 后台子进程永久孤儿，`dispose()` 亦空转），方向是**逃逸**；P1 五条含 `classify_runner_failure` 安全方向误分类、`terminate_for_host_exit` 零调用者（与 M03 `final_drain` 同形）、`dispose_owned` 零调用者（M04 同族第三次）、spill 文件全生命期零清理、行配置整体丢弃（配置投递族第六个 crate，探针 `resolved timeout=60000`）。**M13 subagent**（`doc/review/subagent.md`，P0 0 / P1 3 / P2 6 / P3 3）——移植精密度本轮最高（`depth.rs` 与 dsh 逐函数同构、`ActivationPool` CAS、`DeliveryInFlight` RAII）；P1 三条：`roots` 与 ACP `runs` 两表只增不减（回收族第五、六处，`roots` 注释明说会释放而全仓零 remove）、`assert_max_depth` 恒等函数零调用者致 `maxDepth: 1.5` 静默变不限深（M04 `version: 5.5` 的第二次）、`is_delegated_child` 靠 resident 成员资格致冷恢复后丢失委派身份指令；一条原 P1 经核对降为 P2-6（段文本常量，fr 恒注册两工具故现状正确）。**M14 entries**（`doc/review/entries.md`，P0 0 / P1 2 / P2 6 / P3 4）——协议层与各上游逐条对位（ACP 审批桥/`close_once`/codec、SDK 帧分类且正确地未与 ACP 统一）；P1 两条：TUI 3 号事件不抽 `sessionId` 致子代理流串入父会话（M03 P1-3 落点）、`tui-interaction` 的 `rx.recv()` 无超时无取消（与 M10 P1-2 同一根因两端）；**自我纠错一条**：原拟撤回 M03 的 TUI `show-reasoning` 覆盖问题，核对 `fr/src/assembly.rs:403` 的 `bake_entry_facts` 整体替换 config 后确认该条成立（TUI 未读 `entryConfig`，ACP/SDK 用 `row_section` 读了）。**M15 title/credentials/commands**（`doc/review/title-credentials-commands.md`，P0 0 / P1 1 / P2 5 / P3 3）——**全仓唯一回收做对的正例**：`fr-session-title` 订阅 `session/disposed` + `on_session_disposed` 清 `live`/`work` + 锁外 cancel 三段齐备，`first-prompt-llm` 的 `WorkFlags::retire` 两路径无条件执行，**应作回收清账切片的参考实现**；P1 一条=`fr-commands` 的 `scoped` 表零 remove（回收族第七处，当前生产不可达）。**全景汇总**：P0 共 11 条（config 1 / host-headless 1 / session 1 / storage 1 / permissions 1 / context-assembly 1 / shell 1 / mcp 3），P1 约 47 条。**三个系统性类别建议按类修而非按模块修**：(1) dylib 配置投递缺口——六 crate 全丢（sandbox/approval/permission-presets/system-prompt/attachment/shell）、两 crate 半读（llm-deepseek、subagent）、十二个真读，模板=`RowConfig::parse`；(2) WeakMap→显式回收缺口——已七处（M06/M10/M11×3/M13×2/M15）+ M12 `subprocesses`，参考实现=`fr-session-title`；(3) enter-leg-final 补偿帧——根因在 `fr-tools/src/service.rs:1128-1136` 一处可同时消解 M10 `budgets` 与 M11 `pending_spill`。另两个家族：(a) 宿主机退出钩子零接线（M03 `final_drain` + M12 `terminate_for_host_exit`）；(b) 生命周期删除面零接线（M04 `detach`/`teardown` + M12 `dispose_owned`）。生产树全程未改（`git status --porcelain crates/` 为空，探针全删）；四轮验证回执均零警告零失败。**下一步待用户裁决：按三个系统性类别开修（七步合约流），还是先做全仓回收缺口扫描。**
**2026-11-15（Phase 38 收口）**：TUI 采纳会话 followup 根修 + 队列预览消减完成（route 入 resume 载荷；Model 折叠有序 spliced 消减预览；bus discarded 监听退役）；七步回执全绿，变更单提交入库。下一入口待用户裁决。

**2026-11-14（Phase 38 进行中）**：TUI 采纳会话 followup 根修——用户两裁已落（Q1 增补合同场景 / Q2 同片修队列预览滞留），执行 38a→38d；Phase 38 账见文件末节。

**2026-11-14（Phase 36 全收口）**：36a-36i 全部 complete。最终回执：`scripts/check.sh` all gates passed（116 测试二进制零失败）；knowledge 三门 0 errors、weak-then 0；release `cargo build --workspace --release` EXIT=0；guard 仅既定队列（config 2 skip + session-v4 1 skip）+ mcp/builtin 各 1 隔离复跑绿（负载族）；lifecycle quality EXIT=0、stamp 13/13 Spec-Passing true。下一入口待用户裁决：M5 Web（PRD 18.5 仅能力清单，详案附录先行）或新指示。收口回执见 progress 2026-11-14「36i 收口回执」。

**2026-11-14（36g 六裁全落定，dougong 需求文档待确认）**：Q1a 新 REQ 含服务+提供者；Q2c 探针+body 截止都做；Q3a 自动回收（含内核）；Q4a 全休眠；Q5=watch+alive 混合；Q6=身份双面都开。dougong 需求文档已草拟：doc/maintenance/ownership_requirements.md（ABI v8：self_activation/caller_activation/watch/activation_alive 四字段）。下一步=用户确认文档 → dougong 实现+四关+demo → 发布 0.10.0（push+tag+crates.io）→ fr 升依赖 → 合同管线 → 三 crate 实现。

**工作树未入账改动（源会话未记录于规划文件，git diff --stat 实证）**：
- `.gitignore` += `review.md`（无换行尾）
- `README.md` 已删（review.md 记载其曾被重写——重写版已不在工作树，check.sh 亦缺席）
- 根 `bug.md` 未跟踪（list_agents 缺陷报告，已由 Phase 35a 修复 commit 0776da5，文件处置待裁）
- 根 `review.md` 在树（已 gitignore）= 2026-11-13 评估清单，基于 HEAD 79fcda0（Phase 35 之前）

**review.md 问题清单（170 行）**：P0×2——①合约 12 pending（CONFIG 10=credentials-local 4/lsp-stdio 2/time-context 2/agent-loop agents 2 + SESSION 陈旧 1 可重绑 + PROJECTIONS serial≥6 连绿未自动化）②质量门干净检出不可复现（cdylib 前置/FR_DSH_SOURCE 硬依赖/负载 flake/check.sh 未端到端）；P1×3——fr-attachment 测试依赖 ambient FR_HOME（真隔离缺陷）、lsp 诚实空壳未入 PRD 19.2、负载 flake 定位；P2×6——文档真源漂移（PRD 头 v1.1/task_plan 头/CLAUDE.md 当前阶段/crate 描述）、基准验收弱、生成式目录文档缺席、知识层 1,144 告警、首启 parked 噪音、无 CI（用户已裁暂缓）。建议序：P0-2→P0-1→P1→P2。

**Phase 28 队列**：28b 收口状态待核账（9595bfa/db1f227 均为 wip）；28c agents/28d credentials-local/28e lsp 三包 pending——即 review P0-1 四功能族中的三族（time-context 已裁延后）。

**待用户裁决**：Q1 继续方向（review 清账批 vs Phase 28 队列 vs 合并）；Q2 bug.md 处置；Q3 README.md 处置；Q4 review.md 处置。

### Phase 23 — 下一入口选型（用户裁 A：TUI）
**Status:** decided A（2026-11-09 用户裁 A：锁定 TUI 为 M2 下一入口；WebUI 保持 M5 延后/详案附录先行）
- **TUI（M2）**：PRD 18.2 字段级；53 场景；固定栈 ratatui 0.29/crossterm 0.28/pulldown-cmark 0.10/unicode-width 0.2；shadow-tui 四模块（markdown 1440/diff 289/complete 725/env ~1639）可搬，参考实现 27,455 行；测试 TestBackend+tmux，Rust 四关内可闭环。前置缺口：fr-commands crate 未建；user-questions 生产 answerer 未接线（approval 已有 register-answerer）。
- **M2 完整终态（A）**：`fr-commands`（12 场景）+ user-questions answerer 注册面 + `fr-tui` 全量（53 场景）+ `fr tui` 入口 profile/CLI + tmux 实机脚本；不含 ACP/SDK/Web。
- **WebUI（M5）**：PRD 18.5 仅能力清单（1 场景），技术栈待附录；dsh 参考 apps/web 60,944 行/227 文件 + 71 个 client 包 + webserver 1,545 行；引入 Node/Vite/Playwright/浏览器 e2e 与 HTTP 安全面；需先写详案附录并改 PRD/M5；本次不动。

### Phase 20 — fr-mcp
**Status:** complete（commit 50207e3：lifecycle mcp 25/25 全过 0 skip quality 1.0；四关全绿；workspace FR_DSH_SOURCE EXIT=0；explain+stamp 干跑；下一片 Phase 21 fr-ptc）

1. 勘察 ✓（dsh mcp-client 1209 行+mcp-resources 217 行全读+测试面 103 枚清单+dougong provide=(name,realm) 实证+fr 缝位十锚全绿；裁决点 D1 crate 形态待用户裁）
2. 合同 ✓（D1=1A 裁决落 Decision+协议栈手搓/realm-keyed/每服务器一 slot/kebab 键/协议版本钉六派生行；Allowed 扩 fr-mcp-resources 等 8 路径；25 场景绑真测（23 需求+集成/e2e 两枚）+验证层级/替身元数据+lint-ack 二；lint Quality 100%≥0.7；contract 已读；**收口日补 D2 行**（图片准入裁决+route 载体+三元组+down-hook+diagnostics 沉槽）+Allowed Changes 扩 8 文件）
3. 实现✓（583cc78 ABI v7 配置通道+收口日扩面：give-up 全注销+双日志、fail-on-startup 文案、set_down_hook 传输死亡信号（重连原不可达死代码根修）、图片准入全链、hub 三元组、WireExecution.route；四关全绿）
4. 测试✓（渲染腿根修+单测首跑四处根修+**lifecycle 揭底 16 skip 全补**：连接层 16 新测+hub 两枚+admission 六测；44 fr-mcp 测+17 hub 测+e2e 2/2）
5. 收口✓（fmt/clippy --all-targets -D warnings/doc 全绿；workspace FR_DSH_SOURCE EXIT=0；lifecycle mcp 25/25；guard（FR_DSH_SOURCE）零 fail 只队列项 skip；explain/stamp 干跑）→ 提交（本条进行中）

### Phase 19 — fr-subagent
**Status:** complete（commit 61704bb：clippy 128 清零+跨 crate 五件+D31 grants 根修+manager 20 测+e2e 子 realm 隔离全链；测试逮出七处真 bug 根修；四关全绿 2108 测；lifecycle 五 spec 全绿；stamp 干跑记录）

1. 勘察 ✓（dsh 7400 行全读+fr 缝位八锚+63 绑定面对账：61 实绑+2 ACP 场景 M3 队列 skip）
2. 合同 ✓（subagent spec 21 枚绑真测+2 ACP 场景 M3 skip+Decision 行 7；bt spec Allowed += fr-subagent+37 枚绑真测；session spec fork 绑 adopt 测试+bind 脚本 WITHDRAW 陈旧项清除事故修复；lint×3 全 100%+plan/lint-knowledge 门绿）
3. 实现✓（clippy 128 清零+跨 crate 五件+D31 grants 根修+manager fake-seams 20 测+observe_tool_result/tools-result 监听臂；测试逮出 cold_resume 死锁/可用性误检/preset 顺序/执行帧形/回包形/spill-finalize 键撞/kind 解码七处真 bug 全修）
4. 测试✓（workspace 2108 测 0 败；e2e 子 realm 隔离全链绿；host_boot 6/6）
5. 收口✓（四关全绿；lifecycle subagent 21+bt 358+session 100+headless 33+agent-loop 34 全过）→ explain/stamp/提交（本条进行中）

### Phase 18d — fr-working-directory
**Status:** complete（待提交；详见 progress.md 2026-11-05 18d 完成）

1. 勘察 ✓（findings「18d 开工勘察」：实现体 16f 已全量，纯抽移+跨插件重接线）
2. 合同：builtin-tools/prompt 两 spec 扩边（Allowed += crates/fr-working-directory/**）+47-3A Decision 行 → lint 0.7
3. 实现：新 crate fr-working-directory（core/wire/outbound/plugin_shell/export，18c 判例形；DirectoryLeg 缝走 fs wire 面）+fr-tools-builtin 重接（Seams 增 set、EXECUTE 臂经 seams、删域体/注册/fold_log/describe 165→164、descriptor inject 增名）+fr-schema default-directory rail+manifest 注释+host_boot 清单
4. 测试：9 域测试+context 注册钉迁新 crate（名字不变，spec 选择器不动）；fake Seams ×7 增 set；serve 形/descriptor/注册 spec 钉新增
5. 收口：四关（fmt/clippy/test/doc）→ lifecycle（builtin-tools+prompt）→ explain/stamp/提交


**Status:** complete（lifecycle 29/31 全过 0 败 2 旧欠 skip；四关 receipt：fmt/clippy 0/test 62 组 0 败 EXIT=0/doc ✓；e2e 7/7 serial；stamp 29/31）

1. 勘察 ✓（findings「18c 开工勘察」）
2. 合同 ✓（两 Decision 行+Allowed 扩边+场景重绑/新增；lint Quality 100%）
3. 实现 ✓（fr-llm-retry 全 crate+driver 两段载体+wait_retry_backoff+fr-schema 空 rail；e2e 排障：from_secs_f64 毫秒当秒单位 bug/zstd 日志解码/cdylib 工件陈旧三教训锚 findings）
4. 测试 ✓（fr-llm-retry 11+agent-loop +2+e2e +2 全绿；选择器对齐：spec:99→exhaust e2e 合成场景、spec:105→driver cancel 同名）
5. 收口：四关 ✓（62 组 0 败 EXIT=0;fmt/clippy/doc ✓;host_boot 期望清单随 fr-llm-retry 解析更新）→ lifecycle 跑动中 → explain/stamp/提交

### Phase 18f — M1 小账清零片（Q1A）
**Status:** complete（已提交；dougong daed684+v0.6.1 已 push GitHub 并发 crates.io）

1. 勘察 ✓（19 枚 pending 全对账：headerEquals 三处分裂核实/driver reason 三态/杂 6 归属/approval 9 缺项/两级码组合测试缺/wire 面缺钉测）
2. 合同：session spec 17 枚重绑+扩边 4 crate（Q1A Decision 行）；agent-loop spec 重绑 1+扩 fr-session；builtin-tools 重绑 1；headless spec 新增 abort 补偿集成场景 → lint 0.7
3. 实现：header_equals 族归位 fr-session（canonical_header 邻）+fr-token-meter 删副本改用+driver 两处切换（log_request_header/tools_changed）；新测试 8 枚（fr-session×4：header_equals 钉测/approval 归属/approval 回环/两级码组合+replace 扩断言+reason 扩四词；fr-agent-loop×2：header reason 三态序敏/工具门控；fr-approval×1：审计对逐字键集；fr-tools-builtin×1：ask wire fail-closed）+e2e×1（SIGINT 中途打断+resume interrupted 修复）
4. 测试：全部新测绿+四关全绿
5. 收口：lifecycle（session/agent-loop/builtin-tools/headless[/compaction]）→ explain/stamp/提交

## Errors Encountered
| Error | Attempt | Resolution |
|-------|---------|------------|
| (历史) Edit/Write 尾部退化高频 | 多次 | 小片段写入+写后即验+python 锚定替换 |

### Phase 26 — M3 ACP（勘察完成，待用户裁决 Q1-Q10）
**Status:** complete（2026-11-10：Q1A-Q10A+Q11A/Q12A+Q1A/Q2A/Q4A 落地；ACP lifecycle 42/42、SUBAGENT 28/28、BUILTIN 411/411、MCP 25/25、TOOLS 全绿、CONFIG 0 failed/14 skipped（真实队列）；四关全绿；e2e acp_flow/acp_delegate/acp_entry 全绿；挂死根因修复（早到外部结算丢失））

**裁决：Q1A-Q10A 全 A（2026-11-10）**；需求/合同层已完成（ACP 42 场景/SUBAGENT 28，lint 100%）。

**实现队列（按依赖序；每缝四关绿后前进）：**
1. ✅ fr-wire acp 模块（46 测）；subprocess WRITE/CLOSE_STDIN；SESSION PERSISTED_REQUEST_HEADER；LLM LIST_PROVIDERS/MODELS + 三 provider 壳；attachments SAVE_IMAGES/READ_IMAGE。
2. ✅ fr-tools 会话作用域层（register_scoped/get_for/…_for；wire agent 参数）+ PTC 会话枚举 + agent-loop tools_client 会话 id。
3. ✅ fr-agent-loop SET_OPTIONS(14)/DISPOSE(15) + followup selection pin（141 测）。
4. ✅ fr-subagent：ExternalRun 改为可结算单元（run_id/result cell/stop）、`subagents/external-settled` 事件、REGISTER_EXTERNAL(7)/DRAIN_DESCENDANTS(8) 线上面、Seams::agent_dispose、SubagentResult.diagnostic + 通知尾块；队列 9 补 `Runtime::start` 外部 provider 分派与 provider 名放宽（Q7A）。
5. ✅ fr-mcp 作用域链（Q11A/Q12A）：fr-mcp-core 共享 rlib（连接核心 + wire seams）、fr-mcp-mount 单实例 mount/unmount、hub 会话键/路由/section、system-prompt scoped sections；全仓门禁绿。
6. ✅ fr-subagent-acp（新 crate）：ACP 客户端引擎 + external provider 注册 + permission/stopReason/dispose 阶梯；9 测绿；rail 声明待随 fr-schema 批次补。
7. ✅ fr-acp（新 crate）：协议引擎（首包 initialize/帧/错误码/$cancel_request）+ 会话语义（list/resume/close/prompt/settlement）+ 模型控制 + MCP 挂载 + 审批桥 + 图片 + stdout 纯净；46 测全绿、clippy/fmt 零告警。
8. ✅ fr-config EntryKind::Acp/acp bundle/shipped names；fr-schema fr-acp rail；fr 宿主入口/exit 监听；`fr acp --help`；assembly 入口事实 `entryConfig` 保留声明 config；acp_entry e2e 三测。
9. ✅ e2e：SDK 1.4.0 schema fixture（+source.json 出处/sha256）+ `acp_flow.rs`（Engine 驱动真实 fr acp，双向全帧 schema 校验，close）+ `acp_delegate.rs`（--patch 委派桥）；e2e 逮出并根修 fr-acp 结算镜像乱序、fr-subagent-acp 读偏移字段错拼；配置面补 Q7A/Q8A（provider 任意名/外部分派/acp rail）。
10. ✅ 场景绑定与收口：ACP 42/42、SUBAGENT 28/28（Q1A maxDepth 装载门控）、BUILTIN 411/411（Q2A 生成目录钉测）、MCP 25/25（选择器追账）、TOOLS 全绿、CONFIG 0 failed/14 skipped（真实队列；Q3 用户否决 N-A 草案）；四关 fmt/clippy/test/doc 全绿；guard 按 22c 判例（结构性不可过）；stamp 干跑 ACP Spec-Passing true；挂死根因修复（Manager pending 结算缓冲+注册期排空；acp_delegate watchdog）。

### Phase 27 — M4 SDK（fr-sdk，PRD 18.4 协议契约级）
**Status:** complete（2026-11-10：lifecycle sdk 39/39 quality 1.0；四关全绿（exclude-fr 2645 过+fr 包全绿含 sdk_flow 4/4）；stamp 干跑 39/39 Spec-Passing true；config 0 failed/12 skip=既定队列（sdk 2 枚已绑 rail 钉测）；knowledge 三门 0 Error；致命缺陷两枚根修（write_frame 缺 \n、open_session 持锁 park 死锁）+ !!js 子集 jsonParse 扩展落地 Q1A）

1. 勘察 ✓✓（批 0：dsh packages/sdk 全读；批 1：server.ts/index.ts/transport.ts 全读+fr 缝位逐点核实——findings「M4 SDK 勘察」「实现前置勘察」「实现设计定稿」三节）
2. 合同 ✓✓（批 0：Q1A/Q2A/Q3A/Q4B——决策记录 48；批 1：Q1A/Q2A/Q3B——决策记录 49+Allowed 扩 fr-subagent；lint 100%）
3. 实现 ✓（fr-subagent 三件：parent 字段×4+创建边前移+timeline 钉测；fr-sdk crate 11 模块；装配面：EntryKind::Sdk/bundles/sdk/宿主三 fn+exit 监听+USAGE/fr-schema sdk_row+registry+钉测；!!js jsonParse 扩展落地 Q1A）
4. 测试 ✓（fr-sdk 单测 47 枚含 worker verbatim 转发/resume 无回面/no-replay；e2e sdk_flow 4/4：全流+协议边+子孙覆盖 wait+entry faces）
5. 收口 ✓（39 选择器全绑真实测试名+前缀碰撞 12 枚修复；lifecycle 39/39 quality 1.0；explain 全 pass；stamp 干跑 true；四关全绿；knowledge 三门 0 Error）

**Next Step:** Phase 28 已裁决开工（见下节）。

### Phase 28 — config pending 12 枚清账 + session-title 族 + agents/credentials/lsp 全量（2026-11-10 用户裁决定稿）
**Status:** in_progress（切片队列见下）

**裁决总账（2026-11-10 两批）**：暂不推送（ahead 1=84e6ace）；F1 agents=全量（M）；F2 credentials-local=全量（M）+TUI **仅装配层**扩展（bundle 挂行+解析链经 store，无 UI 命令面，refs 手工编辑 YAML）；F3 lsp=全量（L，三 crate）；F4 time-context=延后留 pending（dsh 同态）；标题族=3 crate（服务/纯库/first-prompt 插件），all-prompts=延后（dsh 实验态同口径）；golden 对拍=**升级含标题行**（重生成 fixture）；条 21 凭证文案=维持现措辞。
自答设计点（可否决）：缝名 "session-title" kebab（fr-wire 判例）；消息源字面 'dsh-session-title-llm' 逐字（19.2 条 29）；跨字段校验走激活期再校验（002/22d 判例）；服务四法 seam 级全量、不新增入口 rename wire 面；PRD 治理=19.1:650 删+19.2 条 45/47 回填+4.5 增行+需求导入全管线。

| 切片 | 内容 | 状态 |
|---|---|---|
| 28t | TUI 内容区噪音根修（用户报障插片）：终端所有权 dup2+备用屏+全帧 Clear/source 感知折叠/[tool call:] 去重/Shift+Tab footer-only；连带 civil_from_days /100 宿主勘误（11,017 天偏移区）；冒烟噪音钉+退出锚 | complete（tmux 四屏验收+冒烟 3/3+四关全绿；详见 progress.md 2026-11-10 插片条目） |
| 28a | fr-config 内部 2 钉测（dylib 镜像不卸载/isolate retire 重插，dougong Reconciler fr 级绑定） | complete（两测绿+绑定落+config lifecycle 310/0/10 队列；**测试逮出 dougong R1 兑现缺失真缺陷**→0.7.4 泄漏修复 commit 577c516 push+tag v0.7.4+crates.io 五件发布（用户指令 push/tag+裁决发布）；钉测技术判例=residency 换字节必须 stage+rename（原地覆写已映射镜像=glibc 懒加载页污染面，dlopen 复用同 handle 但 dlsym 返 NULL）；红绿判别实证；fr 四关全绿（workspace test 干净复跑 EXIT=0；首次跑 acp_delegate 负载 flake=26 期已知型，隔离 3/3 过）；subagent lifecycle 直跑 28/28 quality 1.0（guard 并行跑 1 transient fail=同 flake 面）；guard config 0 failed/10 skipped 队列；pending 12→10 |
| 28b | 标题族：需求导入全管线+3 crate+fr-schema rails+bundle 行（base 双行 5/40/80+5/10/4096/4096/60000；sdk/acp disabled 同 dsh）+golden 升级含标题行 | in_progress（实现主体 9222ee8 已落；队列①27 场景测试全绿+绑定 25 枚+勘误管线定型；队列②golden 含标题行全绿+五真缺陷根修；收口=四关+终局 lifecycle+explain/stamp+提交） |
| 28c | F1 agents 全量（开机创建/恢复；carrier 勘察后定） | pending |
| 28d | F2 credentials-local 全量+TUI 装配扩展 | pending |
| 28e | F3 lsp 三包全量（fr-lsp/fr-lsp-stdio/fr-tool-lsp+fr-wire lsp 缝） | pending |
| — | F4 留 pending 无动作（场景记队列）；条 21 文案不动 | 定稿 |

执行序：28a（小片热身）→ 28b（用户点名的标题族）→ 28c → 28d → 28e；每片独立走七步合约流+四关。

### Phase 28 切片终态更正（2026-11-12 会话恢复核实）
28c/28d/28e 在 progress.md 无独立完成条目（rg 零命中），task_plan 表格状态与 progress 账不一致——待用户或下片核对后更正，本会话不擅改结论，仅登记账面不一致。


### Phase 29 — 内核 lane 根修（2026-11-12 用户裁 Q1A/Q2A）
**Status:** complete（内核 lane 根修已发 dougong 0.9.0；presets 破环落地；环族清剿裁决=方案 A，移交 Phase 30 新对话执行）

- 内核：dougong 0.9.0 五件已发 crates.io（commit c9ee184/tag v0.9.0；**0.8.0 五件此前已发自 4ef3c7e、不含 lane 根修，fr 勿降级**）；tag v0.8.0 已归位 4ef3c7e。fr 已撤 [patch.crates-io]，lock 解析 registry 0.9.0（cc8c2e0），e2e 验证等价。
- fr checkpoint：db1f227（presets PinLane 破环+会话壳两修复+watchdog/mock 根修+插桩临时物+卷宗）。guard 钩子按既决判例 --no-verify。
- 临时物（收口前撤）：dougong lib.rs 的 FR_KERNEL_DEBUG 插桩+stall 看门狗（Q2A 正式化时升级为设施后撤）；fr watchdog 300s 待回 120s；acp_delegate mock 插桩。

1. **K1 lane 根修**（dougong-dylib）：每激活 lane 线程 + 五处 FFI 段 marshal + 锁契约收缩（ChainRestore 显式链，ChainGuard 退役 test-only）。dougong 四关绿；fr serial 挂死绝迹。
2. **fr 破环片**（待裁决）：新等待图正确拒绝真环 presets#2↔sp（13→1→13，serial ~1/3 快败）；候选=presets fold 吃种子/移出 sp 持锁上下文。
3. **K2 诊断设施正式化**（Q2A 全量）：journal（集中格式化/串行写/ThreadId 统一）、stall 看门狗转正式、全局持有注册表投影；dougong 文档钉 D 条目；随后撤全部临时插桩。
4. 收口：fr watchdog 300→120s；dougong 0.9.0 发布裁决（push+crates.io，fr patch 撤除）；28b 收口队列恢复。


### Phase 30 — 环族清剿：投影面拆独立激活（2026-11-13 用户裁方案 A，自包含交接简报）

**Status:** complete（2026-11-12 用户裁 B 按现状提交；拆分全链+三修复落码；delegate serial 10 连 0 败；lifecycle 两 spec 0 failed/既定 skip×2；五门 receipts 见 progress 2026-11-12 终账；workspace 全量门=pump-lane panic（立 Phase 31）+/tmp 清理器环境形态，隔离回执全绿）

**裁决**：环族清剿采用方案 A=拆激活——fr-session 的投影面（投影 registry+STATE_OF/HYDRATE/VIEW/REGISTER/UPDATE/CHECKPOINT 面+fold 调用者）拆为**独立插件激活（新 crate/artifact `fr-session-projections`）**，`session-projections` 服务名由新激活 provide（wire 服务名不变，内核按名解析，消费者零改）。sp（fr-session）退化为纯日志插件（append/read/declare，零跨实例 require）。fold-call grants（Q110′A′）：**各族零改**——grant 按目标服务名寻址（判例 presets plugin_shell.rs:338 `link.grant(session_projections::SERVICE_NAME, service::SERVICE_NAME)`），服务名迁到新激活后内核按名解析自动重定向（已核）。不含 cache 插件（Phase 24 的 fr-session-projection-cache 保持独立，其 HYDRATE require 目标随服务名解析自动切到新激活）。

**背景（一句话版）**：dougong lane 根修（0.9.0）后等待图全盲区消失，正确拒绝了一类真死锁环：sp 的 lane 持 [1] 执行 STATE_OF/HYDRATE 时调各族 fold 端点（等 family 锁），而各族 lane 持自己锁回读 sp（等 1 锁）——互等。presets 族已修（PinLane 判例，db1f227），其余族经普查定性为同病，逐族补丁被否证（title 同步流 worker+等待=lasso/fire-and-forget=破契约/payload 化=病挪 orchestrator）——唯一结构性终止=「fold 调用永不从 [1] 持锁态发起」=本片。证据链全录 findings.md 2026-11-12/13 各节（搜「环族」「LIFO」）。

**实施步骤**：
1. 勘察：fr-session 的 projections.rs/ShellState 面/plugin_shell 分发臂全读；cache 插件对 sp#HYDRATE/VIEW/CHECKPOINT 的 require 面；各族 fold-call grant 挂点（presets/plugin_shell.rs:255 邻判例）；装配行/bundle 的插件清单（新 artifact 要进 host_boot 清单与 bundle yaml）。
2. 合同：七步合约流立片（新 spec 或扩 session spec——投影面服务名不变故 wire 场景大概率不动，重点是 grant 挂点与装配场景）；lint 0.7。
3. 实现：新 crate fr-session-projections（cdylib，判例=fr-permission-presets 形）；projections.rs 代码迁移（fr-session 删除该模块与 ShellState 投影字段/分发臂）；sp 保留服务名 session-persistence；新激活 provide session-projections；装配行+bundle+host_boot 清单+grants 改挂；fr-session 的 session/created 等 emit 不变。
4. 测试：projections.rs 测试随迁；各族 fold-call grant 场景核对；serial acp_delegate ≥6 连绿（验收铁律：挂死绝迹+reentrancy_cycle 快败绝迹）；golden 对拍复跑（日志结构不变预期）。
5. 收口：fr 四关（fmt/clippy --workspace --all-targets -D warnings/FR_DSH_SOURCE workspace test/doc）→ lifecycle/guard/explain/stamp → 提交。

**坑账（必读）**：
- 内核 lane 契约：每激活一条 lane；FFI 段 marshal 至 lane；held-chain=ChainRestore 显式——新插件天然免疫 LIFO 自锁，但**跨实例互等仍会被等待图正确拒绝**（本片要消的正是拓扑环，不是内核缺陷）。
- 账本判例：FR_KERNEL_DEBUG=1 出 /tmp/kdebug_<pid>.log（毫秒时间戳+ThreadId+activation 身份行）；多进程混读必先对 activation 映射（实例号逐 run 漂移）。
- 生成退化判例：Edit 大块 new_string 会腐化——一律 python 锚定替换+count 断言+写后 cargo check。
- rg -r 陷阱：`rg -r` 是 --replace 非 recursive。
- fr watchdog 临时 300s；本片验收后回 120s。
- dougong 依赖勿降 0.8.0（不含 lane 契约）。
- dougong 依赖勿降 0.8.0（不含 lane 契约）。

**已核事实与文件锚点（2026-11-13 补强，实现前仍须复核行号）**：
- fr-session/src/projections.rs=1066 行（registry+六方法分发+ColdLog 定义+内联测试）；fr-wire 依赖仅 `crate::vocabulary::EventVocabulary` 一条——新 crate 依赖方向=fr-session-projections→fr-session（单向，合法）或 EventVocabulary 下沉 fr-wire，勘察定。
- fr-session/src/plugin_shell.rs：WireFoldCaller:180 邻、投影方法分发臂 ~437（METHOD_PROJECTIONS_* 六常量 re-export 57-62）。
- cache 对 sp 的 require 面：fr-session-projection-cache/src/plugin_shell.rs:142-320（storage-domain GET/PUT、session-projections CHECKPOINT/HYDRATE/VIEW、session-persistence READ/COLD_READ）——服务名解析切新激活后自动跟随，代码零改。
- wire 常量真源：fr-wire/src/services.rs:403 `pub mod session_projections`（SERVICE_NAME="session-projections"、METHOD_REGISTER=1000 起）——**常量定义不动**，动的是 provide 它的激活。
- 装配面：fr.patch.yml bundle 行 + assembly.rs host_boot 清单 + 新 artifact 的 cdylib 构建入 workspace。
- fr-session 瘦身面：ShellState 的 Projections 字段、plugin_shell 分发臂、descriptor 的 provide 表（["session-persistence","session-projections"]→仅前者）。
- 验收补全：除 serial ≥6 连绿外，golden 对拍（日志结构不变预期）、host_boot、session e2e 全绿。
- 基线锚点：fr master=db1f227(checkpoint)+cc8c2e0(撤 patch/registry 0.9.0)+ee0f6df(简报初版)；**fr 领先未 push（用户裁决暂不推）**；dougong=0.9.0 已发（c9ee184，tag v0.9.0；crates.io 0.8.0=4ef3c7e 旧内容勿用）。
- 绑定脚本：bind-session-tests.py 的 selector=cargo test 名（非路径）——测试随迁保名则绑定存活；脚本图是否需随迁核对留实现时确认。

### Phase 31 — pump-lane teardown panic（2026-11-12 用户裁 B：另起新片，本节自包含交接简报）

**Status:** complete（实现主体+验证收口；简报三处假设被推翻后真根因修复——①泵车道裸 emit 惰性 spawn 竞速=relay 进 rt.enter（红→绿钉测）；②closing-message 残窗=查询面未折叠 has_commands+inbox pending（Phase 30 账面"折叠保留"与代码不符），双折叠+共享计数接线（两钉测）；③连带修两枚 TMPDIR 耦合测试债（sandbox roots / compaction spill shape×startup sweep 全局发现竞速）。receipt：delegate 修复前 3-5/10 败→修复后 20/20 绿；fr-agent-loop 143、fr 10、compaction 130×5 绿；lifecycle agent-loop 38/38 + headless 33/33 quality 1.0；四关 fmt/clippy/doc 绿；全仓门零 pump-lane panic（残余红=tui_smoke tmux + headless_run/provider_wiring 套件负载形态=Phase 30 基线在案的既有族，隔离全绿回执已录）。未提交+watchdog 回落待用户裁。）

**症状（实证，复现于全量并行门）**：
```
thread 'fr-pump-lane' panicked at dougong-0.9.0/src/event_queue.rs:152:
there is no reactor running, must be called from the context of a Tokio 1.x runtime
fr: acp: frame delivery failed: the ACP connection is closed
```
泵车道 panic → 泵死 → ACP 帧投递断 → delegate e2e 挂死至看门狗（acp_delegate.rs:456 "the delegation run completes without hanging"）。当日复现于 workspace 全量并行门三轮（ws3/ws4/ws5 捕获日志）；**solo/serial delegate 从未复现**（终局 10 连 0 败）——拆序竞速，负载拉宽窗口。

**架构事实（勘察锚点，动手前仍须复核行号）**：
- 泵车道：`crates/fr/src/pump.rs`——宿主专属 OS 线程跑周期 drain tick（Q43-A drain lane），"pump relay keeps its dedicated lane thread so its periodic ticks never occupy a worker"（assembly.rs 注释）。
- 生命周期：`crates/fr/src/assembly.rs` `boot_and_serve`/`RunningTree`（ctx + reconciler + pump: (JoinHandle, PumpStop) + exit-watcher channel）；tokio multi-thread runtime 承载内核 fiber。
- 内核侧：dougong 0.9.0 `src/event_queue.rs:152`——event-queue 操作要求**调用线程处于 tokio runtime context**（thread-local reactor）。
- 根因：`serve_until_shutdown` 收尾序 = **runtime drop 先于泵车道线程终止**；泵车道在 runtime 已 drop 后的最后一次 tick 触碰 event-queue → thread-local reactor 缺失 → panic。

**修复方向（新对话裁决后择一/组合）**：
1. **join 先于 drop**：RunningTree 的 Drop/关闭序把 `pump.0.join()`（经 PumpStop 停旗）放到 tokio runtime drop **之前**——注意泵车道 tick 若 `block_on` 内核调用，join 前必须先停旗否则死等。
2. **Handle 注入**：boot 时 `runtime.handle().clone()` 存入 PumpStop/LiveTree，泵车道全部 event-queue 交互经 `handle.block_on(...)` 路由——线程不再依赖 thread-local reactor（对 runtime drop 也免疫，但 drop 后 handle.block_on 会 panic，仍需 join 纪律）。
3. 方向 1+2 组合为正解候选：Handle 注入消 thread-local 依赖 + join 纪律消 drop 竞争。

**验收铁律**：
- workspace 全量并行门绿（含 acp_delegate），且门日志零 `fr-pump-lane` panic；
- delegate solo/serial 既有绿态保持（当日终局 10 连 0 败基线）；
- `git grep` 门日志无 "no reactor running"。

**坑账（必读）**：
- **watchdog**：本片已回 120s（简报清单），但**全量并行门下 e2e 需 300s**（当日 delegate 141s 超时实证）——本片动工时将 watchdog 回 300s 或在门指令对 e2e 二进制限并发（`--test-threads`），收口时再裁回落策略。
- **/tmp 外部清理器**：本机 /tmp 有周期清扫（Phase 30 当日两次证据文件被删、smoke WORK 目录被扫）——全量门需 `TMPDIR` 定向（如 `TMPDIR=$HOME/fr-test-tmp`，目录须 700 否则 spill 安全检查拒绝）或对 `fr-*`/`dsh-spill-*` 模式设白名单，否则 tmux_smoke/spill_local 环境性失败。
- 插桩纪律：FR_KERNEL_DEBUG 热路径日志会**重排竞态时序**（当日 60 连绿=假绿实证）；竞态诊断一律用冷路径专用追踪（dougong checkout 已有 grant_trace 范例）。
- delegate closing-message flake 已修（三修复：title 第二枚 grant / convergence handoff / runner 同步 fence+settlement 重排），本片动工前先 serial 10 连确认基线仍绿。

### Phase 32 — TUI reasoning 渲染专项（2026-11-12 用户裁：单独立项）
**Status:** complete（2026-11-12 片 2 落地：四裁 Q-A=a dsh 小标题/Q-B=a 仅 reasoning 臂+19.2 条 52/Q-C=b 帮助 hint 行/Q-D=a 观察项 F 另立片。PRD 18.2 思考显示段+19.2 条 52+TUI spec 4 Decision+9 场景 lint 1.0；fr-schema tui rail+fr-tui 五面实现；9 选择器全绑真测；fr-tui 90/90+fr-schema 83/83；四关全绿（workspace 负载族 5 败全隔离绿+两族 /tmp 泄漏已清）；冒烟 5d /details 探点实跑绿（根修=cdylib 工件过时，命令面探点须 cargo build --workspace 后跑）；lifecycle passed quality 1.0）

**待裁决（开工时先呈，编号沿用）**：Q2a 落定思考渲染（a 对齐 dsh / b 不渲染写明）；Q2b show-reasoning 键（a 默认开 / b 默认关 / c 不引入）；Q2c 切换入口（a `/details reasoning` / b Ctrl+E；Ctrl+R 已被 PRD 18.2 占用，动键位=PRD 修订先裁）；Q2d 视觉（a dsh Reasoning 小标题+暗斜体 / b 现状 `…` 前缀）；Q2e 七步序（a 先补合同场景再改码）；观察项 F（`--session-id` 无 transcript 回填）已并入本片核查范围。
**dsh 真源锚点**：packages/ui/tui@7248b5ec8f——config.ts:34,71,105,148,179,207（showReasoning 默认 true）/ transcript.ts:190-214,330-370 / index.ts:1117-1132（Ctrl+R toggleReasoning）,1169-1190,1200。
**坑账**：修复面=fr-tui model.rs assistant_visible_text 拆两路（text→Block::Assistant，reasoning→Block::Reasoning 相邻推入）；数据层无损（v4 日志 reasoning 块完整，task-req-fr-session-v4.spec.md:22）；候选方案三选一互斥（报告第 8 节），禁保留现状（死变体+零覆盖=最差档）。

### Phase 31.5 — 测试残留自清理专项（2026-11-12 用户硬规矩：临时物只进 /tmp + 谁创建谁自动删除）
**Status:** complete（2026-11-12 commit c326cd0：夹具自清理 8 文件 + 6 件 residue 钉测 + 连带卫生两件；随片根修 compile_bug release 链接失败（37 build.rs，全量 release 门 EXIT=0）与 tui 冒烟竞态（7 处 mock 守卫=标题边带偷剧本槽位，直跑三连 PASS）；四关判例形状收口——no-fail-fast 全量 2775 过/8 败全为负载形态既有族且隔离复跑全绿。用户裁 Q1 提交/Q2 立项 Phase 32/Q3 删 compile_bug.md+tui_bug.md 移卷宗，均已执行。）
**已修**：landlock_e2e（拒绝臂改 ReadOnly 授权集+目标落 /tmp+全路径 teardown；spec 选择器保持原名零合同改动，lifecycle passed）；compaction spill shape/store_persists teardown。home 残留已清零（fr-test-tmp/probe-tmp 690MB/fr-sandbox-e2e-out 全删）。
**残留家族清单（创建点已定位，待逐族补 teardown）**：fr-compaction-shell-{compact-now-cancel-mid,success,spill-image-wire,spill-store-face}-*（fr-compaction plugin_shell.rs:2739 temp_root 帮手——失败/取消路径漏清理）；fr-session-service-drain-*、fr-file-store-reclaim-idx-*、fr-acp-delegate-work-*（acp_delegate.rs）、fr-tui-smoke-*（tui_smoke.rs/tui-smoke.sh）。
**2026-11-12 核实**：fr-acp-delegate-*（acp_delegate.rs:93-117 已有 Drop TempDir）与 fr-tui-smoke-*（tui-smoke.sh:26-38 已有 trap cleanup EXIT+rm -rf，TUI_SMOKE_KEEP=1 显式保留例外）两族无需补 teardown；前四族自清理已落树（8 文件 diff，五 crate 测试全绿）。
**做法**：每族测试尾 teardown（含 panic 路径=结构化清理或 std::process 内 atexit 兜底），tmp 根统一 std::env::temp_dir()；补"零残留"钉测（跑后断言 temp_dir 下无本族前缀目录）。每族独立验收+四关。/tmp 磁盘型切换完成后本片全量跑一遍全仓门验证零残留。

### Phase 33 — /plan 装配修复：agent-loop 注册 turnBoundary+inbox 投影（2026-11-12 用户四裁 A/A/方案2/a）
**Status:** complete（单提交已入：fold 端点载体+inbox 同片补注册+合同四场景 lifecycle 42/42 quality 1.0+四关判例形状回执+tui 冒烟 /plan 探点首轮实跑即绿；guard 4 线=既定队列+provider_wiring 负载形态族隔离 6/6；stamp 干跑 Spec-Passing true 42/42；底层经验判例落 doc/experience/2026-11-12-why-assembly-wiring-gaps-cross-every-gate.md。片 2=Phase 32 reasoning 渲染方案 2 待开工。）

**裁决**：载体 A=fold 端点注册（六族判例）；inbox 同片补注册；Phase 32 reasoning=方案 2（对齐 dsh 全量）+入口 /details reasoning on|off。

**实施步骤**：
1. 合同：agent spec（task-req-fr-agent-loop-agent.spec.md）补三场景——①激活期注册两投影带 fold 端点+grant relay（绑真装配链 e2e）②turnBoundary FOLD 冷读折叠语义（绑单测）③inbox FOLD 重建 pending 输入（绑单测）；Decision 行记 Q1-A 载体与 inbox 同片两裁决 → lint 0.7
2. 实现：descriptor inject += session-projections；agent_service.rs METHOD_FOLD=16；setup 增 grant(session-projections←agent)+两 REGISTER（turnBoundary v2/inbox v1，fold:{service:"agent",method:16}）；dispatch 增 FOLD 臂（payload {header,inheritedEventCount,events,seed,fromSeq}→{state}；turnBoundary=serde 解码行→fold_turn_boundary；inbox=spliced 解码→fold_inbox）；driver.rs 本地 fold 保留（消 agent↔relay 互读环，注释记因）
3. 测试：fr-agent-loop fold handler 单测（两投影解码+尾折+应答形状+无效 splice 拒绝）+descriptor 钉测更新；真装配链 e2e=tui_smoke.sh 增 /plan 探点（"Plan mode on." 断言）+tui_smoke.rs 适配
4. 收口：四关 → lifecycle（agent spec+commands spec）→ guard → explain/stamp → 提交

**契约锚点（已勘察）**：fold wire 请求 {header,inheritedEventCount,events,seed,fromSeq}→应答 {state}（fr-session-projections/plugin_shell.rs:143-176）；REGISTER {key,stateVersion,fold:{service,method}}（projections.rs:190-199）；FoldEndpoint service=registrant 自己的 provide 名；grant 判例 presets plugin_shell.rs:362-366+agent-loop setup 已有 D31 grant 循环（plugin_shell.rs:1826-1836）；SessionEvent serde 往返判例 fr-session/session.rs:1572；fold_inbox 类型件 inbox.rs:167。

### Phase 32 执行细节（裁决后补记）
方案 2 落地面：fr-tui model.rs assistant_visible_text 拆两路（reasoning→Block::Reasoning 相邻推入，激活死变体）；纯 reasoning 消息也产块（dsh hasVisibleBody 同态）；ui.rs Reasoning 小标题+暗斜体（对齐 dsh transcript.ts:210-214 视觉）；show-reasoning 配置键（默认 true）落 fr-config tui 段+fr-schema rail；流式渲染同一门控（model.stream_reasoning 消费点）；切换入口 /details reasoning on|off（fr-tui 输入路径本地命令，dsh runDetails 1:1，非 fr-commands 服务命令）；合同=TUI spec 补渲染/gating/命令/补全/帮助/rail 六面场景（commands/config spec 零改动）；观察项 F（--session-id 回填）另立片（用户裁 Q-D=a）。
**2026-11-12 收官勘误**：show-reasoning 初值链=setup _config 解析→ShellState→adopt→run_ui→ui_loop 覆盖 Model 缺省（fr-schema rail 仅声明+校验+dump 面）；补全条目 name/description 逐字（hint 面由帮助行承载）。
**冒烟 5d 探点根修**：首轮败=cdylib 工件过时（check/test/clippy 不产 cdylib，冒烟命令面探点=真装配链探点须 cargo build --workspace 后跑）——装配完备性纪律冒烟条款的工件新鲜度推论，记入 findings。


### Phase 34 — TUI 会话回填（2026-11-13，tui_bug.md 观察项 F 立片）
**Status:** complete（commit 79fcda0：`--session-id` 采纳回填——SESSION_READ 重放持久时间线+替换面单门（live/replay 同语义）+title 副标题+goal 严格折+route 预检；lifecycle TUI 90/90 quality 1.0；根修 fr-ptc persistent 帧缺 cwd 字段（chdir(undefined) 必抛，全仓并行确定性缺席）；详见 progress.md 2026-11-13 Phase 34 两条）

### Phase 35 — TUI 缺陷修复 + 状态栏指标/卡片/性能 + 家目录统一（2026-11-13 用户报障批）
**Status:** complete（六子片全落地；用户五裁=家目录 .fly-rafter+一次性迁移/状态栏 ctx%+tokens/s+hit% 无 rss+cpu/subagent 固定卡片/锐角/ctx 窗口禁默认值；lifecycle TUI 95/95+subagent 29/29 quality 1.0；guard 4 线=Phase 28a/30 既有队列+ptc 负载族零新增；知识三门 0；四关收口见 progress.md）

**批源**：bug.md（list_agents 恒失败，根因已核实）；用户增项=状态栏 ctx%/tokens/s/hit%（不要 rss/cpu）+ subagent 运行时输入栏上方固定卡片（名字/任务/时长）+ 性能（CPU>50% 单核、内存>120MB）+ 家目录 .fr/.fly-rafter 合一（用户定性设计缺陷）+ 卡片锐角（圆角不舒服）；参照面=~/project/shadow TUI。

**子片**：
- **35a list_agents 根修**：壳臂（fr-subagent plugin_shell.rs:204-207）解 call 帧重组 `{agent, args: call.arguments}` 交 runtime（对齐 tool_execute 判例 plugin_shell.rs:261-271）；先失败钉测（serve 18 走 `{call:{agent,arguments:{}}}` 空态文本=dsh list-agents 同款）后修；TUI spec/subagent spec 补装配帧场景；lifecycle/guard 收口。
- **35b 状态栏指标**：model 累加 cache_read/input/output + per-turn 计时（TurnStart/TurnEnd）；ctx_used=最近 usage 提示侧总量；ctx_window=fr-llm listModels 应答加 contextWindow 声明字段（additive）；footer 增 `ctx {p}%`（接通真实数据）/`{rate} tokens/s`/`hit {h}%`（hit=cache_read/(cache_read+input)，shadow stats_segments 语义）；不移植 rss/cpu。
- **35c subagent 固定卡片**：输入栏上方固定带，无运行子代理隐藏；行=`description（名字）· prompt 截断（任务）· 运行时长`；时长锚=catalog childCreatedAt（载荷已有，TUI 补读）；运行态=父会话 subagent/subagent_fork ToolCall→ToolResult 生命周期；锐角。
- **35d 性能**：脏标记绘制（shadow contract 176 判例：事件/键/应答置脏；tick 仅活动时钟/指示器相位推进置脏；空闲零绘制）；release profile strip；修后实测 RSS/CPU 如实回报（基线=105MB 未 strip dylibs+22MB 宿主）。
- **35e 家目录统一**：字面量全归一名（待裁 .fly-rafter 推荐 / .fr）+PRD 19.2 条 33 修正+extract 钉测面同步（fr-system-prompt 文本引用 `~/.fr` 处）；存量迁移（待裁）。
- **35f 锐角**：ui.rs 4 处 BorderType::Rounded→平角（702/729/755/832）。

**合同面**：TUI spec 补场景（指标段/卡片/角形）+ fr-subagent spec 补装配帧场景；lint 0.7→lifecycle→guard→stamp 七步收口。

**用户两裁（2026-11-13）**：家目录=`~/.fly-rafter`（19.2 条 33 修正为偏离更正）；存量=`~/.fr/attachments` 一次性迁移入 `~/.fly-rafter/attachments`（代码不含迁移逻辑）。

### Phase 37 — Phase 35 缺陷回潮根修（2026-11-14 用户报障批，调查完成待裁）
**Status:** complete（随本批单提交入库；用户 2026-11-14 三裁=批准 37b 合同修正 / 37c 完整修复 / 37d 纳入本切片；37a-d 已落；`check.sh` all gates passed EXIT=0；lifecycle TUI 96/96 + subagent 29/29 quality 1.0；stamp 双 Spec-Passing true；guard 三线=两既定 skip + lsp-stdio 隔离复跑 EXIT=0 负载族；新发现 TUI 恢复会话 followup 不启动 turn 已详录 findings.md，待新会话处理）

**批源（用户 2026-11-14 原文要点）**：运行最新 TUI——list_agents 仍恒失败（主 agent 抱怨）；subagent 运行时无固定卡片；工作期间单核 50%、内存 >100MB；35 次"优化"只剥离符号表；质问当时如何验证。

**根因（file:line 证据）**：
- **37a list_agents 恒失败**：0776da56 只修了请求帧解包；回复仍是 `{"text":…}`（crates/fr-subagent/src/runtime.rs:202），而 fr-tools 的 `WireBodyReply` 只认 `{value}`/`{error}`（crates/fr-tools/src/service.rs:1955-1960,2027-2031）→ 真实会话实录 `Error: listener reply decode: data did not match any variant of untagged enum WireBodyReply`（session-7be62d16 turn4 step3/4）。更深一层：dsh 的 body 返回**条目数组**（dsh list-agents.ts execute/render），tool_render 的 LIST_AGENTS 臂缺渲染实现（crates/fr-subagent/src/plugin_shell.rs:668-701 落入 `_` 臂把数组当 JSON 文本）。35a 钉测只断言壳自身 `parsed["text"]`（plugin_shell.rs:1125-1157），未过 fr-tools 回复解码=半管线假绿。
- **37b 固定卡片不出现**：投影源=未落定的 `subagent`/`subagent_fork` Tool 卡（crates/fr-tui/src/model.rs:1049-1078）；实测工具卡 69ms 即落定（session-7be62d16: call time 1794662394815 → result 1794662394884），子 agent 实际运行约 2 分钟 → 卡片不可见。总线上已有 `subagent/start`/`subagent/end`（crates/fr-subagent/src/manager.rs:916-925,1246-1257），但 TUI 监听表未订阅（crates/fr-tui/src/plugin_shell.rs:75-77）。**合同本身写错**：TUI spec 场景"固定 subagent 卡片随运行代理出现与退役"以工具调用在途→ToolResult 退役为生命周期（specs/generated/task-req-fr-tui-tui.spec.md:642-649）；修卡片=改合同，须用户裁决。
- **37c 性能**：实测（release 二进制 + 本地 mock SSE，200x50 tmux）空闲 0.4% avg；600 chunk/6s 流式 peak **40% 单核**（小终端 20x10 peak 25%），RSS 62→85MB（回答仅 8KB）。机制=每个 assistant-stream 事件触发一次整帧重绘（plugin_shell.rs:1584-1608），每帧重建全量时间线（ui.rs:349-417）+ 全屏 Clear（ui.rs:58）；tick 在 running 时也置脏。35d 的 dirty 标记只在空闲生效，"strip"只是文件体积，与运行时无关——用户判断正确。
- **37d 内存**：会话采纳 RSS 随日志近线性放大：6 行小会话 62MB（基线）→ 47KB 日志 70.7MB → 432KB 日志 **167MB**（TUI）/ **240MB 峰值**（headless 同会话）；空闲 20s 稳定不增长（非泄漏）。pmap：匿名脏页 120MB 分散在多个 7-14MB arena=多份完整事件树驻留/临时峰值被分配器保留。机制指向 resume/backfill/projection 多次持整份 `serde_json::Value` 事件树（跨 fr-session/fr-session-projections/fr-agent-loop 的驻留结构）。

**子片**：
- **37a**：runtime 返回 dsh 条目数组（复用 control::output_row）→ 壳臂 `{"value": [entries]}`；tool_render 补 LIST_AGENTS 臂用 `control::render_entries` 出 dsh 逐字文本；钉测改为断言管线回包契约（信封+数组+schema），并新增 crates/fr/tests 进程级 e2e（mock SSE 调 list_agents，断言工具结果文本 `(no subagents)`）。
- **37b ✓ 已落**：TUI 监听表 += `subagent/start`(9)/`subagent/end`(10)；model 由生命周期边维护运行子女集（start 入、end 出，仅 parent=本会话；孙代边不上卡）；卡片行=label（catalog）· prompt（同 label 工具卡关联，无则省略）· 时长（childCreatedAt 起算，无锚点省略）；catalog 事件晚到回填 label/锚点（双车道顺序无关）。合同场景已按用户批准改写为 start→end 生命周期（task-req-fr-tui-tui.spec.md:642-649）。
- **37c ✓ 已落**：帧合并（select 后 try_recv drain bus/ask/cmd + 33ms 帧预算 + sleep_until 唤醒）；时间线渲染缓存（键=blocks_rev/宽度/色彩/show-reasoning/500ms 闪烁桶；流式期间 blocks_rev 恒定=零重建；可见窗口按块高切片，只克隆视口内的块行）。实测前后对比待 release 复跑。
- **37d ✓ 代码已落**：resume 回复 additive 携带 cwd（消除每次恢复的二次全量 SESSION_READ，fr-agent-loop 保留缺字段回退）；TUI backfill 与 agent read_log 改为 `Value::take` 就地去克隆（不再叠加整份事件树）；宿主入口 `mallopt(M_ARENA_MAX,1)`（MALLOC_ARENA_MAX 未设时；实测同会话 167→84.8MB）。复测待 release 构建。

**Next Step**：37a-d 证据全绿、变更未提交；新发现（TUI 恢复会话 followup 不启动 turn）已详录 findings.md，按用户指示另起新会话处理。

### Phase 38 — TUI 采纳会话 followup 根修 + 队列预览消减（2026-11-14 用户两裁）
**Status:** complete（2026-11-15；回执：check.sh all gates passed CHECK2_EXIT=0 /tmp/fr38-check2.log；lifecycle TUI 98/98 quality 1.0 /tmp/fr38-lifecycle-tui.json；explain EXIT=0 /tmp/fr38-explain-tui.md；stamp 干跑 Spec-Passing true 98/98 /tmp/fr38-stamp-tui.log；guard 仅既定两条（config 2 skip + session-v4 1 skip）零新增 /tmp/fr38-guard.log；knowledge 三门 0 errors；tmux smoke 5f 全绿 /tmp/fr38-tui-smoke.log；手动复现回执见 progress）

**用户两裁（2026-11-14）**：Q1 增补合同场景=批准；Q2 同片修队列预览滞留=批准。**更正**：上轮 findings 的「界面无任何错误/TUI 侧无 agent/error」被实测推翻（notice 可见），滞留的是 `1 queued` 预览行。

**批源**：Phase 37 findings 末条「新发现待裁：TUI 采纳已结束会话后 followup 只入队不起 turn」；用户指示另起会话修复。

**调查结论（HEAD a1e2627，debug 构建 + 全新 FR_HOME 沙箱复现 + 源码逐点核验）**：
- 根因链：`crates/fr-tui/src/plugin_shell.rs:1137-1139` adopt_session 的 resume 载荷只有 `{sessionId}` → `crates/fr-agent-loop/src/plugin_shell.rs:1632-1675` 组出空 route 的 AgentOptions → `crates/fr-agent-loop/src/driver.rs:865`（request_header_logged=false）→ `:2010-2021` seed=空 route → `:2026-2031` 抛 `has no provider/model`，turn 在请求发出前失败。dsh 语义=恢复方提供 route（`packages/sdk/server/src/server.ts:409-413`、`packages/acp/acp/src/session.ts:152-155`、`packages/bundle/headless/src/index.ts:280` 三调用方都带 agentOptions）；fr-headless 已对齐（`crates/fr-headless/src/runner.rs:496-505`），TUI 漏。
- 实测更正 Phase 37 记录：agent/error 实际可见（pane 有 notice `has no provider/model`；emit 链 driver.rs:1199-1220 → agent_events.rs:442-448 mirror → TUI decode 事件 2 → apply_error）；上轮「界面无任何错误/模型层收不到」作废。仍成立：消息 claim 后 spliced `removedCount:1, inserted:[]`，无 user/message 落盘，footer `1 queued` 滞留（预览只在 user/message fold 或 bus discarded 事件消减）。
- 预览机制事实：QueuedPrompt 无 id、按 text/index 消减；`agent/inbox/spliced` 为有序 session 事件（target kebab-case、start、removedCount 缺省=0、inserted 全量消息、outcome=canceled 表示丢弃/缺省=claim，inbox.rs:41-90/283-286）；claimed/discarded 为 bus live 事件（无序 best-effort）。splice 事件可经 inbox 镜像按位置精确还原被移除的 message id。

**子片**：
- **38a 根因修复**：adopt_session 增 provider/model/effort 参并写入 resume 载荷（与 create_session/headless 同形；facts 缺失时不写，保持 dsh 失败文案路径）。
- **38b 预览消减**：QueuedPrompt 携 message id；Model 增 inbox 镜像（按 target 的 id FIFO）；折叠 spliced——insert 记录 id、remove 按位置取 id（outcome=canceled→立即移除预览行；缺省→标记 claimed）；user/message 按 id 消减；turn/end 移除仍 claimed 的行（任何 reason；claim 在本 turn 内必被消费或终结）；退役 bus `agent/inbox/discarded` 监听与 fold（有序 spliced 路径取代）。
- **38c 合同**：TUI spec 增两决策行 + 两场景（resume 载荷携 route / 已认领预览行随 turn 终结消减），Test 绑 `adopt_session_resumes_with_the_configured_route` 与 `claimed_preview_rows_clear_when_the_turn_ends_without_admission`；`scripts/bind-tui-tests.py` 加映射。
- **38d 测试与验证**：单测（adopt payload 有/无 facts；预览四路径=claim+turn/end 错误/claim+admission/claim+turn 继续时未认领行保留/canceled 即时移除/外部消息不动预览）；tmux smoke 增 5f（采纳后提交 followup → 脚本按内容应答 → 应答可见且 queued 行消失）；手动复现复跑；四关 + `check.sh` + lifecycle/guard/explain/stamp 回执。

### Phase 39 — 三处实现/合约不一致修复（F1/F2/F3，2026-11-15 用户开片）
**Status:** complete（2026-11-15：39a/39b/39c 全落；六份 lifecycle 全绿：TUI 99/99、ACP 42/42、builtin 415/415（含 teardown 存储域场景）、prompt 48/48、projections 7/7、tools 22/22，quality 1.0；explain/stamp 六份 Spec-Passing true；check.sh 重跑 **all gates passed / CHECK_EXIT=0**（/tmp/fr39-check2.log）；guard 真实门 `--change-scope none` 仅 config 2 / session-v4 1 既定 skip、**0 failed**（/tmp/fr39-guard-none.log）；存储域 re-activation 已修（teardown CLOSE + fr-storage 重开单测）；变更未提交）

**批源**：findings.md 2026-11-15 节 F1/F2/F3；用户指示“修复上一轮中发现的三个问题”。

**勘察复核（HEAD 08e7f1e + 工作树，2026-11-15）**：
- F1 事实维持：`details.rs:17-27` 三值 `DetailsOutcome`；`plugin_shell.rs:1643-1665` 只把 `Applied` 当本地结算，`Failed` 与 `NotLocal` 合流到 commands EXECUTE；TUI spec :36 明文“不经 commands 服务往返”，场景 :505-509 只绑 `run_local` 返回值。
- F2 事实维持并新增：ACP spec :274-278「close 只卸载本会话」绑定的 `scoped_names_are_independent_across_sessions` 实为 `fr-mcp-resources/src/core/tests.rs:793` 的 hub 注册表隔离测试，不含 ACP close 路径（虚假绑定、假绿）；`session.rs:857-921 close_once` 全程无 `mcp::METHOD_UNMOUNT`；`fr-mcp-mount` unmount 幂等（`plugin_shell.rs:157-173`），`mcp` 已在 fr-acp descriptor inject 内。
- F3 事实维持并新增：system-prompt unregister 存在（`service.rs:467-503`，kind=section 按名注销、幂等 no-op；register 重名拒绝 `registry.rs:484-489`）；tools unregister 存在（`METHOD_UNREGISTER=14`；register 回包 `{id}`，二次 no-op）；**session-projections 无 unregister**（selectors 1000-1008），同 key 同版本重复注册被允许（`projections.rs` 测试 “re-register shares”），版本冲突才拒绝；notice worker 在跨插件注册前 spawn（`plugin_shell.rs:2820-2826`），当前后段失败会泄漏线程。

**用户裁决（2026-11-15）**：Q1=A（三值分派+钉测）、Q2=A（close 调 unmount）、Q3=C（内核 effect 化）、Q4=A（同片补场景+钉测）。

**落地记录**：
- **39a F1 ✓**：`details.rs` 增 `CommandDisposition`/`command_disposition`/`settle_command_line`（三值分派，`Failed` 保留草稿且不触 commands 桥）；`plugin_shell.rs` 改走 `settle_command_line`；TUI spec 增「失败 /details 不进入 commands 分支」场景，`bind-tui-tests.py` 加映射；钉测 `failed_details_stay_local`。
- **39b F2 ✓**：`session.rs close_once` 在 agent dispose 后调用 `mcp METHOD_UNMOUNT {sessionId}`，失败并入 failures 聚合；`close_cancels_drains_flushes_and_disposes_in_order` 扩序、新增 `close_unmounts_only_the_closing_session`；ACP spec 的「close 只卸载本会话」从 hub 测试（虚假绑定）重绑到新测试；`fr-acp`/`fr-mcp-mount` 文档同步。
- **39c F3 ✓**：fr-wire 增三个 `RELEASE_BY_OWNER`（system-prompt 10 / session-projections 1009 / tools 21）；三 provider 记录入站 `caller_activation` 为 owner 并实现释放（projections 按引用计数、tools 按 wire 注册、system-prompt 按 section）；fr-tools-builtin 增 `HostLink::watch` 与 `watch_release_targets`，`try_new` 重排（本地构造 → watch → 注册 → ENSURE 词表 → 存储域打开 → 最后 spawn worker），`declare_change_event` 改 ENSURE；钉测 `release_by_owner_*`（三 provider）+ `setup_watches_the_three_release_targets` + `a_refused_watch_declines_the_setup` + `a_failed_setup_watches_the_release_targets_and_retries`；四份合约增 Decision 与场景；四个 crate 文档同步。
- **回执**：受影响七 crate `cargo test` EXIT=0（/tmp/fr39-tests.log）、`cargo clippy -D warnings` EXIT=0（/tmp/fr39-clippy.log）。

**残余（如实记录）**：
- ~~成功 teardown 不关闭存储域~~ **已修**：`teardown` 在 join 调度 worker 后向 storage-domain 发 `METHOD_CLOSE {domain: schedule}`；`Domain::close` 的 on_close 从 facility 移除域名（facility.rs:315-325），同进程再激活可重开。失败 setup 仍由 open 置末 + refusal 释放保证无残留；fr-storage 新增 `close_releases_the_name_for_reopen` 单测，builtin 故障注入测试断言 teardown 发出 CLOSE。
- 失败 setup 的 watch 投递由内核 effect 回滚执行（dougong-dylib/src/lib.rs:2869-2910 源码核实；fr-lsp 判例）；本切片钉测覆盖「watch 登记 + 重试成功 + provider 释放行为」，未在内核级再造 dwatch 投递测试。
- ~~guard staged 边界线~~ **已闭环**：真实门 `--change-scope none` 仅 config 2 / session-v4 1 既定 skip、0 failed；默认 staged 的 23 条是 50 个上轮 staged CLAUDE.md 的边界加载检查，非代码失败（2026-11-12 判例）。
- 首次 TUI lifecycle（/tmp/fr39-lifecycle-tui.json）因并发编辑 fr-acp 导致工作区编译失败（82 uncertain），为无效回执；已修正并以新日志重跑。

**首轮 lifecycle 回执**：`/tmp/fr39-lifecycle-task-req-fr-*.json`——TUI 99/99、ACP 42/42、builtin 414/414、prompt 48/48、projections 7/7、tools 22/22，全部 passed=true / quality 1.0（旧 `/tmp/fr39-lifecycle-tui.json` 为并发编辑导致的无效回执，已作废）。
**owner 映射清理补丁**：`METHOD_UNREGISTER` 的 section 臂在注销后 `forget_section_owner`（fr-mcp-mount 连接 dispose 路径），防长驻 ACP 多会话累积；钉测扩展 `release_by_owner_removes_the_owners_sections`；prompt spec 场景补句；prompt lifecycle 重跑（`/tmp/fr39-lifecycle-task-req-fr-prompt-requirement-2.json`）。
**guard 分类证据**：prompt 在 `--change-scope staged` + `FR_DSH_SOURCE` 下 48/49 passed，唯一失败为 `[boundaries]` 并逐文件列出 50 个 staged CLAUDE.md（/tmp/fr39-guard-prompt-with-src.json）；guard 的 prompt 3 failed 差额 2 为首次 guard 缺 `FR_DSH_SOURCE` 的钉测。guard 23 条=边界线+首次缺环境的额外失败，非代码失败。

**Next Step:** 切片完成；变更未提交（用户未要求提交）。若提交：提交说明附本切片回执（/tmp/fr39-*），guard 的 staged 文档边界线在整理变更集后自然消失。

### Phase 40 — minimal preset 的持久 shell 面（2026-12-10 用户裁决「方案2」）
**Status:** implemented；四关与 e2e 回执见下，PTY/tmux 族受本会话沙箱限制未能实跑。

**问题**：minimal preset 的 wire tools 只剩 `read_image`。dsh 的 `presets/minimal.patch.yml` 经 `persistent-shell` 组挂载 `dsh-tool-bash-persistent`（模型名 `bash`，跨调用持久），fr 把整个 terminal 家族 `BAKED_TERMINAL_TOOLS=false` 且 preset 只做 restrict 减法，于是基线工具与声明面都不符。

**落地**：
- `fr-wire::services::builtin` 增 `METHOD_PERSISTENT_SHELL_REGISTRATIONS=78`：只读，按 `{agent, tools:["bash"|"pwsh"]}` 返回带 agent 的持久注册文档。
- `fr-tools-builtin` 增 method 78 处理（校验 agent/tools；文档来自 `persistent_bash_registration`/`persistent_pwsh_registration`）。写操作不下沉到 builtin：`builtin → tools` 的嵌套 require 在并发驱动挂载下触发 dougong `reentrancy_cycle`（首版 e2e 实测 cordis mount 拒绝），故由 preset 执行器平链完成。
- `fr-agent-preset`：`PRESET_MOUNTS`（persistent-bash→bash / persistent-pwsh→pwsh）+ `ToolPlan.mounts`；`apply_plan` 先 `sync_persistent_shell`（清 bash/pwsh overlay → 取注册文档 → tools scoped register，失败回滚）再 restrict；descriptor 增 `session/disposed`，`on_event` 清该会话 overlay。
- `fr-tools::available_tool_names` 改为只计继承全局层并排除被 scoped 遮蔽的名字：scoped 注册是挂载面、不携带全局 `requiresTool` section（dsh persistent-bash 不注入 section），故 minimal 不渲染普通 bash 指引。
- 五入口 bundle 的 `fr-shell` 行统一开 `terminal-backend: true`（六件套 `terminal_*` 仍 bake-off，无模型面）。
- 合同：TUI spec 的 preset 工具集场景改为 `minimal 恰 {read_image, bash}` + 新场景「minimal preset 的持久 shell 挂载面」；W3b spec 同改；PRD 19.2 条 86。tmux smoke 断言同步（`{read_image, bash}`）。

**回执（本会话）**：
- `cargo build --workspace` EXIT=0（/tmp/fr-build-ws-3.log）。
- `cargo clippy --workspace --all-targets -- -D warnings` EXIT=0（/tmp/fr-clippy-4.log）。
- `cargo test -p fr-agent-preset -p fr-tools -p fr-tools-builtin`（带 FR_DSH_SOURCE）EXIT=0：41 / 119 / 433（/tmp/fr-test-unit-6.log）。
- `cargo test -p fr --test web_entry web_assembly_presents_each_preset_tool_set_in_one_process` EXIT=0：minimal = {read_image, bash}，bash 描述为 persistent，提示词不含普通 bash 指引（/tmp/fr-web-preset-e2e-3.log）。
- `cargo test -p fr-config -p fr-system-prompt -p fr-wire` 全绿；`fr-tui` / `fr-web-api` 182+72+215、`fr --test tui_entry` 3 全绿；`fr-shell` 的 PTY 族在本会话沙箱 `failed to openpty: Permission denied`（环境限制，非本切片改动）；`scripts/tui-preset-tools-smoke.sh` 因 tmux `fork failed: Permission denied` 无法启动（同上），脚本断言已改为 `{read_image, bash}`。
- `agent-spec lifecycle specs/generated/task-req-fr-web-w3b-config-batch.spec.md` passed=true / quality 0.9896 / 32 场景全过（/tmp/fr-lifecycle-w3b-1.json）。TUI 契约 lifecycle 在本会话被中断（~100 场景串行跑全量，本切片场景已由 `minimal_mounts_the_persistent_bash` 单测与 web e2e 覆盖）；tmux 场景受上述 fork 限制无法实跑。

**残余**：持久 bash 的真实执行链（PTY spawn）未在本会话验证；需在允许 openpty/fork 的机器上跑 `cargo test -p fr-shell`、`scripts/tui-preset-tools-smoke.sh` 与 TUI 契约 lifecycle。Windows 的 minimal 清单未列 `persistent-pwsh`（既有省略，PRD 条 86 已记）。

### Phase 41 — TUI 选择器交互根修（2026-12-11 用户裁「交互反思」）
**Status:** implemented（本会话；fr-tui 单测 227 + scenarios 81 全绿；workspace check/clippy/fmt 全绿；TUI lifecycle 167/174，7 项均为宿主 tmux `fork failed: Permission denied` 环境族；Docker tmux 冒烟全绿）

**批源**：用户实测 `/resume` 得输入 `/resume <36 位 session id>`、`/model` 得输入 `<provider>/<model> [effort]`——从 notice 复制 opaque id 的形态不可用；要求按 shadow TUI 的选择器形态重审上一批本地命令。

**落地**：
- 新 `picker.rs`（纯状态）：行携 `value`/`label`/`detail`；键入 fuzzy 过滤，↑/↓ 循环且跳过 disabled，Enter 返回 `PickerChoice` 并关闭，Esc/Ctrl+C 取消，Ctrl+U 清空过滤；空结果与退化尺寸安全。
- `/resume` 裸命令：可过滤会话选择器（标题 · 相对时间 · id8 · [fork]），数据来自 PERSISTED_LIST + LIVE_SET；Enter 采纳；运行中直接拒绝打开。
- `/model` 裸命令：模型路由选择器；选中声明 efforts 的模型后经 RESOLVE_MODEL_INFO 进入第二级 effort 选择器，再 SET_OPTIONS。
- `/preset` 裸命令：名册选择器，当前 preset 选中并标 `*`。
- `/resume` 选择器 Ctrl+V：经 `session-query OBSERVE` 打开候选会话尾部只读预览（标题 `Session · <title>`），picker 保持打开，Esc 关预览回到原选择器。
- `/fork` 裸命令：打开 checkpoint 选择器（首行 `Fork at the end` = 旧行为，其后为本会话真实 user prompt 的 durable seq、最新在前）；有参 `/fork <seq>` 直接 fork。
- `/schedule delete|history` 无 id：提醒选择器；`/queue drop|steer|edit` 无位置：队列选择器（确认回 durable message id，host 再解析当前位置；`edit` 选中后把 `/queue edit <n> <text>` 预填到输入行供就地修改；claimed 行 disabled，全部 claimed 时只发 “No pending queue items.”）；`/files` 与 `/attach` 裸命令：可导航 fs 浏览器（目录行重开、文件行预览或写入 `@path` 提及、500 条截断说明）。
- 覆盖层渲染标题/过滤行/两行每行/当前标记/按键提示；选择器打开时隐藏输入光标；paste 与滚轮归选择器所有；审批/提问 modal 仍优先。
- 显式参数形式全部保留。
- 合同 decisions/scenarios、`scripts/bind-tui-tests.py`、`crates/fr-tui/CLAUDE.md` 同步；测试含 picker 纯逻辑、过滤/确认/Esc/渲染/paste 场景与 host 行构建（resume/model/effort/preset/schedule/queue/files）。

**回执**：`cargo test -p fr-tui` 227 + 81 passed；`cargo build --workspace` EXIT=0（/tmp/fr41-build-ws.log）与 `cargo build -p fr-tui` EXIT=0（/tmp/fr41-build-tui5.log，cdylib 工件刷新后 Docker 冒烟才看到新选择器）；`cargo clippy -p fr-tui --all-targets -- -D warnings` EXIT=0；`cargo check --workspace --all-targets` EXIT=0（/tmp/fr41-check.log）；`cargo clippy --workspace --all-targets -- -D warnings` EXIT=0（/tmp/fr41-clippy-ws.log）；`cargo fmt --check` EXIT=0；`cargo test -p fr --test tui_entry` 3 passed；`python3 scripts/bind-tui-tests.py` bound 110+21；`agent-spec explain` EXIT=0（/tmp/fr41-explain-tui.md）；`agent-spec stamp --dry-run` EXIT=0 / Spec-Passing false（167/174，7 项为上述宿主 tmux 环境族；/tmp/fr41-stamp-tui3.log）。

**Docker tmux 冒烟**：宿主 tmux 被沙箱拒绝（`fork failed: Permission denied`），改用 `fr-smoke:local` + 挂载宿主 glibc（`/hostlib`）与 `FR_PLUGIN_PATH=/work/target/debug` 运行 `scripts/tui-smoke.sh`：最终回执 `tui smoke: ok`（/tmp/fr41-docker-smoke8.log）。冒烟覆盖 `/model` 选择器、`/files` 浏览器 + 过滤、`/attach` 浏览器选文件、`/resume` 空态、以及原有审批/问题/流式/退出链。过程中根修了 `fs LIST_DIR` 真实条目形（`name` + `target.display_path` + `kind=Directory`）被旧假桩掩盖的缺陷——此前真实 fs 目录会在选择器里被误渲染为空目录；假桩已同步真实形状，并新增 `files_picker_surfaces_an_fs_error_instead_of_an_empty_directory` 钉住 in-band error body 不再被当作空目录。
**Lifecycle**：`agent-spec lifecycle specs/generated/task-req-fr-tui-tui.spec.md --code .` → 167 passed / 7 failed / 174 scenarios（/tmp/fr41-lifecycle-tui3.json；第三次运行，含 `/resume` Ctrl+V 预览与 `/fork` checkpoint 选择器）。7 失败全部是 `tmux_smoke_*` 族，隔离复跑回执=`create window failed: fork failed: Permission denied`（本会话沙箱禁止 tmux fork，非本切片回归；与 Phase 40 残余同源）。本切片 14 个新场景（picker 过滤/确认/Esc/渲染、model、effort、resume、resume 预览、preset、fork、schedule、queue drop/steer、queue edit、attach、files）全部 pass。
