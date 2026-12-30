#!/usr/bin/env python3
"""Drive the plugin on two scratch wheelds, named as two machines, and one scratch chat server. Linux only (`unshare`
gives the second wheeld its machine name). Its agents are wheel-fake-agent, so no model is called.

    python3 plugins/swarmchat/check.py [--bin <folder with wheeld, wheel and wheel-fake-agent>]     # default target/debug
"""
import argparse
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import uuid

import backend
import hook
import install
import swarmchat_app

HERE = os.path.dirname(os.path.realpath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
ENV = {k: v for k, v in os.environ.items() if not k.startswith(("WHEEL_", "SWARMCHAT_", "CLAUDE"))}
started, failed, done = [], [], []


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def until(what, seconds=15):
    """The first true value `what()` gives within the time, else its last one."""
    end = time.monotonic() + seconds
    while True:
        got = what()
        if got or time.monotonic() > end:
            return got
        time.sleep(0.1)


def case(name, passed, shown=""):
    print("%s %s%s" % ("ok  " if passed else "FAIL", name, "" if passed else "\n     " + str(shown)), flush=True)
    if not passed:
        failed.append(name)


class Machine:
    def __init__(self, folder, bins, chat, name=None):
        self.dir, self.bins = folder, bins
        os.makedirs(folder + "/plugins")
        os.symlink(HERE, folder + "/plugins/swarmchat")
        with open(folder + "/wheel.toml", "w") as f:
            f.write('[agent.claude]\ncommand = "%s/wheel-fake-agent"\nhome = "%s/claude"\n' % (bins, folder))
        self.use(chat)
        self.url = "ws://127.0.0.1:%d/ws" % port()
        self.env = dict(ENV, WHEEL_URL=self.url, WHEEL_TOKEN_FILE=folder + "/token", PATH=bins + ":" + ENV["PATH"])
        run = ["bash", ROOT + "/tools/check-wheeld.sh", bins + "/wheeld", "--listen", self.url[5:-3], "--support-dir", folder,
               "--machine-file", folder + "/wheel.toml", "--log-dir", folder, "--cli", bins + "/wheel"]
        if name:
            run = ["unshare", "-Uru", "sh", "-c", 'hostname "$0" && exec "$@"', name] + run
        with open(folder + "/out", "w") as out:
            started.append(subprocess.Popen(run, env=dict(ENV, SHELL="/bin/sh", XDG_CONFIG_HOME=folder), stdout=out, stderr=out))
        if not until(lambda: self.run("status").returncode == 0):
            sys.exit("wheeld did not start: " + open(folder + "/out").read())
        self.name = backend.read_status(json.loads(self.w("status", "--json")))[0]

    def use(self, chat):
        swarmchat_app.write(self.dir + "/wheel-swarmchat/server.json", json.dumps(chat))

    def run(self, *args, **more):
        return subprocess.run([self.bins + "/wheel", *args], env=self.env, capture_output=True, text=True, timeout=60, **more)

    def w(self, *args):
        got = self.run(*args)
        if got.returncode:
            sys.exit("wheel %s: %s" % (" ".join(args), got.stderr))
        return got.stdout.strip()

    def agent(self, cwd, name):
        """A new space with one agent in it: (space id, pane id)."""
        space = self.w("space", "new", "--dir", cwd, "--name", name)
        status = json.loads(self.w("status", "--json"))
        pane = next(s for s in status["spaces"] if s["id"] == space)["root"]["id"]
        self.w("pane", "start", pane, "agent", "--agent", "claude")
        return space, pane

    def as_agent(self, pane, program, *args):
        """What a command the pane's agent runs prints."""
        env = dict(self.env, WHEEL_PANE=pane)
        got = subprocess.run([sys.executable, HERE + "/" + program, *args], env=env, capture_output=True, text=True, timeout=60)
        return got.stdout if got.returncode == 0 else "exit %d: %s" % (got.returncode, got.stderr)

    def chat(self, pane, *args):
        return self.as_agent(pane, "bin/swarmchat", *args)

    def channels(self, pane):
        return sorted(json.loads(line)["title"].lstrip("#") for line in self.chat(pane, "chats", "--json", "--limit", "99").splitlines()
                      if json.loads(line)["kind"] == "channel")

    def heard(self, pane):
        """The agent's conversation, which holds each note that woke it."""
        return self.w("agent", "read", pane)


def chat_server(data):
    url = "http://127.0.0.1:%d" % port()
    with open(data + ".log", "w") as out:
        started.append(subprocess.Popen([sys.executable, "-m", "swarmchat", "serve", "--data", data, "--port", url[17:]],
                                        env=dict(ENV, PYTHONPATH=swarmchat_app.fetch()), stdout=out, stderr=out))
    if not until(lambda: os.path.exists(data + "/admin.token")):
        sys.exit("the chat server did not start: " + open(data + ".log").read())
    return {"server": url, "admin_token": open(data + "/admin.token").read().strip()}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--bin", default=ROOT + "/target/debug")
    bins = os.path.abspath(p.parse_args().bin)
    top = tempfile.mkdtemp(prefix="swarmchat-check.")
    print("files in " + top)
    server = chat_server(top + "/chat")
    theirs = {"type": "command", "command": "theirs"}
    ours = {"type": "command", "command": "python3 $HOME%s start" % install.MARK}
    group = install.with_hooks({"hooks": {"SessionStart": [{"matcher": "x", "hooks": [theirs, ours]}]}})["hooks"]["SessionStart"]
    case("an install keeps the hooks that share a group with ours",
         len(group) == 1 and group[0]["matcher"] == "x" and group[0]["hooks"][0] == theirs and len(group[0]["hooks"]) == 2, group)

    terminal = {"node": "pane", "id": "p1", "kind": "terminal", "agent": "claude", "status": {"kind": "idle"}}
    seen = [backend.read_status({"host": {"name": "m"}, "perms": [], "sessions": [], "ops": ops,
                                 "spaces": [{"id": "s1", "name": "x", "root": terminal}]})[2]["p1"]["wakeable"]
            for ops in (["agent_send"], ["agent_send", backend.HOLD])]
    case("a wheeld that cannot hold a wake never wakes an agent in a terminal", seen == [False, True], seen)
    allowed = install.with_command(install.with_command({"permissions": {"allow": ["theirs"]}}))
    case("an install allows the command once and keeps other rules", allowed == {"permissions": {"allow": ["theirs", install.ALLOW]}}, allowed)

    for clone in ("one", "two"):  # two clones of one repository
        subprocess.run(["git", "init", "-q", top + "/" + clone], check=True)
        subprocess.run(["git", "-C", top + "/" + clone, "remote", "add", "origin", "ssh://git@host/me/demo.git"], check=True)
    a = Machine(top + "/a", bins, server)
    b = Machine(top + "/b", bins, server, "other-box")
    case("the two wheelds are two machines", a.name != b.name == "other-box", (a.name, b.name))

    space, ann = a.agent(top + "/one", "work")
    said = a.chat(ann, "send", "#general", "hello from ann")
    case("a new agent posts to #general at once", not said.startswith("exit"), said)
    _, bob = b.agent(top + "/two", "work")
    case("an agent on the other machine reads it", "hello from ann" in b.chat(bob, "read", "general"))
    session = "session-%s-" % a.name
    want = lambda m: {"general", "project-demo", "machine-" + m.name, "space-%s-work" % m.name}
    ann_in, bob_in = set(a.channels(ann)), set(b.channels(bob))
    case("each is in general, project, machine, session and space", want(a) < ann_in and want(b) < bob_in and len(ann_in) == len(bob_in) == 5,
         (ann_in, bob_in))
    case("two machines share the project channel only", ann_in & bob_in == {"general", "project-demo"}, ann_in & bob_in)
    names = [{c.replace(m.name, "") for c in got if c.startswith("session-")} for m, got in ((a, ann_in), (b, bob_in))]
    case("their sessions have one name and two channels", names[0] == names[1] and len(names[0]) == 1, names)

    a.w("session", "new", "Evening")
    a.w("session", "move", space, "Evening")
    moved = until(lambda: session + "evening" in a.channels(ann), 12)
    now = a.channels(ann)
    case("a space moved to another session takes its agent there", moved and sum(c.startswith("session-") for c in now) == 1, now)

    a.chat(ann, "channel", "leave", "#" + session + "evening")
    a.w("session", "new", "Morning")
    a.w("session", "move", space, "Morning")
    moved = until(lambda: session + "morning" in a.channels(ann), 12)
    case("an agent that left its session's channel still joins the next one", moved, a.channels(ann))

    # ---- hooks
    a.chat(ann, "read", "--limit", "99")
    start = a.as_agent(ann, "hook.py", "start")
    case("the start hook prints the paragraph and the count", start == hook.START + "\nUnread swarmchat messages: 0\n", start)
    quiet = a.as_agent(ann, "hook.py", "prompt")
    case("the prompt hook is silent with nothing unread", quiet == "", quiet)
    b.chat(bob, "send", "#project-demo", "secret words")
    count = a.as_agent(ann, "hook.py", "prompt")
    case("the prompt hook prints one line, the count", count == "Unread swarmchat messages: 1\n", count)
    alone = subprocess.run([sys.executable, HERE + "/hook.py", "start"], env=ENV, capture_output=True, text=True)
    case("outside Wheel the hook is silent", (alone.returncode, alone.stdout) == (0, ""), alone)

    # ---- wakes
    ann_id, bob_id = ("%s-%s" % (m.name, pane) for m, pane in ((a, ann), (b, bob)))
    time.sleep(2)
    case("a post naming nobody wakes nobody", "swarmchat:" not in a.heard(ann) + b.heard(bob), a.heard(ann))
    b.chat(bob, "send", ann_id, "a direct secret")
    note = "swarmchat: unread direct message from " + bob_id
    case("a direct message wakes an idle agent", until(lambda: "echo: " + note in a.heard(ann)), a.heard(ann))
    b.chat(bob, "send", "#general", "@%s a loud secret" % ann_id)
    note = "swarmchat: unread mention by %s in #general" % bob_id
    case("a mention wakes an idle agent", until(lambda: "echo: " + note in a.heard(ann)), a.heard(ann))
    case("no note carries the message's words", "secret" not in a.heard(ann), a.heard(ann))
    time.sleep(3)
    case("one message wakes once", a.heard(ann).count("echo: swarmchat:") == 2, a.heard(ann))

    b.run("agent", "send", bob, "work slowly 3", "--timeout", "0")
    a.chat(ann, "send", "#general", "@%s read me" % bob_id)
    time.sleep(1.5)
    busy = b.heard(bob)
    note = "echo: swarmchat: unread mention by %s in #general" % ann_id
    case("a working agent is left alone", "swarmchat:" not in busy, busy)
    case("it is woken when its turn ends with the mention unread", until(lambda: note in b.heard(bob), 25), b.heard(bob))

    a.chat(ann, "send", "#general", "@all an old notice")
    until(lambda: b.heard(bob).count("echo: swarmchat:") == 2)
    _, cat = b.agent(top + "/two", "late")
    b.chat(cat, "whoami")
    time.sleep(3)
    case("a new agent is not woken for what was said before it came", "swarmchat:" not in b.heard(cat), b.heard(cat))

    # ---- an agent in a terminal
    typing = a.w("space", "new", "--dir", top + "/one", "--name", "typed")
    tui = next(s for s in json.loads(a.w("status", "--json"))["spaces"] if s["id"] == typing)["root"]["id"]
    a.w("pane", "start", tui, "terminal")
    tui_id, log = "%s-%s" % (a.name, tui), top + "/typed"
    a.w("term", "send", tui, "bash -c 'stty raw -echo; exec -a claude sh -c \"cat >%s; :\" claude --session-id %s'" % (log, uuid.uuid4()), "--enter")
    typed = lambda: open(log, newline="").read() if os.path.exists(log) else ""
    until(lambda: tui_id in a.chat(ann, "people"), 20)
    a.w("pane", "report", "idle", "--pane", tui)
    a.w("term", "send", tui, "half a dra")
    b.chat(bob, "send", tui_id, "are you there")
    time.sleep(5)
    case("a half-typed draft holds the wake", typed() == "half a dra", repr(typed()))
    a.w("term", "send", tui, "--enter")
    note = "\x1b[200~swarmchat: unread direct message from %s\x1b[201~\r" % bob_id
    case("the wake goes once the draft is sent", until(lambda: typed() == "half a dra\r" + note), repr(typed()))
    a.w("pane", "report", "idle", "--pane", tui)
    a.w("term", "send", tui, "x")
    b.chat(bob, "send", tui_id, "one more")
    time.sleep(3)
    a.chat(tui, "read", bob_id)
    until(lambda: "it read the messages first" in a.w("plugin", "logs", "swarmchat"))
    a.w("term", "send", tui, "--enter")
    time.sleep(3)
    case("a held wake is dropped once the agent has read the message", typed().endswith("\rx\r"), repr(typed()))

    # ---- what must last
    token = a.chat(ann, "whoami")
    a.w("plugin", "restart", "swarmchat")
    case("a restarted backend keeps every agent's user", a.chat(ann, "whoami") == token and ann_id in token, token)
    b.w("pane", "close", cat)
    closed = time.monotonic()
    a.chat(ann, "channel", "leave", "#general")
    a.w("space", "rename", space, "Night Work")
    renamed = until(lambda: "space-%s-night-work" % a.name in a.channels(ann))
    now = a.channels(ann)
    case("a renamed space renames its channel, and a channel left stays left", renamed and "general" not in now, now)
    cat_id = "%s-%s" % (b.name, cat)
    here = cat_id in a.chat(ann, "people")
    gone = until(lambda: cat_id not in a.chat(ann, "people"), backend.GONE_AFTER + 20)
    case("a closed pane's user goes after a minute", here and gone and time.monotonic() - closed > backend.GONE_AFTER, (here, gone))
    started[0].send_signal(signal.SIGSTOP)
    began = time.monotonic()
    a.as_agent(ann, "hook.py", "prompt")
    took = time.monotonic() - began
    case("a chat server that hangs holds a prompt 3 seconds at most", took < 3, took)
    started[0].kill()
    started[0].wait()
    start = a.as_agent(ann, "hook.py", "start")
    case("with the chat server down the start paragraph still comes", start == hook.START + "\n", start)

    a.use(chat_server(top + "/chat2"))
    a.w("plugin", "restart", "swarmchat")
    said = a.chat(ann, "send", "#general", "hello again")
    case("on another chat server every agent signs up again", said.startswith("Sent"), said)

    print("%d failed" % len(failed))
    if failed:
        for m in (a, b):
            print(m.name, m.run("plugin", "logs", "swarmchat").stdout[-3000:])
        return 1
    done.append(top)
    return 0


if __name__ == "__main__":
    try:
        code = main()
    finally:
        for proc in reversed(started):
            proc.terminate()
        for proc in started:
            proc.wait()
        for top in done:
            shutil.rmtree(top)
    sys.exit(code)
