# 环境事实收口清单（2026-12-20，M5）

## 约定

- 进程环境快照只在入口 crate `fr` 启动期采集一次：
  `fr_config::process::install_process_snapshot()`（`crates/fr/src/main.rs` 首行）。
- `fr-config` 保留自身启动期/配置解析所需的直接读取（`env.rs` 的 `FR_HOME` 解析等）。
- **所有插件/rlib 不再直接调用 `std::env::var` / `var_os` / `vars`**；统一经
  `fr_config::process::{var, var_os, vars}` 读取启动期快照。单元测试未安装快照时
  回退到实时进程环境，保持 fixture 行为。
- 收口范围：50 个 `.rs` 文件、83 处生产读取点（`env::var*`/`vars()`），
  另包含 `HOME`/`PATH`/`TERM` 等 OS 环境读取；测试代码同步替换，
  验证命令：`rg 'std::env::var' crates --glob '!fr/**' --glob '!fr-config/**'`
  （仅剩测试夹具的显式进程启动参数，不存在生产读取）。

## 生产 `FR_*` 环境变量

| 变量 | 主要读取方（收口后经 `fr_config::process`） | 语义 / 注入边界 |
| --- | --- | --- |
| `FR_HOME` | `fr-config`（`resolve_home`）、`fr-attachment`、`fr-credentials-local`、`fr-llm-deepseek`、`fr-session`、`fr-settings`、`fr-storage`、`fr-system-prompt`、`fr-tools-builtin` | Fly Rafter 数据根；入口启动快照注入 |
| `FR_HOME_DIR_NAME` | `fr-config` | 默认 `.fly-rafter` 目录名（常量） |
| `FR_PROFILE` | `fr` 装配、`fr-agent-preset`、`fr-plugin-inventory`、`fr-settings`、`fr-tools-builtin` | 当前 profile 名；入口/配置注入 |
| `FR_PROFILE_DIR` | `fr` 装配、`fr-tools-builtin/shell_env` | 当前 profile 目录 |
| `FR_PERMISSION_MODE` | `fr-approval`、`fr-permission-presets`、`fr-sandbox` | 默认权限/沙箱模式（无配置行时） |
| `FR_PLUGIN_PATH` | `fr` 装配、`fr-agent-loop/realm_parent` | 插件搜索路径 |
| `FR_SESSIONS_ROOT` | `fr-session` | 会话根覆盖（优先于 `FR_HOME/sessions`） |
| `FR_STORAGE_ROOT` | `fr-storage` | 存储域根覆盖 |
| `FR_WEB_DIST` | `fr-web/plugin_shell`、`fr-web/static_files` | Web 静态资源目录覆盖 |
| `FR_WEB_URL` | `fr-web-connection`（模型环境贡献者注册）、`fr-web-connection` 读回 | 对外 Web URL（由 fr-web-connection 注册/读取） |
| `FR_WEB_SEARCH_PROVIDER` | `fr-tools-builtin/web_seam` | Web 搜索 provider 选择 |
| `FR_WEB_FETCH_PROVIDER` | `fr-tools-builtin/web_seam` | Web fetch provider 选择 |
| `FR_RIPGREP` | `fr-tools-builtin/search_core` | ripgrep 可执行文件覆盖 |
| `FR_AGENTS_HOME` | `fr-system-prompt/instructions/config`、`fr-tools-builtin/skill_filesystem` | 指令/技能根覆盖 |
| `FR_BUNDLED_SKILL_DIR` | `fr-tools-builtin/skill_filesystem` | 内置技能目录覆盖 |
| `FR_SHELL` / `FR_SESSION_ID` / `FR_PTY_SESSION_ID` | `fr-shell/terminal_bash`、`fr-tools-builtin/shell_env`、`fr-wire/services/session` | shell 环境合成/会话标识传递 |
| `FR_TUI_RENDER_FD` / `FR_TUI_DIAGNOSTICS_LOG` | `fr` tui_redirect、`fr-tui/diagnostics` | TUI 渲染 FD / 诊断日志桥 |
| `FR_SUBPROCESS_CONTROL` | `fr-sandbox`（Windows ACL runner/helper） | 沙箱子进程控制通道模式 |
| `FR_DSH_SOURCE` | `fr-compaction`/`fr-subagent`/`fr-system-prompt`/`fr-tools-builtin` 的 `verify` 提取门 | 离线提取验证（测试门禁依赖） |
| `FR_LOG` | `fr-logging`（入口 crate） | 日志级别覆盖 |
| `FR_HOME_GATE` / `FR_E2E_SCRUB` / `FR_*__` 握手与测试前缀 | 测试/夹具专用 | 不进入运行时合同；仅测试环境构造 |

## 验证

```bash
rg 'std::env::var' crates --glob '!fr/**' --glob '!fr-config/**' || true
cargo test -p fr-config process
FR_DSH_SOURCE="$HOME/project/reference/cordis/deepseek-harness" ./scripts/check.sh
```
