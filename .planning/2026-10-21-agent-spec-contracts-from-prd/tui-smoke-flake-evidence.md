# tui_smoke tmux 时序竞态——证据档案（2026-11-12 Phase 31 收口时记录）

状态：未修复，未定案。本文是 Phase 31 收口时对该族 flake 的全部观测存档；此前 findings/progress 仅有"时序竞态"标签无实况，本档补全。证据分级标注【FACT】/【HYPOTHESIS】/【LOST】。

## 今日运行账（2026-11-12，全部 commit b010527 之树上、修复体在树时）

| 轮 | 场景 | 结果 |
|---|---|---|
| R1 | workspace 门内（-p fr 套件） | FAIL，27s，tui_smoke.rs:92 |
| R2 | 直跑 `bash scripts/tui-smoke.sh` | PASS（exit 0） |
| R3 | 全仓门（gate3）内 | FAIL，27.22s |
| R4 | 直跑（gate 收口隔离复验） | FAIL（exit 1） |
| R5 | 直跑（抓 dump） | FAIL——"timed out waiting for: echo smoke-one" |

直跑 1 绿 2 败；门内恒败（R1/R3 同形态）。

## 失败点【FACT】

- 测试断言：`crates/fr/tests/tui_smoke.rs:92` —— "the TUI tmux acceptance run: scripts/tui-smoke.sh failed with exit status: 1"。
- 脚本失败点：`scripts/tui-smoke.sh:106` `wait_for "echo smoke-one"` 超时（250 次 × 0.1s 轮询）。
- wait_for 机制（tui-smoke.sh:54-66）：`snapshot() = tmux capture-pane -p`——**仅可见视口，无 `-S` 回滚**；`grep -qF` 定长串匹配。
- 场景序（脚本 96-111）：wait_for "idle" → send "run the TUI smoke scenario" → wait_for "AskUserQuestion" → send "1"（颜色题）→ **wait_for "echo smoke-one"（:106，超时处）** → 此时 `y` 尚未发送（:111 才发送）。

## 超时时刻 pane 原文【FACT】（R5 dump，verbatim 摘录）

```
· 155│tool: bash
     │kind: command
◉ bas│echo smoke-two
     │> Yes, proceed (y)
     │  Yes, and don't ask again this session (a)
     │  No, don't run it (n)
     │enter confirm · up/down select · y/a/n decide · esc deny · ctrl+c cancel request
● running
────────────────────────────────────────
/home/greatwallisme/fr-test-tmp/fr-tui-smoke-cWzoBo/ws  ·  deepseek-flash·deepseek-official
mode workspace-write  ·  ↑10 ↓18
```

同 dump 更上方（前段）：`› run the TUI smoke scenario`、`Context · runtime-context`、`✓ ask╭ bash (command)…`（一枚**已带 ✓ 的** ask 卡）、`· 156│tool: bash`。

## 关键未解释观测【FACT】

脚本卡在 :106（smoke-one 的 `y` 未发送），但 pane 显示 smoke-one 卡已 ✓ 结案、smoke-two 卡已活跃在等输入。**smoke-one 是被谁、以何种时序结案的，无证据。**

## 已丢失证据【LOST】

- 失败轮工作目录 `fr-tui-smoke-cWzoBo` 与其会话日志（脚本退出即清理）——工具调用序（mock 是否单消息双 bash 调用、smoke-one 卡是否渲染过）无法追溯。
- R4 失败轮（exit 1）未抓 dump。

## 假说（均未证实）

- **H-a 视口滚动**：smoke-one 卡被滚出可见区，wait_for 的可见区轮询错过。弱点：无法解释 smoke-one 在 `y` 未发送时已 ✓。
- **H-b 批量工具卡时序**：mock 对场景提示单条 assistant 消息携带两条 bash 调用（并行工具卡），TUI 卡片队列下 smoke-one 卡未按脚本预期的"出现→等 y"时序呈现/被标记 ✓ 后 smoke-two 卡顶上。与 dump 相容度最高，但"谁批了 smoke-one"缺证据。
- **H-c 本片改动嫌疑面（待排除）**：METHOD_STATUS 双折叠（has_commands||pending_inbox→Running）若被 TUI 消费（footer/状态面），行为时序改变。本轮未核 fr-tui 是否调用 status 查询。

## 下轮取证协议（专项切片开工步骤）

1. `tui-smoke.sh` 失败路径改造：超时时 `capture-pane -p -S -200`（含回滚）落盘；失败时**不清理 WORK 目录**（保留会话日志），dump+log 复制到固定证据目录。
2. 失败轮读会话日志：核 mock 响应是否单消息双 bash 调用（判 H-b）；核 smoke-one 卡是否渲染过、被谁 resolve。
3. 读 fr-tui 源：是否消费 agent status 查询（判 H-c），若消费则做折叠前/后 A/B。
4. 复跑至失败 ≥3 轮取稳定形态后再修；禁 RUST_BACKTRACE=full 全量导出（观测者效应判例）。
