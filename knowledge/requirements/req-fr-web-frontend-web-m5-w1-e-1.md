---
kind: requirement
id: REQ-FR-WEB-FRONTEND
title: "Web 前端工程（M5 W1-e-1 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, frontend, build]
---

## Problem

M5 Web 入口需要一个真实可构建的前端工程（附录 v3 §10、W1-e-1）：`web/`（workspace 顶层）React 18 + Vite 6 + TypeScript，产物 `web/dist`，生产入口由 `FR_WEB_DIST` 指向 dist 供 fr-web 静态面服务（W1-a 已实现 `DistConfig::from_index`）。组件真源=静态样本页 `doc/appendix-web-sample/`（2026-11-22 裁决③：DOM/令牌/几何逐值转写，样本不得引入 dsh 没有的交互语义，实现不得偏离样本几何与令牌——几何/令牌对齐由每片 code-review 人工对照，2026-11-24 用户裁决）。构建走独立 `scripts/check-web.sh`（node/pnpm 是 web 门禁的显式前置，不进 Rust check.sh、不成全仓硬依赖——2026-11-24 用户裁决维持）。版本基底与配置形状逐字取自 dsh `apps/web`（检出 687f282e：vite ^6.4.3、vitest ^4.1.11、typescript ^^6.0.3、react ^18.2.0、@vitejs/plugin-react ^4.7.0、`base:'./'`、`target:'es2022'`、`dedupe:['react','react-dom']`）。样本页五件令牌 CSS（tokens/dsh-base/dsh-elevation-font/dsh-scrollbar/dsh-corner-shape/dsh-focus）逐字复制进工程。

## Requirements

- [REQ-FR-WEB-FRONTEND-1] 工程形态 MUST（附录 §10；dsh apps/web）：`web/` 为 npm 单工程（`package.json` `type:module`、scripts `build=vite build`/`test=vitest run`/`typecheck=tsc --noEmit`），devDependencies 含 react ^18.2.0、react-dom ^18.2.0、@vitejs/plugin-react ^4.7.0、vite ^6.4.3、vitest ^4.1.11、typescript ^6.0.3；`vite.config.ts` `base:'./'`（相对资产 URL，fr-web 静态面按原样服务）、`build.target:'es2022'`、`resolve.dedupe:['react','react-dom']`；`index.html` 结构对齐 dsh 形状（`<div id="root">` + `/src/main.ts` module 入口），标题为 Fly Rafter。
- [REQ-FR-WEB-FRONTEND-2] 样本真源落位 MUST（附录 §10；裁决③）：`doc/appendix-web-sample/` 的 tokens.css/dsh-base.css/dsh-elevation-font.css/dsh-scrollbar.css/dsh-corner-shape.css/dsh-focus.css 六件逐字复制到 `web/src/styles/`；theme.css（壳层装配）与样本一致地装配令牌；`web/src/main.ts` 挂载 `#root`（对齐 dsh apps/web/src/main.ts 的入口形状，fr 侧无 desktop boot 臂——SRC dev-fallback/desktop 死臂不移植）。
- [REQ-FR-WEB-FRONTEND-3] 独立构建门 MUST（附录 §10；2026-11-24 用户裁决）：`scripts/check-web.sh` 在 `web/` 依次跑 `npm install --no-audit --no-fund`（幂等）、`npm run typecheck`（tsc --noEmit 零错误）、`npm run test`（vitest run 零失败）、`npm run build`（vite build 零警告产出 `web/dist/index.html`）；脚本缺席 node/npm 时给出明确安装指引并以非零退出（不在 Rust check.sh 中调用）；`.gitignore` 增 `web/node_modules/` 与 `web/dist/`。
- [REQ-FR-WEB-FRONTEND-4] FR_WEB_DIST 前置对接 MUST（附录 §10；fr-web W1-a 既有）：`FR_WEB_DIST` 指向 `web/dist` 时静态面服务 index 与资产（index 过认证、其余资产公开——既有钉测面不回退）；`cargo test -p fr-web` 全绿不受 web/ 引入影响（四关保持纯 Rust，node 永不进 cargo test——2026-11-24 用户裁决）。

## Scenarios

Rule: REQ-FR-WEB-FRONTEND-1 — 工程形态与版本基底

场景: npm 门四步全绿
  假设 web/ 工程就绪且 node/npm 可用
  当 scripts/check-web.sh 运行
  那么 typecheck 零错误、vitest 零失败、vite build 产出 dist/index.html，任一步失败脚本以非零退出

场景: 版本与配置逐字对齐 dsh
  假设 dsh apps/web/package.json 与 vite.config.ts（检出 687f282e）
  当 对照 web/package.json 与 web/vite.config.ts
  那么 vite/vitest/typescript/react/plugin-react 主版本与 dsh 一致；base='.'/target='es2022'/dedupe 三项配置同形

Rule: REQ-FR-WEB-FRONTEND-2 — 样本令牌真源

场景: 六件令牌 CSS 逐字
  假设 doc/appendix-web-sample/ 六件令牌 CSS 为真源
  当 与 web/src/styles/ 对应文件比对
  那么 字节一致（diff 为空）；theme.css 壳层职责与样本一致

场景: 入口挂载形状
  假设 index.html 含 `<div id="root">`
  当 main.ts 执行
  那么 React 根挂载到 #root，样本页令牌样式随入口导入生效

Rule: REQ-FR-WEB-FRONTEND-3 — 独立门边界

场景: 缺 node 时明确拒绝
  假设 PATH 无 node 或 npm
  当 scripts/check-web.sh 运行
  那么 打印安装指引并以非零退出，不产生半成品 dist

场景: 四关不依赖 node
  假设 环境 PATH 无 node
  当 cargo test -p fr-web 与全量四关运行
  那么 全绿（web 门不折进 Rust 四关；fr-web 静态面钉测不读 web/）

Rule: REQ-FR-WEB-FRONTEND-4 — FR_WEB_DIST 对接

场景: dist 被静态面服务
  假设 FR_WEB_DIST=web/dist 且 listener 已绑端口
  当 GET /（过认证）与 GET /assets/<chunk>.js
  那么 index 返回 200 且含 base href 与注入行；资产按 MIME 白名单返回

## Dependencies

- REQ-FR-WEB-ASSEMBLY
- REQ-FR-WEB

## Source Trace

- doc/appendix-web-v3.md#10: 前端工程、样本真源、传输客户端、check-web.sh 独立门
- doc/appendix-web-sample/: 组件真源（裁决③⑦）；README 六件令牌 CSS 逐字副本清单
- dsh 检出 687f282e: apps/web/package.json、apps/web/vite.config.ts、apps/web/index.html、apps/web/src/main.ts
- 2026-11-24 用户裁决: 前端合约验证面不建桥（spec 绑 Rust 面，TS 逻辑由 check-web.sh 承担）；几何/令牌对齐由 code-review 人工对照
- confidence: high（工程三件逐字基底；门禁形状=既有 check.sh 判例的 web 侧镜像）

## Open Questions

None.
