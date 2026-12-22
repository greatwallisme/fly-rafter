#!/usr/bin/env python3
"""Audit unwrap/expect/panic sites in production Rust code (M3-5/M5).

Scans crates/**/*.rs, skipping test files and `#[cfg(test)]` items, and
compares per-file counts with doc/unwrap-baseline.json.

Ratchet rules:
  * any new file with a site, or any per-file increase, fails;
  * a stale baseline entry (current < baseline) also fails until the
    baseline is lowered, so no growth slack can accumulate;
  * A-grade boundary paths (plugin_shell/service/persist/transport/
    adapter/runner/web-api/dispatch/lifecycle/read/io/backend/provider/
    manager/main/host/link/wire_seams/config) may never grow, even with
    --allow-growth: return Result and add an error-path test instead;
  * B-grade growth requires --write-baseline --allow-growth "<reason>"
    and is recorded in the baseline growth_approvals ledger.

Usage:
    python3 scripts/checks/check_unwraps.py [--write-baseline]
                                     [--allow-growth REASON] [--json]
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
BASELINE = ROOT / "doc" / "unwrap-baseline.json"
PATTERN = re.compile(r"\.unwrap\(\)|\.expect\(|panic!\(|unreachable!\(|todo!\(|unimplemented!\(")
TEST_PARTS = {"tests", "tests.rs", "test_support.rs"}
TEST_PREFIXES = ("tests_",)
TEST_SUFFIXES = ("_tests.rs",)
A_GRADE_HINTS = (
    "/plugin_shell",
    "/service",
    "/persist",
    "/transport",
    "/adapter",
    "/runner",
    "/web-api/",
    "/dispatch",
    "/lifecycle",
    "/sync",
    "/read.rs",
    "/io.rs",
    "/backend",
    "/provider",
    "/manager_impl",
    "/main.rs",
    "/host.rs",
    "/link.rs",
    "/wire_seams",
    "/config.rs",
)


def is_test_path(path: Path) -> bool:
    for part in path.parts:
        if part in TEST_PARTS or part.startswith(TEST_PREFIXES) or part.endswith(TEST_SUFFIXES):
            return True
    return False


def is_a_grade_path(path: str) -> bool:
    normalized = "/" + path.replace("\\", "/")
    return any(hint in normalized for hint in A_GRADE_HINTS)


def strip_comments_and_strings(text: str) -> str:
    """Replace comments/strings with spaces while preserving newlines."""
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
                for k in range(i, j + 1):
                    keep[k] = False
                if seen_open and depth <= 0:
                    break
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
        hits = sum(
            1
            for line in text.splitlines()
            if PATTERN.search(line) and not line.lstrip().startswith("//")
        )
        if hits:
            counts[str(rel)] = hits
    return counts


def growth_items(old_files: dict[str, int], counts: dict[str, int]) -> list[str]:
    growth: list[str] = []
    for path, count in sorted(counts.items()):
        old = old_files.get(path, 0)
        if count > old:
            growth.append(f"{path}: {count} > baseline {old}")
    return growth


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--write-baseline", action="store_true")
    parser.add_argument("--allow-growth", metavar="REASON", default=None)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.allow_growth is not None and args.allow_growth.strip() == "":
        parser.error("--allow-growth requires a non-empty reason")

    counts = scan()
    old_baseline = json.loads(BASELINE.read_text()) if BASELINE.exists() else {}
    old_files = old_baseline.get("files", {})
    growth = growth_items(old_files, counts)
    a_grade = {path: count for path, count in sorted(counts.items()) if is_a_grade_path(path)}
    a_grade_sites = sum(a_grade.values())

    if args.write_baseline:
        blocked = [item for item in growth if is_a_grade_path(item.split(":", 1)[0])]
        if blocked:
            print("refusing to baseline growth in A-grade boundary files (return Result instead):")
            for item in blocked:
                print(f"  A-GRADE: {item}")
            return 1
        if growth and args.allow_growth is None:
            print("refusing baseline growth without --allow-growth \"<reason>\":")
            for item in growth:
                print(f"  GROWTH: {item}")
            return 1
        approvals = list(old_baseline.get("growth_approvals", []))
        if growth and args.allow_growth:
            approvals.append({
                "scope": "unwrap-audit",
                "reason": args.allow_growth,
                "items": growth,
            })
        payload = {
            "files": dict(sorted(counts.items())),
            "a_grade": {
                "files": sorted(a_grade),
                "sites": a_grade_sites,
            },
            "growth_approvals": approvals,
        }
        BASELINE.parent.mkdir(parents=True, exist_ok=True)
        BASELINE.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n")
        print(f"wrote {BASELINE} ({len(counts)} files, {sum(counts.values())} sites, {len(growth)} growth item(s))")
        return 0

    violations: list[str] = []
    for item in growth:
        violations.append(item)
    for path, allowed in sorted(old_files.items()):
        current = counts.get(path, 0)
        if current < allowed:
            violations.append(
                f"stale baseline {path}: {current} < baseline {allowed} (update baseline downward)"
            )
        elif current == 0:
            violations.append(f"stale baseline entry {path} (update baseline)")

    payload = {
        "sites": sum(counts.values()),
        "files": len(counts),
        "a_grade_sites": a_grade_sites,
        "a_grade_files": sorted(a_grade),
        "counts": counts,
        "growth": growth,
        "violations": violations,
    }
    if args.json:
        print(json.dumps(payload, indent=2, sort_keys=True))
    else:
        print(f"production unwrap/expect/panic sites: {sum(counts.values())} across {len(counts)} files")
        by_crate: dict[str, int] = {}
        for path, count in counts.items():
            crate = path.split("/")[1] if "/" in path else path
            by_crate[crate] = by_crate.get(crate, 0) + count
        for crate, total in sorted(by_crate.items(), key=lambda item: (-item[1], item[0]))[:15]:
            print(f"  {crate:28} {total}")
        print(f"A-grade boundary sites: {a_grade_sites} across {len(a_grade)} files")
        for path, count in sorted(a_grade.items())[:10]:
            print(f"  {path}: {count}")
        for violation in violations:
            tag = "BASELINE" if "stale" in violation else "RATCHET"
            print(f"{tag}: {violation}")
        if violations:
            print("fix violations, or lower/clean the baseline with: python3 scripts/checks/check_unwraps.py --write-baseline")
        else:
            print("unwrap audit: baseline exact, no regressions")
    return 1 if violations else 0


if __name__ == "__main__":
    sys.exit(main())
