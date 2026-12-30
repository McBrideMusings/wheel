#!/usr/bin/env python3
"""Run SwarmChat's server on this Linux machine, as the systemd user unit swarmchat.service.

    python3 host.py [--port 8484]

It listens on the machine's Tailscale address and no other, starts at boot (the user needs `loginctl enable-linger`)
and keeps its data, with the admin and view tokens, in ~/.local/share/swarmchat. Run it again to move to another
pinned commit.
"""
import argparse
import os
import subprocess
import sys
import time
import urllib.request

import swarmchat_app

# The address is asked for at every start. An empty one would mean every interface, so the unit then fails and systemd
# tries again: at boot this waits for Tailscale to come up.
UNIT = """[Unit]
Description=SwarmChat: the chat the coding agents share
StartLimitIntervalSec=0

[Service]
WorkingDirectory={app}
ExecStart=/bin/sh -c 'ip=$$(tailscale ip -4) && [ -n "$$ip" ] && exec python3 -m swarmchat serve --host "$$ip" --port {port}'
Restart=always
RestartSec=3

[Install]
WantedBy=default.target
"""


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--port", type=int, default=8484)
    port = p.parse_args().port
    unit = os.path.expanduser("~/.config/systemd/user/swarmchat.service")
    os.makedirs(os.path.dirname(unit), exist_ok=True)
    with open(unit, "w") as f:
        f.write(UNIT.format(app=swarmchat_app.fetch(), port=port))
    for args in (["daemon-reload"], ["enable", "-q", "swarmchat"], ["restart", "swarmchat"]):
        subprocess.run(["systemctl", "--user", *args], check=True)
    ip = subprocess.run(["tailscale", "ip", "-4"], check=True, capture_output=True, text=True).stdout.strip()
    url = "http://%s:%d" % (ip, port)
    for _ in range(40):
        try:
            urllib.request.urlopen(url + "/v1/health", timeout=2).read()
            break
        except OSError:
            time.sleep(0.25)
    else:
        sys.exit("swarmchat did not answer at %s; read journalctl --user -u swarmchat" % url)
    print("SwarmChat answers at " + url)
    linger = subprocess.run(["loginctl", "show-user", os.environ.get("USER", ""), "-p", "Linger", "--value"],
                            capture_output=True, text=True).stdout.strip()
    if linger != "yes":
        print("It will not start at boot until you run: loginctl enable-linger")


if __name__ == "__main__":
    main()
