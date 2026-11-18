#!/usr/bin/env python3
"""Scripted DeepSeek Messages SSE endpoint for scripts/tui-skill-smoke.sh.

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


if __name__ == "__main__":
    sys.exit(main())
