#!/usr/bin/env python3
"""A minimal stdio LSP fixture server for the lsp e2e (Content-Length framing).

Answers `initialize` with definition/hover capabilities, records the
transient document cycle, and answers `textDocument/definition` with one
fixed location whose URI carries a marker the test asserts in the
rendered tool result. Never exits on its own: the host terminates it.
"""

import json
import sys


def read_message():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        name, _, value = line.decode("ascii").partition(":")
        headers[name.strip().lower()] = value.strip()
    length = int(headers.get("content-length", "0"))
    if length <= 0:
        return None
    body = sys.stdin.buffer.read(length)
    try:
        return json.loads(body.decode("utf-8"))
    except json.JSONDecodeError:
        return None


def write_message(message):
    body = json.dumps(message).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii"))
    sys.stdout.buffer.write(body)
    sys.stdout.buffer.flush()


def main():
    while True:
        message = read_message()
        if message is None:
            return 0
        method = message.get("method", "")
        request_id = message.get("id")
        if method == "initialize":
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "result": {
                        "capabilities": {
                            "definitionProvider": True,
                            "hoverProvider": True,
                            "textDocumentSync": 1,
                        }
                    },
                }
            )
        elif method == "shutdown":
            write_message({"jsonrpc": "2.0", "id": request_id, "result": None})
        elif method == "exit":
            return 0
        elif method == "textDocument/definition":
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "result": [
                        {
                            "uri": "file:///fixture/answer.rs",
                            "range": {
                                "start": {"line": 10, "character": 2},
                                "end": {"line": 10, "character": 6},
                            },
                        }
                    ],
                }
            )
        elif method == "textDocument/hover":
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "result": {"contents": {"kind": "markdown", "value": "fixture hover"}},
                }
            )
        elif request_id is not None:
            write_message(
                {
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "error": {"code": -32601, "message": f"unsupported {method}"},
                }
            )


if __name__ == "__main__":
    sys.exit(main())
