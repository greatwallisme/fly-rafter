#!/usr/bin/env python3
"""Scripted DeepSeek Messages SSE endpoint for scripts/tui-smoke.sh.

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

# The adopted-session followup probe (scripts/tui-smoke.sh step 5f): the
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
            # The adopted-session followup probe (scripts/tui-smoke.sh step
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


if __name__ == "__main__":
    main()
