#!/usr/bin/env python3
"""File-size, structure, and debt-ratchet gate for Fly Rafter (M3-6/M5).

Hard thresholds:
  * production Rust  <= 1500 lines (soft warning at 800)
  * test Rust        <= 2500 lines (soft warning at 1500)
  * web *.tsx        <= 800 lines  (soft warning at 500)
  * web controller .ts <= 1000 lines (soft warning at 600)

Existing oversized files are recorded in doc/size-baseline.json; adding a
new oversized file, growing a baseline file, or leaving a stale baseline
entry fails. Structural ratchets cover `include!`, `internal-test`,
`unsafe impl Send/Sync`, production `thread::sleep`, `.mount(`, forbidden
`parts/`/numbered/nested-tests layouts, inline `#[cfg(test)] mod` growth,
and direct production env/fs/from_raw_parts/lock-expect access, plus the
loop-engine state groups staying private-field-only at zero. Module
directories under crates/<crate>/src are capped at one level
(`src/<module>/<file>.rs`; `deep_module_files = 0`). `#[path = "..."]`
module overrides are forbidden outside the two explicit legacy allowlist
files (`crates/fr-wire/src/services.rs` service-family modules and
`crates/fr/tests/web_entry.rs` test fixture).

Baseline updates:
  python3 scripts/checks/check-size.py --write-baseline
      Allowed for decreases/cleanup only.
  python3 scripts/checks/check-size.py --write-baseline --allow-growth "<reason>"
      Required to add/increase baseline entries; the reason is recorded in
      the baseline's growth_approvals ledger and must be reviewed in the diff.

Usage:
    python3 scripts/checks/check-size.py [--write-baseline] [--allow-growth REASON]
                                  [--summary] [--json]
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
BASELINE = ROOT / "doc" / "size-baseline.json"
TEST_PARTS = {"tests", "tests.rs", "test_support.rs"}
TEST_PREFIXES = ("tests_",)
TEST_SUFFIXES = ("_tests.rs",)

RUST_PROD_LIMIT = 1500
RUST_TEST_LIMIT = 2500
TSX_LIMIT = 800
TS_LIMIT = 1000
SOFT_RUST_PROD_LIMIT = 800
SOFT_RUST_TEST_LIMIT = 1500
SOFT_TSX_LIMIT = 500
SOFT_TS_LIMIT = 600
MAX_RUST_MODULE_DEPTH = 1

UNSAFE_SEND_SYNC = re.compile(r"unsafe\s+impl\s+(?:Send|Sync)\s+for\s+\w+")
UNSAFE_HOST_LINK = re.compile(r"unsafe\s+impl\s+(?:Send|Sync)\s+for\s+HostLink\b")
IMPL_LOOP_DRIVER = re.compile(r"\bimpl\s+LoopDriver\b")
LOOP_DRIVER_PUB_FIELD = re.compile(r"^\s*pub(?:\([^)]*\))?\s+[A-Za-z_][A-Za-z0-9_]*\s*:", re.MULTILINE)
INCLUDE_MACRO = re.compile(r"\binclude!\s*\(")
PATH_ATTRIBUTE = re.compile(r"#\s*\[\s*path\s*=")
PATH_ATTRIBUTE_ALLOWLIST = {
    "crates/fr-wire/src/services.rs",
    "crates/fr/tests/web_entry.rs",
}
MOUNT_CALL = re.compile(r"\.mount\s*\(")
INLINE_TEST_MOD = re.compile(
    r"#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z_][A-Za-z0-9_]*\s*\{"
)
DIRECT_ENV = re.compile(
    r"(?<![\w:])(?:std::)?env::var(?:_os)?\s*\(|(?<![\w:])(?:std::)?env::vars(?:_os)?\s*\("
)
DIRECT_FS_READ = re.compile(r"\bfs::read(?:_to_string)?\s*\(")
DIRECT_FROM_RAW_PARTS = re.compile(r"\bfrom_raw_parts\s*\(")
DIRECT_LOCK_EXPECT = re.compile(r"\.lock\(\)\s*\.expect\s*\(")
NUMBERED_FILE = re.compile(r"^\d+(?:[-_.]|$)")
IGNORED_DIRS = {"node_modules", "dist", "tmp", "target", ".git"}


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


def collect_source_files() -> list[dict[str, object]]:
    files: list[dict[str, object]] = []
    for path in sorted((ROOT / "crates").rglob("*.rs")):
        rel = path.relative_to(ROOT)
        lines = len(path.read_text(encoding="utf-8", errors="replace").splitlines())
        is_test = is_test_path(rel)
        files.append({
            "path": str(rel),
            "lines": lines,
            "kind": "rust-test" if is_test else "rust-production",
            "limit": RUST_TEST_LIMIT if is_test else RUST_PROD_LIMIT,
            "soft_limit": SOFT_RUST_TEST_LIMIT if is_test else SOFT_RUST_PROD_LIMIT,
        })
    for ext, limit, soft_limit, kind in (
        ("tsx", TSX_LIMIT, SOFT_TSX_LIMIT, "web-tsx"),
        ("ts", TS_LIMIT, SOFT_TS_LIMIT, "web-ts-controller"),
    ):
        for path in sorted((ROOT / "web" / "src").rglob(f"*.{ext}")):
            rel = path.relative_to(ROOT)
            if "tests" in rel.parts:
                continue
            lines = len(path.read_text(encoding="utf-8", errors="replace").splitlines())
            files.append({
                "path": str(rel),
                "lines": lines,
                "kind": kind,
                "limit": limit,
                "soft_limit": soft_limit,
            })
    return files


def scan_sizes(all_files: list[dict[str, object]]):
    oversized: dict[str, dict[str, object]] = {}
    soft_warnings: list[dict[str, object]] = []
    for info in all_files:
        lines = int(info["lines"])
        limit = int(info["limit"])
        soft_limit = int(info["soft_limit"])
        path = str(info["path"])
        if lines > limit:
            oversized[path] = {
                "lines": lines,
                "limit": limit,
                "kind": info["kind"],
            }
        elif lines > soft_limit:
            soft_warnings.append({
                "path": path,
                "lines": lines,
                "soft_limit": soft_limit,
                "limit": limit,
                "kind": info["kind"],
            })
    return oversized, soft_warnings


def scan_module_depth() -> list[str]:
    """Reject module directories deeper than `MAX_RUST_MODULE_DEPTH` below src/ (max one)."""
    deep: list[str] = []
    for crate_dir in sorted((ROOT / "crates").iterdir()):
        src = crate_dir / "src"
        if not src.is_dir():
            continue
        for path in sorted(src.rglob("*.rs")):
            inner = path.relative_to(src)
            depth = len(inner.parts) - 1
            if depth > MAX_RUST_MODULE_DEPTH:
                deep.append(str(path.relative_to(ROOT)))
    return deep


def scan_structure():
    parts_dirs: list[str] = []
    numbered_files: list[str] = []
    nested_tests_dirs: list[str] = []
    deep_module_files = scan_module_depth()
    path_attribute_files: list[str] = []
    for path in sorted((ROOT / "crates").rglob("*.rs")):
        rel = str(path.relative_to(ROOT))
        if rel in PATH_ATTRIBUTE_ALLOWLIST:
            continue
        masked = strip_comments_and_strings(
            path.read_text(encoding="utf-8", errors="replace")
        )
        if PATH_ATTRIBUTE.search(masked):
            path_attribute_files.append(rel)
    for base in (ROOT / "crates", ROOT / "web"):
        if not base.exists():
            continue
        for dirpath, dirnames, filenames in __import__("os").walk(base):
            current = Path(dirpath)
            rel = current.relative_to(ROOT)
            pruned = []
            for dirname in dirnames:
                child = current / dirname
                child_rel = child.relative_to(ROOT)
                if dirname in IGNORED_DIRS:
                    continue
                if dirname == "parts":
                    parts_dirs.append(str(child_rel))
                if dirname == "tests":
                    allowed = (
                        len(child_rel.parts) == 3
                        and child_rel.parts[0] == "crates"
                    ) or child_rel == Path("web/tests")
                    if not allowed:
                        nested_tests_dirs.append(str(child_rel))
                pruned.append(dirname)
            dirnames[:] = pruned
            for filename in filenames:
                if NUMBERED_FILE.match(filename):
                    numbered_files.append(str((current / filename).relative_to(ROOT)))
    inline_tests: dict[str, int] = {}
    direct_env = 0
    direct_fs = 0
    direct_raw = 0
    direct_lock_expect = 0
    for path in sorted((ROOT / "crates").rglob("*.rs")):
        rel = path.relative_to(ROOT)
        if is_test_path(rel):
            continue
        masked = strip_comments_and_strings(path.read_text(encoding="utf-8", errors="replace"))
        inline_count = len(INLINE_TEST_MOD.findall(masked))
        if inline_count:
            inline_tests[str(rel)] = inline_count
        prod = production_text(path)
        crate = rel.parts[1]
        if crate not in {"fr", "fr-config"}:
            direct_env += len(DIRECT_ENV.findall(prod))
        if crate != "fr-host-link":
            direct_raw += len(DIRECT_FROM_RAW_PARTS.findall(prod))
        direct_fs += len(DIRECT_FS_READ.findall(prod))
        direct_lock_expect += len(DIRECT_LOCK_EXPECT.findall(prod))
    return {
        "parts_dirs": sorted(parts_dirs),
        "numbered_files": sorted(numbered_files),
        "nested_tests_dirs": sorted(nested_tests_dirs),
        "deep_module_files": sorted(deep_module_files),
        "path_attribute_files": sorted(path_attribute_files),
        "inline_tests": dict(sorted(inline_tests.items())),
        "direct_env_reads": direct_env,
        "direct_fs_reads": direct_fs,
        "direct_from_raw_parts": direct_raw,
        "direct_lock_expect": direct_lock_expect,
    }


def scan_ratchets(structure) -> dict[str, int]:
    rs_files = list((ROOT / "crates").rglob("*.rs"))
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
    driver_root = ROOT / "crates" / "fr-agent-loop" / "src" / "driver"
    driver_entry = ROOT / "crates" / "fr-agent-loop" / "src" / "driver.rs"
    loop_driver_pub_fields = 0
    if driver_entry.exists():
        entry_text = driver_entry.read_text(encoding="utf-8", errors="replace")
        struct_match = re.search(
            r"pub\s+struct\s+LoopDriver\s*\{(.*?)\n\}",
            entry_text,
            re.DOTALL,
        )
        if struct_match:
            loop_driver_pub_fields = len(
                LOOP_DRIVER_PUB_FIELD.findall(struct_match.group(1))
            )
    loop_engine_state_pub_fields = 0
    state_entry = driver_root / "state.rs"
    if state_entry.exists():
        state_text = strip_comments_and_strings(
            state_entry.read_text(encoding="utf-8", errors="replace")
        )
        loop_engine_state_pub_fields = len(LOOP_DRIVER_PUB_FIELD.findall(state_text))
    allowed_impl_files = {
        driver_entry,
        *(
            driver_root / name
            for name in ("request.rs", "state.rs", "step.rs", "stream.rs", "tools.rs", "turn.rs")
        ),
    }
    loop_driver_impls_outside_engine = 0
    impl_candidates = [driver_entry] if driver_entry.exists() else []
    if driver_root.exists():
        impl_candidates.extend(sorted(driver_root.rglob("*.rs")))
    for path in impl_candidates:
        if path in allowed_impl_files:
            continue
        masked = strip_comments_and_strings(
            path.read_text(encoding="utf-8", errors="replace")
        )
        loop_driver_impls_outside_engine += len(IMPL_LOOP_DRIVER.findall(masked))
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
        "parts_dirs": len(structure["parts_dirs"]),
        "numbered_files": len(structure["numbered_files"]),
        "nested_tests_dirs": len(structure["nested_tests_dirs"]),
        "deep_module_files": len(structure["deep_module_files"]),
        "inline_test_modules": sum(structure["inline_tests"].values()),
        "direct_env_reads": structure["direct_env_reads"],
        "direct_fs_reads": structure["direct_fs_reads"],
        "direct_from_raw_parts": structure["direct_from_raw_parts"],
        "direct_lock_expect": structure["direct_lock_expect"],
        "loop_driver_pub_fields": loop_driver_pub_fields,
        "loop_engine_state_pub_fields": loop_engine_state_pub_fields,
        "loop_driver_impls_outside_engine": loop_driver_impls_outside_engine,
    }


def growth_items(old_baseline: dict, sizes: dict, ratchets: dict, inline_tests: dict) -> list[str]:
    old_files = old_baseline.get("files", {})
    old_ratchets = old_baseline.get("ratchets", {})
    old_inline = old_baseline.get("inline_tests", {})
    growth: list[str] = []
    for path, info in sorted(sizes.items()):
        old = old_files.get(path)
        if old is None:
            growth.append(f"new oversized file {path}: {info['lines']} lines > {info['limit']}")
        elif info["lines"] > old["lines"]:
            growth.append(f"oversized file grew {path}: {info['lines']} > baseline {old['lines']}")
    for key, value in sorted(ratchets.items()):
        old = old_ratchets.get(key, 0)
        if value > old:
            growth.append(f"ratchet {key}: {value} > baseline {old}")
    for path, count in sorted(inline_tests.items()):
        old = old_inline.get(path, 0)
        if count > old:
            growth.append(f"inline test modules grew {path}: {count} > baseline {old}")
    return growth


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--write-baseline", action="store_true")
    parser.add_argument("--allow-growth", metavar="REASON", default=None)
    parser.add_argument("--summary", action="store_true")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.allow_growth is not None and args.allow_growth.strip() == "":
        parser.error("--allow-growth requires a non-empty reason")

    all_files = collect_source_files()
    sizes, soft_warnings = scan_sizes(all_files)
    structure = scan_structure()
    ratchets = scan_ratchets(structure)
    inline_tests = structure["inline_tests"]
    old_baseline = json.loads(BASELINE.read_text()) if BASELINE.exists() else {}
    growth = growth_items(old_baseline, sizes, ratchets, inline_tests)
    path_attribute_files = structure["path_attribute_files"]
    if path_attribute_files:
        if args.json:
            print(json.dumps(
                {"path_attribute_violations": path_attribute_files},
                indent=2,
                sort_keys=True,
            ))
        else:
            for path in path_attribute_files:
                print(f"RATCHET: #[path] module override forbidden outside allowlist: {path}")
        return 1

    if args.write_baseline:
        if growth and args.allow_growth is None:
            print("refusing baseline growth without --allow-growth \"<reason>\":")
            for item in growth:
                print(f"  GROWTH: {item}")
            return 1
        approvals = list(old_baseline.get("growth_approvals", []))
        old_files = old_baseline.get("files", {})
        out_files = {}
        for path, info in sorted(sizes.items()):
            entry = {
                "lines": info["lines"],
                "limit": info["limit"],
                "kind": info["kind"],
            }
            old = old_files.get(path)
            if old and old.get("reason"):
                entry["reason"] = old["reason"]
            elif args.allow_growth and (old is None or info["lines"] > old["lines"]):
                entry["reason"] = args.allow_growth
            out_files[path] = entry
        if growth and args.allow_growth:
            approvals.append({
                "scope": "size",
                "reason": args.allow_growth,
                "item_count": len(growth),
                "sample": growth[:20],
            })
        payload = {
            "thresholds": {
                "rust_production": RUST_PROD_LIMIT,
                "rust_test": RUST_TEST_LIMIT,
                "web_tsx": TSX_LIMIT,
                "web_ts_controller": TS_LIMIT,
                "soft_rust_production": SOFT_RUST_PROD_LIMIT,
                "soft_rust_test": SOFT_RUST_TEST_LIMIT,
                "soft_web_tsx": SOFT_TSX_LIMIT,
                "soft_web_ts_controller": SOFT_TS_LIMIT,
            },
            "files": out_files,
            "inline_tests": inline_tests,
            "ratchets": ratchets,
            "growth_approvals": approvals,
        }
        BASELINE.parent.mkdir(parents=True, exist_ok=True)
        BASELINE.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n")
        print(f"wrote {BASELINE} ({len(sizes)} oversized files, {len(growth)} growth item(s))")
        return 0

    violations: list[str] = []
    for item in growth:
        violations.append(item)
    base_files = old_baseline.get("files", {})
    base_ratchets = old_baseline.get("ratchets", {})
    base_inline = old_baseline.get("inline_tests", {})
    for path, info in sorted(sizes.items()):
        old = base_files.get(path)
        if old is None:
            continue
        if info["lines"] < old["lines"]:
            violations.append(
                f"stale baseline size {path}: {info['lines']} < baseline {old['lines']} (update baseline downward)"
            )
    for path, old in sorted(base_files.items()):
        if path not in sizes:
            violations.append(f"stale baseline size entry {path} no longer oversized (update baseline)")
    for key, value in sorted(ratchets.items()):
        old = base_ratchets.get(key)
        if old is None:
            print(f"note: ratchet {key} has no baseline value ({value}); update baseline")
            continue
        if value < old and key != "thread_sleep_total" and key != "mount_calls":
            violations.append(
                f"stale ratchet {key}: {value} < baseline {old} (update baseline downward)"
            )
    for path, count in sorted(inline_tests.items()):
        old = base_inline.get(path, 0)
        if count < old:
            violations.append(
                f"stale inline-test baseline {path}: {count} < baseline {old} (update baseline downward)"
            )
    for path in sorted(base_inline):
        if path not in inline_tests:
            violations.append(f"stale inline-test baseline {path} (update baseline)")

    base = {
        "oversized": len(sizes),
        "soft_warnings": soft_warnings,
        "ratchets": ratchets,
        "inline_test_files": len(inline_tests),
        "growth": growth,
        "violations": violations,
    }
    if args.json:
        print(json.dumps(base, indent=2, sort_keys=True))
    else:
        if args.summary:
            print(f"oversized files: {len(sizes)}; ratchets: {ratchets}")
            for path, info in sorted(sizes.items(), key=lambda kv: -int(kv[1]["lines"]))[:25]:
                print(f"  {info['lines']:5} {path}")
            if soft_warnings:
                print(f"soft-threshold warnings: {len(soft_warnings)}")
                for warning in sorted(soft_warnings, key=lambda item: -int(item["lines"]))[:20]:
                    print(
                        f"  {warning['lines']:5} {warning['path']} "
                        f"(soft {warning['soft_limit']}, hard {warning['limit']})"
                    )
        for violation in violations:
            tag = "RATCHET" if "stale" not in violation else "BASELINE"
            print(f"{tag}: {violation}")
        if violations:
            print("fix violations, or lower/clean the baseline with: python3 scripts/checks/check-size.py --write-baseline")
        else:
            print(
                f"size/ratchet check: {len(sizes)} baseline oversized files, "
                f"{sum(ratchets.values())} structural metric events, no regressions"
            )
    return 1 if violations else 0


if __name__ == "__main__":
    sys.exit(main())
