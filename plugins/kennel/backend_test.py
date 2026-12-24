"""python3 -m unittest backend_test   (from plugins/kennel)"""
import json
import queue
import socket
import threading
import unittest
from http.client import HTTPConnection
from http.server import ThreadingHTTPServer

from backend import Feeds, apply_patch, handler, page_subscriptions


class Backend(unittest.TestCase):
    def test_a_patch_applies_without_changing_the_old_value(self):
        old = {"value": ["a", "b"], "error": None}
        new = apply_patch(old, [{"op": "replace", "path": "/value/0", "value": "c"}, {"op": "add", "path": "/value/2", "value": "d"},
                                {"op": "remove", "path": "/value/1"}, {"op": "replace", "path": "/error", "value": "x"}])
        self.assertEqual(new, {"value": ["c", "d"], "error": "x"})
        self.assertEqual(old, {"value": ["a", "b"], "error": None})

    def test_wheeld_and_a_page_share_one_subscription(self):
        child, wheeld, page = [], [], []
        feeds = Feeds(child.append, wheeld.append)
        feeds.subscribe("vault", {}, "wheeld")
        feeds.update({"params": {"feed": "vault", "params": {}, "value": {"value": 1}}})
        feeds.subscribe("vault", {}, page.append)
        self.assertEqual(([m["method"] for m in child], page), (["feed/subscribe"], [{"value": 1}]))
        feeds.unsubscribe("vault", {}, "wheeld")
        self.assertEqual(len(child), 1)
        feeds.unsubscribe("vault", {}, page.append)
        self.assertEqual(child[-1]["method"], "feed/unsubscribe")
        # A page that opens later draws the last value at once; wheeld waits for the new run.
        later = []
        feeds.subscribe("vault", {}, later.append)
        self.assertEqual(later, [{"value": 1}])

    def test_a_patch_from_a_dropped_subscription_is_ignored(self):
        page = []
        feeds = Feeds(lambda m: None, lambda m: None)
        feeds.subscribe("vault", {}, page.append)
        feeds.update({"params": {"feed": "vault", "params": {}, "patch": [{"op": "replace", "path": "/error", "value": "x"}]}})
        self.assertEqual(page, [])

    def test_a_page_that_leaves_drops_its_feeds_at_once(self):
        sent = queue.Queue()
        server = ThreadingHTTPServer(("127.0.0.1", 0), handler("k", None, Feeds(sent.put, lambda m: None)))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        page = socket.create_connection(server.server_address)
        page.sendall(b"GET /events?view=doctor HTTP/1.1\r\nHost: x\r\nWheel-Key: k\r\n\r\n")
        self.assertEqual(sent.get(timeout=2)["method"], "feed/subscribe")
        page.close()
        self.assertEqual(sent.get(timeout=2)["method"], "feed/unsubscribe")

    def test_a_view_reads_its_own_feeds(self):
        self.assertEqual(page_subscriptions("view=routes", "/p"), [("which", "which", {"dir": "/p"}), ("routes", "routes", {"dir": "/p"})])
        self.assertEqual(page_subscriptions("view=mcp&scope=project&harness=pi", ""),
                         [("harness", "harness", {"section": "mcp", "scope": "global", "harness": "pi"})])
        self.assertEqual(page_subscriptions("file=/f&section=vault&scope=&harness=&rev=", "/p"),
                         [("show", "file_show", {"path": "/f", "section": "vault", "scope": "", "harness": "", "rev": ""})])


class FakeChild:
    """Records each request and answers it at once, as `wheel-commands` would an action."""

    def __init__(self):
        self.calls = []

    def request(self, method, params, answer):
        self.calls.append((method, params))
        answer({"result": {"code": 0, "stdout": "", "stderr": ""}})


class Http(unittest.TestCase):
    def setUp(self):
        self.child = FakeChild()
        server = ThreadingHTTPServer(("127.0.0.1", 0), handler("k", self.child, Feeds(lambda m: None, lambda m: None)))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.port = server.server_address[1]

    def ask(self, method, path, body=None, **headers):
        connection = HTTPConnection("127.0.0.1", self.port, timeout=2)
        self.addCleanup(connection.close)
        connection.request(method, path, body, {name.replace("_", "-"): value for name, value in headers.items()})
        response = connection.getresponse()
        response.read()
        return response.status

    def post(self, action, args, **headers):
        headers = {"Wheel_Key": "k", "Content_Type": "application/json", **headers}
        return self.ask("POST", "/action", json.dumps({"action": action, "args": args}), **headers)

    def test_a_missing_or_wrong_key_is_refused(self):
        for headers in ({}, {"Wheel_Key": "wrong"}):
            self.assertEqual(self.ask("GET", "/web/app.js", **headers), 403)
            self.assertEqual(self.ask("GET", "/events?view=doctor", **headers), 403)
            # No body: the refusal comes before one is read.
            self.assertEqual(self.ask("POST", "/action", **headers), 403)
        self.assertEqual(self.ask("GET", "/web/app.js", Wheel_Key="k"), 200)
        self.assertEqual(self.child.calls, [])

    def test_only_the_listed_actions_run_and_only_from_json(self):
        for action in ("route_prune", "file_log", "shutdown", None):
            self.assertEqual(self.post(action, {}), 404, action)
        self.assertEqual(self.ask("POST", "/action", Wheel_Key="k", Content_Type="text/plain"), 404)
        self.assertEqual(self.child.calls, [])

    def test_a_route_action_runs_in_the_panes_folder_not_the_callers(self):
        self.assertEqual(self.post("route_rm", {"path": "/x", "dir": "/evil"}, Wheel_Dir="/p%20q"), 200)
        self.assertEqual(self.post("route_rm", {"path": "/x", "dir": "/evil"}), 200)
        self.assertEqual([p["args"] for _, p in self.child.calls], [{"path": "/x", "dir": "/p q"}, {"path": "/x"}])

    def test_a_vault_action_is_given_no_folder(self):
        # Its command refuses a `dir`, so one the caller sent must reach it, and the pane's must not be added.
        self.assertEqual(self.post("vault_rm", {"item": "skills/a"}, Wheel_Dir="/p"), 200)
        self.assertEqual(self.post("vault_rm", {"item": "skills/a", "dir": "/evil"}, Wheel_Dir="/p"), 200)
        self.assertEqual([p["args"] for _, p in self.child.calls], [{"item": "skills/a"}, {"item": "skills/a", "dir": "/evil"}])


if __name__ == "__main__":
    unittest.main()
