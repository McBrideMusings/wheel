# Pages that never finish loading, for the reload checks: `/hang` never answers, so its load never
# commits; `/open` commits and waits for a picture that never comes. Each request is a line of `hits`.
# usage: hang-server.py <port> <hits file>
import http.server, sys, time


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        with open(sys.argv[2], "a") as hits:
            hits.write(self.path + "\n")
        if self.path != "/open":
            time.sleep(3600)
            return
        body = b'<!doctype html><title>open</title><h1>Still loading</h1><img src="/picture">'
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
