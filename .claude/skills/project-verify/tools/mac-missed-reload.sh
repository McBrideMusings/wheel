#!/usr/bin/env bash
# § A reload the client missed, in the Mac app: a page is told to reload while the window shows another
# server, or its file changes while wheeld is stopped. Once the client can act again each page loads the
# new file once, a page nothing changed for loads nothing, and a mirror loads with its source.
#
# mac-missed-reload.sh [parked|stopped]: one half, so both can run at once; both halves when neither is named.
# Needs a built Mac app (mac-lib.sh). WHEEL_SHOTS=<dir> keeps the pictures.
PART="${1:-}"
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$CHECKS_DIR/mac-lib.sh"
source "$CHECKS_DIR/plugin-page-fixture.sh"
trap 'app_cleanup; cleanup' EXIT
part() { [ -z "$PART" ] || [ "$PART" = "$1" ]; }
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

free_after() { local p=$(($1 + 1)); while ! port_free "$p"; do p=$((p + 1)); done; echo "$p"; }
PORT="$(pick_port)"; BPORT="$(free_after "$PORT")"; RPORT="$(free_after "$BPORT")"; HPORT="$(free_after "$RPORT")"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
mkdir -p "$PROJ/site" "$PROJ/far" "$PROJ/.wheel/plugins/embeds"
plugin_pages "$PROJ"
version() { printf '<!doctype html><title>%s</title><style>body{background:#fff;color:#000}</style><h1>%s</h1><script src=".wheel/client.js"></script><script src="data.js"></script>\n' "$1" "$1" >"$PROJ/site/index.html"; }
printf 'wheel.onData((value) => { document.body.dataset.value = value })\n' >"$PROJ/site/data.js"
version v1
printf '[artifacts.site]\npath = "site"\n' >"$PROJ/wheel.toml"
printf '[plugin]\nid = "embeds"\nversion = "1.0.0"\n\n[[pane]]\nid = "main"\ntitle = "Embeds an artifact"\nscript = "main.luau"\n' >"$PROJ/.wheel/plugins/embeds/wheel-plugin.toml"
printf 'return { view = function() return ui.WebView{ artifact = "site", height = 120 } end }\n' >"$PROJ/.wheel/plugins/embeds/main.luau"
printf '<!doctype html><title>far</title><h1>Browser page</h1>\n' >"$PROJ/far/index.html"
bg python3 -m http.server "$HPORT" --bind 127.0.0.1 --directory "$PROJ/far" >"$SCR/far.log" 2>&1

SPACE="$(w space new --dir "$PROJ")"
export WHEEL_SPACE="$SPACE"
WEB="$(w space ls | jget spaces.0.root.id)"
BROWSER="$(w pane split "$WEB" right)"
SCRIPT="$(w pane split "$WEB" down)"
FOLDER="$(w pane split "$BROWSER" down)"
EMBEDS="$(w pane split "$SCRIPT" right)"
AGENT="$(w pane split "$BROWSER" right)"
w pane kind "$WEB" web --artifact site >/dev/null || fail "pane kind web"
w pane kind "$BROWSER" browser --page "http://127.0.0.1:$HPORT/" >/dev/null || fail "pane kind browser"
w pane kind "$SCRIPT" plugin --plugin script --plugin-pane main >/dev/null || fail "pane kind script"
w pane kind "$FOLDER" plugin --plugin folder --plugin-pane main >/dev/null || fail "pane kind folder"
w pane kind "$EMBEDS" plugin --plugin embeds --plugin-pane main >/dev/null || fail "pane kind embeds"
w pane start "$AGENT" agent --agent claude >/dev/null || fail "pane start agent"
SERVED="$(w pane split "$AGENT" down)"
w pane kind "$SERVED" plugin --plugin served --plugin-pane main >/dev/null || fail "pane kind served"
MIRROR="$(w pane mirror "$WEB" --space "$SPACE")"

# The other server.
mkdir -p "$SCR/b/support" "$SCR/b/logs" "$SCR/b/dir"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >"$SCR/b/machine.toml"
bg "$WHEELD" --usage-fixture "$CHECKS_DIR/no-usage.json" --listen "127.0.0.1:$BPORT" --support-dir "$SCR/b/support" \
  --machine-file "$SCR/b/machine.toml" --log-dir "$SCR/b/logs" --cli "$WHEEL" >"$SCR/b/wheeld.out" 2>&1
b() { env -u WHEEL_SPACE "$WHEEL" --url "ws://127.0.0.1:$BPORT/ws" --token-file "$SCR/b/support/token" "$@"; }
poll 20 b status || { echo "the second wheeld never answered" >&2; exit 1; }
b space new --dir "$SCR/b/dir" >/dev/null
B_ID="$(b status --json | jq -r .host.id)"
B_SESSION="$(b session ls --json | jq -r '.[0].id')"
A_SESSION="$(w session ls --json | jq -r '.[0].id')"

launch_app && ok "the hidden app starts" || { fail "the hidden app starts"; finish; }
app_post "/window/size?w=1600&h=1000" >/dev/null

shot() { app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null && echo "     shot $SHOTS/$1.png" || fail "shot $1"; }
js() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" -d "$(jq -n --arg p "$1" --arg j "$2" '{pane:$p,js:$j}')" "http://127.0.0.1:$DEBUG_PORT/web/eval" | jq -r .result; }
# asked <pattern>: how many lines of the pages' own log match, one for each page fetched. A view made again starts its own
# count of loads over, so that count cannot tell a page that stayed from one that opened again.
asked() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" --data '{"op":"status"}' "http://127.0.0.1:$DEBUG_PORT/native" | jq -r '.logs[]?' | grep -cE -- "$1"; }
web() { echo "$(asked "web pane $WEB page .*/ -> 200") $(js "$WEB" document.title)"; }
mirror() { echo "$(asked "web pane $MIRROR page .*/ -> 200") $(js "$MIRROR" document.title)"; }
browser() { echo "$(asked "browser pane $BROWSER loaded") $(js "$BROWSER" document.title)"; }
folder() { echo "$(asked "web pane $FOLDER page .*index.html -> 200") $(js "$FOLDER" document.title)"; }
served() { echo "$(asked "web pane $SERVED page .*index.html -> 200") $(js "$SERVED" document.title)"; }
plugin() { app_post "/plugin?pane=$1&action=state"; }
script() { plugin "$SCRIPT" | jq -r '.. | objects | select(has("restarts")) | .restarts' | head -1; }
embed() { echo "$(asked "web pane $EMBEDS#root page .*/ -> 200") $(js "$EMBEDS#root" document.title)"; }
is() { [ "$(eval "$1" 2>/dev/null)" = "$2" ]; }
all() { echo "web $(web) | mirror $(mirror) | browser $(browser) | folder $(folder) | script $(script) | embed $(embed)"; }
count() { local n; n="$(eval "$1")"; echo "${n%% *}"; }
# mark_all: how often each has loaded; loaded_since <view> <times> [title]: it has loaded that often since, and shows it.
mark_all() { for v in web mirror browser folder served script embed ${FRESH:+fresh}; do eval "N_$v=$(count $v)"; eval "WAS_$v=\"$($v)\""; done; }
# stays <view> <what>: it has loaded nothing since mark_all, and shows what it did then, whichever version that is.
stays() { local was="WAS_$1"; sleep 1; eq "$2" "$(eval "$1")" "${!was}"; }
loaded_since() {
  local n="N_$1" want; want="$((${!n} + $2))${3:+ $3}"
  poll 10 is "$1" "$want"; sleep 0.5
  eq "$4" "$(eval "$1")" "$want"
}
show() { # <server> <session>: the window shows that server.
  app_post "/switcher?action=open" >/dev/null
  app_post "/switcher?action=select&item=session:$1:$2" >/dev/null
  poll 20 is "st '.loaded_servers[] | select(.shown) | .server'" "$1"
}
A_KEY="$(st '.loaded_servers[0].server')"
bsleep() { sleep 1.5; }

check "the web pane shows the first version" poll 30 is web "1 v1"
check "its mirror does" poll 20 is mirror "1 v1"
check "the browser loads" poll 20 is browser "1 far"
check "the plugin's page loads" poll 20 is folder "1 Served from its folder"
check "the page its backend serves loads" poll 30 is served "1 Served by its backend"
check "the script runs" poll 20 is script 0
check "the embedded page loads" poll 20 is embed "1 v1"

app_post "/rename?kind=server&action=commit&name=https%3A%2F%2F127.0.0.1%3A$RPORT" >/dev/null
app_post "/rename?kind=server&action=commit&name=$(b remote pair --address 127.0.0.1 | jq -sRr @uri)" >/dev/null
check "the app pairs with the second wheeld" wait_st --arg b "$B_ID" '.directory[] | select(.server == $b) | .up' 20

if part parked; then
# --- the window shows another server ----------------------------------------------------------------
echo "--- 1: told while another server shows"
mark_all
check "the window shows the other server" show "$B_ID" "$B_SESSION"
version v2; bsleep; version v3
w pane reload "$BROWSER" >/dev/null
w pane reload "$SCRIPT" >/dev/null
sed -i '' 's/version one/version two/' "$PROJ/.wheel/plugins/folder/web/pages/index.html"
bsleep
check "the first server shows again" show "$A_KEY" "$A_SESSION"
loaded_since web 1 v3 "the web pane loads the new file once"
loaded_since mirror 1 v3 "its mirror loads it once"
loaded_since browser 1 far "the browser reloads once"
loaded_since folder 1 "Served from its folder" "the plugin's page loads once"
loaded_since script 1 "" "the script runs again once"
loaded_since embed 1 v3 "the embedded page loads once"
shot missed-parked

echo "--- 4: nothing changed while another server shows"
mark_all
show "$B_ID" "$B_SESSION" || fail "the other server shows"
bsleep
show "$A_KEY" "$A_SESSION" || fail "the first server shows"
bsleep
for v in web mirror browser folder served script embed; do stays "$v" "$v loads nothing"; done

fi
if part stopped; then
# --- wheeld stopped ---------------------------------------------------------------------------------
back_up() { wait_st '.connection == "connected"' 40 && sleep 1; }
echo "--- 2: changed while wheeld was stopped"
mark_all
stop_daemon
wait_st '.connection != "connected"' 20 || fail "the app sees wheeld stop"
version v4
start_daemon "${DARGS[@]}"
check "the app is connected again" back_up
loaded_since web 1 v4 "the web pane loads the new file once"
loaded_since mirror 1 v4 "its mirror loads it once"
loaded_since embed 1 v4 "the embedded page loads once"
stays browser "the browser loads nothing"
stays script "the script keeps running"
shot missed-stopped

echo "--- 4: nothing changed while wheeld was stopped"
# Made after its source's last reload: it holds the page as it is now.
LATE="$(w pane mirror "$WEB" --space "$SPACE")"
late() { echo "$(asked "web pane $LATE page .*/ -> 200") $(js "$LATE" document.title)"; }
check "a mirror made now loads" poll 20 is late "1 v4"
# Marked before the stop, so a page that loads again cannot pass for one that recovered.
ticks() { js "$SERVED" 'document.getElementById("ticks").textContent'; }
ticking() { local n; n="$(ticks)"; case "$n" in ''|*[!0-9]*) return 1 ;; esac; }
kept() { eq "$2" "$(js "$1" 'String(window.kept)')" yes; }
check "the backend's page gets its live stream" poll 20 ticking
PID="$(js "$SERVED" 'document.getElementById("pid").textContent')"
js "$WEB" 'window.kept = "yes"' >/dev/null; js "$SERVED" 'window.kept = "yes"' >/dev/null
mark_all
stop_daemon
wait_st '.connection != "connected"' 20 || fail "the app sees wheeld stop"
js "$SERVED" 'document.getElementById("ticks").textContent = "stopped"' >/dev/null
start_daemon "${DARGS[@]}"
check "the app is connected again" back_up
stays web "the web pane loads nothing"
stays mirror "its mirror loads nothing"
eq "a mirror made after the last reload loads nothing" "$(late)" "1 v4"
stays folder "the plugin's page loads nothing"
stays browser "the browser loads nothing"
stays script "the script keeps running"
# talks <eval pane> <page id> <word> <what>: data pushed to the page reaches it, and what it sets is read back.
talks() {
  echo "\"$3\"" | w artifact data "$2" - >/dev/null || fail "artifact data $2"
  check "$4 gets the data pushed to it" poll 15 is "js '$1' document.body.dataset.value" "$3"
  js "$1" "void wheel.set('word', '$3')" >/dev/null
  check "and what it sets is read" poll 10 is "w artifact state $2 word | jq -r ." "$3"
}
talks "$WEB" "$WEB" after "a page that stayed"
kept "$WEB" "with no load of it"
check "the backend's page that stayed gets its live stream again" poll 20 ticking
js "$SERVED" 'void fetch("../../echo", {method: "POST", body: "{}"}).then((r) => r.json()).then((a) => { document.getElementById("pid").textContent = a.pid })' >/dev/null
check "from a backend started again" poll 10 eval '[ "$(js "$SERVED" "document.getElementById(\"pid\").textContent")" -ne "$PID" ]'
kept "$SERVED" "with no load of it"
stays served "the backend's page loads nothing"
talks "$EMBEDS#root" "$(plugin "$EMBEDS" | jq -r '.. | objects | select(.artifact? == "site") | .id' | head -1)" inside "the embedded page"

echo "--- a load cut off by wheeld's stop, with nothing changed"
mark_all
stop_daemon
wait_st '.connection != "connected"' 20 || fail "the app sees wheeld stop"
js "$WEB" 'location.reload()' >/dev/null; sleep 1
start_daemon "${DARGS[@]}"
check "the app is connected again" back_up
loaded_since web 1 v4 "the page whose load failed loads again once"
stays mirror "its mirror, which loaded whole, loads nothing"

fi
if part parked; then
echo "--- 2 behind another server: changed while wheeld was stopped and the window showed the other"
mark_all
show "$B_ID" "$B_SESSION" || fail "the other server shows"
stop_daemon; version v5; start_daemon "${DARGS[@]}"
wait_st '.directory[] | select(.server != "'"$B_ID"'") | .up' 40 || fail "the first server is up"
bsleep
show "$A_KEY" "$A_SESSION" || fail "the first server shows"
loaded_since web 1 v5 "the web pane loads the new file once"
loaded_since mirror 1 v5 "its mirror loads it once"

fi
if part stopped; then
# --- a mirror ---------------------------------------------------------------------------------------
echo "--- 5: a mirror, live and by its own Reload"
mark_all
version v6
loaded_since web 1 v6 "the web pane loads the new file once"
loaded_since mirror 1 v6 "its mirror loads it once"
mark_all
app_post "/panemenu?action=run&pane=$MIRROR&item=reload" >/dev/null
loaded_since mirror 1 v6 "one press of a mirror's Reload loads its page once"
loaded_since web 1 v6 "and its source's once"
# No status has listed this one when its source is told to reload.
FRESH="$(w pane mirror "$WEB" --space "$SPACE")"
fresh() { echo "$(asked "web pane $FRESH page .*/ -> 200") $(js "$FRESH" document.title)"; }
check "a mirror made now loads" poll 20 is fresh "1 v6"
mark_all
version v7
loaded_since web 1 v7 "the web pane loads the new file once"
loaded_since fresh 1 v7 "the mirror just made does"
# The counts above are of the last 200 lines the pages logged; the retries below push those out.
check "the pages' log held every line counted" eval '[ "$(curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" --data "{\"op\":\"status\"}" "http://127.0.0.1:$DEBUG_PORT/native" | jq ".logs | length")" -lt 200 ]'

echo "--- 4: nothing changed, and the backend opens its port late"
js "$SERVED" 'window.kept = "yes"' >/dev/null
stop_daemon
wait_st '.connection != "connected"' 20 || fail "the app sees wheeld stop"
js "$SERVED" 'document.getElementById("ticks").textContent = "stopped"' >/dev/null
touch "$PROJ/.wheel/plugins/served/late"
start_daemon "${DARGS[@]}"
check "the app is connected again" back_up
check "the backend's page gets its live stream again" poll 20 ticking
kept "$SERVED" "with no load of it"

echo "--- 2: changed while wheeld was dead, killed before it could save"
version v8
check "the embedded page loads the new file, live" poll 15 is 'js "$EMBEDS#root" document.title' v8
kill -9 "$DPID"; wait "$DPID" 2>/dev/null
wait_st '.connection != "connected"' 20 || fail "the app sees wheeld die"
version v9
start_daemon "${DARGS[@]}"
check "the app is connected again" back_up
check "the web pane shows the new file" poll 15 is 'js "$WEB" document.title' v9
check "the embedded page does" poll 15 is 'js "$EMBEDS#root" document.title' v9
fi

finish
