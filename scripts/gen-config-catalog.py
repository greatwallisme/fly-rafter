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

`fr-mcp` 是每服务器一行的 MCP 客户端插件。shipped bundles 只预置资源中枢
`fr-mcp-resources`（见上），不预置任何 MCP server；每接入一个 server，在
`fr.patch.yml` 顶层数组增加一条 `insert` 行。补丁层自底向上为：入口默认
bundle → profile bundle → `<profile>/fr.patch.yml` → 家目录
`<FR_HOME>/fr.patch.yml`（默认 `~/.fly-rafter/fr.patch.yml`，对所有 profile
生效）→ `--patch <path>`。多行 `fr-mcp` 共享同一 cdylib 工件，每行一个
server 实例。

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

### 多个 server

多个 MCP server 就是多条 `fr-mcp` 行：既可放在同一个 `insert` 列表，
也可写成多个 `- insert:` 条目；行 `id` 必须互不相同，`server-name` 在所有
活跃行间必须唯一（重名激活失败：`mcp-client: serverName "X" is already in
use by another mcp-client instance — pick a unique serverName in cordis.yml`）。
两种 transport 可以混用：

```yaml
- insert:
    - id: mcp-filesystem
      name: fr-mcp
      config:
        transport: stdio
        server-name: fs
        command: /usr/bin/node
        args:
          - /opt/mcp/filesystem/index.js
          - /tmp
    - id: mcp-github
      name: fr-mcp
      config:
        transport: streamable-http
        server-name: github
        url: https://api.githubcopilot.com/mcp/
        headers:
          Authorization: Bearer xxxxx
    - id: mcp-memory
      name: fr-mcp
      config:
        transport: stdio
        server-name: memory
        command: /usr/bin/python3
        args:
          - /opt/mcp/memory/server.py
```

每个 server 独立维护连接、重连、超时与指令 section（`mcp:<server>`）；工具
按 `mcp__<server>__<raw>` 前缀隔离，不同 server 的同名 raw tool 不冲突。
`fr dump-config` 应列出全部 `mcp-*` 行，TUI `/mcp` 列出全部 active server 名。

### 配置键

| 键 | 类型 | 必填 | 默认 | 说明 |
|---|---|---|---|---|
| `transport` | string | 是 | — | `stdio` 或 `streamable-http` |
| `server-name` | string | 是 | — | 命名空间 `[A-Za-z0-9_-]{1,32}`，活跃实例间唯一；模型工具公名为 `mcp__<server-name>__<raw>` |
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
  `mcp-*` 行；临时补丁可加 `--patch ./mcp.patch.yml`。
- TUI 输入 `/mcp` 只读列出当前会话可见的 active server；`/plugins` 列出
  当前 profile 的装配行。
- 工具以 `mcp__<server-name>__<raw>` 动态注册；任一 server 活跃时同时提供
  `list_mcp_resources` / `read_mcp_resource` / `list_mcp_resource_templates`。
- ACP（`fr acp`，`fr-mcp-mount` 随 acp bundle 装配）还可在 `session/new` /
  `session/resume` 的 `mcpServers` 数组中按会话动态声明多项（归一后名称须
  唯一）：stdio 为 `{name, command(绝对路径), args, env:[{name,value}]}`；
  HTTP 为 `{name, type:"http", url, headers:[{name,value}]}`。挂载按会话
  隔离（不同会话可挂同名 server），`session/close` 自动卸载该会话的全部
  server。"""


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
        "> Dormant plugin rows (`lsp`, `lsp-stdio`, `tool-lsp`) are not composed by the "
        "shipped bundles; a deployment patch enables them (PRD 19.2 条 55).",
        ">",
        "> The MCP client row (`fr-mcp`, one row per server) is likewise user-inserted "
        "rather than composed; see 「MCP 客户端接入」 at the end of this document.",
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
    return "\n".join(lines).rstrip() + "\n\n" + MCP_CLIENT_GUIDE + "\n"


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
