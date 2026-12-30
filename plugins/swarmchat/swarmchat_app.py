"""Where SwarmChat itself lives on this machine, a checkout of one pinned commit, unchanged, and which server it uses."""
import json
import os
import subprocess
import tempfile

SOURCE = "https://github.com/Pranjal2041/swarmchat"
COMMIT = "5ee0c0e307e7b58eb6aa881ee9a7b60d1ace5149"
FOLDER = os.path.join(os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "swarmchat-app", COMMIT)
# {"server": url, "admin_token": ...}, readable by this user alone.
CONFIG = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "wheel-swarmchat", "server.json")


def write(path, text, mode=0o600):
    """Replace a file in one step, so a reader or a crash never meets half of it."""
    os.makedirs(os.path.dirname(path), exist_ok=True)
    fd, part = tempfile.mkstemp(dir=os.path.dirname(path))
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(text)
    os.chmod(part, mode)
    os.replace(part, path)


def config():
    """The chat server this machine uses, or None before one is set."""
    try:
        with open(CONFIG, encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        return None


def fetch():
    """Check the pinned commit out, once. git verifies the content against the commit's own hash."""
    if os.path.isdir(FOLDER):
        return FOLDER
    part = "%s.%d" % (FOLDER, os.getpid())
    os.makedirs(part)
    for args in (["init", "-q"], ["fetch", "-q", "--depth", "1", SOURCE, COMMIT], ["checkout", "-q", COMMIT]):
        subprocess.run(["git", "-C", part, *args], check=True)
    os.rename(part, FOLDER)
    return FOLDER
