#!/usr/bin/env bash
# § A reload the client missed, on the iPhone: a page's file changes, or a page is told to reload, while wheeld is
# stopped or while the app is suspended in the background past its connection's close. Once the app is connected again
# each page loads the new file once, a page nothing changed for loads nothing, and a mirror loads with its source.
#
# ios-missed-reload.sh [stopped|suspended]: one half; both when neither is named.
# Needs WHEEL_IOS_APP: the built Wheel.app for the simulator (WheelPhone scheme), and a pool simulator.
# WHEEL_SHOTS=<dir> keeps ios-missed-<stopped|suspended>.png and phone.log.
PART="${1:-}"
part() { [ -z "$PART" ] || [ "$PART" = "$1" ]; }
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
BUNDLE=com.piercemakes.wheel.phone
UDID=""
ios_cleanup() {
  [ -n "$UDID" ] && [ -n "${WHEEL_SHOTS:-}" ] && cp "$PLOG" "$WHEEL_SHOTS/ios-missed-phone.log" 2>/dev/null
  [ -n "$UDID" ] && "$SIM" release >/dev/null 2>&1
  cleanup
}
trap ios_cleanup EXIT

[ -d "${WHEEL_IOS_APP:-}" ] || { echo "set WHEEL_IOS_APP to the built Wheel.app (WheelPhone, iphonesimulator)" >&2; exit 2; }

free_after() { local p=$(($1 + 1)); while ! port_free "$p"; do p=$((p + 1)); done; echo "$p"; }
PORT="$(pick_port)"; RPORT="$(free_after "$PORT")"; HPORT="$(free_after "$RPORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
mkdir -p "$PROJ/site" "$PROJ/far" "$PROJ/.wheel/plugins/embeds" "$PROJ/.wheel/plugins/script"
# phone.log says how many characters a loaded page shows: each version is one longer than the last.
version() { printf '<!doctype html><title>site</title><style>body{background:#fff;color:#000}</style><h1>%s</h1><script src=".wheel/client.js"></script><script src="echo.js"></script>\n' "$(printf 'v%.0s' $(seq 1 "$1"))" >"$PROJ/site/index.html"; }
version 1
# The page stores what is pushed to it, so the Mac reads back what reached the phone.
printf 'wheel.onData((value) => { wheel.set("echo", value) })\n' >"$PROJ/site/echo.js"
printf '[artifacts.site]\npath = "site"\n' >"$PROJ/wheel.toml"
printf '[plugin]\nid = "embeds"\nversion = "1.0.0"\n\n[[pane]]\nid = "main"\ntitle = "Embeds an artifact"\nscript = "main.luau"\n' >"$PROJ/.wheel/plugins/embeds/wheel-plugin.toml"
printf 'return { view = function() return ui.WebView{ artifact = "site", height = 200 } end }\n' >"$PROJ/.wheel/plugins/embeds/main.luau"
printf '[plugin]\nid = "script"\nversion = "1.0.0"\n\n[[pane]]\nid = "main"\ntitle = "Runs a script"\nscript = "main.luau"\n' >"$PROJ/.wheel/plugins/script/wheel-plugin.toml"
cp "$REPO/daemon/plugins/sample/main.luau" "$PROJ/.wheel/plugins/script/main.luau"
printf '<!doctype html><title>far</title><h1>Browser page</h1>\n' >"$PROJ/far/index.html"
FARLOG="$SCR/far.log"
bg python3 -u -m http.server "$HPORT" --bind 127.0.0.1 --directory "$PROJ/far" >"$FARLOG" 2>&1

SPACE="$(w space new --dir "$PROJ")"
export WHEEL_SPACE="$SPACE"
EMBEDS="$(w space ls | jget spaces.0.root.id)"
WEB="$(w pane split "$EMBEDS" right)"
SCRIPT="$(w pane split "$WEB" down)"
BROWSER="$(w pane split "$SCRIPT" down)"
w pane kind "$EMBEDS" plugin --plugin embeds --plugin-pane main >/dev/null || fail "pane kind embeds"
w pane kind "$WEB" web --artifact site >/dev/null || fail "pane kind web"
w pane kind "$SCRIPT" plugin --plugin script --plugin-pane main >/dev/null || fail "pane kind script"
w pane kind "$BROWSER" browser --page "http://127.0.0.1:$HPORT/" >/dev/null || fail "pane kind browser"
MIRROR="$(w pane mirror "$WEB" --space "$SPACE")"

UDID="$("$SIM" acquire)"
xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
PLOG="$(xcrun simctl get_app_container "$UDID" "$BUNDLE" data)/Documents/phone.log"
rm -f "$PLOG"
plog() { grep -q -- "$1" "$PLOG" 2>/dev/null; }
times() { grep -cE -- "$1" "$PLOG" 2>/dev/null; }
shot() { [ -n "${WHEEL_SHOTS:-}" ] && mkdir -p "$WHEEL_SHOTS" && xcrun simctl io "$UDID" screenshot "$WHEEL_SHOTS/ios-missed-$1.png" >/dev/null 2>&1; return 0; }

# web <pane>: how often its page finished loading, and how many characters the last one showed.
page() { echo "$(times "web pane $1 loaded, status 200") $(grep -E "web pane $1 loaded, status 200" "$PLOG" 2>/dev/null | tail -1 | sed -E 's/.*200, ([0-9]+) char.*/\1/')"; }
web() { page "$WEB"; }
mirror() { page "$MIRROR"; }
browser() { grep -c '"GET / ' "$FARLOG"; }
# A script that runs again from the top starts a runtime with no reload counted, so its count of presses goes back to 0.
script() { times "reload: $SCRIPT "; }
# Embedded pages answer to ids wheeld makes (e<n>); what each fetched is in phone.log.
embed() { times 'web pane e[0-9]+ page [^ ]+/artifacts/e[0-9]+/ -> 200'; }
# talks <word> <what>: data pushed to the page reaches it, and what it sets is read back.
talks() {
  echo "\"$1\"" | w artifact data "$WEB" - >/dev/null || fail "artifact data"
  check "$2" poll 15 is "w artifact state $WEB echo | jq -r ." "$1"
}
is() { [ "$(eval "$1" 2>/dev/null)" = "$2" ]; }
count() { local n; n="$(eval "$1")"; echo "${n%% *}"; }
mark_all() { for v in web mirror browser script embed; do eval "N_$v=$(count $v)"; eval "WAS_$v=\"$($v)\""; done; }
# stays <view> <what>: it has loaded nothing since mark_all, and shows what it did then, whichever version that is.
stays() { local was="WAS_$1"; sleep 1; eq "$2" "$(eval "$1")" "${!was}"; }
# loaded_since <view> <times> <characters or ""> <what>
loaded_since() {
  local n="N_$1" want; want="$((${!n} + $2))${3:+ $3}"
  poll 15 is "$1" "$want"; sleep 1
  eq "$4" "$(eval "$1")" "$want"
}
connections() { times "connected to wss://"; }
launch() { xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null; }
# reconnects <command...>: the command runs and the phone connects again after it. Never the command inside `check`, whose
# subshell would keep the pid start_daemon sets.
reconnects() {
  local n; n="$(connections)"; "$@"
  check "the phone is connected again" poll 60 eval '[ "$(connections)" -gt '"$n"' ]'; sleep 2
}
suspend() { xcrun simctl launch "$UDID" com.apple.Preferences >/dev/null; sleep 12; }

SIMCTL_CHILD_WHEEL_PAIR_JSON="$(w remote pair --address 127.0.0.1)" SIMCTL_CHILD_WHEEL_START_SPACE=proj xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
check "the phone pairs" poll 40 plog "connected to wss://127.0.0.1:$RPORT/ws"
check "the web pane shows the first version" poll 30 is web "1 1"
check "its mirror does" poll 20 is mirror "1 1"
check "the browser loads" poll 20 is browser 1
check "the embedded page loads" poll 20 is embed 1
sleep 2

if part stopped; then
echo "--- 2: changed while wheeld was stopped"
mark_all
stop_daemon; version 2
reconnects start_daemon "${DARGS[@]}"
loaded_since web 1 2 "the web pane loads the new file once"
loaded_since mirror 1 2 "its mirror loads it once"
loaded_since embed 1 "" "the embedded page loads once"
stays browser "the browser loads nothing"
stays script "the script keeps running"
shot stopped

echo "--- 4: nothing changed while wheeld was stopped"
# Made after its source's last reload: it holds the page as it is now.
LATE="$(w pane mirror "$WEB" --space "$SPACE")"
late() { page "$LATE"; }
check "a mirror made now loads" poll 20 is late "1 2"
mark_all
stop_daemon
reconnects start_daemon "${DARGS[@]}"
stays web "the web pane loads nothing"
stays mirror "its mirror loads nothing"
eq "a mirror made after the last reload loads nothing" "$(late)" "1 2"
talks after "the page that stayed gets the data pushed to it, and what it sets is read"
stays web "with no load of it"
stays browser "the browser loads nothing"
stays script "the script keeps running"

fi

if part suspended; then
V=$(web); V="${V#* }"
echo "--- 3: changed and told while the app was suspended and its connection closed"
mark_all
suspend
stop_daemon; start_daemon "${DARGS[@]}"
version 3; w pane reload "$BROWSER" >/dev/null; w pane reload "$SCRIPT" >/dev/null; sleep 2
check "no page loaded while the app was suspended" is web "$N_web $V"
reconnects launch
loaded_since web 1 3 "the web pane loads the new file once"
loaded_since mirror 1 3 "its mirror loads it once"
loaded_since browser 1 "" "the browser reloads once"
loaded_since script 1 "" "the script runs again once"
shot suspended

echo "--- 4: nothing changed while the app was suspended"
mark_all
suspend
stop_daemon; start_daemon "${DARGS[@]}"
reconnects launch
stays web "the web pane loads nothing"
stays mirror "its mirror loads nothing"
stays browser "the browser loads nothing"
stays script "the script keeps running"

fi

if part stopped; then
echo "--- 5: a mirror, live"
mark_all
version 4
loaded_since web 1 4 "the web pane loads the new file once"
loaded_since mirror 1 4 "its mirror loads it once"
loaded_since embed 1 "" "the embedded page loads once"
fi

finish
