#!/usr/bin/env python3
"""Audit unwrap/expect/panic sites in production Rust code (M3-5).

Scans crates/**/*.rs, skipping test files and `#[cfg(test)]` items, and
compares per-file counts with doc/unwrap-baseline.json. New or increased
files fail the ratchet; resolving debt only lowers the counts.

Usage:
    python3 scripts/audit-unwraps.py [--write-baseline] [--json]
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "doc" / "unwrap-baseline.json"
PATTERN = re.compile(r"\.unwrap\(\)|\.expect\(|panic!\(|unreachable!\(|todo!\(|unimplemented!\(")
TEST_PARTS = {"tests", "tests.rs", "test_support.rs"}
TEST_PREFIXES = ("tests_",)
TEST_SUFFIXES = ("_tests.rs",)


def is_test_path(path: Path) -> bool:
    for part in path.parts:
        if part in TEST_PARTS or part.startswith(TEST_PREFIXES) or part.endswith(TEST_SUFFIXES):
            return True
    return False


def strip_comments_and_strings(text: str) -> str:
    """Replace comments/strings with spaces while preserving newlines.

    Keeps brace matching reliable enough to skip `#[cfg(test)]` modules.
    """
    out = list(text)
    i = 0
    n = len(text)
    state = "code"
    while i < n:
        ch = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if state == "code":
            if ch == "/" and nxt == "/":
                state = "line_comment"
                out[i] = out[i + 1] = " "
                i += 2
                continue
            if ch == "/" and nxt == "*":
                state = "block_comment"
                out[i] = out[i + 1] = " "
                i += 2
                continue
            if ch == '"':
                state = "string"
                out[i] = " "
                i += 1
                continue
            if ch == "'":
                # char literal or lifetime; treat as char only if closed soon
                if i + 2 < n and (text[i + 2] == "'" or text[i + 1] == "\\"):
                    state = "char"
                out[i] = " "
                i += 1
                continue
        elif state == "line_comment":
            if ch == "\n":
                state = "code"
            else:
                out[i] = " "
        elif state == "block_comment":
            if ch == "*" and nxt == "/":
                out[i] = out[i + 1] = " "
                state = "code"
                i += 2
                continue
            if ch != "\n":
                out[i] = " "
        elif state in ("string", "char"):
            if ch == "\\":
                out[i] = " "
                if i + 1 < n and text[i + 1] != "\n":
                    out[i + 1] = " "
                i += 2
                continue
            if (state == "string" and ch == '"') or (state == "char" and ch == "'"):
                state = "code"
            if ch != "\n":
                out[i] = " "
        i += 1
    return "".join(out)


def production_text(path: Path) -> str:
    text = path.read_text(encoding="utf-8", errors="replace")
    masked = strip_comments_and_strings(text)
    lines = text.splitlines(keepends=True)
    masked_lines = masked.splitlines(keepends=True)
    keep = [True] * len(lines)
    i = 0
    while i < len(masked_lines):
        if "#[cfg(test)]" in masked_lines[i]:
            # Find the following '{' and skip the whole item by brace depth.
            depth = 0
            seen_open = False
            j = i
            while j < len(masked_lines):
                for ch in masked_lines[j]:
                    if ch == "{":
                        depth += 1
                        seen_open = True
                    elif ch == "}":
                        depth -= 1
                if "#[cfg(test)]" in masked_lines[i]:
                    # skip attribute line(s) and item header too
                    for k in range(i, j + 1):
                        keep[k] = False
                if seen_open and depth <= 0:
                    break
                # a cfg(test) `use`/single-line item without braces
                if not seen_open and j > i + 12:
                    break
                j += 1
            i = j + 1
            continue
        i += 1
    return "".join(line for line, flag in zip(lines, keep) if flag)


def scan() -> dict[str, int]:
    counts: dict[str, int] = {}
    for path in sorted((ROOT / "crates").rglob("*.rs")):
        rel = path.relative_to(ROOT)
        if is_test_path(rel):
            continue
        text = production_text(path)
        hits = sum(1 for line in text.splitlines() if PATTERN.search(line) and not line.lstrip().startswith("//"))
        if hits:
            counts[str(rel)] = hits
    return counts


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--write-baseline", action="store_true")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    counts = scan()
    if args.write_baseline:
        BASELINE.parent.mkdir(parents=True, exist_ok=True)
        BASELINE.write_text(json.dumps({"files": counts}, indent=2, sort_keys=True) + "\n")
        print(f"wrote {BASELINE} ({len(counts)} files, {sum(counts.values())} sites)")
        return 0
    baseline = json.loads(BASELINE.read_text())["files"] if BASELINE.exists() else {}
    violations = []
    for path, count in sorted(counts.items()):
        allowed = baseline.get(path, 0)
        if count > allowed:
            violations.append((path, allowed, count))
    if args.json:
        print(json.dumps({"counts": counts, "violations": violations}, indent=2))
    else:
        by_crate: dict[str, int] = {}
        for path, count in counts.items():
            crate = path.split("/")[1] if "/" in path else path
            by_crate[crate] = by_crate.get(crate, 0) + count
        print(f"production unwrap/expect/panic sites: {sum(counts.values())} across {len(counts)} files")
        for crate, total in sorted(by_crate.items(), key=lambda item: (-item[1], item[0]))[:15]:
            print(f"  {crate:28} {total}")
        for path, allowed, count in violations:
            print(f"RATCHET: {path}: {count} > baseline {allowed}")
    return 1 if violations else 0


if __name__ == "__main__":
    sys.exit(main())
