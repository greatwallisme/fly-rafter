#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "tree-sitter>=0.25",
#   "tree-sitter-rust>=0.24",
# ]
# ///
"""Audit cross-plugin consumer wiring with tree-sitter Rust ASTs.

Run with uv (dependencies come from the inline PEP 723 header):

    uv run scripts/check-wiring.py --root .

The scanner:
  * parses every production Rust file under `crates/<crate>/src` with
    tree-sitter-rust (skipping tests/ and `#[cfg(test)]` items);
  * extracts plugin descriptors (`JSON` string literals, `concat!`, and
    `json!` macro objects backed by const arrays);
  * resolves service names through `fr_wire::services` imports/aliases and
    workspace `SERVICE_NAME` constants;
  * checks every outbound `require` against descriptor `inject`;
  * derives D31 runtime grants from actual `.grant(...)` / vtable grant
    calls plus descriptor `provide` lists, so no free-form allowlist is
    needed;
  * permits a deliberately soft optional `require` only when the call site
    itself carries `// plugin-wiring-waiver: soft-optional - <reason>`.

Exit codes: 0 clean, 1 missing inject, 2 input/setup error.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

from tree_sitter import Language, Node, Parser
import tree_sitter_rust as tsr

TEST_ATTR = re.compile(
    r"#\s*\[\s*(?:cfg\s*\([^]]*\btest\b|cfg_attr\s*\([^]]*\btest\b|"
    r"(?:[A-Za-z_][A-Za-z0-9_]*::)*test\b)"
)
WIRING_WAIVER = re.compile(r"plugin-wiring-waiver:\s*soft-optional\b")
TEST_FILE = re.compile(r"(^tests?\.rs$|^tests_.*\.rs$|_tests\.rs$|^test_support\.rs$)")
IDENT_TEXT = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
METHOD_CONST = re.compile(r"^[A-Z][A-Z0-9_]*$")
SERVICE_CONST = re.compile(
    r'const\s+SERVICE_NAME\s*:\s*&(?:\'static\s+)?str\s*=\s*("(?:\\.|[^"\\])*")\s*;'
)


@dataclass
class SourceFile:
    crate: str
    path: Path
    rel: str
    module_key: str
    text: str
    lines: list[str]
    ignored: list[tuple[int, int]] = field(default_factory=list)


@dataclass
class FileContext:
    aliases: dict[str, str] = field(default_factory=dict)
    local_consts: dict[str, str] = field(default_factory=dict)
    const_arrays: dict[str, list[str] | None] = field(default_factory=dict)


@dataclass(frozen=True)
class RequireSite:
    crate: str
    service: str
    file: str
    line: int
    expression: str
    soft_waived: bool


@dataclass(frozen=True)
class GrantCandidate:
    crate: str
    file: str
    line: int
    targets: list[str] | None
    granted: str | None
    raw_values: list[str]


@dataclass
class CrateReport:
    crate: str
    descriptor_file: str | None
    inject: list[str]
    provide: list[str]
    requires: list[RequireSite]
    grants: list[GrantCandidate]
    unresolved: list[tuple[str, str, int]]


def node_text(node: Node) -> str:
    return node.text.decode("utf-8", "replace") if node.text is not None else ""


def decode_rust_string(literal: str) -> str | None:
    s = literal.strip()
    if s.startswith("r"):
        m = re.match(r'r(#*)"', s)
        if not m:
            return None
        hashes = m.group(1)
        end = len(s) - 1 - len(hashes)
        return s[m.end() : end]
    if s.startswith('"') and s.endswith('"'):
        # Rust string line continuation (`\\` + newline + indentation) is
        # not a JSON escape; strip it before JSON decoding.
        body = re.sub(r"\\\r?\n[ \t]*", "", s[1:-1])
        try:
            return json.loads('"' + body + '"')
        except Exception:
            return None
    return None


def is_test_path(path: Path) -> bool:
    return any(part in {"tests", "test_support.rs"} for part in path.parts) or bool(
        TEST_FILE.match(path.name)
    )


def parse_rust(text: str, parser: Parser) -> object:
    return parser.parse(text.encode("utf-8"))


def parse_source(sf: SourceFile, parser: Parser) -> tuple[Node, list[tuple[int, int]]]:
    tree = parse_rust(sf.text, parser)
    root = tree.root_node
    ignored = collect_test_ranges(root)
    sf.ignored = ignored
    return root, ignored


def collect_test_ranges(node: Node) -> list[tuple[int, int]]:
    ranges: list[tuple[int, int]] = []
    pending = False
    for child in node.named_children:
        if child.type in ("attribute_item", "inner_attribute_item"):
            if TEST_ATTR.search(node_text(child)):
                pending = True
            continue
        if pending:
            ranges.append((child.start_byte, child.end_byte))
            pending = False
            continue
        ranges.extend(collect_test_ranges(child))
    return ranges


def is_ignored(node: Node, ignored: list[tuple[int, int]]) -> bool:
    start = node.start_byte
    return any(lo <= start < hi for lo, hi in ignored)


def active_named_children(node: Node, ignored: list[tuple[int, int]]) -> list[Node]:
    return [
        c
        for c in node.named_children
        if not is_ignored(c, ignored)
        and c.type not in ("line_comment", "block_comment")
    ]


def walk_active(node: Node, ignored: list[tuple[int, int]]):
    if is_ignored(node, ignored):
        return
    yield node
    for child in active_named_children(node, ignored):
        yield from walk_active(child, ignored)


def module_key_for_rel(rel: Path) -> tuple[str, str]:
    parts = list(rel.parts)
    # rel is crates/<crate>/src/...
    crate_name = parts[1]
    crate_ident = crate_name.replace("-", "_")
    inner = parts[3:]
    inner[-1] = inner[-1][:-3]
    if inner == ["lib"] or inner == ["main"]:
        return crate_name, crate_ident
    if inner[-1] == "mod":
        inner.pop()
    return crate_name, "::".join([crate_ident, *inner])


def path_parts(node: Node) -> list[str]:
    t = node.type
    if t in ("identifier", "self", "super", "crate"):
        return [node_text(node)]
    if t == "scoped_identifier":
        p = node.child_by_field_name("path")
        n = node.child_by_field_name("name")
        if p is not None and n is not None:
            return path_parts(p) + [node_text(n)]
    text = node_text(node).strip()
    return [part for part in text.split("::") if part]


def use_tree_entries(node: Node, prefix: list[str]) -> list[tuple[list[str], str | None]]:
    t = node.type
    if t == "identifier":
        return [(prefix + [node_text(node)], None)]
    if t in ("scoped_identifier", "self", "super", "crate"):
        return [(prefix + path_parts(node), None)]
    if t == "use_as_clause":
        p = node.child_by_field_name("path")
        a = node.child_by_field_name("alias")
        if p is None or a is None:
            return []
        base = prefix if p.type == "self" else prefix + path_parts(p)
        return [(base, node_text(a))]
    if t == "scoped_use_list":
        p = node.child_by_field_name("path")
        lst = node.child_by_field_name("list")
        if p is None or lst is None:
            return []
        return use_tree_entries(lst, prefix + path_parts(p))
    if t == "use_list":
        out: list[tuple[list[str], str | None]] = []
        for child in node.named_children:
            out.extend(use_tree_entries(child, prefix))
        return out
    if t == "use_wildcard":
        return []
    return []


EXTERNAL_CRATES = {
    "std", "core", "alloc", "serde", "serde_json", "dougong_abi", "dougong",
    "fr_wire",
}


def expand_use_parts(
    parts: list[str],
    crate_ident: str,
    module_key: str,
    workspace_crates: set[str],
) -> list[str]:
    if not parts:
        return parts
    mods = module_key.split("::")
    if parts[0] == "crate":
        return [crate_ident] + parts[1:]
    if parts[0] == "self":
        return mods + parts[1:]
    if parts[0] == "super":
        base = mods[:]
        i = 0
        while i < len(parts) and parts[i] == "super":
            if len(base) > 1:
                base.pop()
            i += 1
        return base + parts[i:]
    if parts[0] not in workspace_crates and parts[0] not in EXTERNAL_CRATES:
        return mods + parts
    return parts


def const_item_name(node: Node) -> str | None:
    name = node.child_by_field_name("name")
    return node_text(name) if name is not None else None


def const_array_elements(node: Node) -> list[Node] | None:
    value = node.child_by_field_name("value")
    while value is not None and value.type in (
        "reference_expression",
        "parenthesized_expression",
    ):
        inner = value.child_by_field_name("value")
        if inner is None:
            named = value.named_children
            inner = named[0] if named else None
        value = inner
    if value is None or value.type != "array_expression":
        return None
    return [
        c
        for c in value.named_children
        if c.type not in ("line_comment", "block_comment")
    ]


def resolve_path_text(text: str, ctx: FileContext, const_index: dict[str, str], service_names: dict[str, str]) -> str | None:
    s = text.strip()
    if not s:
        return None
    if s.startswith("&"):
        s = s[1:].strip()
    while s.startswith("(") and s.endswith(")"):
        s = s[1:-1].strip()
    if s.startswith("r") and '"' in s:
        decoded = decode_rust_string(s)
        if decoded is not None:
            return decoded
    if s.startswith('"'):
        decoded = decode_rust_string(s)
        if decoded is not None:
            return decoded
    if s in ctx.local_consts:
        return ctx.local_consts[s]
    parts = s.split("::")
    if len(parts) == 1:
        if s in ctx.aliases:
            full = ctx.aliases[s]
        else:
            full = s
    else:
        if parts[0] in ctx.aliases:
            full = ctx.aliases[parts[0]] + "::" + "::".join(parts[1:])
        else:
            full = s
    segs = full.split("::")
    if len(segs) >= 4 and segs[0] == "fr_wire" and segs[1] == "services":
        if segs[3] == "SERVICE_NAME":
            return service_names.get(segs[2], segs[2])
    if full in const_index:
        return const_index[full]
    if len(segs) == 3 and segs[0] == "fr_wire" and segs[1] == "services":
        return service_names.get(segs[2], segs[2])
    return None


def resolve_service_expr(
    node: Node | None,
    ctx: FileContext,
    const_index: dict[str, str],
    service_names: dict[str, str],
) -> str | None:
    if node is None:
        return None
    t = node.type
    if t in ("string_literal", "raw_string_literal"):
        return decode_rust_string(node_text(node))
    if t in ("identifier", "scoped_identifier"):
        return resolve_path_text(node_text(node), ctx, const_index, service_names)
    if t in ("reference_expression", "parenthesized_expression"):
        inner = node.child_by_field_name("value")
        if inner is None and node.named_children:
            inner = node.named_children[0]
        return resolve_service_expr(inner, ctx, const_index, service_names)
    return None


def resolve_service_list_tokens(
    tokens: list[str],
    ctx: FileContext,
    const_index: dict[str, str],
    service_names: dict[str, str],
) -> str | None:
    text = "".join(tokens).strip()
    return resolve_path_text(text, ctx, const_index, service_names)


def parse_token_array(
    tree_node: Node,
    ctx: FileContext,
    const_index: dict[str, str],
    service_names: dict[str, str],
) -> list[str] | None:
    children = list(tree_node.children)
    # Drop outer [ ] and comments.
    inner = []
    depth = 0
    started = False
    for ch in children:
        txt = node_text(ch)
        if ch.type == "line_comment" or ch.type == "block_comment":
            continue
        if not started:
            if txt == "[":
                started = True
                depth = 1
            continue
        if ch.type == "token_tree" or txt in "([{":
            depth += 1
        elif ch.type == "token_tree" or txt in ")]}":
            depth -= 1
            if depth == 0:
                break
        if txt in "[{(" and ch.type != "token_tree":
            depth += 1
        inner.append(ch)
    # Simpler and robust: split by top-level commas in the token stream.
    elements: list[list[str]] = []
    current: list[str] = []
    depth = 0
    started = False
    for ch in children:
        txt = node_text(ch)
        if ch.type in ("line_comment", "block_comment"):
            continue
        if not started:
            if txt == "[":
                started = True
                depth = 1
            continue
        if ch.type == "token_tree":
            current.append(txt)
            continue
        if txt in "([{":
            depth += 1
            if depth == 1:
                continue
            current.append(txt)
            continue
        if txt in ")]}":
            depth -= 1
            if depth == 0:
                break
            current.append(txt)
            continue
        if txt == "," and depth == 1:
            if current:
                elements.append(current)
                current = []
            continue
        current.append(txt)
    if current:
        elements.append(current)
    values: list[str] = []
    for tokens in elements:
        if len(tokens) == 1:
            dec = decode_rust_string(tokens[0])
            if dec is not None:
                values.append(dec)
                continue
        resolved = resolve_service_list_tokens(
            tokens, ctx, const_index, service_names
        )
        if resolved is None:
            return None
        values.append(resolved)
    return values


def expand_ident_path(text: str, ctx: FileContext) -> str:
    s = text.strip()
    parts = s.split("::")
    if parts and parts[0] in ctx.aliases:
        return ctx.aliases[parts[0]] + ("::" + "::".join(parts[1:]) if len(parts) > 1 else "")
    return s


def parse_macro_array_value(
    value_node: Node,
    ctx: FileContext,
    const_index: dict[str, str],
    const_array_index: dict[str, list[str]],
    service_names: dict[str, str],
) -> list[str] | None:
    if value_node.type == "token_tree" and node_text(value_node).lstrip().startswith("["):
        return parse_token_array(value_node, ctx, const_index, service_names)
    ident = node_text(value_node).strip()
    if ident in ctx.const_arrays:
        return ctx.const_arrays[ident]
    full = expand_ident_path(ident, ctx)
    if full in const_array_index:
        return const_array_index[full]
    resolved = resolve_path_text(ident, ctx, const_index, service_names)
    if resolved is not None:
        return [resolved]
    return None


def parse_json_macro_object(
    token_tree: Node,
    ctx: FileContext,
    const_index: dict[str, str],
    const_array_index: dict[str, list[str]],
    service_names: dict[str, str],
) -> dict | None:
    # Find the `{...}` token tree nested inside the macro token tree.
    obj: Node | None = None
    stack = [token_tree]
    while stack:
        cur = stack.pop()
        if cur.type == "token_tree" and node_text(cur).lstrip().startswith("{"):
            obj = cur
            break
        for child in reversed(cur.named_children):
            stack.append(child)
    if obj is None:
        return None
    fields: dict[str, list[str] | None] = {}
    children = list(obj.children)
    i = 0
    while i < len(children):
        ch = children[i]
        if ch.type in ("string_literal", "raw_string_literal"):
            key = decode_rust_string(node_text(ch))
            if key in ("inject", "provide"):
                j = i + 1
                while j < len(children) and node_text(children[j]).strip() in ("", ":"):
                    j += 1
                if j < len(children):
                    fields[key] = parse_macro_array_value(
                        children[j], ctx, const_index, const_array_index, service_names
                    )
                    i = j + 1
                    continue
        i += 1
    if "inject" not in fields or "provide" not in fields:
        return None
    if fields["inject"] is None or fields["provide"] is None:
        return None
    return {"inject": fields["inject"], "provide": fields["provide"]}


def descriptor_candidates_for_file(
    sf: SourceFile,
    root: Node,
    ctx: FileContext,
    const_index: dict[str, str],
    const_array_index: dict[str, list[str]],
    service_names: dict[str, str],
) -> list[tuple[str, dict]]:
    candidates: list[tuple[str, dict]] = []
    for node in walk_active(root, sf.ignored):
        if node.type in ("string_literal", "raw_string_literal"):
            decoded = decode_rust_string(node_text(node))
            if not decoded or '"inject"' not in decoded or '"provide"' not in decoded:
                continue
            try:
                doc = json.loads(decoded)
            except Exception:
                continue
            if isinstance(doc, dict) and isinstance(doc.get("inject"), list) and isinstance(doc.get("provide"), list):
                candidates.append((sf.rel, doc))
        elif node.type == "macro_invocation":
            macro = node.child_by_field_name("macro")
            name = node_text(macro) if macro is not None else ""
            token_tree = next(
                (c for c in node.named_children if c.type == "token_tree"), None
            )
            if token_tree is None:
                continue
            if name == "concat":
                pieces = []
                for piece in walk_active(token_tree, sf.ignored):
                    if piece.type in ("string_literal", "raw_string_literal"):
                        decoded = decode_rust_string(node_text(piece))
                        if decoded is not None:
                            pieces.append(decoded)
                try:
                    doc = json.loads("".join(pieces))
                except Exception:
                    continue
                if isinstance(doc, dict) and isinstance(doc.get("inject"), list) and isinstance(doc.get("provide"), list):
                    candidates.append((sf.rel, doc))
            elif name == "json":
                doc = parse_json_macro_object(
                    token_tree, ctx, const_index, const_array_index, service_names
                )
                if doc is not None:
                    doc["name"] = sf.crate
                    candidates.append((sf.rel, doc))
    return candidates


def select_descriptor(
    candidates: list[tuple[str, dict]], crate: str
) -> tuple[dict | None, str | None]:
    if not candidates:
        return None, None
    named = [(rel, doc) for rel, doc in candidates if doc.get("name") == crate]
    if named:
        return named[0][1], named[0][0]
    unique: list[tuple[str, dict]] = []
    for rel, doc in candidates:
        if not any(doc == existing for _, existing in unique):
            unique.append((rel, doc))
    return (unique[0][1], unique[0][0]) if unique else (None, None)


def build_contexts(
    sf: SourceFile,
    root: Node,
    crate_ident: str,
    const_index: dict[str, str],
    service_names: dict[str, str],
    workspace_crates: set[str],
) -> FileContext:
    ctx = FileContext()
    const_nodes: dict[str, list[Node]] = {}
    for node in walk_active(root, sf.ignored):
        if node.type == "use_declaration":
            arg = node.child_by_field_name("argument")
            if arg is None:
                continue
            for parts, alias in use_tree_entries(arg, []):
                expanded = expand_use_parts(parts, crate_ident, sf.module_key, workspace_crates)
                if alias == "self" or (not expanded):
                    continue
                alias_name = alias or expanded[-1]
                if alias_name in ("_", "self"):
                    continue
                ctx.aliases[alias_name] = "::".join(expanded)
        elif node.type == "const_item":
            name = const_item_name(node)
            if name is None:
                continue
            value = node.child_by_field_name("value")
            if value is not None and value.type in ("string_literal", "raw_string_literal"):
                decoded = decode_rust_string(node_text(value))
                if decoded is not None:
                    ctx.local_consts[name] = decoded
            elems = const_array_elements(node)
            if elems is not None:
                const_nodes[name] = elems
    for name, elems in const_nodes.items():
        values: list[str] = []
        ok = True
        for el in elems:
            if el.type in ("string_literal", "raw_string_literal"):
                dec = decode_rust_string(node_text(el))
                if dec is None:
                    ok = False
                    break
                values.append(dec)
            else:
                resolved = resolve_service_expr(el, ctx, const_index, service_names)
                if resolved is None:
                    ok = False
                    break
                values.append(resolved)
        ctx.const_arrays[name] = values if ok else None
    return ctx


def load_service_names(files: list[SourceFile], parser: Parser) -> dict[str, str]:
    mapping: dict[str, str] = {}
    for sf in files:
        if sf.crate != "fr-wire" or not sf.rel.startswith("crates/fr-wire/src/services/"):
            continue
        root, ignored = parse_source(sf, parser)
        for node in active_named_children(root, ignored):
            if node.type != "mod_item":
                continue
            name_node = node.child_by_field_name("name")
            body = node.child_by_field_name("body")
            if name_node is None or body is None:
                continue
            for item in active_named_children(body, ignored):
                if item.type != "const_item" or const_item_name(item) != "SERVICE_NAME":
                    continue
                val_node = item.child_by_field_name("value")
                if val_node is not None:
                    decoded = decode_rust_string(node_text(val_node))
                    if decoded is not None:
                        mapping[node_text(name_node)] = decoded
    return mapping


def build_const_index(
    files: list[SourceFile], parser: Parser, workspace_crates: set[str]
) -> dict[str, str]:
    index: dict[str, str] = {}
    reexports: list[tuple[str, str, str]] = []
    for sf in files:
        root, ignored = parse_source(sf, parser)
        crate_ident = sf.crate.replace("-", "_")
        for node in walk_active(root, ignored):
            if node.type == "const_item":
                name = const_item_name(node)
                value = node.child_by_field_name("value")
                if name is not None and value is not None and value.type in ("string_literal", "raw_string_literal"):
                    decoded = decode_rust_string(node_text(value))
                    if decoded is not None:
                        index[f"{sf.module_key}::{name}"] = decoded
            elif node.type == "use_declaration":
                txt = node_text(node).lstrip()
                if not re.match(r"pub(?:\([^)]*\))?\s+use\b", txt):
                    continue
                arg = node.child_by_field_name("argument")
                if arg is None:
                    continue
                for parts, alias in use_tree_entries(arg, []):
                    expanded = expand_use_parts(
                        parts, crate_ident, sf.module_key, workspace_crates
                    )
                    if not expanded:
                        continue
                    alias_name = alias or expanded[-1]
                    if alias_name in ("_", "self"):
                        continue
                    reexports.append(
                        (f"{sf.module_key}::{alias_name}", "::".join(expanded), sf.module_key)
                    )
    changed = True
    while changed:
        changed = False
        for key, target, _ in reexports:
            if key not in index and target in index:
                index[key] = index[target]
                changed = True
    return index


def build_const_arrays(
    files: list[SourceFile],
    parser: Parser,
    const_index: dict[str, str],
    service_names: dict[str, str],
    workspace_crates: set[str],
) -> dict[str, list[str]]:
    arrays: dict[str, list[str]] = {}
    reexports: list[tuple[str, str]] = []
    for sf in files:
        root, ignored = parse_source(sf, parser)
        crate_ident = sf.crate.replace("-", "_")
        ctx = build_contexts(
            sf, root, crate_ident, const_index, service_names, workspace_crates
        )
        for name, values in ctx.const_arrays.items():
            if values is not None:
                arrays[f"{sf.module_key}::{name}"] = values
        for node in walk_active(root, ignored):
            if node.type != "use_declaration":
                continue
            txt = node_text(node).lstrip()
            if not re.match(r"pub(?:\([^)]*\))?\s+use\b", txt):
                continue
            arg = node.child_by_field_name("argument")
            if arg is None:
                continue
            for parts, alias in use_tree_entries(arg, []):
                expanded = expand_use_parts(
                    parts, crate_ident, sf.module_key, workspace_crates
                )
                if not expanded:
                    continue
                alias_name = alias or expanded[-1]
                if alias_name in ("_", "self"):
                    continue
                reexports.append(
                    (f"{sf.module_key}::{alias_name}", "::".join(expanded))
                )
    changed = True
    while changed:
        changed = False
        for key, target in reexports:
            if key not in arrays and target in arrays:
                arrays[key] = arrays[target]
                changed = True
    return arrays


def scan_file_facts(
    sf: SourceFile,
    root: Node,
    ctx: FileContext,
    crate: str,
    const_index: dict[str, str],
    service_names: dict[str, str],
) -> tuple[list[RequireSite], list[GrantCandidate], list[tuple[str, str, int]]]:
    requires: list[RequireSite] = []
    grants: list[GrantCandidate] = []
    unresolved: list[tuple[str, str, int]] = []
    for node in walk_active(root, sf.ignored):
        if node.type != "call_expression":
            continue
        fn = node.child_by_field_name("function")
        args = node.child_by_field_name("arguments")
        if fn is None or args is None:
            continue
        is_require = False
        if fn.type == "field_expression":
            field = fn.child_by_field_name("field")
            is_require = field is not None and node_text(field) == "require"
        elif fn.type == "scoped_identifier":
            name = fn.child_by_field_name("name")
            is_require = name is not None and node_text(name) == "require"
        if not is_require:
            continue
        arg_nodes = list(args.named_children)
        if not arg_nodes:
            continue
        first = arg_nodes[0]
        expr_text = node_text(first).strip()
        service = resolve_service_expr(first, ctx, const_index, service_names)
        row = node.start_point[0]
        line = row + 1
        if service is None:
            if (
                expr_text in ("self", "&self")
                or (
                    METHOD_CONST.match(expr_text)
                    and "SERVICE_NAME" not in expr_text
                )
            ):
                continue
            unresolved.append((sf.rel, expr_text, line))
            continue
        waived = any(
            WIRING_WAIVER.search(sf.lines[i])
            for i in range(max(0, row - 3), min(len(sf.lines), row + 1))
        )
        requires.append(
            RequireSite(crate, service, sf.rel, line, expr_text, waived)
        )
    _scan_grants_env(
        crate, sf, root, {}, ctx, const_index, service_names, grants
    )
    return requires, grants, unresolved


def _resolve_env_value(
    node: Node | None,
    ctx: FileContext,
    const_index: dict[str, str],
    service_names: dict[str, str],
    env: dict[str, str | list[str]],
    ignored: list[tuple[int, int]],
) -> str | list[str] | None:
    if node is None:
        return None
    t = node.type
    if t == "identifier":
        name = node_text(node)
        if name in env:
            return env[name]
        return resolve_service_expr(node, ctx, const_index, service_names)
    if t in ("string_literal", "raw_string_literal"):
        return decode_rust_string(node_text(node))
    if t in ("parenthesized_expression", "reference_expression"):
        inner = node.child_by_field_name("value")
        if inner is None and node.named_children:
            inner = node.named_children[0]
        return _resolve_env_value(inner, ctx, const_index, service_names, env, ignored)
    if t == "array_expression":
        values: list[str] = []
        for el in active_named_children(node, ignored):
            v = _resolve_env_value(el, ctx, const_index, service_names, env, ignored)
            if isinstance(v, list):
                values.extend(v)
            elif isinstance(v, str):
                values.append(v)
            else:
                return None
        return values
    if t == "scoped_identifier":
        return resolve_service_expr(node, ctx, const_index, service_names)
    return None


def _record_standard_grant(
    crate: str,
    sf: SourceFile,
    call: Node,
    ctx: FileContext,
    const_index: dict[str, str],
    service_names: dict[str, str],
    grants: list[GrantCandidate],
) -> None:
    args = call.child_by_field_name("arguments")
    if args is None:
        return
    arg_nodes = list(args.named_children)
    if len(arg_nodes) < 2:
        return
    # env-aware pass covers loops/lets; this direct pass keeps top-level
    # const grants when no env names are involved.
    g = resolve_service_expr(arg_nodes[1], ctx, const_index, service_names)
    t = resolve_service_expr(arg_nodes[0], ctx, const_index, service_names)
    if t is None or g is None:
        return
    grants.append(
        GrantCandidate(crate, sf.rel, call.start_point[0] + 1, [t], g, [])
    )


def _record_raw_grant(
    crate: str,
    sf: SourceFile,
    call: Node,
    args: list[Node],
    grants: list[GrantCandidate],
) -> None:
    # Direct vtable calls cannot be resolved without env; env-aware pass
    # records them. This hook is intentionally a no-op to avoid duplicate
    # candidates from non-env arguments.
    _ = (crate, sf, call, args, grants)


def _collect_identifiers(node: Node, out: list[str]) -> None:
    if node.type == "identifier":
        out.append(node_text(node))
    for child in node.named_children:
        _collect_identifiers(child, out)


def _scan_grants_env(
    crate: str,
    sf: SourceFile,
    node: Node,
    env: dict[str, str | list[str]],
    ctx: FileContext,
    const_index: dict[str, str],
    service_names: dict[str, str],
    grants: list[GrantCandidate],
) -> None:
    if is_ignored(node, sf.ignored):
        return
    t = node.type
    if t == "block":
        cur = dict(env)
        for child in active_named_children(node, sf.ignored):
            if child.type == "let_declaration":
                pat = child.child_by_field_name("pattern")
                val = child.child_by_field_name("value")
                if pat is not None and pat.type == "identifier":
                    resolved = _resolve_env_value(
                        val, ctx, const_index, service_names, cur, sf.ignored
                    )
                    if resolved is not None:
                        cur[node_text(pat)] = resolved
                if val is not None:
                    _scan_grants_env(
                        crate, sf, val, cur, ctx, const_index, service_names, grants
                    )
                continue
            _scan_grants_env(
                crate, sf, child, cur, ctx, const_index, service_names, grants
            )
        return
    if t == "for_expression":
        pat = node.child_by_field_name("pattern")
        val = node.child_by_field_name("value")
        body = node.child_by_field_name("body")
        resolved = _resolve_env_value(
            val, ctx, const_index, service_names, env, sf.ignored
        )
        newenv = dict(env)
        if pat is not None and pat.type == "identifier" and resolved is not None:
            newenv[node_text(pat)] = resolved
        if body is not None:
            _scan_grants_env(
                crate, sf, body, newenv, ctx, const_index, service_names, grants
            )
        return
    if t == "call_expression":
        fn = node.child_by_field_name("function")
        args = node.child_by_field_name("arguments")
        if fn is not None and args is not None:
            arg_nodes = list(args.named_children)
            if fn.type == "field_expression":
                field = fn.child_by_field_name("field")
                if field is not None and node_text(field) == "grant" and len(arg_nodes) >= 2:
                    tv = _resolve_env_value(
                        arg_nodes[0], ctx, const_index, service_names, env, sf.ignored
                    )
                    gv = _resolve_env_value(
                        arg_nodes[1], ctx, const_index, service_names, env, sf.ignored
                    )
                    if gv is not None and not isinstance(gv, list):
                        targets: list[str] = []
                        if isinstance(tv, list):
                            targets.extend(tv)
                        elif isinstance(tv, str):
                            targets.append(tv)
                        if targets:
                            grants.append(
                                GrantCandidate(
                                    crate,
                                    sf.rel,
                                    node.start_point[0] + 1,
                                    targets,
                                    gv,
                                    [],
                                )
                            )
                    return
            elif fn.type == "scoped_identifier":
                name = fn.child_by_field_name("name")
                if name is not None and node_text(name) == "grant" and len(arg_nodes) >= 2:
                    tv = _resolve_env_value(
                        arg_nodes[0], ctx, const_index, service_names, env, sf.ignored
                    )
                    gv = _resolve_env_value(
                        arg_nodes[1], ctx, const_index, service_names, env, sf.ignored
                    )
                    if gv is not None and not isinstance(gv, list):
                        targets = []
                        if isinstance(tv, list):
                            targets.extend(tv)
                        elif isinstance(tv, str):
                            targets.append(tv)
                        if targets:
                            grants.append(
                                GrantCandidate(
                                    crate,
                                    sf.rel,
                                    node.start_point[0] + 1,
                                    targets,
                                    gv,
                                    [],
                                )
                            )
                    return
            elif fn.type == "parenthesized_expression" and "grant" in node_text(fn) and len(arg_nodes) >= 5:
                idents: list[str] = []
                for arg in arg_nodes:
                    _collect_identifiers(arg, idents)
                raw_values: list[str] = []
                for ident in idents:
                    if ident not in env:
                        continue
                    v = env[ident]
                    vals = v if isinstance(v, list) else [v]
                    for item in vals:
                        if item not in raw_values:
                            raw_values.append(item)
                if len(raw_values) >= 2:
                    grants.append(
                        GrantCandidate(
                            crate,
                            sf.rel,
                            node.start_point[0] + 1,
                            None,
                            None,
                            raw_values,
                        )
                    )
                return
        # Recurse into receiver/arguments so chained calls such as
        # `link.grant(...).ok()?` or a grant inside a `let` initializer
        # are still visited.
        for child in active_named_children(node, sf.ignored):
            _scan_grants_env(
                crate, sf, child, env, ctx, const_index, service_names, grants
            )
        return
    for child in active_named_children(node, sf.ignored):
        _scan_grants_env(
            crate, sf, child, env, ctx, const_index, service_names, grants
        )


def load_sources(root: Path) -> list[SourceFile]:
    files: list[SourceFile] = []
    crates_root = root / "crates"
    for crate_dir in sorted(crates_root.iterdir()):
        src = crate_dir / "src"
        if not crate_dir.is_dir() or not src.is_dir():
            continue
        for path in sorted(src.rglob("*.rs")):
            if is_test_path(path.relative_to(crate_dir)):
                continue
            rel_path = path.relative_to(root)
            crate, module_key = module_key_for_rel(rel_path)
            text = path.read_text(encoding="utf-8", errors="replace")
            files.append(
                SourceFile(
                    crate=crate,
                    path=path,
                    rel=str(rel_path),
                    module_key=module_key,
                    text=text,
                    lines=text.splitlines(),
                )
            )
    return files


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", default=".")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--verbose", action="store_true")
    args = parser.parse_args()
    root = Path(args.root).resolve()
    crates_root = root / "crates"
    if not crates_root.is_dir():
        print(f"check_wiring: no crates/ directory under {root}", file=sys.stderr)
        return 2
    parser_ts = Parser(Language(tsr.language()))
    files = load_sources(root)
    workspace_crates = {sf.crate.replace("-", "_") for sf in files}
    service_names = load_service_names(files, parser_ts)
    const_index = build_const_index(files, parser_ts, workspace_crates)
    const_array_index = build_const_arrays(
        files, parser_ts, const_index, service_names, workspace_crates
    )
    files_by_crate: dict[str, list[SourceFile]] = {}
    for sf in files:
        files_by_crate.setdefault(sf.crate, []).append(sf)
    reports: list[CrateReport] = []
    for crate in sorted(files_by_crate):
        crate_ident = crate.replace("-", "_")
        candidates: list[tuple[str, dict]] = []
        requires: list[RequireSite] = []
        grants: list[GrantCandidate] = []
        unresolved: list[tuple[str, str, int]] = []
        for sf in files_by_crate[crate]:
            root_node, ignored = parse_source(sf, parser_ts)
            ctx = build_contexts(
                sf, root_node, crate_ident, const_index, service_names, workspace_crates
            )
            candidates.extend(
                descriptor_candidates_for_file(
                    sf, root_node, ctx, const_index, const_array_index, service_names
                )
            )
            req, gr, unres = scan_file_facts(
                sf, root_node, ctx, crate, const_index, service_names
            )
            requires.extend(req)
            grants.extend(gr)
            unresolved.extend(unres)
        descriptor, descriptor_file = select_descriptor(candidates, crate)
        if descriptor is None:
            continue
        inject = [str(x) for x in descriptor.get("inject", [])]
        provide = [str(x) for x in descriptor.get("provide", [])]
        reports.append(
            CrateReport(
                crate,
                descriptor_file,
                inject,
                provide,
                requires,
                grants,
                unresolved,
            )
        )
    provide_map: dict[str, set[str]] = {}
    for report in reports:
        for service in report.provide:
            provide_map.setdefault(service, set()).add(report.crate)
    verified_grants: dict[tuple[str, str], str] = {}
    unresolved_grants: list[str] = []
    for report in reports:
        granter_provide = set(report.provide)
        for grant in report.grants:
            granted = grant.granted
            targets = grant.targets or []
            if granted is None:
                owned = [v for v in grant.raw_values if v in granter_provide]
                others = [v for v in grant.raw_values if v not in granter_provide]
                if len(owned) != 1:
                    unresolved_grants.append(
                        f"{grant.file}:{grant.line}: cannot isolate granted service from {grant.raw_values}"
                    )
                    continue
                granted = owned[0]
                targets = others
            if granted not in granter_provide:
                unresolved_grants.append(
                    f"{grant.file}:{grant.line}: granter {report.crate} does not provide {granted}"
                )
                continue
            for target in targets:
                consumers = provide_map.get(target, set())
                if not consumers:
                    unresolved_grants.append(
                        f"{grant.file}:{grant.line}: grant target {target} matches no provider"
                    )
                    continue
                for consumer in consumers:
                    verified_grants[(consumer, granted)] = (
                        f"{report.crate} grant {target} <- {granted} "
                        f"at {grant.file}:{grant.line}"
                    )
    violations = []
    waivers = []
    unresolved_requires = []
    for report in reports:
        for site in report.requires:
            if site.service in report.inject:
                continue
            if (report.crate, site.service) in verified_grants:
                continue
            if site.soft_waived:
                waivers.append(
                    {
                        "crate": report.crate,
                        "service": site.service,
                        "file": site.file,
                        "line": site.line,
                    }
                )
                continue
            violations.append(
                {
                    "crate": report.crate,
                    "service": site.service,
                    "file": site.file,
                    "line": site.line,
                    "expression": site.expression,
                }
            )
        for file, expr, line in report.unresolved:
            unresolved_requires.append(
                {"crate": report.crate, "file": file, "line": line, "expression": expr}
            )
    if args.json:
        print(
            json.dumps(
                {
                    "plugins_checked": len(reports),
                    "verified_grants": len(verified_grants),
                    "soft_waivers": waivers,
                    "violations": violations,
                    "unresolved_requires": unresolved_requires,
                    "unresolved_grants": unresolved_grants,
                },
                indent=2,
                sort_keys=True,
            )
        )
    else:
        if args.verbose:
            for report in reports:
                print(
                    f"checked {report.crate}: inject={report.inject} provide={report.provide} "
                    f"requires={len(report.requires)} grants={len(report.grants)} "
                    f"unresolved={len(report.unresolved)} descriptor={report.descriptor_file}"
                )
            for key, evidence in sorted(verified_grants.items()):
                print(f"GRANT {key[0]} may require \"{key[1]}\" via {evidence}")
            for waiver in waivers:
                print(
                    f"WAIVER {waiver['crate']} requires \"{waiver['service']}\" "
                    f"({waiver['file']}:{waiver['line']}) with inline soft-optional waiver"
                )
            for item in unresolved_grants:
                print(f"UNRESOLVED_GRANT: {item}")
        for violation in violations:
            print(
                f"VIOLATION: {violation['crate']} requires \"{violation['service']}\" "
                f"({violation['file']}:{violation['line']}) but descriptor inject lacks it "
                f"and no verified runtime grant covers it"
            )
        if args.verbose:
            for item in unresolved_requires:
                print(
                    f"UNRESOLVED_REQUIRE: {item['crate']} {item['file']}:{item['line']} "
                    f"expr={item['expression']!r}"
                )
        print(
            f"check_wiring: checked {len(reports)} plugin descriptors, "
            f"{len(verified_grants)} verified runtime grant(s), "
            f"{len(waivers)} inline soft waiver(s), "
            f"{len(violations)} missing inject(s), "
            f"{len(unresolved_requires)} unresolved require expression(s)"
        )
    return 1 if violations else 0


if __name__ == "__main__":
    sys.exit(main())
