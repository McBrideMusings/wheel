"""footer.py's items for a repo subfolder with a pull request: python3 test_footer.py."""
import os
import footer

os.environ.update(PARAM_PANE="p1", PARAM_PROFILE=".claude", PARAM_HOME="/h/.claude", PARAM_BRANCH="main", PARAM_ADDED="3", PARAM_REMOVED="0")
got = footer.items("/r/wheel/cli", "/r/wheel", "https://github.com/o/wheel", {"number": 7, "url": "u"}, 2)
assert [i["id"] for i in got] == ["profile", "repo", "dir", "branch", "papercuts", "changes"], got
assert got[0]["press"] == {"type": "action", "action": "statusline.open", "args": {"pane": "p1", "dir": "/h/.claude"}}
assert (got[2]["text"], got[3]["text"], got[4]["text"]) == ("cli", "#7 main", "2")
assert [i["text"] for i in got[5]["items"]] == ["+3", "\u22120"]
import tempfile

asked = []
footer.shutil.which = lambda _: "gh"
footer.run = lambda *a: asked.append(a) or '{"number": 7, "url": "u", "state": "OPEN"}'
os.environ["XDG_CACHE_HOME"] = tempfile.mkdtemp()
assert footer.pull_request("/r") == footer.pull_request("/r") and len(asked) == 1, asked
print("ok")
