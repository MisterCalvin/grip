#!/usr/bin/env python3
"""Tiny HTTP server for the gRIP plugin tests (python3 mock_server.py PORT)."""
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def reply(self, status, body, content_type="text/plain"):
        data = body if isinstance(body, bytes) else body.encode()
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def route(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length else b""
        if self.path == "/hello":
            self.reply(200, "hello")
        elif self.path == "/echo":
            self.reply(200, json.dumps({
                "method": self.command,
                "body": body.decode("utf-8", "replace"),
                "x-test": self.headers.get("X-Test", ""),
                "user-agent": self.headers.get("User-Agent", ""),
                "content-type": self.headers.get("Content-Type", ""),
            }), "application/json")
        elif self.path == "/slow":
            time.sleep(3)
            self.reply(200, "late")
        elif self.path == "/missing":
            self.reply(404, "not here")
        else:
            self.reply(500, "unknown path")

    def route_quietly(self):
        try:
            self.route()
        except (BrokenPipeError, ConnectionResetError):
            pass  # the client cancelled or timed out

    do_GET = do_POST = do_PUT = do_DELETE = route_quietly


if __name__ == "__main__":
    ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
