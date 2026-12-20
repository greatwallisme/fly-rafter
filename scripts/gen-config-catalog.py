#!/usr/bin/env python3
"""Generate the user-facing config catalog from the real composition schema.

PRD 21 (文档即生成物): the config-catalog equivalent is produced from the
composed assemblies (`fr dump-config-schema`) and verified in --check mode.
The dump needs the built host binary: run `cargo build --workspace` first
(the same prerequisite as the e2e suites).

The catalog merges the five shipped profiles so every plugin config row a
deployment can set is covered; a plugin whose schema is identical across
profiles renders once.

Usage:
    python3 scripts/gen-config-catalog.py
    python3 scripts/gen-config-catalog.py --check
Output:
    doc/catalog/config-catalog.md
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
OUT = REPO_ROOT / "doc" / "catalog" / "config-catalog.md"
PROFILES = ("headless", "tui", "acp", "sdk", "web")
DOC_REF = "doc/catalog/config-catalog.md"


def host_binary() -> str:
    explicit = os.environ.get("FR_BIN")
    if explicit:
        return explicit
    target = os.environ.get("CARGO_TARGET_DIR")
    base = Path(target) if target else REPO_ROOT / "target"
    if not base.is_absolute():
        base = REPO_ROOT / base
    return str(base / "debug" / "fr")


def dump(profile: str) -> dict:
    binary = host_binary()
    if not Path(binary).exists():
        raise SystemExit(
            f"gen-config-catalog: host binary not found at {binary}; "
            "run `cargo build --workspace` first"
        )
    home = tempfile.mkdtemp(prefix="fr-config-catalog-")
    try:
        env = dict(os.environ)
        env["FR_HOME"] = home
        result = subprocess.run(
            [binary, "dump-config-schema", "--profile", profile],
            capture_output=True,
            text=True,
            env=env,
            cwd=REPO_ROOT,
            check=False,
        )
        if result.returncode != 0:
            raise SystemExit(
                f"gen-config-catalog: dump-config-schema --profile {profile} "
                f"failed:\n{result.stderr}"
            )
        return json.loads(result.stdout)
    finally:
        shutil.rmtree(home, ignore_errors=True)


def object_properties(schema) -> tuple[dict, list]:
    """Collects the object-union properties and required set of one schema."""
    properties: dict = {}
    required: list = []

    def walk(node) -> None:
        if not isinstance(node, dict):
            return
        for key in ("anyOf", "oneOf", "allOf"):
            for branch in node.get(key, []):
                walk(branch)
        props = node.get("properties")
        if isinstance(props, dict):
            for name, prop in props.items():
                properties.setdefault(name, prop)
        for name in node.get("required", []):
            if name not in required:
                required.append(name)

    walk(schema)
    return properties, required


def type_text(schema) -> str:
    if not isinstance(schema, dict):
        return "any"
    if "$ref" in schema:
        target = str(schema["$ref"]).rsplit("/", 1)[-1]
        return "表达式（!!js）" if target == "loaderExpression" else target
    kind = schema.get("type")
    if isinstance(kind, list):
        return " 或 ".join(str(item) for item in kind)
    if kind:
        return str(kind)
    for key in ("anyOf", "oneOf"):
        if key in schema:
            variants = sorted({type_text(branch) for branch in schema[key]})
            return " 或 ".join(variants)
    if "enum" in schema:
        return "enum"
    if "additionalProperties" in schema:
        return "object"
    return "any"


def render_value(value) -> str:
    if value is None:
        return "null"
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float, str)):
        return cell(str(value))
    return cell(json.dumps(value, ensure_ascii=False))


def cell(text: str) -> str:
    return str(text).replace("|", "\\|").replace("\n", " ").strip()


def rows(schema, prefix: str = "", depth: int = 2) -> list[tuple]:
    properties, required = object_properties(schema)
    rendered = []
    for name, prop in properties.items():
        path = f"{prefix}.{name}" if prefix else name
        prop = prop if isinstance(prop, dict) else {}
        enum = prop.get("enum")
        default = render_value(prop["default"]) if "default" in prop else "—"
        rendered.append(
            (
                path,
                type_text(prop),
                "是" if name in required else "否",
                default,
                cell(", ".join(render_value(item) for item in enum)) if enum else "—",
                cell(prop.get("description", "")),
            )
        )
        if depth > 1:
            nested, _ = object_properties(prop)
            if nested:
                rendered.extend(rows(prop, path, depth - 1))
    return rendered


def collect_entries() -> dict:
    """Groups entries by plugin name across the shipped profiles."""
    collected: dict = {}
    for profile in PROFILES:
        document = dump(profile)
        definitions = document.get("$defs", {})
        entries = document.get("x-fr", {}).get("entries", [])
        for entry in entries:
            name = entry.get("name", "?")
            ref = str(entry.get("configRef", "")).rsplit("/", 1)[-1]
            schema = definitions.get(ref)
            slot = collected.setdefault(
                name,
                {"ids": [], "profiles": [], "statuses": [], "schema": None},
            )
            if entry.get("id") not in slot["ids"]:
                slot["ids"].append(entry.get("id"))
            if profile not in slot["profiles"]:
                slot["profiles"].append(profile)
            status = entry.get("status", "?")
            if status not in slot["statuses"]:
                slot["statuses"].append(status)
            if schema is not None and slot["schema"] is None:
                slot["schema"] = schema
    return collected


MCP_CLIENT_GUIDE = """## MCP 客户端接入（`fr-mcp`）

`fr-mcp` 是 MCP 客户端插件。shipped bundles 只预置资源中枢
`fr-mcp-resources`（见上），不预置任何 MCP server；静态接入时在
`fr.patch.yml` 顶层数组增加一条 `insert` 行。补丁层自底向上为：入口默认
bundle → profile bundle → `<profile>/fr.patch.yml` → 家目录
`<FR_HOME>/fr.patch.yml`（默认 `~/.fly-rafter/fr.patch.yml`，对所有 profile
生效）→ `--patch <path>`。

**当前实现限制**：`fr-config` 编译 loader 文档时按插件名 `name` 执行
「一插件一实例」收敛，同一装配树中多条 `name: fr-mcp` 行只有第一条启用的
行会进入 loader 建立连接；其余行只保留为装配行事实（`dump-config` /
`/plugins` 可见，不启动 server）。因此静态补丁当前只能配置一个 MCP server；
需要多个 server 时请用 ACP 的 `mcpServers` 数组（见「多个 server（ACP
动态挂载）」）。

### stdio 示例

```yaml
- insert:
    - id: mcp-demo
      name: fr-mcp
      config:
        transport: stdio
        server-name: demo
        command: /usr/bin/python3
        args:
          - /abs/path/to/mcp_server.py
        env:
          SOME_TOKEN: xxxxx
        cwd: /abs/path/to/workdir
        tool-call-timeout-ms: 60000
        fail-on-startup-error: false
        max-instruction-bytes: 32768
        reconnect:
          enabled: true
          initial-delay-ms: 500
          max-delay-ms: 30000
          max-attempts: 10
```

### Streamable HTTP 示例

```yaml
- insert:
    - id: mcp-remote
      name: fr-mcp
      config:
        transport: streamable-http
        server-name: remote
        url: https://example.com/mcp
        headers:
          Authorization: Bearer xxxxx
```

### `id`、`server-name` 与多个 server

- `id`：`fr.patch.yml` 装配行的身份标识，后续补丁层按 `id` 覆盖该行；
  当前它不是多实例键（见上方限制）。
- `server-name`：MCP server 的命名空间，必须匹配
  `[A-Za-z0-9_-]{1,32}` 且同一作用域内活跃实例唯一（重名激活失败：
  `mcp-client: serverName "X" is already in use by another mcp-client instance
  — pick a unique serverName in cordis.yml`）。它决定模型可见工具名
  `mcp__<server-name>__<raw>`、提示词 section `mcp:<server-name>`、资源
  请求的 `server` 参数与诊断前缀 `mcp-client(<server-name>)`。
- `name: fr-mcp`：插件工件名，不是 server 名。

不要用多个静态 `fr-mcp` 行来挂载多个 server：首条启用行之外的行不会建立
连接。多个 server 当前通过 ACP 动态声明实现（`fr-mcp-mount` 随 acp bundle
装配）。

#### 多个 server（ACP 动态挂载）

`fr acp` 在 `session/new` / `session/resume` 的 `mcpServers` 数组中可一次
声明多项（归一后名称须唯一），挂载按会话隔离（不同会话可挂同名 server），
`session/close` 自动卸载该会话的全部 server：

```json
{
  "cwd": "/abs/workspace",
  "mcpServers": [
    {
      "name": "fs",
      "command": "/usr/bin/node",
      "args": ["/opt/mcp/filesystem/index.js", "/tmp"],
      "env": [{ "name": "SOME_TOKEN", "value": "xxxxx" }]
    },
    {
      "name": "github",
      "type": "http",
      "url": "https://api.githubcopilot.com/mcp/",
      "headers": [{ "name": "Authorization", "value": "Bearer xxxxx" }]
    }
  ]
}
```

stdio 项为 `{name, command(绝对路径), args, env:[{name,value}]}`；
HTTP 项为 `{name, type:"http", url, headers:[{name,value}]}`。

### 配置键

| 键 | 类型 | 必填 | 默认 | 说明 |
|---|---|---|---|---|
| `transport` | string | 是 | — | `stdio` 或 `streamable-http` |
| `server-name` | string | 是 | — | 命名空间 `[A-Za-z0-9_-]{1,32}`，同一作用域内活跃实例唯一；模型工具公名为 `mcp__<server-name>__<raw>` |
| `command` | string | stdio 是 | — | 可执行文件（建议绝对路径） |
| `args` | array | stdio 否 | `[]` | 直接传给子进程的参数，不经 shell 插值 |
| `env` | object | stdio 否 | `{}` | 追加到净化父进程环境之上的子进程环境 |
| `cwd` | string | stdio 否 | — | 子进程工作目录；缺省继承 |
| `url` | string | http 是 | — | MCP 端点 URL |
| `headers` | object | http 否 | `{}` | 附加请求头 |
| `tool-call-timeout-ms` | number | 否 | `60000` | 单次工具/资源调用超时毫秒数 |
| `fail-on-startup-error` | boolean | 否 | `false` | 首次连接/同步失败是否令该行激活失败；`false` 时 stderr 诊断并自动重连 |
| `max-instruction-bytes` | integer | 否 | `32768` | 服务器指令最大字节数 |
| `reconnect.enabled` | boolean | 否 | `true` | 是否启用自动重连 |
| `reconnect.initial-delay-ms` | number | 否 | `500` | 首次重连延迟；逐次翻倍 |
| `reconnect.max-delay-ms` | number | 否 | `30000` | 退避上限，同时是重置预算的稳定窗 |
| `reconnect.max-attempts` | integer | 否 | `10` | 每次断连的连续尝试上限 |

配置键统一 kebab-case（camelCase 会被拒绝）；未知键、非法 server-name、
非法重连数值均在激活期拒绝并把原因写到 stderr。

### 验证与观察

- `fr dump-config --profile headless`（或 `--profile tui` 等）检查合并后的
  `mcp-*` 行；临时补丁可加 `--patch ./mcp.patch.yml`。注意多条
  `name: fr-mcp` 行在 dump 中都会出现，但当前只有第一条启用行进入 loader。
- TUI 输入 `/mcp` 只读列出当前会话可见的 active server；`/plugins` 列出
  当前 profile 的装配行。
- 工具以 `mcp__<server-name>__<raw>` 动态注册；任一 server 活跃时同时提供
  `list_mcp_resources` / `read_mcp_resource` / `list_mcp_resource_templates`。
- ACP 动态挂载的多个 server 各自独立维护连接、重连、超时与指令 section
  （`mcp:<server>`），工具按 `mcp__<server>__<raw>` 前缀隔离。"""


WEB_TOOLS_GUIDE = """### Web 搜索/抓取（`web`、`tool-web`、`web-*`）的 patch 配置

`web_search` / `web_fetch` 及全部 web provider 的配置都在 `fr-tools-builtin` 的
`tools-builtin` 装配行里（配置键统一 kebab-case，camelCase 会被 schema 拒绝）。
补丁层自底向上为：入口默认 bundle → profile bundle →
`<profile>/fr.patch.yml` → 家目录 `<FR_HOME>/fr.patch.yml`（默认
`~/.fly-rafter/fr.patch.yml`，对所有 profile 生效）→ `--patch <path>`。

**覆盖语义**：按 `id: tools-builtin` 覆盖时 `config` 整键替换、不深合并。
schema 要求 `allow-parallel-in-progress` 与 `sample-over-cap-glob-results`
两个键必填，覆盖行的 `config` 必须同时带上它们；未写的可选键回到 schema
默认值，而不是 bundle 值。例如不写 `web` 就没有 provider 钉选，未钉选时若
有多个可用 provider（都设置了对应 API key）执行会报
`WEB_PROVIDER_AMBIGUOUS`；不写 `tool-web.search-timeout-ms` 则回到 schema
默认 `30000` 而非 bundle 的 `60000`。因此覆盖该行时请保留下方示例里的
`web` / `tool-web` 组并按需修改。

shipped bundle 的默认组合（五个 profile 相同）：`web.search-provider:
deepseek-official`、`web.fetch-provider: http`、`tool-web.fetch: true`、
`tool-web.search-timeout-ms: 60000`；其余 `tool-web` 键取 schema 默认
（`search: true`、`search-max-results: 8`、`search-max-queries: 4`、
`fetch-timeout-ms: 30000`、`fetch-max-output-chars: 200000`）。

可选的 provider id：

| 能力 | provider id | 说明 | 凭证 |
|---|---|---|---|
| search | `deepseek-official` | DeepSeek Anthropic 兼容 `/messages`，携带 `web_search_20250305` server tool（一次辅助模型调用） | `web-search-deepseek.api-key-env`（缺省 `DEEPSEEK_API_KEY`）或 `api-key` |
| search | `deepseek-search-api` | DeepSeek Search API `/v1/tools/search`，不经过模型 | `web-deepseek-api.api-key-env`（缺省 `DEEPSEEK_API_KEY`）或 `api-key` |
| search | `exa` | Exa `/search` | `web-search-exa.api-key`，缺省回退环境变量 `EXA_API_KEY` |
| search | `perplexity` | Perplexity `/chat/completions` | `web-search-perplexity.api-key`，缺省回退环境变量 `PERPLEXITY_API_KEY` |
| fetch | `http` | 本地 HTTP 抓取（SSRF 校验 + HTML→markdown），限值取 `web-fetch-http.*` | 无需 |
| fetch | `deepseek-fetch-api` | DeepSeek Fetch API `/v1/tools/fetch` | 同 `web-deepseek-api` |

示例一：改用 DeepSeek Search API（不经辅助模型），fetch 保持本地 HTTP：

```yaml
- id: tools-builtin
  config:
    allow-parallel-in-progress: true
    sample-over-cap-glob-results: false
    web:
      search-provider: deepseek-search-api
      fetch-provider: http
    tool-web:
      search: true
      fetch: true
      search-max-results: 8
      search-max-queries: 4
      search-timeout-ms: 60000
      fetch-timeout-ms: 30000
      fetch-max-output-chars: 200000
    web-deepseek-api:
      api-key-env: DEEPSEEK_API_KEY
      base-url: https://api.deepseek.com/v1/tools
      count: 10
      send-original-question: true
```

示例二：改用 Exa 搜索（凭证经环境变量 `EXA_API_KEY` 提供，不写进配置文件）：

```yaml
- id: tools-builtin
  config:
    allow-parallel-in-progress: true
    sample-over-cap-glob-results: false
    web:
      search-provider: exa
      fetch-provider: http
    tool-web:
      fetch: true
      search-timeout-ms: 60000
    web-search-exa:
      base-url: https://api.exa.ai
      search-type: auto
      num-results: 5
      highlights-per-result: 1
```

`web-search-deepseek` 的其余可配键（`base-url`、`model`、`api-version`、
`max-tokens`、`max-uses`）、`web-fetch-http`（`max-response-bytes`、
`max-body-chars`、`timeout-ms`、`max-redirects`、`user-agent`）与
`web-search-perplexity`（`base-url`、`model`、`max-tokens`、
`search-recency`）同理写在 `tools-builtin` 的 `config` 下；`!!js` 表达式
（声明式子集）也可用于字符串/数字值。`tool-web` 的五个数值键都必须是
正整数（`tool-web: <camelName> must be a positive integer`，否则激活期
拒绝）；`search: false` / `fetch: false` 会同时移除对应工具与提示词
section。

用 `fr dump-config --profile headless --patch ./web.patch.yml` 可核对合并后的
`tools-builtin` 行是否带上你的配置。"""


WEBHOOK_GUIDE = """## Webhook（`fr-webhook` / `fr-webhook-github`）

`fr-webhook`（provide `webhookRuntime`，dsh `experimental/webhook` 1:1）与
`fr-webhook-github`（provide `webhook-github`，dsh `experimental/webhook-github`
1:1）把经签名认证的 GitHub 事件转为可选的新根会话。两行在五个 shipped bundle 中
默认休眠，必须在部署 patch 里 `insert` 后启用；补丁层自底向上与上文相同。

### patch 示例

```yaml
- insert:
    - id: webhook-runtime
      name: fr-webhook
    - id: webhook-github
      name: fr-webhook-github
      config:
        source: primary-github
        path: /github
        secret-env: FR_WEBHOOK_GITHUB_SECRET
        max-body-bytes: 1048576
```

`fr-webhook-github` 配置键全部必填（kebab-case）：

| 键 | 类型 | 必填 | 默认 | 说明 |
|---|---|---|---|---|
| `source` | string | 是 | — | 非空且无首尾空格的适配器实例名，随 delivery 传给规则 |
| `path` | string | 是 | — | 精确路由绝对 pathname（非 `/`、无尾斜杠/query/fragment） |
| `secret-env` | string | 是 | — | GitHub webhook secret 的 credential ref（`^[A-Za-z_][A-Za-z0-9_]*$`） |
| `max-body-bytes` | number | 是 | — | 原始请求体字节上限（正安全整数） |

secret 每次请求经 `credentials` 解析（轮换即时生效）；HTTP 契约：仅 POST
`application/json`（可带单个 `charset=utf-8`），要求 `x-hub-signature-256`
（精确 `sha256=<小写 hex>`，HMAC-SHA256 验原始 body）、`x-github-delivery`、
`x-github-event` 各恰一个非空值；签名通过后才解析 JSON 且必须为顶层对象；
成功分发答 `202` 空 body。状态映射：`400/401/405(+allow: POST)/413/415/503`
文案与 dsh 逐字；任何告警不包含 secret、签名或 payload。

### 规则插件契约（fr 结构差异）

fr 无进程内 JS 回调：规则由插件端点承载，规则插件在自己的 setup 中调用
`webhookRuntime#register`（`{id, kind, run:{service, method}}`）并
`host.watch("webhookRuntime", 3)`；worker 以 `{"delivery": <VerifiedWebhookDelivery>}`
调用 `run` 端点，reply 为 `null`（不创建）或 Session request
`{workspacePath, title, prompt, agentPreset, permissionPreset, model?}`。规则
owner 由 `caller_activation` 记录，宿主 teardown 以 release-by-owner 隐藏规则、
置取消标志并 drain 活跃调用；无跨 dylib `AbortSignal`，规则端点须及时返回。
`fr-webhook-github` 的路由注册延迟到 `web/api/attach`（listener id 1），
与 `fr-web` 的监听器绑定时机对齐；teardown 注销该精确路由。结构性偏差登记在
PRD 19.2 条 139。

### 验证与观察

- `fr dump-config --profile web --patch ./webhook.patch.yml` 确认两行进入合并配置；
  `fr --profile web --patch ./webhook.patch.yml` 启用后 `POST /github` 签名请求得
  `202`、坏签名得 `401`。
- `fr-webhook` 的 register/dispatch/release-by-owner 与 `fr-webhook-github` 的
  HTTP 契约单测覆盖运行时/适配器；两行无模型可见工具或提示词 section。"""

HOOKS_GUIDE = """## Hooks 桥（`fr-hooks-claude-code` / `fr-hooks-codex`）

`fr-hooks-claude-code`（provide `hooks-claude-code`，dsh `hooks-claude-code` 1:1）与
`fr-hooks-codex`（provide `hooks-codex`，dsh `hooks-codex` 1:1）把用户现有的
Claude Code / Codex `hooks.json` 命令钩子桥到 fr 的扩展点。两行在五个 shipped
bundle 中默认休眠，必须在部署 patch 里 `insert` 后启用；补丁层自底向上为：
入口默认 bundle → profile bundle → `<profile>/fr.patch.yml` → 家目录
`<FR_HOME>/fr.patch.yml`（默认 `~/.fly-rafter/fr.patch.yml`，对所有 profile
生效）→ `--patch <path>`。

### patch 示例

```yaml
- insert:
    - id: hooks-claude
      name: fr-hooks-claude-code
      config:
        config-path: /abs/path/to/claude-hooks.json
        plugin-root: /abs/path/to/plugin
        project-dir: /abs/path/to/project
        default-timeout-ms: 600000
        stderr-summary-max-chars: 500
    - id: hooks-codex
      name: fr-hooks-codex
      config:
        config-path: /abs/path/to/codex-hooks.json
        model: ""
        default-timeout-ms: 600000
        stderr-summary-max-chars: 500
```

`config-path` 在激活期读取一次（相对路径按进程启动 cwd 解析，建议绝对路径），
指向裸 `hooks.json` 事件表或带 `hooks` 键的 settings 文件；读失败/JSON
解析失败时插件 inactive（stderr 一条告警、不注册任何钩子，会话循环照常运行）。
配置键统一 kebab-case；未知键、camelCase 键与 schema 外类型在激活期拒绝。

### 配置键

Claude Code 行（`fr-hooks-claude-code`）：

| 键 | 类型 | 必填 | 默认 | 说明 |
|---|---|---|---|---|
| `config-path` | string | 是 | — | Claude Code hooks 配置路径 |
| `plugin-root` | string | 否 | — | 替换命令中的 `${CLAUDE_PLUGIN_ROOT}` |
| `project-dir` | string | 否 | — | 替换命令中的 `${CLAUDE_PROJECT_DIR}` 并导出同名环境变量；缺省用会话工作目录 |
| `default-timeout-ms` | number | 否 | `600000` | 钩子未设 `timeout` 时的默认超时（毫秒） |
| `stderr-summary-max-chars` | number | 否 | `500` | `hook/result` 持久化的 stderr 摘要上限（正整数字，运行期校验） |

Codex 行（`fr-hooks-codex`）：

| 键 | 类型 | 必填 | 默认 | 说明 |
|---|---|---|---|---|
| `config-path` | string | 是 | — | Codex hooks 配置路径 |
| `model` | string | 否 | `""` | 写入每个钩子 payload 的 `model` 字段 |
| `default-timeout-ms` | number | 否 | `600000` | 钩子未设 `timeout`/`timeoutSec` 时的默认超时（毫秒） |
| `stderr-summary-max-chars` | number | 否 | `500` | `hook/result` 持久化的 stderr 摘要上限（正整数字，运行期校验） |

### hooks.json 事件与脚本示例

只运行 `type: "command"` 的钩子（`type` 省略视为 command）；其他类型告警跳过。
钩子进程的 stdin 是 JSON payload，stdout 在 exit 0 时可按协议返回 JSON
（顶层 `continue`/`stopReason`/`systemMessage`/`decision`，或
`hookSpecificOutput.hookEventName` + `permissionDecision`/`permissionDecisionReason`/
`additionalContext`/`updatedInput`）；exit 2 表示 block/deny，trimmed stderr
作为 reason；其他退出码为不阻塞的错误。

Claude Code 支持事件：`SessionStart`、`UserPromptSubmit`、`PreToolUse`、
`PostToolUse`、`Stop`、`SubagentStart`、`SubagentStop`（`UserPromptSubmit`/`Stop`
丢弃 matcher；其余按 tool name/source 等匹配）。示例：

```json
{
  "hooks": {
    "SessionStart": [
      { "matcher": "startup", "hooks": [{ "type": "command", "command": "/abs/session-start.sh" }] }
    ],
    "PreToolUse": [
      { "matcher": "bash", "hooks": [{ "type": "command", "command": "/abs/pre-tool.sh", "timeout": 30 }] }
    ]
  }
}
```

Codex 支持事件（五事件子集）：`PreToolUse`、`PostToolUse`、`SessionStart`、
`UserPromptSubmit`、`Stop`；只运行同步命令钩子（`async: true` 告警跳过），
`timeout` 或 `timeoutSec` 均可（单位秒），stdin 无尾换行。示例：

```json
{
  "hooks": {
    "Stop": [
      { "hooks": [{ "type": "command", "command": "/abs/stop.sh" }] }
    ]
  }
}
```

### 行为要点

- SessionStart 的 `additionalContext` 暂存并在首个 `agent/pre-step` 前置到 claimed 批次；UserPromptSubmit 的 `additionalContext` 追加到后续批次；注入消息 `source.kind` 为 `hooks-claude-code` / `hooks-codex`。
- PreToolUse deny 阻断工具（reason 缺省 `blocked by PreToolUse hook`），ask 仅 Claude 生效；PostToolUse deny 以 block 反馈回注且 context 置顶；UserPromptSubmit deny 在模型调用前结束 turn（`blocked`）；Stop deny 以 steer 注入 `reason` 或 `continue: blocked by Stop hook` 触发续步。
- `hook/invoked` / `hook/result` 成对写入会话日志（仅在 session 与 turn 齐备时；SessionStart/Subagent 点无 turn 不落盘），`handlerId` 关联同一对。
- `updatedInput` 与 `systemMessage` 目前解析但仅告警不生效；`continue: false` 记录为 `stop` 而不中断运行（dsh 同为 TODO）。
- 钩子命令经 `shell` 服务以 unowned transient job 运行（不写 owner session 的 job 事件）；取消走 `jobs kill` + 5s 收口宽限，默认超时 600000ms。
- 结构性偏差（tools pre/post-execute 回调端点、`agent/created` / `agent/turn-stopping` 串行内核事件、fancy-regex、shell-job 取消载体等）登记在 PRD 19.2 条 138。

### 验证与观察

- `fr dump-config --profile headless --patch ./hooks.patch.yml` 确认两行进入合并配置；`fr --patch ./hooks.patch.yml --profile headless "<task>"` 启动启用桥的真实会话。
- 配置/激活告警带 `fr-hooks-claude-code:` / `fr-hooks-codex:` 前缀写到 stderr；会话日志可查 `hook/invoked` / `hook/result` 事件。
- hooks 桥不注册模型可见工具，因此 [tool catalog](tool-catalog.md) 不含 hooks 条目。"""


def render(entries: dict) -> str:
    lines = [
        "# Fly Rafter Config Catalog",
        "",
        f"> Generated by `scripts/gen-config-catalog.py` from `fr dump-config-schema` "
        f"over profiles {', '.join(f'`{p}`' for p in PROFILES)}. DO NOT EDIT.",
        ">",
        "> The deployment-axis reference: every `config:` key a composed plugin row "
        "accepts. The model-facing parameter surface is the "
        "[tool catalog](tool-catalog.md).",
        ">",
        "> Dormant plugin rows (`lsp-stdio`, `worktree`, `tool-worktree`, "
        "`hooks-claude-code`, `hooks-codex`, `webhook`, `webhook-github`) are not "
        "composed by the shipped bundles; a deployment patch enables them "
        "(PRD 19.2 条 55/134/138/139). The TUI entry's `tui-presets` development "
        "layer (PRD 19.2 entry 146) composes `lsp-stdio`, `worktree`, "
        "`tool-worktree`, and the env-gated hooks rows on TUI; the webhook rows "
        "stay dormant everywhere.",
        ">",
        "> The MCP client row (`fr-mcp`) is likewise user-inserted rather than composed "
        "(static single-instance today; multiple servers via ACP `mcpServers`); see "
        "「MCP 客户端接入」 at the end of this document.",
        ">",
        "> The web tool groups (`web`, `tool-web`, `web-*`) under `fr-tools-builtin` "
        "carry a patch-configuration guide inside that section.",
        ">",
        "> The hooks rows (`fr-hooks-claude-code`, `fr-hooks-codex`) carry "
        "a patch-configuration guide at the end of this document; the webhook "
        "rows (`fr-webhook`, `fr-webhook-github`) carry theirs beside it.",
        "",
        f"Plugins: {len(entries)}.",
        "",
    ]
    for name in sorted(entries):
        slot = entries[name]
        ids = ", ".join(f"`{item}`" for item in slot["ids"])
        profiles = ", ".join(f"`{p}`" for p in slot["profiles"])
        lines.append(f"## `{name}`")
        lines.append("")
        lines.append(f"- 配置行 id：{ids}")
        lines.append(f"- 出现于 profile：{profiles}")
        lines.append(f"- dump 状态：{', '.join(f'`{s}`' for s in slot['statuses'])}")
        lines.append("")
        if slot["schema"] is None:
            lines.append("该行没有 fr-schema 声明（插件按自有契约读取 config）。")
            lines.append("")
            continue
        table = rows(slot["schema"])
        if not table:
            if all(status != "schema" for status in slot["statuses"]):
                lines.append("该行没有 fr-schema 声明（插件按自有契约读取 config）。")
            else:
                lines.append("该行的 schema 无顶层属性。")
            lines.append("")
            continue
        lines.append("| 键 | 类型 | 必填 | 默认 | 枚举 | 说明 |")
        lines.append("|---|---|---|---|---|---|")
        for path, kind, required, default, enum, description in table:
            lines.append(
                f"| `{path}` | {kind} | {required} | {default} | {enum} | {description} |"
            )
        lines.append("")
        if name == "fr-tools-builtin":
            lines.append(WEB_TOOLS_GUIDE)
            lines.append("")
    return (
        "\n".join(lines).rstrip()
        + "\n\n"
        + MCP_CLIENT_GUIDE
        + "\n\n"
        + HOOKS_GUIDE
        + "\n\n"
        + WEBHOOK_GUIDE
        + "\n"
    )


def main() -> int:
    check = "--check" in sys.argv[1:]
    rendered = render(collect_entries())
    if check:
        current = OUT.read_text(encoding="utf-8") if OUT.exists() else ""
        if current != rendered:
            import difflib

            diff = list(
                difflib.unified_diff(
                    current.splitlines(),
                    rendered.splitlines(),
                    fromfile=str(DOC_REF),
                    tofile="regenerated",
                    lineterm="",
                )
            )
            sys.stdout.write("\n".join(diff[:60]) + "\n")
            sys.stderr.write(
                f"gen-config-catalog --check: {DOC_REF} drifted; "
                "rerun `python3 scripts/gen-config-catalog.py`\n"
            )
            return 1
        return 0
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(rendered, encoding="utf-8")
    sys.stdout.write(f"wrote {DOC_REF} ({len(rendered.splitlines())} lines)\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
