#!/usr/bin/env python3
"""A fake OpenAI-compatible service for lite-chat's tests.

    fake_openai.py SCRIPT.json LOG.jsonl

Prints the port it listens on (127.0.0.1), then answers:

- GET /v1/models: a fixed list.
- POST /v1/chat/completions with tools (the agent loop): the next entry of
  the script's "responses", streamed as server-sent events (or as one JSON
  answer when the request does not stream, or the entry says "whole").
- POST /v1/chat/completions without tools (a title, a summary, the closing
  reply asked with tool_choice "none" still has tools): the script's "quick"
  text.

Every request body is appended to LOG as one JSON line.

A response entry:
  text, reasoning      what the model writes (streamed in "chunks" pieces)
  calls                [{"name": ..., "args": {...} or "raw text"}]: native calls
  status, error        an HTTP error with an OpenAI-style message
  refuse_extras        answer 400 while the body carries optional fields
  refuse_images        answer 400 while a message carries a picture
  delay, chunk_delay   seconds before the first byte, between pieces
"""

import json
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

script = json.load(open(sys.argv[1], encoding="utf-8"))
log_path = sys.argv[2]
responses = list(script.get("responses", []))
lock = threading.Lock()
EXTRAS = ("reasoning_effort", "thinking", "stream_options", "chat_template_kwargs")


def pieces(text, n):
    if not text:
        return []
    n = max(1, min(n, len(text)))
    step = -(-len(text) // n)
    return [text[i:i + step] for i in range(0, len(text), step)]


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def send_json(self, status, obj):
        body = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.endswith("/models"):
            self.send_json(200, {"data": [{"id": "fake-small"}, {"id": "fake-large"}]})
        else:
            self.send_json(404, {"error": {"message": "not found"}})

    def do_POST(self):
        n = int(self.headers.get("Content-Length", "0"))
        body = json.loads(self.rfile.read(n) or b"{}")
        if not self.path.endswith("/chat/completions"):
            return self.send_json(404, {"error": {"message": "not found"}})
        with lock:
            with open(log_path, "a", encoding="utf-8") as f:
                f.write(json.dumps(body) + "\n")
        if not body.get("tools"):
            return self.answer(body, {"text": script.get("quick", "Test chat")})
        with lock:
            entry = responses.pop(0) if responses else {"text": "OK."}
        if entry.get("refuse_images") and any(isinstance(m.get("content"), list) for m in body.get("messages", [])):
            with lock:
                responses.insert(0, entry)
            return self.send_json(400, {"error": {"message": "this model does not support image input"}})
        if entry.get("refuse_extras") and any(k in body for k in EXTRAS):
            with lock:
                responses.insert(0, entry)
            return self.send_json(400, {"error": {"message": "unknown field: reasoning_effort"}})
        if entry.get("status"):
            return self.send_json(entry["status"], {"error": {"message": entry.get("error", "failed")}})
        time.sleep(entry.get("delay", 0))
        self.answer(body, entry)

    def answer(self, body, e):
        calls = e.get("calls", [])
        native = [
            {"id": f"call_{i}", "type": "function",
             "function": {"name": c["name"], "arguments": c["args"] if isinstance(c["args"], str) else json.dumps(c["args"])}}
            for i, c in enumerate(calls)
        ]
        if not body.get("stream") or e.get("whole"):
            msg = {"role": "assistant", "content": e.get("text", "")}
            if native:
                msg["tool_calls"] = native
            if e.get("reasoning"):
                msg["reasoning_content"] = e["reasoning"]
            return self.send_json(200, {"choices": [{"index": 0, "message": msg, "finish_reason": "tool_calls" if native else "stop"}],
                                        "usage": {"prompt_tokens": 100, "completion_tokens": 10}})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        gap = e.get("chunk_delay", 0)

        def event(delta, finish=None):
            obj = {"choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
            self.wfile.write(b"data: " + json.dumps(obj).encode() + b"\n\n")
            self.wfile.flush()
            if gap:
                time.sleep(gap)

        try:
            for p in pieces(e.get("reasoning", ""), e.get("chunks", 3)):
                event({"reasoning_content": p})
            for p in pieces(e.get("text", ""), e.get("chunks", 4)):
                event({"content": p})
            for i, c in enumerate(native):
                args = c["function"]["arguments"]
                half = len(args) // 2
                event({"tool_calls": [{"index": i, "id": c["id"], "type": "function", "function": {"name": c["function"]["name"], "arguments": args[:half]}}]})
                event({"tool_calls": [{"index": i, "function": {"arguments": args[half:]}}]})
            event({}, "tool_calls" if native else "stop")
            if body.get("stream_options", {}).get("include_usage"):
                self.wfile.write(b'data: {"choices": [], "usage": {"prompt_tokens": 120, "completion_tokens": 12, "prompt_cache_hit_tokens": 64}}\n\n')
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass
        self.close_connection = True


server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print(server.server_address[1], flush=True)
server.serve_forever()
