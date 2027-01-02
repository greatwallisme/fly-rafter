# web/（Fly Rafter Web 前端，M5 第五入口）

React 18 + Vite 6 + TypeScript SPA；产物 `web/dist` 由 `fr-web` 经 `FR_WEB_DIST` 服务（`fr --profile web`）。本文件懒加载：会话内首次读 `web/` 内文件后下一轮注入，不在会话启动时进上下文。

## 真源层级（冲突时上位赢）

1. `doc/prd.md` 18.5 + §19.2 决策记录与 `specs/generated/` Web 合约 —— M5 能力/偏差/验收真源（原详案附录 v3 已于 2026-12-21 过期清理删除，有效内容已吸收到 PRD 与各切片需求）
2. `doc/dsh-web-reference/` —— 真机 dsh 结构/交互唯一真源：真机 dsh `687f282e86` 的截图（`shots/` 31 张）+ DOM（`dom/`）+ `LEDGER.md` 102 条逐项台账；「样本页当组件真源」已被判定为根本错误，任何「样本=dsh」的主张不可信
3. 行为/协议逐字对齐 dsh（`~/project/reference/cordis/deepseek-harness`）；组件/CSS 逐字拷、原语本地化（`web-dsh-port` 三层法：deps 类型镜像 + snapshot 适配器 + 容器喂真实 seat）

## 命令（均已验证）

```bash
./scripts/checks/check-web.sh          # web 门：npm ci → tsc → vitest → vite build（flock 单实例）
./scripts/checks/check-web.sh --e2e      # e2e 门：前置 cargo build --workspace + check-web.sh + npx playwright install chromium
npx playwright test -g "<name>" # 单条 e2e（在 web/ 内；每用例自启 --port 0 宿主）
node <tests/e2e/.probe-*.mjs>   # 走查探针（点前缀=gitignore；提交前必删）
```

单步命令（package.json scripts，均已验证；改一行后要 dist 就跑 build，不必过整门）：

```bash
cd web && npm run build        # 只打包：vite build → web/dist；tsc 不跑；产物由 fr-web 按 --dist flag > FR_WEB_DIST > 自动发现 web/dist 三级解析
cd web && npm run dev          # dev 服务器：先另起 fr --profile web（默认 127.0.0.1:3080）；vite 代理 /api 与 /connect 到它，缺宿主则页面无后端
cd web && npm run typecheck    # 只 tsc --noEmit（不跑 vitest、不产 dist）
cd web && npm run test         # 只 vitest run（不产 dist）
```

- node/npm 是 web 门显式前置（2026-11-24 裁决：不进 Rust `check.sh`、不成全仓硬依赖）；engines 锚 `^20 || ^22 || >=24`
- `npx playwright trace <zip> --list|--errors-only`：失败诊断走文本回执，不重跑不截图
- 依赖解析用 `npm ci`（lock 是唯一真源）；并发跑门会竞写 node_modules/dist，flock 已挡

## 分层（依赖方向）

- `src/api/` —— RPC 面（`callApi`/session/jobs/goals/schedule…），一对一映射附录 §11 端点
- `src/state/` —— `app-store.ts`（应用状态）+ projections/settings-mirror/config-form
- `src/components/` —— 按域分目录（dockkit/documentpreview/composer-base/firstrun…）；App.tsx 是装配点
- `src/components/workflow/` —— LEDGER K9 工作流运行 Chat 节点：`workflow-run-timeline.ts` 把 `tool-workflow/*` 持久记录折叠为单 run 行（阶段/成员、运行/终态、出生 turn 中断；`workflow-obs/agent` 更新 restart 后 childId）并按 run-start seq 并入 Chat 行序；尾页缺少 `run-start` 时按 pending-until-prepend 忽略后续更新（补入更早页后重建）；基础 `timeline.ts` 将 `tool-workflow/*`/`workflow/*`/`workflow-obs/*` 记录置 quiet；`WorkflowRunRow.tsx` 移植 dsh `ui-workflow-run` 状态驱动折叠；成员导航只对当前父会话的 running subagent 子会话开放（`workflowMemberAvailable`）。ChatFlow 的 workflow 折叠按 `timeline.events` memo 化（assistant 流式帧不重算；每次 durable 事件追加仍执行一次与 `deriveTimeline` 同阶的 O(N) 扫描/排序）。
- 品牌与圆角：`src/components/BrandMark.tsx` + `src/styles/brand.css` 统一使用仓库 `assets/fr.svg`（currentColor mask，按 artwork 768/561 比例裁掉 viewBox 留白）；`brand.css` 在 `main.tsx` 最后导入，把 `--dsw-radius-*` 令牌与滚动条 thumb 覆盖为 2px（六件 dsh 令牌 CSS 保持逐字不改），所有 `50%` 圆形指示器保留 `corner-shape: round`；`vite.config.ts` 的 `server.fs.allow` 仅放行 `web/` 与仓库 `assets/` 目录以支持 dev 下读取外部 asset。此组视觉覆盖是 2026-12-24 用户指定的 fr 自有偏差，登记在 `doc/prd.md` §19.2 条 55 / §23 决策 152，不属 dsh 令牌面。
- `src/transport/` —— mux 协议 + 恢复梯（500ms→10s 封顶，50–100% jitter）+ `$events` 唯一 generation 源；wire 层字段逐字对齐 dsh（命名约束豁免区）
- `tests/`：`transport|api|components` 走 vitest（`include: tests/**/*.test.ts`）；`e2e/` 走 Playwright（`workers:1` 单 worker，`trace: retain-on-failure`，每用例独立宿主；fixtures：host.ts 真 `fr --profile web` 启停 + shell.ts 首跑门 seed + observers.ts 失败地板 + api.ts 页内 `/api` 直呼）

## 已知坑（血债条款）

- **恒可见元素不是状态证据**：`#sendBtn` 在 hero 与会话态都渲染；等待面必须随目标状态翻转（pre-state gate），e2e 等待选择器选错 = 假绿（2026-12-02 审计判例：`#sendBtn`→`button.add`）
- **e2e 无失败地板 = 带病绿**：console error/pageerror/requestfailed/api 5xx+sentinel 四观察者在 fixtures/observers.ts，任何新 spec 必须经 shell fixture（自动获得地板）
- **FortuneSheet resize 反馈环**：documentpreview Excel 臂曾打爆 prod React 185（settle 窗+2px 阈值已修，勿拆）；Excel worker 加载必须 `?worker`（`?raw` 会把 TS 喂给 Worker = SyntaxError）
- **首跑门**：welcome notice + get-started 持久化 key 在 fixtures/shell.ts 的 init script 里 seed；探针/新 spec 不 seed 会被 inert 根卡住（假象：菜单「不打开」）
- **canary 纪律**：改 e2e harness 后先跑已知假断言证红再信绿（web-e2e-test 技能 v2）

## Phase 10.4 实验插件开关
- `PluginsMainPanel` 的「实验功能」区列出 fr 内置可选实验 bundle（当前 `session-auto-resume` / 会话自动恢复），读取 `pluginInventory/list` 的行启用态，点击经 `pluginManager/setPluginEnabled`（`src/api/plugins.ts` `pluginManagerSetPluginEnabled`）热启用/停用并由宿主 reconcile 立即生效；结果 `applied` 显示即时生效，其它结果展示 `nextStep`。组件测试在 `web/tests/components/shell-surfaces.test.ts`，API 测试 `web/tests/api/plugins.test.ts`，源码合约钉测 `crates/fr/tests/web_components_phase10.rs::the_web_components_contract_pins_the_experimental_bundle_store`。
