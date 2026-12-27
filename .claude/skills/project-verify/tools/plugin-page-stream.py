"""The fixture backend of plugin-page-stream.sh: a page's live stream in the frames .wheel/stream.js plays."""
import array
import json
import math
import os
import struct
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

HERE = os.path.dirname(os.path.abspath(__file__))
seen = {}


def frame(kind, payload):
    return struct.pack(">BI", kind, len(payload)) + payload


def clip(codec):
    """The parameter sets and the access units of an Annex-B clip with one slice a picture."""
    with open(os.path.join(HERE, "demo." + codec), "rb") as f:
        units = [u.rstrip(b"\x00") for u in f.read().split(b"\x00\x00\x01")[1:]]
    sets, pictures, lead = {}, [], b""
    for u in units:
        kind = u[0] & 31 if codec == "h264" else (u[0] >> 1) & 63
        unit = b"\x00\x00\x00\x01" + u
        if kind in ((7, 8) if codec == "h264" else (32, 33, 34)):
            sets[kind] = unit
        elif kind in ((1, 5) if codec == "h264" else range(32)):
            pictures.append(lead + unit)
            lead = b""
        else:
            lead += unit
    return bytes([1 if codec == "h264" else 2]) + b"".join(sets[k] for k in sorted(sets)), pictures


# 1/60 s of a 440 Hz tone too quiet to hear (a check makes no noise on the person's speakers): 800 stereo samples at 48 kHz, in two 10 ms-ish packets.
def tone(n):
    return array.array("h", (int(8 * math.sin(2 * math.pi * 440 * (n + i) / 48000)) for i in range(400) for _ in (0, 1))).tobytes()


class Pages(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def answer(self, status, body, kind="application/json"):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def keyed(self):
        if self.headers["Wheel-Key"] == os.environ["WHEEL_PLUGIN_KEY"]:
            return True
        self.answer(403, b"{}")
        return False

    def do_GET(self):
        if not self.keyed():
            return
        url = urlsplit(self.path)
        if url.path == "/web/stream":
            return self.stream(parse_qs(url.query)["codec"][0])
        kind = {"html": "text/html; charset=utf-8", "js": "text/javascript"}
        stem, _, ext = url.path.rpartition(".")
        if stem in ("/web/h264", "/web/hevc") and ext in kind:
            with open(HERE + url.path, "rb") as f:
                return self.answer(200, f.read(), kind[ext])
        self.answer(404, b"{}")

    def stream(self, codec):
        sets, pictures = clip(codec)
        self.send_response(200)
        self.send_header("Content-Type", "application/vnd.wheel.stream")
        self.send_header("Connection", "close")
        self.end_headers()
        start = time.monotonic()
        try:
            for n in range(1 << 30):
                time.sleep(max(0, start + n / 60 - time.monotonic()))
                out = b""
                if n % len(pictures) == 0:
                    out += frame(1, sets)
                out += frame(2, struct.pack(">Q", n * 1000000 // 60) + pictures[n % len(pictures)])
                for half in (0, 400):
                    out += frame(3, struct.pack(">IB", 48000, 2) + tone(n * 800 + half))
                if n % 15 == 0:
                    out += frame(5, json.dumps({"sent": time.time() * 1000}).encode())
                self.wfile.write(out)
                self.wfile.flush()
        except OSError:
            pass

    def do_POST(self):
        if not self.keyed():
            return
        report = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        seen[("phone_" if report["phone"] else "mac_") + report["codec"]] = report
        self.answer(200, b"{}")


server = ThreadingHTTPServer(("127.0.0.1", int(os.environ["WHEEL_PLUGIN_PORT"])), Pages)
threading.Thread(target=server.serve_forever, daemon=True).start()


def send(message):
    body = json.dumps(dict(message, jsonrpc="2.0")).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


while True:
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit()
        if not line.strip():
            break
        name, _, value = line.decode().partition(":")
        if name.lower() == "content-length":
            length = int(value)
    message = json.loads(sys.stdin.buffer.read(length))
    if message.get("method") == "initialize":
        send({"id": message["id"], "result": {"feeds": [], "actions": ["seen"]}})
    elif message.get("method") == "action/invoke":
        send({"id": message["id"], "result": seen})
