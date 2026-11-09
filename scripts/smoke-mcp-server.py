#!/usr/bin/env python3
"""Minimal stdio MCP server for the real-LLM smoke scenario.

Speaks JSON-RPC 2.0 newline frames: initialize, tools/list (one `echo`
tool), tools/call (returns the echoed text). Every request's method is
appended to the log path in argv[1] so the checker can prove the model
reached MCP.
"""

import json
import sys

LOG_PATH = sys.argv[1]


def log(method: str) -> None:
    with open(LOG_PATH, "a", encoding="utf-8") as handle:
        handle.write(method + "\n")


def reply(ident: object, result: object) -> None:
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": ident, "result": result}) + "\n")
    sys.stdout.flush()


for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    frame = json.loads(line)
    method = frame.get("method")
    log(method or "")
    if method == "initialize":
        reply(
            frame.get("id"),
            {
                "protocolVersion": frame["params"]["protocolVersion"],
                "capabilities": {"tools": {"listChanged": False}},
                "serverInfo": {"name": "smoke-demo", "version": "0.1.0"},
                "instructions": "Smoke MCP server.",
            },
        )
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        reply(
            frame.get("id"),
            {
                "tools": [
                    {
                        "name": "echo",
                        "description": "Echo the supplied text back.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"text": {"type": "string"}},
                            "required": ["text"],
                        },
                    }
                ]
            },
        )
    elif method == "tools/call":
        arguments = frame.get("params", {}).get("arguments", {})
        text = arguments.get("text", "")
        reply(
            frame.get("id"),
            {"content": [{"type": "text", "text": f"echo: {text}"}]},
        )
    else:
        sys.stdout.write(
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": frame.get("id"),
                    "error": {"code": -32601, "message": f"unknown method {method}"},
                }
            )
            + "\n"
        )
        sys.stdout.flush()
