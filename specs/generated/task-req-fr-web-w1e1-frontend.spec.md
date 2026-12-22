spec: task
name: "M5 W1-e-1 Web 前端工程（web/ 脚手架 + 独立构建门）"
tags: [requirements, web, frontend, build, w1e1]
satisfies: [REQ-FR-WEB-FRONTEND]
---

## Intent

M5 Web 入口 W1-e-1（附录 v3 §10）：建 `web/` 前端工程（React 18 + Vite 6 + TypeScript，版本与配置形状逐字取自 dsh `apps/web` 检出 687f282e），六件令牌 CSS 落位并保持与真机 dsh 令牌面一致（现行真源=`doc/dsh-web-reference/`；原静态样本页已删除），`scripts/check-web.sh` 独立构建门（install/typecheck/vitest/build 四步），`.gitignore` 排除 node_modules 与 dist。2026-11-24 用户裁决：前端合约验证面绑 `Rust` 面（`agent-spec` TestVerifier 是 `cargo test`-only，TS 逻辑由 web 门承担）；几何/令牌对齐由每片 `code-review` 人工对照。

## Constraints

- `agent-spec` TestVerifier 只绑 `cargo test` 可执行的钉测（`crates/fr/tests/web_frontend_contract.rs`），TS 行为测试不进 lifecycle
- 四关（`Rust`）永不调用 web 门、永不依赖 node（`scripts/check.sh` 不得出现 check-web）
- 六件令牌 CSS（tokens/dsh-base/dsh-elevation-font/dsh-scrollbar/dsh-corner-shape/dsh-focus）落位 `web/src/styles/` 并保持与真机 dsh 令牌面一致（现行真源=`doc/dsh-web-reference/`）
- 版本基底逐字：react ^18.2.0、react-dom ^18.2.0、vite ^6.4.3、vitest ^4.1.11、typescript ^6.0.3、@vitejs/plugin-react ^4.7.0、@types/node ^22.20.5
- vite 配置三同形：`base:'./'`、`build.target:'es2022'`、`resolve.dedupe:['react','react-dom']`
- web 门缺 node/npm 时打印安装指引非零退出，不产半成品 dist

## Decisions

- `web/` 为 npm 单工程（`type:module`；scripts build=vite build / test=vitest run / typecheck=tsc --noEmit），不是 pnpm monorepo——fr 无 dsh 的 client-* 包族，结构按单工程重造、行为对齐
- 入口 `web/src/main.tsx`（`React` 18 createRoot 挂 `#root`）+ `App.tsx` 壳；dsh 的 desktop-boot 臂、SRC dev-fallback、preview worker 不移植（附录 §14 死臂清单）
- web 门 = `scripts/check-web.sh`（四步 + dist/index.html 存在断言），独立于 `scripts/check.sh`
- `Rust` 侧合同钉测落 `crates/fr/tests/web_frontend_contract.rs`（7 探点，读仓库文件不调 node——nodeless 四关仍绿）
- devDeps 版本由 dsh `apps/web` 实测基底取值；@types/react ^18.3.12 / @types/react-dom ^18.3.1 为 React 18 类型配套

## Boundaries

### Allowed Changes
- web/**
- scripts/check-web.sh
- crates/fr/tests/web_frontend_contract.rs
- .gitignore
- doc/requirements-intake.md
- knowledge/requirements/req-fr-web-frontend-web-m5-w1-e-1.md
- knowledge/requirements/req-fr-web-transport-web-m5-w1-e-2.md
- knowledge/requirements/req-fr-web-components-web-m5-w1-e-3.md
- knowledge/requirements/req-fr-web-web-m5-httpd-rpc.md
- specs/generated/task-req-fr-web-w1e1-frontend.spec.md

### Forbidden
- 不得在 `scripts/check.sh` 中调用 web 门或任何 node/npm 命令
- 不得改动六件令牌 CSS 的任何字节（逐字真源）
- 不得在 `cargo test` 路径上引入 node 依赖（web_frontend_contract 探点只读文件）
- 不得把 desktop-boot/SRC dev-fallback/preview worker 死臂移植进 `web/`

## Completion Criteria

Rule: sample-source — 样本令牌真源

场景: 七件样式表字节一致
  Test:
    Package: fr
    Filter: every_copied_stylesheet_is_a_byte_for_byte_sample_copy
  假设 doc/dsh-web-reference/ 真机 dsh 令牌面为真源
  当 与 web/src/styles/ 对应文件比对
  那么 全部字节一致

场景: 入口导入全部令牌并挂载 root
  Test:
    Package: fr
    Filter: the_entry_imports_every_token_sheet_and_mounts_the_root
  假设 web/src/main.tsx 与 web/index.html 就位
  当 检查入口
  那么 main.tsx 含 createRoot 挂 #root 且按序导入全部样式表；index.html 含 root 容器与 module 入口

Rule: dsh-baseline — 版本基底与 vite 形状

场景: package.json 基底与门脚本
  Test:
    Package: fr
    Filter: package_json_carries_the_dsh_version_baseline_and_gate_scripts
  假设 web/package.json 就位
  当 解析断言
  那么 type=module、三脚本形状精确、九个 devDeps 版本逐字等于 dsh 基底（含 @types/node、@types/react、@types/react-dom）

场景: vite 配置三同形
  Test:
    Package: fr
    Filter: vite_config_carries_the_relative_base_and_es2022_target
  假设 web/vite.config.ts 就位
  当 检查
  那么 base='.'/target='es2022'/dedupe=['react','react-dom'] 三项同形

Rule: web-gate — 独立构建门

场景: 门脚本四步与 Rust 门隔离
  Test:
    Package: fr
    Filter: the_web_gate_script_runs_the_four_steps_without_touching_check_sh
  假设 scripts/check-web.sh 与 scripts/check.sh 就位
  当 检查
  那么 web 门含 npm ci/typecheck/test/build 四步、rm -rf dist 与 dist/index.html 断言；check.sh 不含 npm/npx/node/pnpm 任何调用形状

场景: gitignore 卫生
  Test:
    Package: fr
    Filter: gitignore_excludes_web_node_modules_and_dist
  假设 .gitignore 就位
  当 检查
  那么 含 web/node_modules/ 与 web/dist/ 两行

场景: 探点不依赖 node
  Test:
    Package: fr
    Filter: the_contract_probes_never_shell_out
  假设 nodeless 环境
  当 cargo test -p fr --test web_frontend_contract
  那么 全绿（探点源码无进程派生形状，只读文件）

Rule: web-gate-live — 门实跑（check-web.sh 回执，lifecycle 外部证据）

场景: web 门四步全绿
  Test:
    Package: fr
    Filter: the_web_gate_script_runs_the_four_steps_without_touching_check_sh
  替身: 门脚本自身（./scripts/check-web.sh 本地实跑回执进提交说明）
  假设 node/npm 可用
  当 ./scripts/check-web.sh 运行
  那么 npm ci 幂等、typecheck 零错误、vitest 3/3、vite build 产新 dist/index.html，退出码 0
