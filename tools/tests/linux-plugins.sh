#!/bin/bash
# linux-plugins.py stages a machine plugin as its checkout's git-tracked files, links it by id and
# protects what its .gitignore names. A `bin/` program is built with a stand-in cargo.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
fail() { echo "FAIL: $*"; exit 1; }

mkdir -p "$T/repo/plugins/demo/panes" "$T/repo/plugins/demo/state"
git -C "$T/repo" init -q
printf '[plugin]\nid = "demo"\n' > "$T/repo/plugins/demo/wheel-plugin.toml"
echo 'return {}' > "$T/repo/plugins/demo/panes/demo.luau"
printf '/state/\n# a comment\n*.log\n!keep.log\n' > "$T/repo/plugins/demo/.gitignore"
echo 'written by the backend' > "$T/repo/plugins/demo/state/hosts"
git -C "$T/repo" add -A
# A plugin that is its own repo: its folder is the checkout's root.
mkdir -p "$T/solo"
git -C "$T/solo" init -q
printf '[plugin]\nid = "solo"\n' > "$T/solo/wheel-plugin.toml"
printf '/state/\n' > "$T/solo/.gitignore"
git -C "$T/solo" add -A
# A plugin another tool installed, outside any checkout: left out, and the others still stage.
mkdir -p "$T/installed"
printf '[plugin]\nid = "installed"\n' > "$T/installed/wheel-plugin.toml"
mkdir -p "$T/machine"
ln -s "$T/repo/plugins/demo" "$T/machine/demo"

out="$(printf '[{"id": "demo", "scope": "machine", "dir": "%s", "backend": {"command": "wheel-commands"}}, {"id": "solo", "scope": "machine", "dir": "%s"}, {"id": "sample", "scope": "builtin"}, {"id": "installed", "scope": "machine", "dir": "%s"}]' "$T/machine/demo" "$T/solo" "$T/installed" |
  python3 "$ROOT/tools/linux-plugins.py" "$T/stage/out" x86_64-unknown-linux-gnu "$T/build.log")"

[ -f "$T/stage/out/repo/plugins/demo/wheel-plugin.toml" ] || fail "the manifest was not staged"
[ -f "$T/stage/out/repo/plugins/demo/panes/demo.luau" ] || fail "the pane script was not staged"
[ ! -e "$T/stage/out/repo/plugins/demo/state" ] || fail "an untracked state folder was staged"
[ -f "$T/stage/out/solo/wheel-plugin.toml" ] || fail "the repo-root plugin was not staged"
python3 - "$out" <<'EOF' || fail "plan: $out"
import json, sys
plan = json.loads(sys.argv[1])
assert plan["links"] == {"demo": "repo/plugins/demo", "solo": "solo"}, plan
assert plan["protect"] == ["/repo/plugins/demo/state/", "/repo/plugins/demo/*.log", "/repo/plugins/demo/**/*.log", "/solo/state/"], plan
EOF
if printf '[{"id": "demo", "scope": "machine", "dir": "%s", "error": "bad manifest"}]' "$T/machine/demo" |
  python3 "$ROOT/tools/linux-plugins.py" "$T/stage/bad" x86_64-unknown-linux-gnu "$T/build.log" >/dev/null 2>"$T/bad.err"; then
  fail "a plugin that does not load was staged"
fi
grep -q "demo does not load: bad manifest" "$T/bad.err" || fail "no reason given: $(cat "$T/bad.err")"
# A backend under bin/ is built for the host and staged where the manifest names it.
mkdir -p "$T/repo/plugins/rusty/bin" "$T/stubs"
printf '[plugin]\nid = "rusty"\n' > "$T/repo/plugins/rusty/wheel-plugin.toml"
git -C "$T/repo" add plugins/rusty/wheel-plugin.toml
echo 'for the Mac' > "$T/repo/plugins/rusty/bin/rusty"
cat > "$T/stubs/cargo" <<STUB
#!/bin/sh
if [ "\$1" = metadata ]; then echo '{"target_directory": "$T/out"}'; exit 0; fi
mkdir -p "$T/out/x86_64-unknown-linux-gnu/debug" && echo 'for Linux' > "$T/out/x86_64-unknown-linux-gnu/debug/rusty"
STUB
chmod +x "$T/stubs/cargo"
printf '[{"id": "rusty", "scope": "machine", "dir": "%s", "backend": {"command": "bin/rusty backend"}}]' "$T/repo/plugins/rusty" |
  PATH="$T/stubs:$PATH" python3 "$ROOT/tools/linux-plugins.py" "$T/stage/bin" x86_64-unknown-linux-gnu "$T/build.log" >/dev/null
[ "$(cat "$T/stage/bin/repo/plugins/rusty/bin/rusty")" = 'for Linux' ] || fail "the bin/ program was not built for the host"
echo "ok: linux-plugins stages tracked files, links by id, protects ignored state and refuses a broken plugin"
