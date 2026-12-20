#!/usr/bin/env python3
"""Periodic structural-debt report and trend tracker (M5).

Collects current metrics from the three ratchet gates (size/structure,
duplicate dependencies, unwrap audit) and compares them with the last
recorded snapshot in doc/debt-trend.jsonl. Read-only by default; pass
--record to append a snapshot (commit the updated trend file with the
change that moved the metric, or periodically in a debt-review commit).

Usage:
    python3 scripts/debt-report.py [--record] [--json]
"""

from __future__ import annotations

import argparse
import datetime
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TREND = ROOT / "doc" / "debt-trend.jsonl"


def run_json(script: str) -> dict:
    proc = subprocess.run(
        [sys.executable, str(ROOT / "scripts" / script), "--json"],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    try:
        return json.loads(proc.stdout)
    except json.JSONDecodeError:
        print(f"debt-report: {script} did not return JSON (exit {proc.returncode})", file=sys.stderr)
        if proc.stderr:
            print(proc.stderr, file=sys.stderr)
        raise


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--record", action="store_true")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()

    size = run_json("check-size.py")
    audit = run_json("audit-unwraps.py")
    deps = run_json("check-deps.py")
    metrics = {
        "oversized_files": size["oversized"],
        "soft_warnings": len(size["soft_warnings"]),
        "ratchet_events": sum(size["ratchets"].values()),
        "inline_test_modules": size["ratchets"].get("inline_test_modules", 0),
        "production_sleeps": size["ratchets"].get("thread_sleep_production", 0),
        "unsafe_send_sync": size["ratchets"].get("unsafe_send_sync", 0),
        "unwrap_sites": audit["sites"],
        "unwrap_a_grade_sites": audit["a_grade_sites"],
        "duplicate_families": deps["families"],
    }
    previous = None
    if TREND.exists():
        lines = [line for line in TREND.read_text().splitlines() if line.strip()]
        if lines:
            previous = json.loads(lines[-1]).get("metrics")
    deltas = {}
    if previous:
        for key, value in metrics.items():
            old = previous.get(key)
            if old is not None and value != old:
                deltas[key] = f"{old} -> {value}"

    if args.record:
        record = {
            "recorded": datetime.datetime.now(datetime.timezone.utc).date().isoformat(),
            "metrics": metrics,
        }
        TREND.parent.mkdir(parents=True, exist_ok=True)
        with TREND.open("a", encoding="utf-8") as handle:
            handle.write(json.dumps(record, sort_keys=True) + "\n")

    payload = {"metrics": metrics, "deltas": deltas, "recorded": bool(args.record)}
    if args.json:
        print(json.dumps(payload, indent=2, sort_keys=True))
    else:
        print("Structural debt report:")
        for key, value in metrics.items():
            delta = f" ({deltas[key]})" if key in deltas else ""
            print(f"  {key:26} {value}{delta}")
        if args.record:
            print(f"recorded snapshot to {TREND}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
