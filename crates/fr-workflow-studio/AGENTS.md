# fr-workflow-studio（crates/fr-workflow-studio/）

Workflow Studio TUI surface 插件（仅 TUI bundle 挂载）：通用 `tui-view` surface provider、workflow 观测折叠、控制与保存。

## 形态与契约

- 形态：cdylib 插件（ABI v10）；provide `workflow-studio`；inject `tui-view`, `commands`, `workflowLibrary`, `workflowEngine`, `session-persistence`, `working-directory`；listen `workflow/start|phase|log|agent-start|agent-end|end`, `session/event`, `session/disposed`。
- setup 向 `tui-view` 注册 surface（frame=1/key=2/mouse=3/close=5）并向 `commands` 注册动态命令 `workflows`（COMMAND=4），向两服务 grant；不触碰终端模式/raw/alt screen/mouse capture/OSC。
- 定制接口：`tui-view` FrameRequest/FrameReply（语义调色板 Tone 行协议）、Key/Mouse/ViewReply；get 关闭状态 O(1) 丢弃事件，打开状态折叠 `workflow-obs/*`/`tool-workflow/*` 与 live kernel 事件，`SessionRead` 类型过滤 + 冷分页回放。

## 关键文件

- `src/model.rs` — bounded `StudioData` 折叠（旧 TUI 模型迁移）：run/phase/agent/attempt/control、obs 持久记录、去重与上限裁剪；`src/state.rs` — `StudioState`（模式/视图/选择/Inspector/确认/保存弹窗/live child progress/120 行预览缓存），key/鼠标路由、pause/restart/stop/save 控制经服务面，打开/关闭/会话释放与帧 revision/unchanged；`src/state/history.rs` — 分页 live/cold 历史读取（16MiB reply 上限收缩 + 冷回退）与 Inspector 预览（冷回退/tail 读取/错误显式展示）。
- `src/render.rs` — 纯语义行帧构造（Board/Timeline/Graph/Inspector/Save 弹窗/紧凑回落/CJK 安全截断），无 ratatui/终端依赖；run list 与选择共用排序并滚动窗口、错误文本入帧、滚动偏移按实际渲染行回写、Graph 行按显示宽度补齐。
- `src/plugin_shell.rs` — ABI 壳与 endpoint dispatch（FRAME/KEY/MOUSE/COMMAND/CLOSE/on_event/teardown）；`src/tests.rs` — 冷/热 fold、帧渲染、键盘控制与 release/关闭状态释放测试。
- 验收脚本：`scripts/e2e/tui-workflow-studio-smoke.sh`（真实 tmux：打开、暂停/恢复、视图切换、Inspector、restart/stop、保存、`/<name>` 运行、冷重开）与 `scripts/e2e/tui-workflow-studio-perf.sh`（release `/proc` CPU 峰值 <15%、均值 <5%、RSS <100MB）。

## 失败路径与不变量

- 帧拉取仅在 surface 打开时发生：脏帧/pull 立即，运行中最多 5Hz（200ms），关闭后 host 清零缓存并通知 close 端点 `reset` 释放全部 per-session 状态；`unchanged:true` 空行短路。
- 事件关闭时 O(1) 按原子 open 预筛丢弃；打开时只折叠当前会话或已知 child 事件；caps：runs≤64、agents≤4096、attempts≤16/agent、log≤500 行/run、script≤1MiB、preview≤120 行；run 裁剪同时剪除孤儿 child progress/preview 与 ownership。working-directory 解析失败显式报错（不回落进程 cwd）；保存弹窗按 `scope` 探测目标存在。
- 模态让位由 `fr-tui` generic host 保证（approval/question/secret prompt 优先）；错误/拒绝均显式 notice，不伪造成功；teardown 注销 surface/命令并清状态。
