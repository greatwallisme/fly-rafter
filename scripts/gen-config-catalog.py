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
    return "\n".join(lines).rstrip() + "\n"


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
