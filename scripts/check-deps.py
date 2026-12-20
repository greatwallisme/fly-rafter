#!/usr/bin/env python3
"""Duplicate-dependency gate for Fly Rafter (M3-5).

Runs `cargo tree -d --workspace --locked` and compares the duplicate
name -> versions map with doc/dependency-baseline.json. Any new duplicate
family or changed version set fails until the baseline is updated with a
reason (no forced upgrades or `[patch]` are performed here).

Usage:
    python3 scripts/check-deps.py [--write-baseline]
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BASELINE = ROOT / "doc" / "dependency-baseline.json"
LINE = re.compile(r"^([A-Za-z0-9_-]+) v([^\s]+)(?:\s|$)")

KNOWN_REASONS = {
    "thiserror": "filedescriptor 0.8.3 (portable-pty 0.9 pin) and wasmtime-wasi -> witx/wiggle still pull thiserror 1.x",
    "syn": "wasmtime 48.x ecosystem pulls syn 3.x alongside the older syn 2.x tree",
    "hashbrown": "yaml-edit/rowan/indexmap/wasmtime independently pin hashbrown generations",
    "windows-sys": "platform crates pin independent windows-sys generations",
    "base64": "alacritty_terminal 0.26 and yaml-edit pin older base64 than fr's direct users",
    "bitflags": "wasmtime/wasmparser pins an older bitflags alongside the newer tree",
}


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


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--write-baseline", action="store_true")
    args = parser.parse_args()
    current = scan()
    if args.write_baseline:
        existing = {}
        if BASELINE.exists():
            existing = json.loads(BASELINE.read_text()).get("duplicates", {})
        out = {}
        for name, versions in current.items():
            reason = known_reasons_for(name, existing)
            out[name] = {"versions": versions, "reason": reason}
        BASELINE.parent.mkdir(parents=True, exist_ok=True)
        BASELINE.write_text(
            json.dumps({"duplicates": out}, indent=2, sort_keys=True) + "\n"
        )
        print(f"wrote {BASELINE} ({len(out)} duplicate families)")
        return 0
    baseline = json.loads(BASELINE.read_text()).get("duplicates", {}) if BASELINE.exists() else {}
    violations = []
    for name, versions in current.items():
        entry = baseline.get(name)
        if entry is None:
            violations.append(f"new duplicate family {name}: {versions}")
        elif entry.get("versions") != versions:
            violations.append(
                f"duplicate versions changed for {name}: {entry.get('versions')} -> {versions}"
            )
    for name in baseline:
        if name not in current:
            print(f"note: baseline duplicate {name} no longer present (update baseline)")
    if violations:
        for violation in violations:
            print(f"RATCHET: {violation}")
        return 1
    print(f"duplicate dependency check: {len(current)} families match the baseline")
    return 0


def known_reasons_for(name: str, existing: dict) -> str:
    if name in existing and existing[name].get("reason"):
        return existing[name]["reason"]
    return KNOWN_REASONS.get(
        name,
        "transitive duplicate pinned by locked upstream dependencies; tracked in baseline",
    )


if __name__ == "__main__":
    sys.exit(main())
