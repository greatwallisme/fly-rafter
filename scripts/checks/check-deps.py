#!/usr/bin/env python3
"""Duplicate-dependency gate for Fly Rafter (M3-5/M5).

Runs `cargo tree -d --workspace --locked` and compares the duplicate
name -> versions map with doc/dependency-baseline.json. Any new duplicate
family, changed version set, or stale baseline entry fails until the
baseline is updated (no forced upgrades or `[patch]` are performed here).

It also enforces the shape-only boundary of the `fr-wire` base library:
its dependency table may contain only `dougong-abi`, `serde`, and
`serde_json`. Any domain/business dependency is a hard failure (no
baseline growth can approve it).

Baseline updates:
  python3 scripts/checks/check-deps.py --write-baseline
      Cleanup/removal only.
  python3 scripts/checks/check-deps.py --write-baseline --allow-growth "<reason>"
      Required for new/changed duplicate families; the reason is stored
      with the baseline entry and in growth_approvals.

Usage:
    python3 scripts/checks/check-deps.py [--write-baseline] [--allow-growth REASON] [--json]
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
BASELINE = ROOT / "doc" / "dependency-baseline.json"
LINE = re.compile(r"^([A-Za-z0-9_-]+) v([^\s]+)(?:\s|$)")
FR_WIRE_ALLOWED_DEPS = {"dougong-abi", "serde", "serde_json"}

KNOWN_REASONS = {
    "thiserror": "filedescriptor 0.8.3 (portable-pty 0.9 pin) and wasmtime-wasi -> witx/wiggle still pull thiserror 1.x",
    "syn": "wasmtime 48.x ecosystem pulls syn 3.x alongside the older syn 2.x tree",
    "hashbrown": "yaml-edit/rowan/indexmap/wasmtime independently pin hashbrown generations",
    "windows-sys": "platform crates pin independent windows-sys generations",
    "base64": "alacritty_terminal 0.26 and yaml-edit pin older base64 than fr's direct users",
    "bitflags": "wasmtime/wasmparser pins an older bitflags alongside the newer tree",
}


def fr_wire_dependency_violations() -> list[str]:
    """Keep fr-wire a stateless shape library, not a domain mega-package."""
    cargo = ROOT / "crates" / "fr-wire" / "Cargo.toml"
    if not cargo.exists():
        return ["fr-wire crate is missing (crates/fr-wire/Cargo.toml)"]
    section = ""
    violations: list[str] = []
    for raw in cargo.read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line.strip("[]").strip()
            continue
        if section == "dependencies" or section.endswith("dependencies"):
            if "=" not in line:
                continue
            name = line.split("=", 1)[0].strip().strip('"')
            if name not in FR_WIRE_ALLOWED_DEPS:
                violations.append(
                    f"fr-wire dependency `{name}` is outside the shape-only whitelist "
                    f"{sorted(FR_WIRE_ALLOWED_DEPS)}"
                )
    return violations


def scan() -> dict[str, list[str]]:
    proc = subprocess.run(
        ["cargo", "tree", "-d", "--workspace", "--locked"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    )
    versions: dict[str, set[str]] = {}
    for line in proc.stdout.splitlines():
        match = LINE.match(line)
        if not match:
            continue
        name, version = match.group(1), match.group(2)
        versions.setdefault(name, set()).add(version)
    return {name: sorted(vals) for name, vals in sorted(versions.items())}


def growth_items(old_dups: dict, current: dict[str, list[str]]) -> list[str]:
    growth: list[str] = []
    for name, versions in sorted(current.items()):
        entry = old_dups.get(name)
        if entry is None:
            growth.append(f"new duplicate family {name}: {versions}")
        elif entry.get("versions") != versions:
            growth.append(
                f"duplicate versions changed for {name}: {entry.get('versions')} -> {versions}"
            )
    return growth


def known_reason_for(name: str, existing: dict, override: str | None) -> str:
    if override is not None:
        return override
    if name in existing and existing[name].get("reason"):
        return existing[name]["reason"]
    return KNOWN_REASONS.get(
        name,
        "transitive duplicate pinned by locked upstream dependencies; tracked in baseline",
    )


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--write-baseline", action="store_true")
    parser.add_argument("--allow-growth", metavar="REASON", default=None)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    if args.allow_growth is not None and args.allow_growth.strip() == "":
        parser.error("--allow-growth requires a non-empty reason")

    shape_violations = fr_wire_dependency_violations()
    if shape_violations:
        if args.json:
            print(json.dumps({"fr_wire_violations": shape_violations}, indent=2, sort_keys=True))
        else:
            for violation in shape_violations:
                print(f"RATCHET: {violation}")
        return 1

    current = scan()
    old_baseline = json.loads(BASELINE.read_text()) if BASELINE.exists() else {}
    old_dups = old_baseline.get("duplicates", {})
    growth = growth_items(old_dups, current)

    if args.write_baseline:
        if growth and args.allow_growth is None:
            print("refusing baseline growth without --allow-growth \"<reason>\":")
            for item in growth:
                print(f"  GROWTH: {item}")
            return 1
        approvals = list(old_baseline.get("growth_approvals", []))
        if growth and args.allow_growth:
            approvals.append({
                "scope": "dependency-duplicates",
                "reason": args.allow_growth,
                "items": growth,
            })
        out = {}
        grown_names = {item.split()[3].rstrip(":") for item in growth if item.startswith("new duplicate")}
        changed_names = {item.split()[4].rstrip(":") for item in growth if item.startswith("duplicate versions changed")}
        for name, versions in current.items():
            override = args.allow_growth if name in grown_names or name in changed_names else None
            out[name] = {
                "versions": versions,
                "reason": known_reason_for(name, old_dups, override),
            }
        payload = {
            "duplicates": out,
            "growth_approvals": approvals,
        }
        BASELINE.parent.mkdir(parents=True, exist_ok=True)
        BASELINE.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n")
        print(f"wrote {BASELINE} ({len(out)} duplicate families, {len(growth)} growth item(s))")
        return 0

    violations: list[str] = []
    for item in growth:
        violations.append(item)
    for name in old_dups:
        if name not in current:
            violations.append(
                f"stale baseline duplicate family {name} no longer present (remove it from baseline)"
            )

    payload = {
        "families": len(current),
        "duplicates": current,
        "fr_wire_violations": shape_violations,
        "growth": growth,
        "violations": violations,
    }
    if args.json:
        print(json.dumps(payload, indent=2, sort_keys=True))
    else:
        for violation in violations:
            tag = "BASELINE" if violation.startswith("stale") else "RATCHET"
            print(f"{tag}: {violation}")
        if violations:
            print("update the baseline only for reviewed changes: python3 scripts/checks/check-deps.py --write-baseline [--allow-growth REASON]")
        else:
            print(f"duplicate dependency check: {len(current)} families match the baseline")
    return 1 if violations else 0


if __name__ == "__main__":
    sys.exit(main())
