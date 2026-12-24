"""python3 -m unittest backend_test   (from plugins/kennel)"""
import queue
import socket
import threading
import unittest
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


if __name__ == "__main__":
    unittest.main()
