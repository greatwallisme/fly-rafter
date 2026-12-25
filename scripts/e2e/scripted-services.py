#!/usr/bin/env python3
"""Scripted external services for the e2e smoke scripts.

Usage: python3 scripts/e2e/scripted-services.py <command> [args...]
Commands: tui-smoke, tui-preset-tools, tui-skill, lsp.
"""

from __future__ import annotations

import sys

def _cmd_tui_smoke(argv):
    """Run the migrated tui-smoke-server.py server."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        """Scripted DeepSeek Messages SSE endpoint for scripts/e2e/tui-smoke.sh.

        Binds an ephemeral loopback port, writes it to --port-file, then serves one
        scripted exchange per request in order. The script walks the TUI through an
        ask_user_question card, three same-command escalations (y, a, then the
        allowlist auto-approval), one different-command escalation (n), and a final
        markdown stream whose table is held back until its closing chunk arrives.

        Extra requests past the script receive a plain end_turn answer so a run can
        never hang on the scripted endpoint.
        """

        import argparse
        import json
        import sys
        import time
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

        PREAMBLE = (
            ': ping\n\n'
            'event: message_start\n'
            'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}\n\n'
        )


        def tool_call(call_id, name, arguments):
            return PREAMBLE + (
                'event: content_block_start\ndata: '
                + json.dumps(
                    {
                        "type": "content_block_start",
                        "index": 0,
                        "content_block": {"type": "tool_use", "id": call_id, "name": name, "input": {}},
                    }
                )
                + "\n\n"
                + 'event: content_block_delta\ndata: '
                + json.dumps(
                    {
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": {"type": "input_json_delta", "partial_json": json.dumps(arguments)},
                    }
                )
                + "\n\n"
                + 'event: content_block_stop\ndata: {"type":"content_block_stop","index":0}\n\n'
                + 'event: message_delta\ndata: '
                + json.dumps({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 9}})
                + "\n\n"
                + 'event: message_stop\ndata: {"type":"message_stop"}\n\n'
            )


        def text_chunks(chunks):
            body = [PREAMBLE]
            body.append(
                'event: content_block_start\ndata: {"type":"content_block_start","index":0,'
                '"content_block":{"type":"text","text":""}}\n\n'
            )
            for chunk in chunks:
                body.append(
                    'event: content_block_delta\ndata: '
                    + json.dumps(
                        {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": chunk}}
                    )
                    + "\n\n"
                )
            body.append('event: content_block_stop\ndata: {"type":"content_block_stop","index":0}\n\n')
            body.append(
                'event: message_delta\ndata: '
                + json.dumps({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 9}})
                + "\n\n"
            )
            body.append('event: message_stop\ndata: {"type":"message_stop"}\n\n')
            return "".join(body)


        APPROVAL_ONE = "echo smoke-one"
        APPROVAL_TWO = "echo smoke-two"
        APPROVAL_PREFIX = "echo smoke-two --more"
        APPROVAL_DENIED = "printf smoke-denied"


        def escalation(command):
            return {
                "description": "Run the smoke approval command",
                "command": command,
                "sandbox_permissions": "danger-full-access",
                "justification": "The smoke script needs the wider mode to prove the approval card.",
            }


        ESCALATION_ARGS = escalation(APPROVAL_ONE)
        ESCALATION_TWO_ARGS = escalation(APPROVAL_TWO)
        ESCALATION_PREFIX_ARGS = escalation(APPROVAL_PREFIX)
        ESCALATION_B_ARGS = escalation(APPROVAL_DENIED)

        # (response body, delay-before-close seconds). The holdback body streams its
        # first text chunk, then sleeps so the script can capture the withheld table.
        SCRIPT = [
            (
                tool_call(
                    "call-q1",
                    "ask_user_question",
                    {
                        "questions": [
                            {
                                "id": "q1",
                                "header": "Color",
                                "question": "Pick a color",
                                "options": [{"label": "Red"}, {"label": "Blue"}],
                            }
                        ]
                    },
                ),
                0.0,
            ),
            (tool_call("call-b1", "bash", ESCALATION_ARGS), 0.0),
            (tool_call("call-b2", "bash", ESCALATION_TWO_ARGS), 0.0),
            (tool_call("call-b3", "bash", ESCALATION_PREFIX_ARGS), 0.0),
            (tool_call("call-b4", "bash", ESCALATION_B_ARGS), 0.0),
            (
                text_chunks(
                    [
                        "Here is the table:\n| half | table",
                        " |\n| --- | --- |\n| a | b |\n\nAll done.",
                    ]
                ),
                0.0,
            ),
        ]

        FALLBACK = text_chunks(["smoke complete"])

        # The adopted-session followup probe (scripts/e2e/tui-smoke.sh step 5f): the
        # prompt marker and its content-matched reply.
        ADOPT_PROMPT = "adopt followup after resume"
        ADOPT_REPLY = text_chunks(["adopt followup answered"])


        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.0"

            def log_message(self, format, *args):  # noqa: A002 - the stdlib signature
                sys.stderr.write("%s - %s\n" % (self.address_string(), format % args))

            def do_POST(self):  # noqa: N802 - the stdlib signature
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length).decode("utf-8", "replace")
                if '"purpose":"session-title"' in body or (
                    "Create a concise title for an AI coding-assistant session" in body
                ):
                    # The auxiliary title request errors: the record stays logged
                    # and the provider work cancels without consuming a script
                    # entry. The M1 assembly mounts no extensions service, so the
                    # `purpose` marker never serializes into the body — match the
                    # verbatim title system prompt instead.
                    self.send_response(500)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                if ADOPT_PROMPT in body:
                    # The adopted-session followup probe (scripts/e2e/tui-smoke.sh step
                    # 5f): content-matched so the reply is independent of how many
                    # script entries earlier steps consumed.
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream")
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.wfile.write(ADOPT_REPLY.encode())
                    self.wfile.flush()
                    return
                index = self.server.served
                self.server.served += 1
                payload, delay = SCRIPT[index] if index < len(SCRIPT) else (FALLBACK, 0.0)
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.send_header("Connection", "close")
                self.end_headers()
                if index == len(SCRIPT) - 1:
                    # The final markdown stream pauses after the half-table chunk so
                    # the smoke script can capture the pane mid-holdback.
                    parts = payload.split("\n\n")
                    split_at = next(
                        i for i, part in enumerate(parts) if "| half | table" in part
                    )
                    early = "\n\n".join(parts[: split_at + 1]) + "\n\n"
                    late = "\n\n".join(parts[split_at + 1 :])
                    self.wfile.write(early.encode())
                    self.wfile.flush()
                    time.sleep(1.5)
                    self.wfile.write(late.encode())
                    self.wfile.flush()
                else:
                    self.wfile.write(payload.encode())
                    self.wfile.flush()
                if delay:
                    time.sleep(delay)

            def do_GET(self):  # noqa: N802 - the stdlib signature
                self.send_response(404)
                self.end_headers()


        def main():
            parser = argparse.ArgumentParser()
            parser.add_argument("--port-file", required=True)
            args = parser.parse_args()
            server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
            server.served = 0
            with open(args.port_file, "w", encoding="utf-8") as handle:
                handle.write(str(server.server_address[1]))
            try:
                server.serve_forever()
            except KeyboardInterrupt:
                server.server_close()
        return main()
    finally:
        sys.argv = _saved_argv

def _cmd_tui_preset_tools(argv):
    """Run the migrated tui-preset-tools-server.py server."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        """Provider-faithful DeepSeek Messages endpoint for the per-preset tool-set
        smoke (scripts/e2e/tui-preset-tools-smoke.sh).

        Unlike the tui-smoke scenario (a scripted exchange), this endpoint:
          * records every non-title request's model-facing tool name set to the
            --capture file (one JSON object per line), and
          * rejects the WHOLE request like the real DeepSeek API when any tool's
            input_schema carries a non-JSON-Schema ``type`` word (the 2026-11-29
            cordis_inspect_query class), so a schema regression fails the smoke at
            the wire instead of silently passing.

        Every accepted request answers a plain end_turn text stream.
        """

        import argparse
        import json
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

        VALID_TYPES = {"object", "array", "string", "number", "integer", "boolean", "null"}

        REPLY = (
            ": ping\n\n"
            'event: message_start\ndata: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}\n\n'
            'event: content_block_start\ndata: {"type":"content_block_start","index":0,'
            '"content_block":{"type":"text","text":""}}\n\n'
            'event: content_block_delta\ndata: {"type":"content_block_delta","index":0,'
            '"delta":{"type":"text_delta","text":"ok"}}\n\n'
            'event: content_block_stop\ndata: {"type":"content_block_stop","index":0}\n\n'
            'event: message_delta\ndata: {"type":"message_delta","delta":{"stop_reason":"end_turn"},'
            '"usage":{"output_tokens":1}}\n\n'
            'event: message_stop\ndata: {"type":"message_stop"}\n\n'
        )

        # The read-image probe turn: the model asks for the tool, then the next
        # request must carry the returned image block.
        REPLY_READ_IMAGE_CALL = (
            ": ping\n\n"
            'event: message_start\ndata: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}\n\n'
            'event: content_block_start\ndata: {"type":"content_block_start","index":0,'
            '"content_block":{"type":"tool_use","id":"read-image-probe","name":"read_image","input":{}}}\n\n'
            'event: content_block_delta\ndata: {"type":"content_block_delta","index":0,'
            '"delta":{"type":"input_json_delta","partial_json":"{\\"file_path\\":\\"__IMAGE_PATH__\\"}"}}\n\n'
            'event: content_block_stop\ndata: {"type":"content_block_stop","index":0}\n\n'
            'event: message_delta\ndata: {"type":"message_delta","delta":{"stop_reason":"tool_use"},'
            '"usage":{"output_tokens":1}}\n\n'
            'event: message_stop\ndata: {"type":"message_stop"}\n\n'
        )

        READ_IMAGE_PROBE = "READ_IMAGE_PROBE"


        def probe_reply(raw):
            """Builds the read-image call for this probe, using the message's path."""
            start = raw.find("<read-image-path>")
            end = raw.find("</read-image-path>", start + 1) if start >= 0 else -1
            path = raw[start + len("<read-image-path>"):end] if start >= 0 and end >= 0 else ""
            quoted = json.dumps(path)[1:-1]
            return REPLY_READ_IMAGE_CALL.replace("__IMAGE_PATH__", quoted)


        def contains_image(node):
            """Finds one content `image` block anywhere in the request document."""
            if isinstance(node, dict):
                if node.get("type") == "image":
                    return True
                return any(contains_image(value) for value in node.values())
            if isinstance(node, list):
                return any(contains_image(value) for value in node)
            return False



        def first_bad_type(node):
            """Returns the first ``type`` word outside the JSON Schema set."""
            if isinstance(node, dict):
                word = node.get("type")
                if isinstance(word, str) and word not in VALID_TYPES:
                    return word
                for value in node.values():
                    found = first_bad_type(value)
                    if found:
                        return found
            elif isinstance(node, list):
                for value in node:
                    found = first_bad_type(value)
                    if found:
                        return found
            return None


        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.0"

            def log_message(self, *args):  # silence the per-request log
                pass

            def _json(self, status, payload):
                body = json.dumps(payload).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):  # noqa: N802 - the stdlib signature
                length = int(self.headers.get("Content-Length") or 0)
                raw = self.rfile.read(length).decode("utf-8", "replace")
                if "session-title" in raw or "Create a concise title" in raw:
                    # The title request is auxiliary; error it (the smoke ignores it).
                    self.send_response(500)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                try:
                    parsed = json.loads(raw)
                except json.JSONDecodeError:
                    self._json(400, {"error": {"message": "unparsable body", "type": "invalid_request_error"}})
                    return
                tools = parsed.get("tools") or []
                names = [tool.get("name") for tool in tools]
                for tool in tools:
                    bad = first_bad_type(tool.get("input_schema"))
                    if bad:
                        message = (
                            "Invalid schema for function '%s': \"%s\" is not valid under any of the "
                            "schemas listed in the 'anyOf' keyword" % (tool.get("name"), bad)
                        )
                        with open(self.server.capture, "a", encoding="utf-8") as handle:
                            handle.write(json.dumps({"error": message, "tools": names}) + "\n")
                        self._json(400, {"error": {"message": message, "type": "invalid_request_error", "code": "INVALID_REQUEST"}})
                        return
                with open(self.server.capture, "a", encoding="utf-8") as handle:
                    handle.write(
                        json.dumps(
                            {
                                "ok": True,
                                "tools": names,
                                "probe": READ_IMAGE_PROBE in raw,
                                "image": contains_image(parsed),
                            }
                        )
                        + "\n"
                    )
                reply = probe_reply(raw) if READ_IMAGE_PROBE in raw else REPLY
                if READ_IMAGE_PROBE in raw and contains_image(parsed):
                    reply = REPLY
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(reply.encode())
                self.wfile.flush()

            def do_GET(self):  # noqa: N802 - the stdlib signature
                self.send_response(404)
                self.end_headers()


        def main():
            parser = argparse.ArgumentParser()
            parser.add_argument("--port-file", required=True)
            parser.add_argument("--capture", required=True)
            args = parser.parse_args()
            server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
            server.capture = args.capture
            open(args.capture, "w", encoding="utf-8").close()
            with open(args.port_file, "w", encoding="utf-8") as handle:
                handle.write(str(server.server_address[1]))
            try:
                server.serve_forever()
            except KeyboardInterrupt:
                server.server_close()
        return main()
    finally:
        sys.argv = _saved_argv

def _cmd_tui_skill(argv):
    """Run the migrated tui-skill-smoke-server.py server."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        """Scripted DeepSeek Messages SSE endpoint for scripts/e2e/tui-skill-smoke.sh.

        Every request is answered with the same short plain-text stream. The smoke
        probe only needs the agent loop to start a turn and the request body to be
        observable: the skill assertions live in the TUI pane (`/` menu rows) and in
        the captured request bodies (the injected `<skill_content>` block).
        """

        import argparse
        import json
        import sys
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

        REPLY = (
            ': ping\n\n'
            'event: message_start\n'
            'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}\n\n'
            'event: content_block_start\n'
            'data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}\n\n'
            'event: content_block_delta\n'
            'data: {"type":"content_block_delta","index":0,'
            '"delta":{"type":"text_delta","text":"acknowledged"}}\n\n'
            'event: content_block_stop\n'
            'data: {"type":"content_block_stop","index":0}\n\n'
            'event: message_delta\n'
            'data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},'
            '"usage":{"output_tokens":3}}\n\n'
            'event: message_stop\n'
            'data: {"type":"message_stop"}\n\n'
        )


        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_args):
                return

            def do_POST(self):  # noqa: N802 - the stdlib signature
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length).decode("utf-8", "replace")
                record = self.server.requests
                record.append(body)
                with open(self.server.capture, "a", encoding="utf-8") as handle:
                    handle.write(json.dumps(body) + "\n")
                if '"purpose":"session-title"' in body or (
                    "Create a concise title for an AI coding-assistant session" in body
                ):
                    # The auxiliary title request errors so it never consumes the
                    # turn budget; the record stays logged.
                    self.send_response(500)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.send_header("Connection", "close")
                self.send_header("Content-Length", str(len(REPLY.encode())))
                self.end_headers()
                self.wfile.write(REPLY.encode())
                self.wfile.flush()

            def do_GET(self):  # noqa: N802 - the stdlib signature
                self.send_response(404)
                self.send_header("Content-Length", "0")
                self.end_headers()


        def main():
            parser = argparse.ArgumentParser()
            parser.add_argument("--port-file", required=True)
            parser.add_argument("--capture", required=True)
            args = parser.parse_args()
            server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
            server.requests = []
            server.capture = args.capture
            with open(args.port_file, "w", encoding="utf-8") as handle:
                handle.write(str(server.server_address[1]))
            try:
                server.serve_forever()
            except KeyboardInterrupt:
                pass
            finally:
                server.server_close()
            return 0
        return main()
    finally:
        sys.argv = _saved_argv

def _cmd_lsp(argv):
    """Run the migrated lsp-fixture-server.py server."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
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
        return main()
    finally:
        sys.argv = _saved_argv



def _cmd_workflow_studio(argv):
    """Run the scripted endpoint for the Workflow Studio tmux smoke."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        import argparse
        import json
        import threading
        import time
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

        PREAMBLE = (
            ': ping\n\n'
            'event: message_start\n'
            'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}\n\n'
        )

        def text_body(text):
            return (
                PREAMBLE
                + 'event: content_block_start\ndata: {"type":"content_block_start","index":0,'
                '"content_block":{"type":"text","text":""}}\n\n'
                + 'event: content_block_delta\ndata: '
                + json.dumps({
                    "type": "content_block_delta",
                    "index": 0,
                    "delta": {"type": "text_delta", "text": text},
                })
                + "\n\n"
                + 'event: content_block_stop\ndata: {"type":"content_block_stop","index":0}\n\n'
                + 'event: message_delta\ndata: '
                + json.dumps({
                    "type": "message_delta",
                    "delta": {"stop_reason": "end_turn"},
                    "usage": {"output_tokens": 4},
                })
                + "\n\n"
                + 'event: message_stop\ndata: {"type":"message_stop"}\n\n'
            )

        def workflow_tool_body(arguments):
            return (
                PREAMBLE
                + 'event: content_block_start\ndata: '
                + json.dumps({
                    "type": "content_block_start",
                    "index": 0,
                    "content_block": {
                        "type": "tool_use",
                        "id": "toolu_studio_wf",
                        "name": "workflow",
                        "input": {},
                    },
                })
                + "\n\n"
                + 'event: content_block_delta\ndata: '
                + json.dumps({
                    "type": "content_block_delta",
                    "index": 0,
                    "delta": {
                        "type": "input_json_delta",
                        "partial_json": json.dumps(arguments),
                    },
                })
                + "\n\n"
                + 'event: content_block_stop\ndata: {"type":"content_block_stop","index":0}\n\n'
                + 'event: message_delta\ndata: '
                + json.dumps({
                    "type": "message_delta",
                    "delta": {"stop_reason": "tool_use"},
                    "usage": {"output_tokens": 9},
                })
                + "\n\n"
                + 'event: message_stop\ndata: {"type":"message_stop"}\n\n'
            )

        script = (
            "phase('Scan')\n"
            "const both = await parallel([() => agent('alpha task'), () => agent('beta task')])\n"
            "phase('Review')\n"
            "return both"
        )

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_args):
                return

            def do_POST(self):  # noqa: N802
                length = int(self.headers.get("Content-Length") or 0)
                body = self.rfile.read(length).decode("utf-8", "replace")
                with self.server.lock:
                    self.server.requests.append(body)
                if (
                    '"purpose":"session-title"' in body
                    or "Create a concise title for an AI coding-assistant session" in body
                    or "Generate the session title from this JSON array" in body
                ):
                    self.send_response(500)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                if "start studio workflow" in body:
                    with self.server.lock:
                        self.server.parent_turns += 1
                        turn = self.server.parent_turns
                    if turn == 1:
                        reply = workflow_tool_body({
                            "script": script,
                            "meta": {
                                "name": "audit",
                                "description": "studio audit",
                                "phases": [
                                    {"title": "Scan", "detail": "collect"},
                                    {"title": "Review", "detail": "check"},
                                ],
                            },
                            "run_in_background": True,
                        })
                    else:
                        reply = text_body("workflow started")
                elif "alpha task" in body or "beta task" in body:
                    label = "alpha" if "alpha task" in body else "beta"
                    with self.server.lock:
                        self.server.child_turns[label] += 1
                        turn = self.server.child_turns[label]
                    if turn == 1 or (label == "beta" and turn == 2):
                        time.sleep(30)
                    reply = text_body(f"{label} result {turn}")
                else:
                    reply = text_body("workflow started")
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Cache-Control", "no-cache")
                self.send_header("Connection", "close")
                self.send_header("Content-Length", str(len(reply.encode())))
                self.end_headers()
                self.wfile.write(reply.encode())
                self.wfile.flush()

            def do_GET(self):  # noqa: N802
                self.send_response(404)
                self.send_header("Content-Length", "0")
                self.end_headers()

        def main():
            parser = argparse.ArgumentParser()
            parser.add_argument("--port-file", required=True)
            parser.add_argument("--capture", required=False)
            args = parser.parse_args()
            server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
            server.requests = []
            server.lock = threading.Lock()
            server.parent_turns = 0
            server.child_turns = {"alpha": 0, "beta": 0}
            with open(args.port_file, "w", encoding="utf-8") as handle:
                handle.write(str(server.server_address[1]))
            try:
                server.serve_forever()
            except KeyboardInterrupt:
                pass
            finally:
                server.server_close()
            return 0

        return main()
    finally:
        sys.argv = _saved_argv

def _cmd_subagents_soak(argv):
    """Scripted Messages endpoint for scripts/e2e/tui-subagents-soak.sh.

    The parent model starts ``--children`` continuable subagents in one
    assistant turn and then keeps doing its own tool work. Every child
    streams text chunks and calls a short bash tool on each step, so the
    soak exercises concurrent streaming, tool dispatch, session appends
    and the subagent catalog/listing paths without any external provider.
    """
    import argparse
    import json
    import re
    import threading
    import time
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    PREAMBLE = (
        ': ping\n\n'
        'event: message_start\n'
        'data: {"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}\n\n'
    )

    def event(name, payload):
        return f"event: {name}\ndata: {json.dumps(payload)}\n\n"

    def tool_start(index, call_id, name, arguments):
        return (
            event(
                "content_block_start",
                {
                    "type": "content_block_start",
                    "index": index,
                    "content_block": {
                        "type": "tool_use",
                        "id": call_id,
                        "name": name,
                        "input": {},
                    },
                },
            )
            + event(
                "content_block_delta",
                {
                    "type": "content_block_delta",
                    "index": index,
                    "delta": {
                        "type": "input_json_delta",
                        "partial_json": json.dumps(arguments),
                    },
                },
            )
            + event("content_block_stop", {"type": "content_block_stop", "index": index})
        )

    def finish(stop_reason, output_tokens=9):
        return (
            event(
                "message_delta",
                {
                    "type": "message_delta",
                    "delta": {"stop_reason": stop_reason},
                    "usage": {"output_tokens": output_tokens},
                },
            )
            + event("message_stop", {"type": "message_stop"})
        )

    def multi_tool_parts(calls):
        parts = [(PREAMBLE, 0.0)]
        for index, (call_id, name, arguments) in enumerate(calls):
            parts.append((tool_start(index, call_id, name, arguments), 0.0))
        parts.append((finish("tool_use"), 0.0))
        return parts

    def streaming_tool_parts(chunks, chunk_delay_ms, call_id, name, arguments):
        parts = [(PREAMBLE, 0.0)]
        parts.append(
            (
                event(
                    "content_block_start",
                    {
                        "type": "content_block_start",
                        "index": 0,
                        "content_block": {"type": "text", "text": ""},
                    },
                ),
                0.0,
            )
        )
        delay = chunk_delay_ms / 1000.0
        for chunk in chunks:
            parts.append(
                (
                    event(
                        "content_block_delta",
                        {
                            "type": "content_block_delta",
                            "index": 0,
                            "delta": {"type": "text_delta", "text": chunk},
                        },
                    ),
                    delay,
                )
            )
        parts.append((event("content_block_stop", {"type": "content_block_stop", "index": 0}), 0.0))
        parts.append((tool_start(1, call_id, name, arguments), 0.0))
        parts.append((finish("tool_use"), 0.0))
        return parts

    def text_only_parts(text):
        return [
            (PREAMBLE, 0.0),
            (
                event(
                    "content_block_start",
                    {
                        "type": "content_block_start",
                        "index": 0,
                        "content_block": {"type": "text", "text": ""},
                    },
                ),
                0.0,
            ),
            (
                event(
                    "content_block_delta",
                    {
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": {"type": "text_delta", "text": text},
                    },
                ),
                0.0,
            ),
            (event("content_block_stop", {"type": "content_block_stop", "index": 0}), 0.0),
            (finish("end_turn", 4), 0.0),
        ]

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.0"

        def log_message(self, *_args):
            return

        def do_POST(self):  # noqa: N802
            length = int(self.headers.get("Content-Length") or 0)
            body = self.rfile.read(length).decode("utf-8", "replace")
            with self.server.lock:
                self.server.requests.append(body)
            if (
                '"purpose":"session-title"' in body
                or "Create a concise title for an AI coding-assistant session" in body
                or "Generate the session title from this JSON array" in body
            ):
                self.send_response(500)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return

            deadline_passed = (
                self.server.deadline is not None
                and time.monotonic() >= self.server.deadline
            )
            child = re.search(r"SOAK_CHILD:(\d+)", body)
            if child is not None:
                index = child.group(1)
                with self.server.lock:
                    self.server.child_turns[index] = (
                        self.server.child_turns.get(index, 0) + 1
                    )
                    turn = self.server.child_turns[index]
                if deadline_passed:
                    parts = text_only_parts(f"soak child {index} done")
                else:
                    chunks = [
                        f"soak child {index} step {turn} ",
                        "streaming ",
                        "tick ",
                        "payload ",
                        "still ",
                        "working ",
                        "on ",
                        "it. ",
                    ][: self.server.chunks]
                    parts = streaming_tool_parts(
                        chunks,
                        self.server.chunk_delay_ms,
                        f"call_soak_child_{index}_{turn}",
                        "bash",
                        {
                            "command": f"sleep 0.6; printf soak-child-{index}-{turn}",
                            "description": f"soak child {index} tick {turn}",
                        },
                    )
            elif "SOAK_PARENT" in body:
                with self.server.lock:
                    self.server.parent_turns += 1
                    turn = self.server.parent_turns
                if deadline_passed:
                    parts = text_only_parts("soak complete")
                elif turn == 1:
                    calls = [
                        (
                            f"call_soak_sub_{index}",
                            "subagent",
                            {
                                "description": f"soak child {index}",
                                "prompt": f"SOAK_CHILD:{index} keep working on the soak workload",
                            },
                        )
                        for index in range(1, self.server.children + 1)
                    ]
                    parts = multi_tool_parts(calls)
                elif turn % 3 == 0:
                    parts = multi_tool_parts(
                        [
                            (
                                f"call_soak_list_{turn}",
                                "list_agents",
                                {"scope": "descendants"},
                            )
                        ]
                    )
                else:
                    parts = multi_tool_parts(
                        [
                            (
                                f"call_soak_parent_{turn}",
                                "bash",
                                {
                                    "command": f"sleep 0.8; printf soak-parent-{turn}",
                                    "description": f"soak parent tick {turn}",
                                },
                            )
                        ]
                    )
            else:
                parts = text_only_parts("soak fallback")

            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Cache-Control", "no-cache")
            self.send_header("Connection", "close")
            self.end_headers()
            try:
                for payload, delay in parts:
                    self.wfile.write(payload.encode())
                    self.wfile.flush()
                    if delay > 0:
                        time.sleep(delay)
            except (BrokenPipeError, ConnectionResetError):
                return

        def do_GET(self):  # noqa: N802
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()

    def main():
        parser = argparse.ArgumentParser()
        parser.add_argument("--port-file", required=True)
        parser.add_argument("--children", type=int, default=6)
        parser.add_argument("--duration-ms", type=int, default=0)
        parser.add_argument("--chunk-delay-ms", type=int, default=25)
        parser.add_argument("--chunks", type=int, default=8)
        args = parser.parse_args(argv)
        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        server.requests = []
        server.lock = threading.Lock()
        server.parent_turns = 0
        server.child_turns = {}
        server.children = max(1, args.children)
        server.chunk_delay_ms = max(0, args.chunk_delay_ms)
        server.chunks = max(1, args.chunks)
        server.deadline = (
            time.monotonic() + args.duration_ms / 1000.0
            if args.duration_ms > 0
            else None
        )
        with open(args.port_file, "w", encoding="utf-8") as handle:
            handle.write(str(server.server_address[1]))
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
        finally:
            server.server_close()
        return 0

    return main()


COMMANDS = {
    "tui-smoke": _cmd_tui_smoke,
    "tui-preset-tools": _cmd_tui_preset_tools,
    "tui-skill": _cmd_tui_skill,
    "lsp": _cmd_lsp,
    "workflow-studio": _cmd_workflow_studio,
    "subagents-soak": _cmd_subagents_soak,
}

def main() -> int:
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        return 0 if len(sys.argv) >= 2 else 2
    action = COMMANDS.get(sys.argv[1])
    if action is None:
        print(f"scripted-services: unknown command: {sys.argv[1]}", file=sys.stderr)
        return 2
    result = action(sys.argv[2:])
    return int(result) if isinstance(result, int) else 0

if __name__ == "__main__":
    sys.exit(main())
