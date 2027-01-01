"""A stand-in OpenAI-compatible transcription server: answers every request
with one sentence and logs how much audio it was sent."""

import json
import re
import struct
import sys
from http.server import BaseHTTPRequestHandler
from socketserver import ThreadingTCPServer

PORT, LOG, TEXT = int(sys.argv[1]), sys.argv[2], sys.argv[3]


class Handler(BaseHTTPRequestHandler):
    def reply(self, body):
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log(self, line):
        with open(LOG, "a") as f:
            f.write(line + "\n")

    def do_GET(self):
        self.log(f"GET {self.path}")
        if self.path.endswith("/models"):
            self.reply({"object": "list", "data": [{"id": "fake-stt", "object": "model"}]})
        else:
            self.send_error(404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        wav = body.find(b"RIFF")
        rate = struct.unpack("<I", body[wav + 24 : wav + 28])[0] if wav >= 0 else 0
        seconds = (len(body) - wav) / 2 / rate if rate else 0
        model = re.search(rb'name="model"\r\n\r\n([^\r]*)', body)
        self.log(f"POST {self.path} {seconds:.1f}s of audio, model {model and model[1].decode()}")
        self.reply({"text": TEXT})

    def log_message(self, *args):
        pass


ThreadingTCPServer(("127.0.0.1", PORT), Handler).serve_forever()
