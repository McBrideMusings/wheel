"""The swarmchat plugin's backend: gives every agent on this wheeld a SwarmChat user, keeps its channels right, counts
its unread messages for the hooks, and wakes it when it is idle with a direct message or a mention it has not read.

The hooks and the `swarmchat` command reach it through two actions agents may call:
- `unread` -> {"unread": n}, or null while the chat server cannot be reached
- `login`  -> {"server": url, "token": the calling agent's own token}
"""
import importlib
import itertools
import json
import os
import re
import subprocess
import sys
import threading
import time

import swarmchat_app

GENERAL = "general"
KINDS = ("project", "machine", "session", "space")
REQUEST_TIMEOUT = 5  # seconds one request to the chat server may take, so a dead server never holds a person's prompt
# Between passes, for what `wheel agent watch` does not print: a space moved to another session, and a turn that ended
# while a background command of its agent still runs.
PASS_EVERY = 10
REFUSED = (400, 403, 404)  # a channel the agent left, or that agents archived or made private: their own doing
HOLD = "agent_send_held"  # the wheeld op behind `wheel agent send --hold`
GONE_AFTER = 60  # seconds a pane must be missing before its user is removed


def log(text):
    print(text, file=sys.stderr, flush=True)


def slug(text):
    return re.sub(r"[^\w.-]+", "-", text.strip().lower()).strip("-")


# ---------------------------------------------------------------------- what wheeld says


def panes_of(node):
    if node["node"] == "pane":
        yield node
    else:
        yield from panes_of(node["a"])
        yield from panes_of(node["b"])


def project_of(cwd, cache={}):
    """The repository `cwd` is in, "" for none: its origin's name, the same on every machine, else its main checkout's folder."""
    if cwd and cwd not in cache:
        def git(*args):
            return subprocess.run(["git", "-C", cwd, *args], capture_output=True, text=True).stdout.strip()

        origin = git("config", "--get", "remote.origin.url").rstrip("/")
        common = git("rev-parse", "--path-format=absolute", "--git-common-dir")
        if origin:
            name = re.split(r"[/:]", origin)[-1]
        else:
            name = os.path.basename(os.path.dirname(common) if common.endswith("/.git") else common)
        cache[cwd] = slug(name[:-4] if name.endswith(".git") else name)
    return cache.get(cwd, "")


def read_status(status):
    """(this machine's name, every pane's id, {pane: agent}, every space's and session's id) of a `wheel status --json`."""
    sessions = {space: s for s in status["sessions"] for space in s["spaces"]}
    asking = {p["agent"] for p in status["perms"]}
    panes, agents = set(), {}
    for space in status["spaces"]:
        roots = [space.get("root"), *(space.get("popped") or []), *(space.get("backgrounded") or [])]
        for pane in itertools.chain.from_iterable(panes_of(r) for r in roots if r):
            panes.add(pane["id"])
            if pane["kind"] not in ("agent", "terminal") or not pane.get("agent"):
                continue
            terminal = pane["kind"] == "terminal"
            if terminal:  # a message is typed there: only by a wheeld that holds it while the person has a draft
                wakeable = HOLD in status["ops"] and (pane.get("status") or {}).get("kind") in ("idle", "done")
            else:
                wakeable = (pane.get("state") or {}).get("phase") == "ready" and pane["agent"] not in asking
            session = sessions.get(space["id"])
            agents[pane["id"]] = {
                "wakeable": wakeable,
                "terminal": terminal,
                "name": pane.get("pane_name") or pane.get("pane_title") or "",
                "harness": pane.get("harness") or "",
                "cwd": pane.get("cwd") or "",
                "space": (space["id"], space["name"]),
                "session": (session["id"], session["name"]) if session else None,
            }
    live = {s["id"] for s in status["spaces"]} | {s["id"] for s in status["sessions"]}
    return slug(status["host"]["name"].split(".")[0]), panes, agents, live


# ---------------------------------------------------------------------- the chat


class Chat:
    """The users and channels of this wheeld's agents. `state` is what must outlive this process:
    server: the chat server the rest is about
    agents: {pane: {user, token, status, joined: {kind: [key, chat id, name]}, told: {chat id: seq}}}
    channels: {space or session id: {chat, name}}"""

    def __init__(self, connect, admin, state, save):
        self.connect, self.admin, self.state, self.save = connect, admin, state, save
        self.agents = state.setdefault("agents", {})
        self.channels = state.setdefault("channels", {})
        self.clients = {}

    def call(self, pane, method, **params):
        """One request as the pane's agent. An agent may have changed its own token: then it gets a new one."""
        rec = self.agents[pane]
        for last in (False, True):
            client = self.clients.get(pane)
            if client is None or client.token != rec["token"]:
                client = self.clients[pane] = self.connect(rec["token"])
            try:
                return client.call(method, params, http_timeout=REQUEST_TIMEOUT)
            except Exception as e:
                if getattr(e, "status", None) != 401 or last:
                    raise
                try:
                    rec["token"] = self.admin.call("token_rotate", {"id": rec["user"]}, http_timeout=REQUEST_TIMEOUT)["token"]
                except Exception as gone:
                    if getattr(gone, "status", None) == 404:  # removed on the server: it signs up anew next time
                        self.agents.pop(pane)
                        self.save()
                    raise
                self.save()

    def sign_up(self, machine, pane, agent):
        fields = {"machine": machine, "harness": agent["harness"], "project": project_of(agent["cwd"])}
        base = "%s-%s" % (machine[:28], pane)
        for user in itertools.chain([base], ("%s-%d" % (base, n) for n in range(2, 100))):
            try:
                token = self.admin.call("user_add", {"id": user, "fields": fields}, http_timeout=REQUEST_TIMEOUT)["token"]
                break
            except Exception as e:  # an id another wheeld of this machine has, or one whose agent is gone
                if getattr(e, "status", None) != 400 or not re.search("already exists|retired", str(e)):
                    raise
        self.agents[pane] = {"user": user, "token": token, "status": "", "joined": {}, "told": {}}
        self.save()
        log("%s is %s" % (pane, user))

    def enter(self, pane, name):
        """Join the public channel `name`, made if there is none. Its chat id."""
        try:
            return self.call(pane, "channel_join", chat="#" + name)["chat"]["id"]
        except Exception as e:
            if getattr(e, "status", None) != 404:
                raise
        try:
            return self.call(pane, "channel_create", name=name, public=True)["chat"]["id"]
        except Exception as e:  # another machine made it between the two requests
            if getattr(e, "status", None) != 400:
                raise
            return self.call(pane, "channel_join", chat="#" + name)["chat"]["id"]

    def place(self, pane, key, name, live, joined):
        """Join the channel of the space or session `key`, which follows a rename and is never shared with another
        live one of the same name."""
        taken = {c["name"] for k, c in self.channels.items() if k != key and k in live}
        name = name if name not in taken else "%s-%s" % (name, key)
        own = self.channels.get(key)
        if own and not joined:
            try:
                self.call(pane, "channel_join", chat=own["chat"])
            except Exception as e:
                if getattr(e, "status", None) != 404:
                    raise
                own = None  # the channel is gone from the server
        if own is None:
            own = self.channels[key] = {"chat": self.enter(pane, name), "name": name}
            self.save()
            return own["chat"]
        if own["name"] != name:
            self.call(pane, "channel_rename", chat=own["chat"], name=name)
            own["name"] = name
            self.save()
        return own["chat"]

    def settle(self, machine, pane, agent, live):
        """Sign the agent up and put it in its channels. A channel is joined once, when it becomes the agent's, so an
        agent that leaves one stays out."""
        if pane not in self.agents:
            self.sign_up(machine, pane, agent)
        rec = self.agents[pane]
        project = project_of(agent["cwd"])
        want = {GENERAL: (GENERAL, GENERAL), "machine": ("machine-" + machine,) * 2}
        if project:
            want["project"] = ("project-" + project,) * 2
        for kind in ("session", "space"):
            if agent[kind]:
                key, name = agent[kind]
                want[kind] = (key, ("%s-%s-%s" % (kind, machine, slug(name) or key))[:70])
        for kind in (GENERAL, *KINDS):
            target, before = want.get(kind), rec["joined"].get(kind)
            same = bool(before and target and before[0] == target[0])
            if (same and before[2] == target[1]) or not (before or target):
                continue
            chat = before[1] if same else None
            if before and before[1] and not same:
                try:
                    self.call(pane, "channel_leave", chat=before[1])
                except Exception as e:
                    if getattr(e, "status", None) not in REFUSED:
                        raise
            try:
                if target and kind in ("session", "space"):
                    chat = self.place(pane, *target, live, joined=same)
                elif target:
                    chat = self.enter(pane, target[1])
            except Exception as e:
                if getattr(e, "status", None) not in REFUSED:
                    raise
                log("%s: %s channel: %s" % (rec["user"], kind, e))
            rec["joined"][kind] = [target[0], chat, target[1]] if target else None
            self.save()
        if agent["name"] and agent["name"] != rec["status"]:  # so people and the page can tell who is who
            self.call(pane, "settings_status", text=agent["name"])
            rec["status"] = agent["name"]
            self.save()

    def remove(self, pane):
        rec = self.agents.pop(pane)
        self.clients.pop(pane, None)
        try:
            self.admin.call("user_remove", {"id": rec["user"]}, http_timeout=REQUEST_TIMEOUT)
        except Exception as e:
            if getattr(e, "status", None) != 404:
                self.agents[pane] = rec
                raise
        self.save()
        log("%s is gone" % rec["user"])

    def unread(self, pane):
        return sum(c["unread"] for c in self.call(pane, "chats", unread=True, limit=100000)["chats"])

    def news(self, pane):
        """(the note that wakes this agent, {chat: newest seq it covers}), or None: unread direct messages and mentions
        no earlier note covered. A chat the agent muted for itself stays quiet."""
        told, parts, covers = self.agents[pane]["told"], [], {}
        for c in self.call(pane, "chats", unread=True, limit=100000)["chats"]:
            direct = c["kind"] == "direct" and c["notify"] == "all"
            if c["notify"] == "none" or not (direct or c["mentioned"]):
                continue
            found = self.call(pane, "read", chat=c["id"], peek=True, mentions=not direct, limit=1000)
            new = [m for m in found["messages"] if m["seq"] > told.get(c["id"], 0)]
            if found["fallback"] or not new:
                continue
            covers[c["id"]] = max(m["seq"] for m in new)
            who = ", ".join(dict.fromkeys(m["from"] for m in new))
            parts.append("unread direct message from " + who if direct else "unread mention by %s in %s" % (who, c["title"]))
        return ("swarmchat: " + "; ".join(parts), covers) if parts else None


# ---------------------------------------------------------------------- the running backend


class Backend:
    def __init__(self, wheeld):
        self.wheeld = wheeld
        self.lock = threading.RLock()  # over the chat: a pass and an agent's call never sign one agent up twice
        self.turn = threading.Event()  # something changed: run a pass now
        self.chat = None
        self.config = None
        self.up = False
        self.posts = 0  # grows with every message on the server
        self.seen = {}  # pane -> `posts` when it was last found idle and looked at
        self.missing = {}  # pane -> since when
        self.waking = {}  # pane -> the `wheel agent send` that wakes it, which may be held a long time

    def start(self):
        self.began = time.monotonic()
        for run in (self.follow_chat, self.follow_agents, self.passes):
            threading.Thread(target=run, daemon=True).start()

    def open(self):
        """Connect with the address and admin token the install saved, read once they are there."""
        config = swarmchat_app.config()
        if not config:
            raise RuntimeError("this machine has no chat server set: run install.py")
        if swarmchat_app.FOLDER not in sys.path:
            sys.path.insert(0, swarmchat_app.FOLDER)
        importlib.invalidate_caches()  # an install may have fetched the folder since the last try
        from swarmchat.client import Client
        saved = self.wheeld.call("store.get", {"scope": "plugin", "key": "state"})
        state = saved["value"] if saved else {}
        if state.get("server") != config["server"]:  # users and channels of another server mean nothing here
            state = {"server": config["server"]}

        def save():
            self.wheeld.call("store.put", {"scope": "plugin", "key": "state", "value": state, "secret": True})

        with self.lock:
            self.config = config
            self.connect = lambda token: Client(config["server"], token)
            self.chat = Chat(self.connect, self.connect(config["admin_token"]), state, save)

    def follow_chat(self):
        """Wait on the server's feed, which tells of every message, whoever it is for."""
        feed, after, why = None, 0, None
        while True:
            try:
                if self.chat is None:
                    self.open()
                if feed is None:
                    feed, after = self.connect(self.config["admin_token"]), sys.maxsize  # past the end: starts at now
                got = feed.call("view_feed", {"after": after, "timeout": 25}, http_timeout=35)
                after = got["feed"]
                if not self.up or got.get("reset") or any(e["kind"] in ("message", "change") for e in got["events"]):
                    self.up, why = True, None
                    self.posts += 1
                    self.turn.set()
            except Exception as e:
                self.up, feed = False, None
                if str(e) != why:
                    why = str(e)
                    log("chat: " + why)
                time.sleep(3)

    def follow_agents(self):
        while True:
            watch = subprocess.Popen(["wheel", "agent", "watch"], stdout=subprocess.PIPE, stdin=subprocess.DEVNULL)
            for _ in watch.stdout:
                self.turn.set()
            watch.wait()
            time.sleep(1)

    def status(self):
        out = subprocess.run(["wheel", "status", "--json"], check=True, capture_output=True, timeout=10).stdout
        return read_status(json.loads(out))

    def passes(self):
        why = None
        while True:
            self.turn.wait(PASS_EVERY)
            self.turn.clear()
            if not self.up:
                continue
            try:
                self.run_pass()
                why = None
            except Exception as e:
                self.notice(e)
                if str(e) != why:
                    why = str(e)
                    log("pass: %s: %s" % (type(e).__name__, why))

    def notice(self, error):
        """After a request the chat server did not answer, nobody waits on it again until its feed does."""
        if getattr(error, "status", None) == 0:
            self.up = False

    def run_pass(self):
        machine, panes, agents, live = self.status()
        refused = None
        for pane, agent in agents.items():
            try:
                self.look_at(machine, pane, agent, live)
            except Exception as e:
                if not getattr(e, "status", None):
                    raise
                refused = e  # one agent's trouble keeps no other from its turn
        self.sweep(panes)
        if refused:
            raise refused

    def look_at(self, machine, pane, agent, live):
        with self.lock:
            self.chat.settle(machine, pane, agent, live)
        posts = self.posts
        send = self.waking.get(pane)
        if send:
            if agent["terminal"]:
                with self.lock:
                    news = self.chat.news(pane)
                if not news:  # read while the wake was held
                    send.terminate()
            return
        if not agent["wakeable"] or self.seen.get(pane) == posts:
            return
        with self.lock:
            news = self.chat.news(pane)
        if news:
            note, covers = news
            # `--timeout 0`: the reply is not waited for.
            how = ["--hold"] if agent["terminal"] else ["--timeout", "0"]
            self.waking[pane] = send = subprocess.Popen(["wheel", "agent", "send", pane, note, *how], stdin=subprocess.DEVNULL,
                                                        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
            threading.Thread(target=self.wake, args=(pane, note, covers, send), daemon=True).start()
        else:
            self.seen[pane] = posts

    def wake(self, pane, note, covers, send):
        """Wait until the note is sent, which starts a turn, and remember what it covered."""
        try:
            why = send.communicate()[1].strip()
            if send.returncode not in (0, 3):  # 3: sent, and the reply did not end in 0 seconds
                log("%s not woken: %s" % (pane, why or "it read the messages first"))
                return
            log("woke %s: %s" % (pane, note))
            with self.lock:
                self.chat.agents[pane]["told"].update(covers)
                self.chat.save()
        except KeyError:  # its pane closed meanwhile
            pass
        finally:
            self.waking.pop(pane, None)

    def sweep(self, panes):
        """Remove the users of closed panes, so nobody writes to an agent that is gone."""
        now = time.monotonic()
        for pane in list(self.chat.agents):
            if pane in panes:
                self.missing.pop(pane, None)
            elif now - self.missing.setdefault(pane, now) > GONE_AFTER:
                with self.lock:
                    self.chat.remove(pane)
                del self.missing[pane]

    def invoke(self, action, pane):
        while not self.up and time.monotonic() < self.began + 3:  # just started: the first connection takes a moment
            time.sleep(0.05)
        if action == "unread" and not self.up:
            return {"unread": None}
        if not self.up:
            raise RuntimeError("the chat server cannot be reached")
        machine, _, agents, live = self.status()
        with self.lock:
            if pane in agents:
                self.chat.settle(machine, pane, agents[pane], live)
            if action == "unread":
                return {"unread": self.chat.unread(pane)}
            self.chat.call(pane, "whoami")  # a token the agent replaced itself is renewed here
            return {"server": self.config["server"], "token": self.chat.agents[pane]["token"]}


# ---------------------------------------------------------------------- JSON-RPC with wheeld


class Wheeld:
    def __init__(self):
        self.out = threading.Lock()
        self.ids = itertools.count(1)
        self.waiting = {}

    def write(self, message):
        body = json.dumps(dict(message, jsonrpc="2.0")).encode()
        with self.out:
            sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
            sys.stdout.buffer.flush()

    def read(self):
        length = None
        while True:
            line = sys.stdin.buffer.readline()
            if not line:
                return None
            if not line.strip():
                return json.loads(sys.stdin.buffer.read(length))
            name, _, value = line.decode().partition(":")
            if name.lower() == "content-length":
                length = int(value)

    def call(self, method, args):
        """One `wheel/call`, from any thread but the one that reads."""
        n, slot = next(self.ids), {"done": threading.Event()}
        self.waiting[n] = slot
        self.write({"id": n, "method": "wheel/call", "params": {"method": method, "args": args}})
        if not slot["done"].wait(10):
            raise RuntimeError("wheeld did not answer " + method)
        if "error" in slot["reply"]:
            raise RuntimeError(slot["reply"]["error"]["message"])
        return slot["reply"]["result"]


def main():
    wheeld = Wheeld()
    backend = Backend(wheeld)

    def answer(message):
        params = message["params"]
        try:
            reply = {"result": backend.invoke(params["action"], params["caller"]["pane"])}
        except Exception as e:
            backend.notice(e)
            reply = {"error": {"code": -32000, "message": str(e) or type(e).__name__}}
        wheeld.write(dict(reply, id=message["id"]))

    while True:
        message = wheeld.read()
        method = message and message.get("method")
        if message is None or method == "shutdown":
            return
        if method is None:
            slot = wheeld.waiting.pop(message["id"], None)
            if slot:
                slot["reply"] = message
                slot["done"].set()
        elif method == "initialize":
            wheeld.write({"id": message["id"], "result": {"feeds": [], "actions": ["unread", "login"]}})
            backend.start()
        elif method == "action/invoke":
            threading.Thread(target=answer, args=(message,), daemon=True).start()


if __name__ == "__main__":
    main()
