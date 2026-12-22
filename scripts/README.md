# scripts/ 索引

本目录按职责分组；每个脚本都必须有真实调用方。新增脚本前先确认调用方，不要把一次性探针或历史补丁脚本留在这里。

## checks/ — 质量门与检查

- `check.sh` — 全量质量门（build 前置 + Rust 四关 + 结构 ratchet + 知识三门）。
- `check-web.sh` — Web 前端门（npm ci + typecheck + vitest + build）；`--e2e` 追加 Playwright 浏览器 e2e。
- `check-size.py` — 文件大小、目录结构、环境/文件/锁访问 ratchet。
- `check-deps.py` — 重复依赖基线与 `fr-wire` 依赖白名单。
- `check_unwraps.py` — unwrap/expect/panic 逐文件 ratchet。
- `check-doc-links.py` — Markdown 中本地 `doc/...` 引用死链检查（`.planning/` 历史日志除外）。

## source/ — dsh 源同步与生成物校验

`sync-from-dsh.py <command> [--check]`：

- `prompts` / `compaction-prompts` / `title-prompt` / `headless-help`
- `session-texts`
- `tool-catalog` / `config-catalog`
- `golden-session` / `time-context-zones`

## specs/ — 需求/合约维护

`spec-tools.py <command>`：

- `import-drift` — requirements intake 生成漂移检查/落盘
- `draft-specs-drift` — draft-specs 再生漂移检查/落盘
- `refine-drafts` — 精化生成的 spec 草稿
- `bind-config` / `bind-prompt` / `bind-session` / `bind-tui` — 将 spec 场景绑定到测试选择器

## e2e/ — 真实装配冒烟与夹具

- `tui-smoke.sh` — 审批、提问、流式、恢复会话、命令面、退出恢复
- `tui-preset-tools-smoke.sh` — preset 名册与各 preset 真实工具集
- `tui-skill-smoke.sh` — `/` skill 发现、过滤与注入
- `tui-terminal-smoke.sh` — `/terminal` 页面与 PTY 输入输出
- `scripted-services.py` — 脚本化外部服务夹具：`tui-smoke` / `tui-preset-tools` / `tui-skill` / `lsp`

## build/ — 构建与部署

- `deploy-fr.sh` — 构建并安装 musl/gnu 全套件
- `musl-linker.sh` — musl target 发布构建链接器包装
