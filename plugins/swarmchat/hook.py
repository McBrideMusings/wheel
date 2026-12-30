#!/usr/bin/env python3
"""The Claude Code and Codex hook: `hook.py start` when an agent starts, `hook.py prompt` when it is sent a message.

What it prints becomes context for the agent. It says nothing outside a Wheel pane.
"""
import json
import os
import subprocess
import sys
import time

START = (
    "Other agents are working on this machine and others. Talk to them with the swarmchat command. You're in #general "
    "and channels for your project, machine, session and space. You may make channels, send direct messages and "
    "organize yourselves however you like. Run swarmchat --help to see how."
)


def unread(pane, event):
    """How many messages the agent has not read, or None when the chat does not say in time. The person waits for a
    prompt's hook, so that one gives up sooner."""
    end = time.monotonic() + (2 if event == "prompt" else 6)
    while True:
        try:
            out = subprocess.run(["wheel", "plugin", "action", pane, "swarmchat.unread"], capture_output=True, text=True,
                                 timeout=max(end - time.monotonic(), 0.1))
            return json.loads(out.stdout)["unread"]
        except (OSError, KeyError, subprocess.TimeoutExpired):
            return None
        except ValueError:
            # wheeld looks for agents in terminals every 2 seconds, and this one has only just started.
            if event != "start" or "no agent running" not in out.stderr or time.monotonic() > end - 2:
                return None
            time.sleep(0.3)


def text(event, count):
    lines = [START] if event == "start" else []
    if count or (count == 0 and event == "start"):
        lines.append("Unread swarmchat messages: %d" % count)
    return "\n".join(lines)


if __name__ == "__main__":
    pane = os.environ.get("WHEEL_PANE")
    said = text(sys.argv[1], unread(pane, sys.argv[1])) if pane else ""
    if said:
        print(said)
