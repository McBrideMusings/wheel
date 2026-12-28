# Pages that never finish loading, for the reload checks: `/hang` never answers, so its load never
# commits; `/open` commits and waits for a picture that never comes; `/once` answers its first request,
# uncacheable, and never another; `/next...` answers. Each request is a line of `hits`.
# usage: hang-server.py <port> <hits file>
import http.server, sys, time


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        with open(sys.argv[2], "a") as hits:
            hits.write(self.path + "\n")
        with open(sys.argv[2]) as hits:
            first = hits.read().split("\n").count(self.path) == 1
        if self.path == "/open":
            body = b'<!doctype html><title>open</title><h1>Still loading</h1><img src="/picture">'
        elif self.path == "/once" and first:
            body = b"<!doctype html><title>once</title>"
        elif self.path.startswith("/next"):
            body = b"<!doctype html><title>next</title>"
        else:
            time.sleep(3600)
            return
        self.send_response(200)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
