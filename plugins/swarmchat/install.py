#!/usr/bin/env python3
"""Put the agent chat on this machine, for every agent its Wheel runs. Safe to run again.

    python3 install.py                                  # what a deploy runs: keeps the chat server set before
    python3 install.py --server http://<host>:8484      # the first time; the server's admin token on standard input

It fetches SwarmChat's pinned commit, links the plugin as ~/.wheel/plugins/swarmchat and the command as
~/.local/bin/swarmchat, and adds the start and prompt hooks to every Claude Code (~/.claude*) and Codex (~/.codex*)
home, where Codex must also trust them. Both may then run `swarmchat` unasked. `--claude <dir>` and `--codex <dir>` name the
homes instead.
"""
import argparse
import glob
import json
import os
import shutil
import subprocess
import sys

import swarmchat_app

HERE = os.path.dirname(os.path.realpath(__file__))
HOME = os.path.expanduser("~")
EVENTS = {"SessionStart": "start", "UserPromptSubmit": "prompt"}
MARK = "/.wheel/plugins/swarmchat/hook.py"
ALLOW = "Bash(swarmchat:*)"
CODEX_ALLOW = 'prefix_rule(pattern = ["swarmchat"], decision = "allow")\n'


def command(event):
    """Silent outside a Wheel pane and where the plugin is not linked, so a leftover entry costs nothing."""
    return '[ -z "$WHEEL_PANE" ] || [ ! -f "$HOME%s" ] || python3 "$HOME%s" %s' % (MARK, MARK, event)


def with_hooks(settings):
    """`settings` holding this plugin's hooks once each. An entry already there keeps its place: Codex's trust names an
    entry by its position."""
    hooks = settings.setdefault("hooks", {})
    for event, arg in EVENTS.items():
        entry = {"type": "command", "command": command(arg), "timeout": 10}
        mine = [(g["hooks"], i) for g in hooks.setdefault(event, []) for i, h in enumerate(g.get("hooks", []))
                if MARK in h.get("command", "")]
        if mine:
            group, i = mine[0]
            group[i] = entry  # the group may hold other people's hooks too
        else:
            hooks[event].append({"hooks": [entry]})
    return settings


def with_command(settings):
    """`settings` where Claude Code runs `swarmchat` without asking the person."""
    allow = settings.setdefault("permissions", {}).setdefault("allow", [])
    if ALLOW not in allow:
        allow.append(ALLOW)
    return settings


def edit(path, change):
    """Edit the file a settings link points at, once, leaving every other key as it was."""
    path = os.path.realpath(path)
    old = ""
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            old = f.read()
    before = json.loads(old or "{}")
    after = change(json.loads(old or "{}"))
    if after == before:
        return
    mode = os.stat(path).st_mode & 0o777 if old else 0o600
    swarmchat_app.write(path, json.dumps(after, indent=2, ensure_ascii=False) + "\n", mode)
    print("chat added to " + path)


def trust(home):
    """Codex skips a hook until its hash is trusted, which its review screen does: do the same through app-server, for
    this plugin's two entries only."""
    env = dict(os.environ, CODEX_HOME=home)
    server = subprocess.Popen(["codex", "app-server"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, text=True)

    def call(n, method, params):
        server.stdin.write(json.dumps({"id": n, "method": method, "params": params}) + "\n")
        server.stdin.flush()
        for line in server.stdout:
            message = json.loads(line)
            if message.get("id") == n and "method" not in message:
                if "error" in message:
                    raise RuntimeError("codex %s: %s" % (method, message["error"]["message"]))
                return message["result"]
        raise RuntimeError("codex app-server ended before it answered " + method)

    try:
        call(1, "initialize", {"clientInfo": {"name": "wheel-swarmchat", "title": "swarmchat", "version": "0"}})
        listed = call(2, "hooks/list", {"cwds": ["/"]})["data"]
        new = {h["key"]: h["currentHash"] for d in listed for h in d["hooks"]
               if MARK in (h.get("command") or "") and h["trustStatus"] != "trusted"}
        if new:
            call(3, "config/batchWrite", {"edits": [
                {"keyPath": "hooks.state.%s.trusted_hash" % json.dumps(key), "mergeStrategy": "upsert", "value": value}
                for key, value in new.items()]})
            print("Codex trusts the hooks in " + home)
    finally:
        server.kill()
        server.wait()


def link(target, at):
    """Point `at` to `target`. A file or folder someone put there is left alone; a link is replaced in one step."""
    if os.path.realpath(at) == os.path.realpath(target):
        return
    if os.path.exists(at) and not os.path.islink(at):
        sys.exit("%s is not a link this install made; move it away first" % at)
    os.makedirs(os.path.dirname(at), exist_ok=True)
    part = "%s.%d" % (at, os.getpid())
    os.symlink(target, part)
    os.replace(part, at)
    print("linked " + at)


def homes(name, holds):
    return [d for d in sorted(glob.glob(os.path.join(HOME, name + "*"))) if os.path.isfile(os.path.join(d, holds))]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--server", help="the chat server's URL; its admin token is read from standard input")
    p.add_argument("--claude", action="append", metavar="DIR")
    p.add_argument("--codex", action="append", metavar="DIR")
    a = p.parse_args()
    if not a.server and not swarmchat_app.config():
        return print("No chat server is set on this machine, so nothing was installed: run install.py --server.")
    swarmchat_app.fetch()
    link(HERE, os.path.join(HOME, ".wheel/plugins/swarmchat"))
    link(os.path.join(HOME, ".wheel/plugins/swarmchat/bin/swarmchat"), os.path.join(HOME, ".local/bin/swarmchat"))
    if a.server:
        swarmchat_app.write(swarmchat_app.CONFIG, json.dumps({"server": a.server, "admin_token": sys.stdin.readline().strip()}))
        subprocess.run(["wheel", "plugin", "restart", "swarmchat"], check=True, stdout=subprocess.DEVNULL)
    for home in a.claude or homes(".claude", "settings.json"):
        edit(os.path.join(home, "settings.json"), lambda s: with_command(with_hooks(s)))
    for home in a.codex or homes(".codex", "config.toml"):
        edit(os.path.join(home, "hooks.json"), with_hooks)
        rules = os.path.join(home, "rules/swarmchat.rules")
        os.makedirs(os.path.dirname(rules), exist_ok=True)
        swarmchat_app.write(rules, CODEX_ALLOW, 0o644)
        if shutil.which("codex"):
            trust(home)
        else:
            print("codex is not on PATH, so %s does not trust the hooks yet: run this again where it is" % home)
    print("The agent chat is on this machine.")


if __name__ == "__main__":
    main()
