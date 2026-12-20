#!/usr/bin/env python3
"""File-size and structural ratchet gate for Fly Rafter (M3-6).

Thresholds:
  * production Rust  <= 1500 lines
  * test Rust        <= 2500 lines
  * web *.tsx        <= 800 lines
  * web controller .ts <= 1000 lines

Existing oversized files are recorded in doc/size-baseline.json; adding a
new oversized file or growing a baseline file fails. Ratchets also cover
`include!`, `internal-test`, `unsafe impl Send/Sync`, production
`thread::sleep`, and `.mount(` counts.

Usage:
    python3 scripts/check-size.py [--write-baseline] [--summary]
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "doc" / "size-baseline.json"
TEST_PARTS = {"tests", "tests.rs", "test_support.rs"}
TEST_PREFIXES = ("tests_",)
TEST_SUFFIXES = ("_tests.rs",)

RUST_PROD_LIMIT = 1500
RUST_TEST_LIMIT = 2500
TSX_LIMIT = 800
TS_LIMIT = 1000

UNSAFE_SEND_SYNC = re.compile(r"unsafe\s+impl\s+(?:Send|Sync)\s+for\s+\w+")
UNSAFE_HOST_LINK = re.compile(r"unsafe\s+impl\s+(?:Send|Sync)\s+for\s+HostLink\b")
INCLUDE_MACRO = re.compile(r"\binclude!\s*\(")
MOUNT_CALL = re.compile(r"\.mount\s*\(")


def is_test_path(path: Path) -> bool:
    for part in path.parts:
        if part in TEST_PARTS or part.startswith(TEST_PREFIXES) or part.endswith(TEST_SUFFIXES):
            return True
    return False


def strip_comments_and_strings(text: str) -> str:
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
            if state == "string" and ch == '"':
                state = "code"
            elif state == "char" and ch == "'":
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


def scan_sizes() -> dict[str, dict[str, object]]:
    found: dict[str, dict[str, object]] = {}
    for path in sorted((ROOT / "crates").rglob("*.rs")):
        rel = path.relative_to(ROOT)
        lines = len(path.read_text(encoding="utf-8", errors="replace").splitlines())
        is_test = is_test_path(rel)
        limit = RUST_TEST_LIMIT if is_test else RUST_PROD_LIMIT
        if lines > limit:
            found[str(rel)] = {
                "lines": lines,
                "limit": limit,
                "kind": "rust-test" if is_test else "rust-production",
            }
    for ext, limit, kind in (("tsx", TSX_LIMIT, "web-tsx"), ("ts", TS_LIMIT, "web-ts-controller")):
        for path in sorted((ROOT / "web" / "src").rglob(f"*.{ext}")):
            rel = path.relative_to(ROOT)
            if "tests" in rel.parts:
                continue
            lines = len(path.read_text(encoding="utf-8", errors="replace").splitlines())
            if lines > limit:
                found[str(rel)] = {"lines": lines, "limit": limit, "kind": kind}
    return found


def scan_ratchets() -> dict[str, int]:
    rs_files = list((ROOT / "crates").rglob("*.rs"))
    web_files = list((ROOT / "web" / "src").rglob("*.ts")) + list((ROOT / "web" / "src").rglob("*.tsx"))
    all_rs = {str(p): p.read_text(encoding="utf-8", errors="replace") for p in rs_files}
    prod_rs = {
        str(p): production_text(p)
        for p in rs_files
        if not is_test_path(p.relative_to(ROOT))
    }
    cargo_text = "\n".join(
        p.read_text(encoding="utf-8", errors="replace")
        for p in list((ROOT / "crates").glob("*/Cargo.toml")) + [ROOT / "Cargo.toml"]
    )
    return {
        "include_macro": sum(len(INCLUDE_MACRO.findall(t)) for t in all_rs.values()),
        "internal_test_feature": cargo_text.count("internal-test"),
        "unsafe_send_sync": sum(len(UNSAFE_SEND_SYNC.findall(t)) for t in all_rs.values()),
        "unsafe_send_sync_host_link": sum(
            len(UNSAFE_HOST_LINK.findall(t)) for t in all_rs.values()
        ),
        "thread_sleep_total": sum(t.count("thread::sleep") for t in all_rs.values()),
        "thread_sleep_production": sum(t.count("thread::sleep") for t in prod_rs.values()),
        "mount_calls": sum(len(MOUNT_CALL.findall(t)) for t in all_rs.values()),
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--write-baseline", action="store_true")
    parser.add_argument("--summary", action="store_true")
    args = parser.parse_args()
    sizes = scan_sizes()
    ratchets = scan_ratchets()
    if args.write_baseline:
        payload = {
            "thresholds": {
                "rust_production": RUST_PROD_LIMIT,
                "rust_test": RUST_TEST_LIMIT,
                "web_tsx": TSX_LIMIT,
                "web_ts_controller": TS_LIMIT,
            },
            "files": sizes,
            "ratchets": ratchets,
        }
        BASELINE.parent.mkdir(parents=True, exist_ok=True)
        BASELINE.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n")
        print(f"wrote {BASELINE} ({len(sizes)} oversized files)")
        return 0
    baseline = json.loads(BASELINE.read_text()) if BASELINE.exists() else {}
    base_files = baseline.get("files", {})
    base_ratchets = baseline.get("ratchets", {})
    violations: list[str] = []
    for path, info in sorted(sizes.items()):
        allowed = base_files.get(path)
        if allowed is None:
            violations.append(
                f"new oversized file {path}: {info['lines']} lines > {info['limit']}"
            )
        elif info["lines"] > allowed["lines"]:
            violations.append(
                f"oversized file grew {path}: {info['lines']} > baseline {allowed['lines']}"
            )
    for path, allowed in sorted(base_files.items()):
        current = sizes.get(path)
        if current is None:
            print(f"note: baseline size entry resolved: {path}")
        elif current["lines"] < allowed["lines"]:
            print(f"note: baseline size entry shrank: {path} ({allowed['lines']} -> {current['lines']})")
    for key, value in sorted(ratchets.items()):
        allowed = base_ratchets.get(key)
        if allowed is None:
            print(f"note: ratchet {key} has no baseline value ({value})")
            continue
        if value > allowed:
            violations.append(f"ratchet {key}: {value} > baseline {allowed}")
    if args.summary:
        print(f"oversized files: {len(sizes)}; ratchets: {ratchets}")
        for path, info in sorted(sizes.items(), key=lambda kv: -int(kv[1]["lines"]))[:25]:
            print(f"  {info['lines']:5} {path}")
    if violations:
        for violation in violations:
            print(f"RATCHET: {violation}")
        return 1
    print(
        f"size/ratchet check: {len(sizes)} baseline oversized files, "
        f"{sum(ratchets.values())} structural metric events, no regressions"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
