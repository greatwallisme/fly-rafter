#!/usr/bin/env python3
"""Single-core CPU / RSS / thread-stack-leak budget sampler for one fr process.

The sampler is scenario-agnostic: the caller drives whatever workload it likes
and hands over a live PID. It measures:

- single-core CPU peak over sliding 500ms windows and the window average;
- peak RSS (VmRSS) over the sampling window;
- anonymous thread-stack guard mappings (`---p` <= 16KiB), live thread count
  and total mapping count, so a leak of finished-but-unjoined thread stacks
  shows up even when the dead threads are gone from /proc/<pid>/task;
- optional per-thread CPU attribution (overall and inside the peak window).

Exits non-zero when any budget is exceeded.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time


def read_cpu_ticks(pid: int) -> int:
    text = open(f"/proc/{pid}/stat", encoding="utf-8").read()
    # Field 2 is `(comm)` and may contain spaces; everything after the last
    # `)` is whitespace-separated starting at field 3 (state).
    rest = text[text.rfind(")") + 2 :].split()
    return int(rest[11]) + int(rest[12])


def read_rss_kb(pid: int) -> int:
    for line in open(f"/proc/{pid}/status", encoding="utf-8"):
        if line.startswith("VmRSS:"):
            return int(line.split()[1])
    return 0


def read_stack_guards(pid: int) -> int:
    """Count anonymous guard mappings that sit between pthread stacks."""
    guards = 0
    try:
        lines = open(f"/proc/{pid}/maps", encoding="utf-8").read().splitlines()
    except OSError:
        return 0
    for line in lines:
        fields = line.split()
        if len(fields) != 5:
            continue  # named mapping
        perms = fields[1]
        if not perms.startswith("---"):
            continue
        start, end = (int(part, 16) for part in fields[0].split("-"))
        if end - start <= 16 * 1024:
            guards += 1
    return guards


def read_map_count(pid: int) -> int:
    try:
        return sum(1 for _ in open(f"/proc/{pid}/maps", encoding="utf-8"))
    except OSError:
        return 0


def read_thread_count(pid: int) -> int:
    try:
        return len(os.listdir(f"/proc/{pid}/task"))
    except OSError:
        return 0


def read_thread_table(pid: int) -> dict[str, tuple[str, int]]:
    table: dict[str, tuple[str, int]] = {}
    try:
        tids = os.listdir(f"/proc/{pid}/task")
    except OSError:
        return table
    for tid in tids:
        try:
            text = open(f"/proc/{pid}/task/{tid}/stat", encoding="utf-8").read()
        except OSError:
            continue
        name = text[text.find("(") + 1 : text.rfind(")")]
        rest = text[text.rfind(")") + 2 :].split()
        table[tid] = (name, int(rest[11]) + int(rest[12]))
    return table


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--seconds", type=float, required=True)
    parser.add_argument("--interval", type=float, default=0.1)
    parser.add_argument("--window", type=float, default=0.5)
    parser.add_argument("--max-peak-percent", type=float, default=60.0)
    parser.add_argument("--max-average-percent", type=float, default=10.0)
    parser.add_argument("--max-rss-mb", type=float, default=150.0)
    parser.add_argument("--max-stack-growth", type=int, default=64)
    parser.add_argument("--max-thread-growth", type=int, default=64)
    parser.add_argument("--report", default="")
    parser.add_argument("--thread-breakdown", action="store_true")
    parser.add_argument("--debug", action="store_true")
    args = parser.parse_args()

    clk = os.sysconf(os.sysconf_names["SC_CLK_TCK"])
    samples: list[tuple[float, int, int, int, int, int]] = []
    thread_deltas: list[dict[str, int]] = []
    thread_cpu: dict[str, int] = {}
    thread_spawns: dict[str, int] = {}
    previous_threads: dict[str, tuple[str, int]] = {}
    try:
        previous_threads = read_thread_table(args.pid) if args.thread_breakdown else {}
        start = time.monotonic()
        previous_ticks = read_cpu_ticks(args.pid)
        samples.append(
            (
                0.0,
                previous_ticks,
                read_rss_kb(args.pid),
                read_stack_guards(args.pid),
                read_thread_count(args.pid),
                read_map_count(args.pid),
            )
        )
        thread_deltas.append({})
        while True:
            now = time.monotonic()
            if now - start >= args.seconds:
                break
            sleep_for = args.interval - (time.monotonic() - now)
            if sleep_for > 0:
                time.sleep(sleep_for)
            at = time.monotonic() - start
            try:
                ticks = read_cpu_ticks(args.pid)
                rss = read_rss_kb(args.pid)
                guards = read_stack_guards(args.pid)
                threads = read_thread_count(args.pid)
                maps = read_map_count(args.pid)
            except (FileNotFoundError, ProcessLookupError):
                print(
                    f"resource-budget: process {args.pid} exited during sampling",
                    file=sys.stderr,
                )
                return 2
            samples.append((at, ticks, rss, guards, threads, maps))
            deltas: dict[str, int] = {}
            if args.thread_breakdown:
                try:
                    current = read_thread_table(args.pid)
                except OSError:
                    current = {}
                for tid, (name, cpu) in current.items():
                    if tid in previous_threads:
                        delta = cpu - previous_threads[tid][1]
                    else:
                        # A thread born since the previous scan: credit all of
                        # its CPU so short-lived workers are not invisible.
                        delta = cpu
                        thread_spawns[name] = thread_spawns.get(name, 0) + 1
                    if delta > 0:
                        deltas[name] = deltas.get(name, 0) + delta
                previous_threads = current
                for name, delta in deltas.items():
                    thread_cpu[name] = thread_cpu.get(name, 0) + delta
            thread_deltas.append(deltas)
    except FileNotFoundError:
        print(f"resource-budget: process {args.pid} exited during sampling", file=sys.stderr)
        return 2
    except ProcessLookupError:
        print(f"resource-budget: process {args.pid} exited during sampling", file=sys.stderr)
        return 2

    if len(samples) < 2:
        print("resource-budget: too few samples", file=sys.stderr)
        return 2

    peak = 0.0
    peak_range = (0, 1)
    for index, (start_t, start_ticks, *_rest) in enumerate(samples):
        for end_index in range(index + 1, len(samples)):
            end_t, end_ticks, *_tail = samples[end_index]
            elapsed = end_t - start_t
            if elapsed >= args.window:
                percent = ((end_ticks - start_ticks) / clk) / elapsed * 100.0
                if percent >= peak:
                    peak = percent
                    peak_range = (index, end_index)
                break
    first_t, first_ticks, *_ = samples[0]
    last_t, last_ticks, *_ = samples[-1]
    average = ((last_ticks - first_ticks) / clk) / (last_t - first_t) * 100.0
    rss_mb = max(row[2] for row in samples) / 1024.0
    guards_start = samples[0][3]
    guards_max = max(row[3] for row in samples)
    guards_end = samples[-1][3]
    threads_start = samples[0][4]
    threads_max = max(row[4] for row in samples)
    threads_end = samples[-1][4]
    maps_start = samples[0][5]
    maps_end = samples[-1][5]

    peak_start, peak_end = peak_range
    peak_elapsed = max(samples[peak_end][0] - samples[peak_start][0], 1e-9)
    peak_thread_cpu: dict[str, int] = {}
    for deltas in thread_deltas[peak_start + 1 : peak_end + 1]:
        for name, delta in deltas.items():
            peak_thread_cpu[name] = peak_thread_cpu.get(name, 0) + delta

    stack_growth = max(0, guards_max - guards_start)
    thread_growth = max(0, threads_max - threads_start)
    violations = []
    if peak >= args.max_peak_percent:
        violations.append(
            f"single-core CPU peak {peak:.2f}% >= {args.max_peak_percent:.2f}%"
        )
    if average >= args.max_average_percent:
        violations.append(
            f"single-core CPU average {average:.2f}% >= {args.max_average_percent:.2f}%"
        )
    if rss_mb >= args.max_rss_mb:
        violations.append(f"RSS {rss_mb:.2f}MB >= {args.max_rss_mb:.2f}MB")
    if stack_growth > args.max_stack_growth:
        violations.append(
            f"thread-stack guard mappings grew by {stack_growth} "
            f"(start {guards_start} -> max {guards_max}); "
            f"leaked unjoined thread stacks? budget {args.max_stack_growth}"
        )
    if thread_growth > args.max_thread_growth:
        violations.append(
            f"live threads grew by {thread_growth} "
            f"(start {threads_start} -> max {threads_max}); budget {args.max_thread_growth}"
        )

    report = {
        "pid": args.pid,
        "measured_seconds": round(last_t - first_t, 3),
        "samples": len(samples),
        "window_seconds": args.window,
        "cpu_peak_percent": round(peak, 3),
        "cpu_average_percent": round(average, 3),
        "rss_mb": round(rss_mb, 3),
        "thread_stack_guards": {
            "start": guards_start,
            "end": guards_end,
            "max": guards_max,
            "growth": stack_growth,
            "budget": args.max_stack_growth,
        },
        "threads": {
            "start": threads_start,
            "end": threads_end,
            "max": threads_max,
            "growth": thread_growth,
            "budget": args.max_thread_growth,
        },
        "mappings": {"start": maps_start, "end": maps_end},
        "peak_window": {
            "start_seconds": round(samples[peak_start][0], 2),
            "end_seconds": round(samples[peak_end][0], 2),
            "threads": [
                {
                    "name": name,
                    "cpu_percent": round(
                        (cpu / clk) / peak_elapsed * 100.0, 2
                    ),
                }
                for name, cpu in sorted(
                    peak_thread_cpu.items(), key=lambda item: item[1], reverse=True
                )[:10]
            ],
        },
        "top_threads": [
            {
                "name": name,
                "cpu_percent": round(
                    (cpu / clk) / max(last_t - first_t, 1e-9) * 100.0, 2
                ),
                "spawns": thread_spawns.get(name, 0),
            }
            for name, cpu in sorted(
                thread_cpu.items(), key=lambda item: item[1], reverse=True
            )[:12]
        ],
        "budgets": {
            "cpu_peak_percent": args.max_peak_percent,
            "cpu_average_percent": args.max_average_percent,
            "rss_mb": args.max_rss_mb,
        },
        "passed": not violations,
        "violations": violations,
    }
    if args.report:
        with open(args.report, "w", encoding="utf-8") as handle:
            json.dump(report, handle, indent=2)
            handle.write("\n")
    print(json.dumps(report, ensure_ascii=False))
    if args.debug:
        for at, ticks, rss, guards, threads, maps in samples:
            print(
                f"t={at:.2f}s ticks={ticks} rss={rss / 1024:.1f}MB "
                f"guards={guards} threads={threads} maps={maps}",
                file=sys.stderr,
            )
    if args.thread_breakdown and (violations or args.debug):
        peak_summary = ", ".join(
            f"{row['name']}:{row['cpu_percent']:.2f}%"
            for row in report["peak_window"]["threads"][:8]
        )
        overall_summary = ", ".join(
            f"{row['name']}:{row['cpu_percent']:.2f}%/{row['spawns']}spawn"
            for row in report["top_threads"][:8]
        )
        print(
            f"resource-budget: peak window {report['peak_window']['start_seconds']}s-"
            f"{report['peak_window']['end_seconds']}s threads: {peak_summary}",
            file=sys.stderr,
        )
        print(
            f"resource-budget: overall threads: {overall_summary}",
            file=sys.stderr,
        )
    if violations:
        print("resource-budget: FAILED: " + "; ".join(violations), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
