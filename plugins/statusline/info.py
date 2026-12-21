"""Prints JSON for the directory in $PARAM_TARGET. With the argument `pr`: {pr: {number, url} | null}, the open pull
request of the branch (a network call, so its own feed). Without: {root, name, repo, papercuts}.

`root` is the checkout's top folder and `name` the repo's name (the GitHub repo's, else the folder's). `repo` is the https address of the GitHub repo when origin is one, else null. `papercuts` counts the
entries in the repo's `.claude/papercuts.md` (each starts with an ISO timestamp line).
"""
import json
import os
import re
import shutil
import subprocess
import sys

DIR = os.environ.get("PARAM_TARGET") or os.getcwd()


def run(*cmd):
    try:
        done = subprocess.run(cmd, cwd=DIR, capture_output=True, text=True, timeout=15)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return done.stdout.strip() if done.returncode == 0 else None


def github_repo(remote):
    m = re.match(r"^(?:git@github\.com:|ssh://git@github\.com/|https://github\.com/)([^/]+/[^/]+?)(?:\.git)?/?$", remote or "")
    return "https://github.com/" + m.group(1) if m else None


root = run("git", "rev-parse", "--show-toplevel")
out = {"root": None, "name": None, "repo": None, "papercuts": 0}
if len(sys.argv) > 1 and sys.argv[1] == "pr":
    out = {"pr": None}
    if root and github_repo(run("git", "remote", "get-url", "origin")) and shutil.which("gh"):
        raw = run("gh", "pr", "view", "--json", "number,url,state")
        pr = json.loads(raw) if raw else {}
        if pr.get("state") == "OPEN":
            out["pr"] = {"number": pr["number"], "url": pr["url"]}
elif root:
    out["root"] = root
    out["repo"] = github_repo(run("git", "remote", "get-url", "origin"))
    out["name"] = out["repo"].rsplit("/", 1)[1] if out["repo"] else os.path.basename(root)
    log = os.path.join(root, ".claude", "papercuts.md")
    if os.path.isfile(log):
        with open(log, encoding="utf-8", errors="replace") as f:
            out["papercuts"] = sum(1 for line in f if re.match(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ - ", line))
print(json.dumps(out))
