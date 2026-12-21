"""Run: python3 test_info.py. Checks the GitHub address parser and the papercut count against a scratch repo."""
import json, os, subprocess, sys, tempfile
HERE = os.path.dirname(os.path.abspath(__file__))
with tempfile.TemporaryDirectory() as d:
    subprocess.run(["git", "init", "-q", d], check=True)
    subprocess.run(["git", "-C", d, "remote", "add", "origin", "git@github.com:o/r.git"], check=True)
    os.makedirs(os.path.join(d, ".claude"))
    with open(os.path.join(d, ".claude", "papercuts.md"), "w") as f:
        f.write("# Papercuts\n\n2026-10-12T01:30:04Z - hook - p\n\nx\n\n2026-10-12T01:30:10Z - hook - p\n\ny\n")
    env = dict(os.environ, PARAM_TARGET=d, PATH="/usr/bin:/bin")
    got = json.loads(subprocess.run([sys.executable, os.path.join(HERE, "info.py")], env=env, capture_output=True, text=True, check=True).stdout)
    assert got == {"root": os.path.realpath(d), "name": "r", "repo": "https://github.com/o/r", "papercuts": 2}, got
    env["PARAM_TARGET"] = tempfile.gettempdir()
    got = json.loads(subprocess.run([sys.executable, os.path.join(HERE, "info.py")], env=env, capture_output=True, text=True, check=True).stdout)
    assert got == {"root": None, "name": None, "repo": None, "papercuts": 0}, got
    env["PARAM_TARGET"] = d
    got = json.loads(subprocess.run([sys.executable, os.path.join(HERE, "info.py"), "pr"], env=env, capture_output=True, text=True, check=True).stdout)
    assert got == {"pr": None}, got
print("ok")
