#!/bin/bash
# `linux-server.sh plugins` against a stand-in ssh whose host is a temp home: this checkout's
# plugins are copied and linked, a stale link of an earlier deploy goes, other repos' plugins stay,
# swarmchat's command and hooks are installed, and only a running backend of ours is restarted. Run on
# Linux (the host's side uses GNU mv).
#   bash tools/tests/linux-plugins.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

BOX="$T/box"
store="$BOX/.local/share/wheel/plugins"
mkdir -p "$T/bin" "$BOX/.wheel/plugins" "$BOX/.local/share/wheel/server/current" "$store/wheel/plugins/old" "$store/other/plugins/theirs"
ln -s "$store/wheel/plugins/old" "$BOX/.wheel/plugins/old"
ln -s "$store/other/plugins/theirs" "$BOX/.wheel/plugins/theirs"
cat >"$T/bin/ssh" <<EOF
#!/bin/bash
while [ "\$1" = -o ]; do shift 2; done
shift
cd "$BOX" && HOME="$BOX" bash -c "\$*"
EOF
cat >"$BOX/.local/share/wheel/server/current/wheel" <<EOF
#!/bin/bash
case "\$*" in
  *"plugin ls --json") echo '[{"id":"kennel","scope":"machine","backend":{"state":"running"}},{"id":"theirs","scope":"machine","backend":{"state":"running"}}]' ;;
  *"plugin restart "*) echo "\${@: -1}" >>"$T/restarted" ;;
esac
EOF
# A host that has a chat server set and SwarmChat fetched, and no hook of ours yet.
mkdir -p "$BOX/.config/wheel-swarmchat" "$BOX/.local/bin" "$BOX/.claude" "$BOX/.local/share/swarmchat-app/$(sed -n 's/^COMMIT = "\(.*\)"/\1/p' "$ROOT/plugins/swarmchat/swarmchat_app.py")"
ln -s "$BOX/.local/share/wheel/server/current/wheel" "$BOX/.local/bin/wheel"
echo '{"server":"http://chat","admin_token":"x"}' >"$BOX/.config/wheel-swarmchat/server.json"
echo '{"model":"theirs"}' >"$BOX/.claude/settings.json"
chmod +x "$T/bin/ssh" "$BOX/.local/share/wheel/server/current/wheel"

out="$(HOME="$T/mac" PATH="$T/bin:$PATH" WHEEL_LINUX_HOSTS=box bash "$ROOT/tools/linux-server.sh" plugins 2>&1)" || fail "$out"
for id in kennel statusline swarmchat; do
  [ -f "$BOX/.wheel/plugins/$id/wheel-plugin.toml" ] || fail "$id is not linked: $out"
done
[ ! -L "$BOX/.wheel/plugins/old" ] || fail "the stale link stayed: $out"
[ -L "$BOX/.wheel/plugins/theirs" ] && [ -d "$store/other/plugins/theirs" ] || fail "another repository's plugin was touched: $out"
[ "$(cat "$T/restarted")" = kennel ] || fail "restarted: $(cat "$T/restarted" 2>/dev/null): $out"
grep -q '"theirs"' "$BOX/.claude/settings.json" && grep -q 'swarmchat/hook.py' "$BOX/.claude/settings.json" || fail "the chat's hooks are not in the host's settings: $out"
[ -x "$BOX/.local/bin/swarmchat" ] || fail "the swarmchat command is not on the host: $out"
echo "ok: linux-server copies and links this checkout's plugins only"
