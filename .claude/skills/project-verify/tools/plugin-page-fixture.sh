#!/usr/bin/env bash
# The plugins the plugin page checks show (ADR-0080). Source it after lib.sh; never run it.
#
# plugin_pages <project>: writes three packages into the project:
#   served  a page two folders down, on the port wheeld gives its backend. The page takes a
#           stylesheet and a script by relative address, reads an event stream, posts a form, then
#           posts what it saw to the backend, which keeps it for the agent action `served.seen`.
#   folder  the same kind of page with no backend: wheeld serves it from the package.
#   script  a pane that runs a Luau script.
plugin_pages() {
  local at="$1/.wheel/plugins"
  mkdir -p "$at/served/web/pages" "$at/folder/web/pages" "$at/script"
  cat >"$at/served/wheel-plugin.toml" <<'TOML'
[plugin]
id = "served"
version = "1.0.0"

[[pane]]
id = "main"
title = "Served by its backend"
page = "web/pages/index.html"
watch = ["web/*"]

[backend]
command = "exec python3 backend.py"
restart = "always"

[agent]
actions = ["seen"]
TOML
  cat >"$at/served/backend.py" <<'PY'
import json, os, sys, threading, time, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = os.path.dirname(os.path.abspath(__file__))
KINDS = {".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript"}
seen = []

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
        path = self.path.partition("?")[0]
        if path == "/ticks":
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            try:
                for n in range(1, 100000):
                    self.wfile.write(b"data: %d\n\n" % n)
                    self.wfile.flush()
                    time.sleep(0.3)
            except OSError:
                pass
            return
        file = os.path.normpath(HERE + path)
        if not file.startswith(HERE + "/web/") or not os.path.isfile(file):
            return self.answer(404, b"{}")
        with open(file, "rb") as f:
            self.answer(200, f.read(), KINDS.get(os.path.splitext(file)[1], "application/octet-stream"))

    def do_POST(self):
        if not self.keyed():
            return
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/seen":
            seen.append(body)
        about = {k: urllib.parse.unquote(self.headers["Wheel-" + k]) for k in ("Pane", "Space", "Project", "Dir")}
        self.answer(200, json.dumps({"echo": body, "about": about, "pid": os.getpid()}).encode())

def listen():
    server = ThreadingHTTPServer(("127.0.0.1", int(os.environ["WHEEL_PLUGIN_PORT"])), Pages)
    threading.Thread(target=server.serve_forever, daemon=True).start()

# A file named `late` beside it makes it open its port two seconds after it answers wheeld.
if os.path.exists(os.path.join(HERE, "late")):
    threading.Timer(2, listen).start()
else:
    listen()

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
        send({"id": message["id"], "result": {"seen": seen, "pid": os.getpid()}})
PY
  cat >"$at/served/web/pages/index.html" <<'HTML'
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Served by its backend</title>
<link rel="stylesheet" href="../look.css">
<h1>Served by its backend</h1>
<dl>
  <dt>Stylesheet</dt><dd id="styled">waiting</dd>
  <dt>Event stream</dt><dd id="ticks">waiting</dd>
  <dt>Post</dt><dd id="posted">waiting</dd>
  <dt>Pane</dt><dd id="pane">waiting</dd>
  <dt>Process</dt><dd id="pid">waiting</dd>
</dl>
<script src="../page.js"></script>
</html>
HTML
  cat >"$at/served/web/look.css" <<'CSS'
body { margin: 0; padding: 24px; font: 17px/1.5 system-ui; background: rgb(18, 74, 60); color: white; }
h1 { font-size: 24px; }
dt { opacity: 0.7; }
dd { margin: 0 0 12px; }
CSS
  cat >"$at/served/web/page.js" <<'JS'
const show = (id, text) => { document.getElementById(id).textContent = text }
const post = async (path, body) => (await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) })).json()
const saw = { phone: /iPhone/.test(navigator.userAgent), at: location.pathname, background: getComputedStyle(document.body).backgroundColor }
show('styled', saw.background)
const ticks = new EventSource('../../ticks')
const ticked = new Promise((done) => {
  ticks.onmessage = (e) => { show('ticks', e.data); if (Number(e.data) >= 3) done(Number(e.data)) }
})
;(async () => {
  const answer = await post('../../echo', { word: 'grün' })
  saw.posted = answer.echo.word
  saw.about = answer.about
  show('posted', saw.posted)
  show('pane', answer.about.Pane)
  show('pid', answer.pid)
  saw.ticks = await ticked
  await post('../../seen', saw)
})()
JS
  cat >"$at/folder/wheel-plugin.toml" <<'TOML'
[plugin]
id = "folder"
version = "1.0.0"

[[pane]]
id = "main"
title = "Served from its folder"
page = "web/pages/index.html"
watch = ["web/*"]
TOML
  cat >"$at/folder/web/pages/index.html" <<'HTML'
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Served from its folder</title>
<link rel="stylesheet" href="../look.css">
<h1>Served from its folder</h1>
<p id="word">version one</p>
</html>
HTML
  sed 's/rgb(18, 74, 60)/rgb(74, 40, 96)/' "$at/served/web/look.css" >"$at/folder/web/look.css"
  cat >"$at/script/wheel-plugin.toml" <<'TOML'
[plugin]
id = "script"
version = "1.0.0"

[[pane]]
id = "main"
title = "Runs a script"
script = "main.luau"
TOML
  cp "$REPO/daemon/plugins/sample/main.luau" "$at/script/main.luau"
}

# seen <jq filter>: what the served plugin's pages posted, asked as an agent asks: the action the
# manifest grants, from agent pane $AGENT, over the backend's JSON-RPC.
seen() { w plugin action "$AGENT" served.seen 2>/dev/null | jq -r "$1" 2>/dev/null; }
# saw <seconds> <jq filter> <text>: waits until `seen <filter>` prints the text.
saw() {
  local i
  for i in $(seq 1 $(($1 * 5))); do [ "$(seen "$2")" = "$3" ] && return 0; sleep 0.2; done
  echo "wanted $3, got $(seen "$2"); all: $(seen .)"; return 1
}
