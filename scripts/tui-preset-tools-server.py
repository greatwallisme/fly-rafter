#!/usr/bin/env python3
"""Provider-faithful DeepSeek Messages endpoint for the per-preset tool-set
smoke (scripts/tui-preset-tools-smoke.sh).

Unlike scripts/tui-smoke-server.py (a scripted exchange), this endpoint:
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


if __name__ == "__main__":
    main()
