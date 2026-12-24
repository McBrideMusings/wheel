#!/usr/bin/env bash
# § What wheeld adds to a plugin page's request (project-perf, "plugin page"). The same small file is
# asked for 300 times on one kept connection from the backend's port, and through wheeld at the pane's address,
# with PACKAGES (40) more packages in the project; the check is the median of what the second takes over the first.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$CHECKS_DIR/plugin-page-fixture.sh"
LIMIT_MS="${LIMIT_MS:-10}"
PACKAGES="${PACKAGES:-40}"
PROJ="$SCR/proj"
mkdir -p "$PROJ"
plugin_pages "$PROJ"
for i in $(seq 1 "$PACKAGES"); do
  mkdir -p "$PROJ/.wheel/plugins/other$i"
  sed "s/\"folder\"/\"other$i\"/" "$PROJ/.wheel/plugins/folder/wheel-plugin.toml" >"$PROJ/.wheel/plugins/other$i/wheel-plugin.toml"
done
# The key is the backend's own; this copy takes any, so the port can be timed without wheeld.
sed -i '' 's/^    def keyed(self):/    protocol_version = "HTTP\/1.1"\n    def keyed(self):\n        return True/' "$PROJ/.wheel/plugins/served/backend.py"
start_daemon --state-file "$SCR/spaces.json"
w space new --dir "$PROJ" >/dev/null
export WHEEL_SPACE="$(w space ls | jget spaces.0.id)"
P="$(w space ls | jget spaces.0.root.id)"
w pane kind "$P" plugin --plugin served --plugin-pane main >/dev/null
curl -s -o /dev/null -H "Authorization: Bearer $(TOKEN)" "$(BASE)/artifacts/$P/web/look.css"
BPORT="$(w plugin ls --json | jq -r '.. | objects | select(.id? == "served") | .backend.port')"
OUT="$(python3 -I - "$PORT" "$BPORT" "/artifacts/$P" "$(TOKEN)" <<'PY'
import http.client, statistics, sys, time
port, backend, prefix, token = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3], sys.argv[4]
def median(port, path):
    c = http.client.HTTPConnection("127.0.0.1", port)
    took = []
    for _ in range(300):
        at = time.perf_counter()
        c.request("GET", path, headers={"Authorization": "Bearer " + token})
        r = c.getresponse(); r.read()
        assert r.status == 200, (path, r.status)
        took.append((time.perf_counter() - at) * 1000)
    return statistics.median(took)
direct, proxied = median(backend, "/web/look.css"), median(port, prefix + "/web/look.css")
print("%.2f %.2f %.2f" % (direct, proxied, proxied - direct))
PY
)"
read -r DIRECT PROXIED ADDED <<<"$OUT"
echo "median request: $DIRECT ms from the backend, $PROXIED ms through wheeld, $ADDED ms added (limit $LIMIT_MS)"
check "wheeld adds under $LIMIT_MS ms to a page's request" python3 -c "import sys; sys.exit(not float('${ADDED:-999}') < $LIMIT_MS)"
finish
