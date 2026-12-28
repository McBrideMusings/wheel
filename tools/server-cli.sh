#!/bin/bash
# Check `wheel server` and the global `--server` (wheel-2aln.6, ADR-0057) against two throwaway
# wheelds, each with its remote listener on 127.0.0.1: `server add` pairs with A's code and records
# its id; `--server` reaches A's spaces and not B's; a renamed label still resolves by id; disable
# refuses; a dead address ahead of a live one is passed over and the live one remembered (ADR-0062);
# an address that now leads to B is refused naming both ids; `remove` forgets it. The list
# goes to a scratch file (WHEEL_SERVERS_FILE); the credential goes to the login Keychain under
# "Wheel Server" and the scratch server's id, and `remove` takes it out. Then the ssh:// route through
# this Mac's sshd (skipped when it needs a prompt). Prints PASS or FAIL per
# check. Uses no GUI; kills what it starts by pid.
#
#   tools/server-cli.sh        # uses target/debug/wheeld and target/debug/wheel
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
WHEELD=${WHEELD:-$ROOT/target/debug/wheeld}
WHEEL=${WHEEL:-$ROOT/target/debug/wheel}
T=/private/tmp/claude/wheel/server-cli
FAILS=0
PIDS=()
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; FAILS=$((FAILS + 1)); }
port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
cleanup() {
  [ -n "${A_ID:-}" ] && security delete-generic-password -s "Wheel Server" -a "$A_ID" > /dev/null 2>&1
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null && wait "$p" 2>/dev/null; done
}
trap cleanup EXIT

# start <dir> <local port> <remote port>
start() {
  mkdir -p "$1/support" "$1/logs"
  printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$3" > "$1/machine.toml"
  "$WHEELD" --listen "127.0.0.1:$2" --support-dir "$1/support" --machine-file "$1/machine.toml" \
    --log-dir "$1/logs" --cli "$WHEEL" >> "$1/wheeld.out" 2>&1 &
  PIDS+=($!)
  for _ in $(seq 1 100); do
    [ -f "$1/support/token" ] && nc -z 127.0.0.1 "$3" > /dev/null 2>&1 && return
    sleep 0.2
  done
  echo "wheeld in $1 never listened on $3"
}
# local <dir> <port> <args...>: a command on that wheeld's local listener.
local_w() { local d=$1 p=$2; shift 2; env -u WHEEL_PANE -u WHEEL_SPACE "$WHEEL" --url "ws://127.0.0.1:$p/ws" --token-file "$d/support/token" "$@"; }
# w <args...>: a command that names its server with --server, from inside a pane's environment.
w() { env WHEEL_SERVERS_FILE="$T/servers.toml" WHEEL_PANE=p999999 "$WHEEL" "$@"; }
id_of() { local_w "$1" "$2" status --json | python3 -c "import json,sys; print(json.load(sys.stdin)['host']['id'])"; }

rm -rf "$T"
mkdir -p "$T"
AL=$(port); AR=$(port); BL=$(port); BR=$(port)
start "$T/a" "$AL" "$AR"
start "$T/b" "$BL" "$BR"
A_ID=$(id_of "$T/a" "$AL")
B_ID=$(id_of "$T/b" "$BL")
local_w "$T/a" "$AL" space new --dir "$T" --name only-on-a > /dev/null
local_w "$T/b" "$BL" space new --dir "$T" --name only-on-b > /dev/null

CODE=$(local_w "$T/a" "$AL" remote pair --address 127.0.0.1)
OUT=$(w server add "$CODE" --label dev 2>&1)
echo "$OUT" | grep -q "paired with dev ($A_ID)" && pass "server add pairs and records the id ($A_ID)" || fail "server add: $OUT"
grep -q "id = \"$A_ID\"" "$T/servers.toml" && pass "servers.toml holds the id" || fail "servers.toml holds the id"
grep -qi "credential" "$T/servers.toml" && fail "servers.toml holds no credential" || pass "servers.toml holds no credential"
security find-generic-password -s "Wheel Server" -a "$A_ID" > /dev/null 2>&1 && pass "the credential is in the Keychain" || fail "the credential is in the Keychain"
local_w "$T/a" "$AL" remote devices | grep -q "wheel CLI on" && pass "A lists the CLI as a device" || fail "A lists the CLI as a device"

SPACES=$(w --server dev space ls 2>&1)
echo "$SPACES" | grep -q only-on-a && ! echo "$SPACES" | grep -q only-on-b && pass "--server dev space ls lists A's spaces" || fail "--server dev space ls: $SPACES"
w --server "$A_ID" space ls 2>&1 | grep -q only-on-a && pass "--server takes the id" || fail "--server takes the id"
OUT=$(w --server dev pane near 2>&1)
echo "$OUT" | grep -q p999999 && fail "--server ignores this machine's WHEEL_PANE: $OUT" || pass "--server ignores this machine's WHEEL_PANE"

w server rename dev box > /dev/null
w --server box space ls 2>&1 | grep -q only-on-a && pass "the new label resolves" || fail "the new label resolves"
w --server "$A_ID" space ls 2>&1 | grep -q only-on-a && pass "a renamed server still resolves by id" || fail "a renamed server still resolves by id"
w server rename box local > /dev/null 2>&1 && fail "the label local is refused" || pass "the label local is refused"

STATUS=$(w server status --url "ws://127.0.0.1:$AL/ws" --token-file "$T/a/support/token" 2>&1)
echo "$STATUS" | grep -q "^box .*ok:" && pass "server status reports box ok" || fail "server status: $STATUS"

# A server is a label and ordered addresses (ADR-0062). With an ssh address (no route built yet)
# and a dead one ahead of A's, the dead one marked as the last to answer, a command skips the ssh
# one, fails on the dead one, reaches A on the third, and remembers it.
DEAD=$(port)
python3 - "$T/servers.toml" "wss://127.0.0.1:$DEAD/ws" <<'PY'
import json, sys, tomllib
path, dead = sys.argv[1], sys.argv[2]
with open(path, "rb") as f:
    data = tomllib.load(f)
server = data["server"][0]
real = server["addresses"][0]
server["addresses"] = [{"route": "ssh", "url": "ssh://me@127.0.0.1"}, {"route": "https", "url": dead, "fingerprint": real["fingerprint"]}, real]
server["answered"] = dead
value = lambda v: str(v).lower() if isinstance(v, bool) else json.dumps(v)
lines = []
for s in data["server"]:
    lines += ["[[server]]"] + [f"{k} = {value(v)}" for k, v in s.items() if k != "addresses"]
    for a in s["addresses"]:
        lines += ["", "[[server.addresses]]"] + [f"{k} = {value(v)}" for k, v in a.items()]
    lines.append("")
open(path, "w").write("\n".join(lines))
PY
REAL_URL="wss://127.0.0.1:$AR/ws"
w server list | grep -q "ssh://me@127.0.0.1, wss://127.0.0.1:$DEAD/ws, $REAL_URL" && pass "server list shows the addresses in order" || fail "server list: $(w server list 2>&1)"
w --server box space ls 2>&1 | grep -q only-on-a && pass "a dead address ahead of a live one is passed over" || fail "ordered addresses: $(w --server box space ls 2>&1)"
grep -q "^answered = \"$REAL_URL\"" "$T/servers.toml" && pass "the address that answered is remembered" || fail "answered: $(cat "$T/servers.toml")"
STATUS=$(w server status --url "ws://127.0.0.1:$AL/ws" --token-file "$T/a/support/token" --json 2>&1)
echo "$STATUS" | python3 -c "import json,sys; r=[x for x in json.load(sys.stdin) if x['label']=='box'][0]; sys.exit(r['url'] != '$REAL_URL' or r['state'] != 'ok')" && pass "server status names the address that answered" || fail "status url: $STATUS"

w server disable box > /dev/null
w --server box space ls > /dev/null 2>&1 && fail "a disabled server is refused" || pass "a disabled server is refused"
w server enable box > /dev/null

# A wheeld that lost its server-id (reinstalled, its support folder wiped) answers at the same
# address with the same certificate and devices, and a new id: only the id tells it apart.
kill "${PIDS[0]}" 2>/dev/null; wait "${PIDS[0]}" 2>/dev/null
rm "$T/a/support/server-id"
start "$T/a" "$AL" "$AR"
NEW_ID=$(id_of "$T/a" "$AL")
OUT=$(w --server box space ls 2>&1)
echo "$OUT" | grep -q "another wheeld" && echo "$OUT" | grep -q "$A_ID" && echo "$OUT" | grep -q "$NEW_ID" && pass "a server answering with another id is refused, naming both" || fail "another id: $OUT"
echo "$OUT" | grep -q only-on-a && fail "the refused server's spaces are not listed" || pass "the refused server's spaces are not listed"

w server remove box > /dev/null
security find-generic-password -s "Wheel Server" -a "$A_ID" > /dev/null 2>&1 && fail "remove deletes the credential" || pass "remove deletes the credential"
w server list | grep -q box && fail "remove drops the entry" || pass "remove drops the entry"

# The ssh:// route (ADR-0062), through this Mac's own sshd and the person's keys: the far end's
# `wheel remote local` reports A, and the CLI forwards to it. WHEEL_SSH_REMOTE_WHEEL points the far
# end at this build and A. Skipped when ssh to 127.0.0.1 needs a prompt.
if ssh -o BatchMode=yes -o ConnectTimeout=5 127.0.0.1 true > /dev/null 2>&1; then
  REPORT=$(local_w "$T/a" "$AL" remote local 2>&1)
  echo "$REPORT" | python3 -c "import json,sys; r=json.load(sys.stdin); sys.exit(not (r['port'] == $AL and r['server'] == '$NEW_ID' and r['token'] == open('$T/a/support/token').read().strip()))" && pass "remote local reports A's port, token and id" || fail "remote local: $REPORT"
  # A temp folder of this run's own: a killed wheel's socket folder in the person's is not this run's.
  mkdir -p "$T/tmp"; export TMPDIR="$T/tmp"
  export WHEEL_SSH_REMOTE_WHEEL="'$WHEEL' --url ws://127.0.0.1:$AL/ws --token-file '$T/a/support/token'"
  OUT=$(w server add ssh://127.0.0.1 --label viassh 2>&1)
  echo "$OUT" | grep -q "added viassh ($NEW_ID) the address ssh://127.0.0.1" && pass "server add ssh:// adds A by its id" || fail "server add ssh: $OUT"
  grep -q 'route = "ssh"' "$T/servers.toml" && pass "servers.toml lists the ssh address" || fail "servers.toml: $(cat "$T/servers.toml")"
  w --server viassh space ls 2>&1 | grep -q only-on-a && pass "--server reaches A over ssh" || fail "--server over ssh: $(w --server viassh space ls 2>&1)"
  pgrep -f "wheel-ssh-[^/]+/wheeld.sock" > /dev/null && fail "the forward ends with the command" || pass "the forward ends with the command"
  ls -d "${TMPDIR:-/tmp}"/wheel-ssh-* > /dev/null 2>&1 && fail "the forward's socket folder is removed: $(ls -d "${TMPDIR:-/tmp}"/wheel-ssh-*)" || pass "the forward's socket folder is removed"
  OUT=$(WHEEL_SSH_REMOTE_WHEEL=/nonexistent/wheel w server add ssh://127.0.0.1 2>&1)
  echo "$OUT" | grep -q "has no \`wheel\`" && pass "a far end without wheel says so" || fail "no wheel: $OUT"
  OUT=$(w server add ssh://-oProxyCommand=touch 2>&1)
  echo "$OUT" | grep -q "not an ssh://" && pass "an address ssh would read as an option is refused" || fail "option address: $OUT"
  w server remove viassh > /dev/null
  unset WHEEL_SSH_REMOTE_WHEEL
else
  echo "SKIP ssh:// route: ssh to 127.0.0.1 needs a prompt"
fi

[ "$FAILS" -eq 0 ] && echo "ALL PASS" || { echo "$FAILS FAILED"; exit 1; }
