"""Prints the items of the line under an agent's composer: the login, the repo, the folder in it the agent works in,
the branch or its open pull request, the papercuts logged and the lines changed.

wheeld runs this as the `footer` feed with the pane's context in PARAM_*: target (the agent's directory), pane, branch,
added, removed, profile, home (the login's folder) and user_home.
"""
import hashlib
import json
import os
import re
import shutil
import subprocess
import time


def param(name):
    value = os.environ.get("PARAM_" + name.upper(), "")
    return "" if value == "null" else value


def run(directory, *cmd):
    try:
        done = subprocess.run(cmd, cwd=directory, capture_output=True, text=True, timeout=15)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return done.stdout.strip() if done.returncode == 0 else None


def github_repo(remote):
    m = re.match(r"^(?:git@github\.com:|ssh://git@github\.com/|https://github\.com/)([^/]+/[^/]+?)(?:\.git)?/?$", remote or "")
    return "https://github.com/" + m.group(1) if m else None


def papercuts(root):
    log = os.path.join(root, ".claude", "papercuts.md")
    if not os.path.isfile(log):
        return 0
    with open(log, encoding="utf-8", errors="replace") as f:
        return sum(1 for line in f if re.match(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ - ", line))


def pull_request(directory):
    """The branch's open pull request. The feed runs again on every change to the line counts, so
    GitHub is asked at most once a minute for a directory and branch."""
    if not shutil.which("gh"):
        return None
    key = hashlib.sha256(f"{directory}\0{param('branch')}".encode()).hexdigest()[:16]
    cache = os.path.join(os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache"), "wheel", "statusline", key)
    try:
        if time.time() - os.path.getmtime(cache) < 60:
            with open(cache, encoding="utf-8") as f:
                return json.load(f)
    except (OSError, ValueError):
        pass
    raw = run(directory, "gh", "pr", "view", "--json", "number,url,state")
    pr = json.loads(raw) if raw else {}
    pr = pr if pr.get("state") == "OPEN" else None
    os.makedirs(os.path.dirname(cache), exist_ok=True)
    with open(cache, "w", encoding="utf-8") as f:
        json.dump(pr, f)
    return pr


def text(id, words, icon=None, color="secondary", tooltip=None, press=None):
    item = {"type": "text", "id": id, "text": words, "color": color}
    for key, value in (("icon", icon), ("tooltip", tooltip), ("press", press)):
        if value is not None:
            item[key] = value
    return item


def with_tilde(path, home):
    if home and (path == home or path.startswith(home + "/")):
        return "~" + path[len(home):]
    return path


def items(directory, root, repo, pr, cuts):
    out = []
    profile, home = param("profile"), param("home")
    if profile:
        press = {"type": "action", "action": "statusline.open", "args": {"pane": param("pane"), "dir": home}} if home else None
        out.append(text("profile", profile, "person.crop.circle", tooltip=f"Open {home} in Wheel" if home else None, press=press))

    def folder(id, words, icon, path):
        return text(id, words, icon, "blue", f"Show {words} in Finder", {"type": "reveal", "path": path})

    if root:
        name = repo.rsplit("/", 1)[1] if repo else os.path.basename(root)
        if repo:
            out.append(text("repo", name, "book.closed", "blue", f"Open {name} on GitHub", {"type": "open", "url": repo}))
        else:
            out.append(folder("repo", name, "book.closed", root))
        # Where in the repo the agent works, when that is not the top.
        if directory.startswith(root + "/"):
            out.append(folder("dir", directory[len(root) + 1:], "folder", directory))
    elif directory:
        out.append(folder("dir", with_tilde(directory, param("user_home")), "folder", directory))

    branch = param("branch")
    if branch:
        if pr:
            out.append(text("branch", f"#{pr['number']} {branch}", "arrow.triangle.pull", "green", "Open the pull request", {"type": "open", "url": pr["url"]}))
        elif repo:
            out.append(text("branch", branch, "arrow.triangle.branch", "green", f"Open {branch} on GitHub", {"type": "open", "url": f"{repo}/tree/{branch}"}))
        else:
            out.append(text("branch", branch, "arrow.triangle.branch", "green"))

    if cuts:
        noun = "papercut" if cuts == 1 else "papercuts"
        out.append(text("papercuts", str(cuts), "sparkle", "orange", f"{cuts} {noun} logged in this repo"))

    added, removed = int(param("added") or 0), int(param("removed") or 0)
    if branch and added + removed > 0:
        out.append({"type": "row", "id": "changes", "gap": 5, "tooltip": "Lines added and removed against HEAD, untracked files not counted",
                    "items": [text("", f"+{added}", color="green"), text("", f"\u2212{removed}", color="red")]})
    return out


def main():
    directory = param("target") or os.getcwd()
    root = run(directory, "git", "rev-parse", "--show-toplevel")
    repo = github_repo(run(directory, "git", "remote", "get-url", "origin")) if root else None
    pr = pull_request(directory) if repo else None
    print(json.dumps({"items": items(directory, root, repo, pr, papercuts(root) if root else 0)}))


if __name__ == "__main__":
    main()
