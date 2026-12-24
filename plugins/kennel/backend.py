"""The kennel plugin's backend: the page over HTTP on the port wheeld gave it, and the kennel.* feeds and actions.

The commands themselves are run by Wheel's command backend, `wheel-commands`, as a child in commands/: this process
passes wheeld's JSON-RPC to it, and subscribes and invokes for the page on the same connection, so an action from either
side runs every feed again for both.
"""
import hmac
import itertools
import json
import os
import queue
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlsplit

HERE = os.path.dirname(os.path.abspath(__file__))
WEB = os.path.join(HERE, "web")
FILES = {
    "index.html": "text/html; charset=utf-8",
    "app.js": "text/javascript; charset=utf-8",
    "style.css": "text/css; charset=utf-8",
}
ROUTE_ACTIONS = ("route_add", "route_rm")
VAULT_ACTIONS = ("vault_add", "vault_unlink", "vault_install", "vault_copy", "vault_update", "vault_rm")
SECTIONS = ("skills", "guidance", "permissions", "hooks", "mcp")
KEEPALIVE = 10


def apply_patch(doc, patch):
    """`doc` after the RFC 6902 `add`, `remove` and `replace` operations a feed's patch holds, without changing `doc`."""
    for op in patch:
        keys = [k.replace("~1", "/").replace("~0", "~") for k in op["path"].split("/")[1:]]
        if not keys:
            doc = op.get("value")
            continue
        doc = top = doc.copy()
        for key in keys[:-1]:
            key = int(key) if isinstance(top, list) else key
            top[key] = top[key].copy()
            top = top[key]
        last = keys[-1]
        if isinstance(top, list):
            i = len(top) if last == "-" else int(last)
            if op["op"] == "add":
                top.insert(i, op["value"])
            elif op["op"] == "remove":
                del top[i]
            else:
                top[i] = op["value"]
        elif op["op"] == "remove":
            del top[last]
        else:
            top[last] = op["value"]
    return doc


def feed_key(feed, params):
    return feed, json.dumps(params or {}, sort_keys=True)


class Feeds:
    """Each (feed, params) anyone reads: subscribed in the child once, its value kept for whoever comes later."""

    def __init__(self, child_send, wheeld_send):
        self.child_send, self.wheeld_send = child_send, wheeld_send
        self.lock = threading.Lock()
        self.subs = {}
        # Each feed's last value, for a page that opens before the command has run again, as a client keeps one.
        self.last = {}

    def subscribe(self, feed, params, sink):
        """`sink` is "wheeld" or a page stream's `put(value)`."""
        key = feed_key(feed, params)
        with self.lock:
            sub = self.subs.get(key)
            if sub is None:
                sub = self.subs[key] = {"feed": feed, "params": params, "sinks": [], "value": None}
                self.child_send({"jsonrpc": "2.0", "method": "feed/subscribe", "params": {"feed": feed, "params": params}})
            sub["sinks"].append(sink)
            if sub["value"] is None and sink != "wheeld" and key in self.last:
                sink(self.last[key])
            if sub["value"] is not None:
                if sink == "wheeld":
                    self.wheeld_send({"jsonrpc": "2.0", "method": "feed/update",
                                      "params": {"feed": feed, "params": params, "value": sub["value"]}})
                else:
                    sink(sub["value"])

    def unsubscribe(self, feed, params, sink):
        key = feed_key(feed, params)
        with self.lock:
            sub = self.subs.get(key)
            if sub is None or sink not in sub["sinks"]:
                return
            sub["sinks"].remove(sink)
            if not sub["sinks"]:
                del self.subs[key]
                self.child_send({"jsonrpc": "2.0", "method": "feed/unsubscribe", "params": {"feed": feed, "params": sub["params"]}})

    def update(self, message):
        """One `feed/update` from the child."""
        p = message["params"]
        with self.lock:
            key = feed_key(p["feed"], p.get("params"))
            sub = self.subs.get(key)
            # A patch read before this subscription's first whole value belongs to the one dropped before it.
            if sub is None or ("patch" in p and sub["value"] is None):
                return
            sub["value"] = self.last[key] = apply_patch(sub["value"], p["patch"]) if "patch" in p else p["value"]
            for sink in sub["sinks"]:
                if sink == "wheeld":
                    self.wheeld_send(message)
                else:
                    sink(sub["value"])


def page_subscriptions(query, folder):
    """The (slot, feed, params) the page's view reads. `folder` is the pane's own folder, "" when it has none."""
    q = {k: v[0] for k, v in parse_qs(query, keep_blank_values=True).items()}
    here = {"dir": folder} if folder else {}
    if q.get("file"):
        file = {"path": q["file"], "section": q.get("section", ""), "scope": q.get("scope", ""), "harness": q.get("harness", "")}
        if "rev" in q:
            return [("show", "file_show", dict(file, rev=q["rev"]))]
        return [("log", "file_log", file)]
    view = q.get("view", "routes")
    harness = q.get("harness", "claude")
    if view == "routes":
        return [("which", "which", here), ("routes", "routes", here)]
    if view == "doctor":
        return [("doctor", "doctor", here)]
    if view == "vault":
        subs = [("vault", "vault", here)]
        if folder:
            subs.append(("skills", "harness", dict(here, section="skills", scope=folder, harness=harness)))
        return subs
    if view not in SECTIONS:
        return []
    scope = "global" if q.get("scope") == "global" or not folder else folder
    return [("harness", "harness", dict(here, section=view, scope=scope, harness=harness))]


class Child:
    """`wheel-commands` run on the table in commands/, spoken to in JSON-RPC with Content-Length framing."""

    def __init__(self):
        self.process = subprocess.Popen(["wheel-commands"], cwd=os.path.join(HERE, "commands"),
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.lock = threading.Lock()
        self.ids = itertools.count(1)
        self.waiting = {}

    def send(self, message):
        with self.lock:
            write_message(self.process.stdin, message)

    def request(self, method, params, answer):
        """Send a request; `answer(reply)` gets the child's response."""
        n = next(self.ids)
        self.waiting[n] = answer
        self.send({"jsonrpc": "2.0", "id": n, "method": method, "params": params})


def read_message(stream):
    length = None
    while True:
        line = stream.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        name, _, value = line.decode().partition(":")
        if name.lower() == "content-length":
            length = int(value)
    return None if length is None else json.loads(stream.read(length))


def write_message(stream, message):
    body = json.dumps(message).encode()
    stream.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    stream.flush()


def handler(key, child, feeds):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def allowed(self):
            """Only wheeld knows the key: anything else on this machine can reach the port."""
            if hmac.compare_digest(self.headers.get("Wheel-Key", "").encode(), key.encode()):
                return True
            self.reply(403, "text/plain", b"no Wheel-Key")
            return False

        def reply(self, status, ctype, body):
            self.send_response(status)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def folder(self):
            return unquote(self.headers.get("Wheel-Dir", ""))

        def do_GET(self):
            if not self.allowed():
                return
            url = urlsplit(self.path)
            if url.path == "/events":
                return self.events(url.query)
            name = url.path.removeprefix("/web/")
            if url.path.startswith("/web/") and name in FILES:
                with open(os.path.join(WEB, name), "rb") as f:
                    return self.reply(200, FILES[name], f.read())
            self.reply(404, "text/plain", b"not found")

        def events(self, query):
            """The page's one stream: the pane's folder, then each value of each feed its view reads."""
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            out = queue.Queue()
            folder = self.folder()
            subs = [(feed, params, lambda value, slot=slot: out.put({"slot": slot, **value}))
                    for slot, feed, params in page_subscriptions(query, folder)]
            out.put({"dir": folder})

            # The page sends nothing after its request, so this read ends when it leaves. The stream drops its feeds
            # then, not at the next write, so a view opened again runs its commands again.
            def gone():
                try:
                    self.rfile.read(1)
                except OSError:
                    pass
                out.put(None)

            threading.Thread(target=gone, daemon=True).start()
            try:
                for feed, params, sink in subs:
                    feeds.subscribe(feed, params, sink)
                while True:
                    try:
                        value = out.get(timeout=KEEPALIVE)
                        if value is None:
                            break
                        line = "data: %s\n\n" % json.dumps(value)
                    except queue.Empty:
                        line = ": keepalive\n\n"
                    self.wfile.write(line.encode())
                    self.wfile.flush()
            except OSError:
                pass
            finally:
                for feed, params, sink in subs:
                    feeds.unsubscribe(feed, params, sink)

        def do_POST(self):
            if not self.allowed():
                return
            # A form on another site cannot send this type without a preflight, which is never answered.
            if urlsplit(self.path).path != "/action" or self.headers.get("Content-Type") != "application/json":
                return self.reply(404, "text/plain", b"not found")
            body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
            action, args = body.get("action"), dict(body.get("args") or {})
            if action in ROUTE_ACTIONS:
                args.pop("dir", None)
                if self.folder():
                    args["dir"] = self.folder()
            elif action not in VAULT_ACTIONS:
                return self.reply(404, "text/plain", b"no such action")
            done = queue.Queue()
            child.request("action/invoke", {"action": action, "args": args, "caller": {
                "pane": unquote(self.headers.get("Wheel-Pane", "")), "space": unquote(self.headers.get("Wheel-Space", "")),
                "plugin": "kennel", "plugin_pane": "kennel"}}, done.put)
            answer = done.get()
            result = answer.get("result") or {"error": (answer.get("error") or {}).get("message", "the action failed")}
            self.reply(200, "application/json", json.dumps(result).encode())

    return Handler


def main():
    lock = threading.Lock()

    def wheeld_send(message):
        with lock:
            write_message(sys.stdout.buffer, message)

    child = Child()
    feeds = Feeds(child.send, wheeld_send)
    # Listening before `initialize` is answered: wheeld passes requests on from then.
    server = ThreadingHTTPServer(("127.0.0.1", int(os.environ["WHEEL_PLUGIN_PORT"])),
                                 handler(os.environ["WHEEL_PLUGIN_KEY"], child, feeds))
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()

    def from_child():
        while (message := read_message(child.process.stdout)) is not None:
            if message.get("method") == "feed/update":
                feeds.update(message)
            elif "method" not in message:
                answer = child.waiting.pop(message.get("id"), None)
                if answer:
                    answer(message)
            else:
                wheeld_send(message)
        # Without it there is nothing to answer with; wheeld starts both again.
        print("wheel-commands ended", file=sys.stderr, flush=True)
        os._exit(1)

    threading.Thread(target=from_child, daemon=True).start()
    while (message := read_message(sys.stdin.buffer)) is not None:
        method, params = message.get("method"), message.get("params") or {}
        if "id" in message:
            child.request(method, params, lambda reply, n=message["id"]: wheeld_send(dict(reply, id=n)))
        elif method == "feed/subscribe":
            feeds.subscribe(params["feed"], params.get("params") or {}, "wheeld")
        elif method == "feed/unsubscribe":
            feeds.unsubscribe(params["feed"], params.get("params") or {}, "wheeld")
        elif method == "shutdown":
            break
        else:
            child.send(message)
    child.process.stdin.close()
    child.process.wait(timeout=1)


if __name__ == "__main__":
    main()
