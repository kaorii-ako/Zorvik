#!/usr/bin/env python3
import http.server, json, time, sys

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 8765

class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path in ("/health", "/healthz", "/v1/health"):
            self.send_response(200); self.end_headers(); self.wfile.write(b"ok"); return
        if self.path.startswith("/v1/models"):
            self.send_response(200); self.send_header("Content-Type","application/json"); self.end_headers()
            self.wfile.write(json.dumps({"data":[{"id":"mock-model"}]}).encode()); return
        self.send_response(404); self.end_headers()

    def do_POST(self):
        n = int(self.headers.get("Content-Length","0"))
        body = self.rfile.read(n) if n else b""
        if self.path.endswith("chat/completions"):
            self.send_response(200)
            self.send_header("Content-Type","text/event-stream")
            self.send_header("Cache-Control","no-cache")
            self.end_headers()
            chunks = [
                {"choices":[{"delta":{"role":"assistant","content":"OK"},"index":0}]},
                {"choices":[{"delta":{},"finish_reason":"stop","index":0}],"usage":{"prompt_tokens":10,"completion_tokens":1,"total_tokens":11}},
            ]
            for c in chunks:
                self.wfile.write(f"data: {json.dumps(c)}\n\n".encode()); self.wfile.flush(); time.sleep(0.01)
            self.wfile.write(b"data: [DONE]\n\n"); self.wfile.flush(); return
        self.send_response(404); self.end_headers()

    def log_message(self, *a): pass

if __name__ == "__main__":
    http.server.ThreadingHTTPServer.allow_reuse_address = True
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", PORT), H)
    print(f"mock server on {PORT}", flush=True)
    srv.serve_forever()
EOF