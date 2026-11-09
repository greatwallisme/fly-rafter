#!/usr/bin/env python3
"""Assertions for the real-LLM smoke scenario.

Reads the v4 session log (plain or zstd), the workspace REPORT.md, the
MCP server log, and the run's stderr; checks the coverage matrix
(tools, MCP, compaction) and the context-size band. Exit 1 with the
first failed assertion printed.
"""

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

EXPECTED_EVENTS = (150, 900)
EXPECTED_COMPACTIONS = (1, 3)
FINAL_TOOLS = {"read", "bash", "write", "edit", "grep", "glob"}


def load_events(session: Path) -> list[dict]:
    if session.suffix == ".zstd":
        text = subprocess.run(
            ["zstd", "-dc", str(session)],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    else:
        text = session.read_text(encoding="utf-8")
    events = []
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            value = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(value, dict) and "type" in value:
            events.append(value)
    return events


def fail(message: str) -> None:
    sys.stderr.write(f"FAIL: {message}\n")
    sys.exit(1)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--provider", required=True)
    parser.add_argument("--session", required=True, type=Path)
    parser.add_argument("--workspace", required=True, type=Path)
    parser.add_argument("--mcp-log", required=True, type=Path)
    parser.add_argument("--stderr", required=True, type=Path)
    args = parser.parse_args()

    events = load_events(args.session)
    total = len(events)
    if not EXPECTED_EVENTS[0] <= total <= EXPECTED_EVENTS[1]:
        fail(
            f"{args.provider}: session event count {total} outside "
            f"{EXPECTED_EVENTS[0]}..{EXPECTED_EVENTS[1]}"
        )

    tool_names = [
        event.get("data", {}).get("name", "")
        for event in events
        if event.get("type") == "tool/call"
    ]
    missing = sorted(tool for tool in FINAL_TOOLS if tool not in tool_names)
    if missing:
        fail(f"{args.provider}: missing tool calls {missing}; saw {sorted(set(tool_names))}")
    mcp_calls = [name for name in tool_names if name.startswith("mcp__demo__")]
    if not mcp_calls:
        fail(f"{args.provider}: no mcp__demo__ tool call; saw {sorted(set(tool_names))}")

    types = [event.get("type") for event in events]
    starts = types.count("compaction/start")
    if not EXPECTED_COMPACTIONS[0] <= starts <= EXPECTED_COMPACTIONS[1]:
        fail(f"{args.provider}: compaction/start count {starts} outside {EXPECTED_COMPACTIONS}")
    for required in ("compaction/summary", "compaction/end"):
        if required not in types:
            fail(f"{args.provider}: missing {required} event")

    report = args.workspace / "REPORT.md"
    if not report.exists():
        fail(f"{args.provider}: REPORT.md was not written")
    text = report.read_text(encoding="utf-8", errors="replace")
    todo_word = "TO" + "DO"
    if todo_word not in text:
        fail(f"{args.provider}: REPORT.md does not mention {todo_word}")
    if not re.search(r"E\d{3}", text):
        fail(f"{args.provider}: REPORT.md does not contain an error code")
    if not re.search(r"\b[0-9a-fA-F]{64}\b", text):
        fail(f"{args.provider}: REPORT.md does not contain a sha256 digest")

    if not args.mcp_log.exists() or "tools/call" not in args.mcp_log.read_text(encoding="utf-8"):
        fail(f"{args.provider}: the MCP server never saw tools/call")

    stderr = args.stderr.read_text(encoding="utf-8", errors="replace")
    for marker in ("MISSING_CREDENTIAL", "unknown generation", "TRANSPORT"):
        if marker in stderr:
            fail(f"{args.provider}: stderr carries {marker}")

    sys.stdout.write(
        f"OK {args.provider}: {total} events, {len(tool_names)} tool calls, "
        f"{starts} compaction(s), tools={sorted(set(tool_names))}\n"
    )


if __name__ == "__main__":
    main()
