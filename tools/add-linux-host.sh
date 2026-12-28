#!/bin/bash
# Put Wheel on a Linux machine this Mac reaches over ssh (ADR-0058): `make add-linux-host HOST=user@box`.
# It refuses a host ssh cannot reach, then runs the Linux deploy for that host alone (build
# wheeld on WHEEL_BUILD_HOST, stage it, install the systemd user unit and start it, give it this
# checkout's plugins),
# then lists it in the `wheel` CLI's servers and in the Mac app's, which connects at once. Later
# deploys reach it once it is in WHEEL_LINUX_HOSTS; the last line says whether it is.
set -euo pipefail
HOST="${1:-}"
[ -n "$HOST" ] || { echo "usage: make add-linux-host HOST=user@box" >&2; exit 2; }
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WHEEL="${WHEEL:-wheel}"

reach="$(ssh -o BatchMode=yes -o ConnectTimeout=10 "$HOST" 'uname -sm; command -v systemctl python3 tar' 2>&1)" ||
  { echo "add-linux-host: ssh $HOST failed: $(tail -1 <<<"$reach")" >&2; exit 1; }
case "$(head -1 <<<"$reach")" in
  "Linux x86_64") ;;
  *) echo "add-linux-host: $HOST is $(head -1 <<<"$reach"); the Linux deploy builds for x86_64 Linux only" >&2; exit 1 ;;
esac
for tool in systemctl python3 tar; do
  grep -q "/$tool\$" <<<"$reach" || { echo "add-linux-host: $HOST has no $tool, which the deploy runs there" >&2; exit 1; }
done

for step in deploy restart pages plugins; do
  WHEEL_LINUX_HOSTS="$HOST" bash "$ROOT/tools/linux-server.sh" "$step"
done

"$WHEEL" server add "ssh://$HOST"
id="$("$WHEEL" server list --json | python3 -c '
import json, sys
url = sys.argv[1]
print(next(s["id"] for s in json.load(sys.stdin)["servers"] if any(a["url"] == url for a in s["addresses"])))
' "ssh://$HOST")"
"$WHEEL" server app add "$id"

if [ -z "${WHEEL_LINUX_HOSTS+set}" ] && [ -f "$HOME/.claude/.env" ]; then
  hosts="$(set -a; . "$HOME/.claude/.env"; printf '%s' "${WHEEL_LINUX_HOSTS:-}")"
else
  hosts="${WHEEL_LINUX_HOSTS:-}"
fi
case " $hosts " in
  *" $HOST "*) echo "add-linux-host: $HOST is in WHEEL_LINUX_HOSTS, so every deploy reaches it" ;;
  *) echo "add-linux-host: $HOST is not in WHEEL_LINUX_HOSTS (\"$hosts\"), so later deploys skip it until it is added" ;;
esac
