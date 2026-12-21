# scripts/ 索引

本目录只保留有明确调用方（门禁、测试、文档或生成器链）的脚本。
新增脚本前先确认调用方；一次性历史探针/补救脚本不要留在这里。

## 门禁（check.sh / CI / doc/develop.md）

- `check.sh` — 全量质量门（构建前置 + Rust 四关 + 知识三门）。
- `check-web.sh` — Web 前端门（npm ci + typecheck + vitest + build）。
- `check-web-e2e.sh` — Playwright 浏览器 e2e 门。
- `check-size.py` / `check-deps.py` / `audit-unwraps.py` / `debt-report.py` — 结构、依赖、unwrap、债务 ratchet。
- `musl-linker.sh` — musl target 发布构建链接器包装。

## 需求/合约真源生成与漂移校验

- `extract-prompts` / `extract-compaction-prompts` / `extract-title-prompt`
- `extract-headless-help.py` / `extract-session-texts.py`
- `generate-tool-catalog.py` / `gen-config-catalog.py` / `gen-golden-session.py`
- `generate-time-context-zones.py`
- `check-import-drift.py` / `check-draft-specs-drift.py` / `refine-drafts.py`
- `bind-config-tests.py` / `bind-prompt-tests.py` / `bind-session-tests.py` / `bind-tui-tests.py`

## 真实装配 / 协议冒烟与测试夹具

- `tui-smoke.sh` / `tui-smoke-server.py`
- `tui-preset-smoke.sh`
- `tui-preset-tools-smoke.sh` / `tui-preset-tools-server.py`
- `tui-skill-smoke.sh` / `tui-skill-smoke-server.py`
- `tui-terminal-smoke.sh`
- `lsp-fixture-server.py`

## 项目接线审计（手动工具，不进 check.sh）

- `check-wiring.py` — tree-sitter Rust AST 扫描插件 descriptor
  `provide`/`inject` 与 `require`/`grant`，校验 D31 runtime grant；
  soft-optional require 需在调用点带
  `// plugin-wiring-waiver: soft-optional - <reason>`。
  运行：
  ```bash
  uv run scripts/check-wiring.py --root .
  ```
  依赖声明在脚本内联 PEP 723 头中，不依赖仓库 Python 环境。
