#!/usr/bin/env bash
# § Reload any pane (ADR-0065), in the Mac app: ⌘R and the pane menu's Reload on a page plugin pane, a
# script plugin pane, a web pane, a browser, a mirror, a terminal idle and busy, and an agent, each seen
# to have reloaded, a browser on a page
# that never finishes loading too; the plugin's backend keeps running; ⌘R never reaches a terminal's program.
#
# Needs a built Mac app (mac-lib.sh). WHEEL_SHOTS=<dir> keeps the pictures.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$CHECKS_DIR/mac-lib.sh"
source "$CHECKS_DIR/plugin-page-fixture.sh"
trap 'app_cleanup; cleanup' EXIT
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

PORT="$(pick_port)"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
mkdir -p "$PROJ/site" "$PROJ/far"
plugin_pages "$PROJ"
cp "$REPO/daemon/plugins/sample/main.luau" "$PROJ/.wheel/plugins/script/main.luau"
printf '<!doctype html><title>site</title><h1>Web artifact</h1>\n' >"$PROJ/site/index.html"
printf '[artifacts.site]\npath = "site"\n' >"$PROJ/wheel.toml"
printf '<!doctype html><title>far</title><h1>Browser page</h1>\n' >"$PROJ/far/index.html"
HPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
bg python3 -m http.server "$HPORT" --bind 127.0.0.1 --directory "$PROJ/far" >/dev/null 2>&1

SPACE="$(w space new --dir "$PROJ")"
export WHEEL_SPACE="$SPACE"
SERVED="$(w space ls | jget spaces.0.root.id)"
SCRIPT="$(w pane split "$SERVED" right)"
WEB="$(w pane split "$SERVED" down)"
BROWSER="$(w pane split "$SCRIPT" down)"
AGENT="$(w pane split "$SCRIPT" right)"
TERM="$(w pane split "$AGENT" down)"
w pane start "$AGENT" agent --agent claude >/dev/null || fail "pane start agent"
w pane start "$TERM" terminal >/dev/null || fail "pane start terminal"
w pane kind "$SERVED" plugin --plugin served --plugin-pane main >/dev/null || fail "pane kind served"
w pane kind "$SCRIPT" plugin --plugin script --plugin-pane main >/dev/null || fail "pane kind script"
w pane kind "$WEB" web --artifact site >/dev/null || fail "pane kind web"
w pane kind "$BROWSER" browser --page "http://127.0.0.1:$HPORT/" >/dev/null || fail "pane kind browser"

launch_app && ok "the hidden app starts" || { fail "the hidden app starts"; finish; }

# js <pane> <script>: the script's result in the pane's page.
js() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" -d "$(jq -n --arg p "$1" --arg j "$2" '{pane:$p,js:$j}')" "http://127.0.0.1:$DEBUG_PORT/web/eval" | jq -r .result; }
is() { [ "$(eval "$1" 2>/dev/null)" = "$2" ]; }
wait_is() { poll "${3:-15}" is "$1" "$2"; }
menu() { app_post "/panemenu?action=run&pane=$1&item=reload" >/dev/null; }
focus() { w pane focus "$1" >/dev/null && wait_st --arg p "$1" '.panes[$p].focused'; }
press() { focus "$1" || fail "focus $1"; app_key cmd+r >/dev/null; }
asked() { st '.confirmation.title // "none"'; }
items() { app_post "/panemenu?action=open&pane=$1" >/dev/null; st '.pane_menu.items | join(" ")'; app_post "/panemenu?action=close" >/dev/null; }
shot() { app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null && echo "     shot $SHOTS/$1.png" || fail "shot $1"; }
term_of() { w space ls | jq -r --arg p "$1" '.. | objects | select(.id? == $p and .node? == "pane") | .term'; }
backend() { w plugin ls --json | jq -r ".. | objects | select(.id? == \"served\") | .backend.pid"; }

for p in "$SERVED" "$SCRIPT" "$WEB" "$BROWSER" "$AGENT" "$TERM"; do
  case " $(items "$p") " in *" reload "*) ok "the ⋯ menu of $p offers Reload" ;; *) fail "the ⋯ menu of $p offers Reload: $(items "$p")" ;; esac
done

# --- a page plugin pane ---------------------------------------------------------------------------
check "the served page loaded" saw 30 '.seen[-1].ticks' 3
PID="$(backend)"
N="$(seen '.seen | length')"
press "$SERVED"
check "⌘R loads the page plugin pane's page again" saw 20 '.seen | length' "$((N + 1))"
check "the menu's Reload does too" eval 'menu "$SERVED" && saw 20 ".seen | length" "$((N + 2))"'
N="$(seen '.seen | length')"
w pane reload "$SERVED" >/dev/null
check "and so does wheel pane reload" saw 20 '.seen | length' "$((N + 1))"
eq "the plugin's backend keeps running" "$(backend)" "$PID"

# --- a script plugin pane -------------------------------------------------------------------------
script_text() { app_post "/plugin?pane=$SCRIPT&action=state" | grep -o 'Count [0-9]*' | head -1; }
wait_is script_text "Count 0" || fail "the script pane drew"
app_post "/plugin?pane=$SCRIPT&action=press&component=root/Button0" >/dev/null
if wait_is script_text "Count 1"; then
  press "$SCRIPT"
  check "⌘R runs the script pane again from the top" wait_is script_text "Count 0"
else
  fail "the script pane's button counts: $(app_post "/plugin?pane=$SCRIPT&action=state")"
fi

# --- a web pane and its mirror ---------------------------------------------------------------------
MIRROR="$(w pane mirror "$WEB" --space "$SPACE")"
wait_is 'js "$WEB" "document.title"' site || fail "the web pane loaded"
wait_is 'js "$MIRROR" "document.title"' site || fail "the mirror loaded"
js "$WEB" 'window.mark = 1' >/dev/null
press "$WEB"
check "⌘R loads the web pane's page again" wait_is 'js "$WEB" "document.title + typeof window.mark"' siteundefined
js "$WEB" 'window.mark = 1' >/dev/null
js "$MIRROR" 'window.mark = 1' >/dev/null
menu "$MIRROR"
check "a mirror's Reload loads its source again" wait_is 'js "$WEB" "document.title + typeof window.mark"' siteundefined
check "and the mirror's own page" wait_is 'js "$MIRROR" "document.title + typeof window.mark"' siteundefined
w pane close "$MIRROR" >/dev/null

# --- a browser -------------------------------------------------------------------------------------
wait_is 'js "$BROWSER" "document.title"' far || fail "the browser loaded"
js "$BROWSER" 'window.mark = 1' >/dev/null
press "$BROWSER"
check "⌘R reloads the browser's page" wait_is 'js "$BROWSER" "document.title + typeof window.mark"' farundefined

FAR="$(w pane mirror "$BROWSER" --space "$SPACE")"
wait_is 'js "$FAR" "document.title"' far || fail "the browser's mirror loaded"
js "$BROWSER" 'window.mark = 1' >/dev/null
js "$FAR" 'window.mark = 1' >/dev/null
press "$FAR"
check "⌘R on a browser mirror reloads its source" wait_is 'js "$BROWSER" "document.title + typeof window.mark"' farundefined
check "and the mirror's own page" wait_is 'js "$FAR" "document.title + typeof window.mark"' farundefined
eq "the keyboard stays on the mirror" "$(st --arg p "$FAR" '.panes[$p].focused')" true
w pane close "$FAR" >/dev/null

# --- a browser whose page never finishes loading ----------------------------------------------------
LPORT="$(PORT=$((HPORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
HITS="$SCR/hits"
: >"$HITS"
bg python3 "$CHECKS_DIR/hang-server.py" "$LPORT" "$HITS" 2>/dev/null
hits() { grep -cx "$1" "$HITS"; }
loading() { st --arg p "$1" '.panes[$p].browser.loading'; }
# reloads <what> <pane> <path>: ⌘R, the menu's Reload and `wheel pane reload` each ask for <path> again.
reloads() {
  local n
  wait_is "loading $2" true || fail "$1 is loading"
  n="$(hits "$3")"; press "$2"
  check "⌘R loads $1 again" wait_is "hits $3" "$((n + 1))"
  n="$(hits "$3")"; menu "$2"
  check "the menu's Reload loads $1 again" wait_is "hits $3" "$((n + 1))"
  n="$(hits "$3")"; w pane reload "$2" >/dev/null
  check "wheel pane reload loads $1 again" wait_is "hits $3" "$((n + 1))"
  check "and $1 is still loading" wait_is "loading $2" true
}
w pane page "$BROWSER" "http://127.0.0.1:$LPORT/hang" >/dev/null || fail "pane page hang"
wait_is 'hits /hang' 1 || fail "the browser asked for the hanging page"
reloads "a page that never commits, over a loaded one" "$BROWSER" /hang
w pane kind "$BROWSER" empty >/dev/null
w pane kind "$BROWSER" browser --page "http://127.0.0.1:$LPORT/hang" >/dev/null || fail "pane kind browser hang"
: >"$HITS"
wait_is 'hits /hang' 1 || fail "the new browser asked for the hanging page"
reloads "a new browser's first page that never commits" "$BROWSER" /hang
w pane page "$BROWSER" "http://127.0.0.1:$LPORT/open" >/dev/null || fail "pane page open"
wait_is 'js "$BROWSER" "document.title"' open || fail "the unfinished page committed"
reloads "a page that never finishes" "$BROWSER" /open

# Back to a page that no longer answers: enough pages in between that WebKit's back/forward cache has let it go.
address() { st --arg p "$1" '.panes[$p].browser.address'; }
visit() { w pane page "$BROWSER" "http://127.0.0.1:$LPORT/$1" >/dev/null && wait_is 'js "$BROWSER" "location.pathname + location.search"' "/$1" || fail "pane page $1"; }
for page in once next 'next?1' 'next?2' 'next?3' 'next?4' 'next?5'; do visit "$page"; done
eq "one request for the page that answers once" "$(hits /once)" 1
js "$BROWSER" 'history.go(-6)' >/dev/null
check "Back asks the server for the page again" wait_is 'hits /once' 2
reloads "a page Back is waiting on" "$BROWSER" /once
eq "and the browser stays on it" "$(address "$BROWSER")" "http://127.0.0.1:$LPORT/once"
eq "with the pages ahead still there" "$(st --arg p "$BROWSER" '.panes[$p].browser.can_go_forward')" true

# --- a terminal ------------------------------------------------------------------------------------
sleep 2
T1="$(term_of "$TERM")"
press "$TERM"
check "⌘R on an idle shell reloads it with no question" wait_is 'term_of "$TERM" | grep -vx "$T1" | wc -l | tr -d " "' 1
eq "no question was asked" "$(asked)" "none"
sleep 2
T2="$(term_of "$TERM")"
# The kitty keyboard protocol on, so a ⌘ chord the app let through would be printed by cat.
w term send "$T2" "printf '\\033[>1u'; cat -v" --enter >/dev/null
sleep 2
focus "$TERM"
app_key cmd+j >/dev/null
check "control: a ⌘ chord Wheel does not bind reaches the program" poll 10 sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' term read '$T2' --timeout 0.3 | grep -q '106;9u'"
press "$TERM"
check "⌘R on a busy terminal asks first" wait_st '.confirmation.title == "Did you mean to reload this pane?" and .confirmation.button == "Reload Pane" and (.confirmation.rows | length) == 1'
shot mac-busy-question
app_post "/confirm?answer=no" >/dev/null
eq "Cancel keeps the shell" "$(term_of "$TERM")" "$T2"
check_not() { ! "$@"; }
check "⌘R never reached the program" check_not sh -c "'$WHEEL' --url ws://127.0.0.1:$PORT/ws --token-file '$INST/token' term read '$T2' --timeout 0.3 | grep -q '114;9u'"
menu "$TERM"
wait_st '.confirmation != null' || fail "the menu's Reload asks too"
app_post "/confirm?answer=yes" >/dev/null
check "yes starts a new shell" wait_is 'term_of "$TERM" | grep -vx "$T2" | wc -l | tr -d " "' 1

# --- an agent --------------------------------------------------------------------------------------
agent_line() { grep -c "pane=$AGENT .*reload\|reload.*pane=$AGENT" "$(LOG)"; }
wait_st --arg p "$AGENT" '.panes[$p].agent != null' || fail "the agent pane shows an agent"
BEFORE="$(agent_line)"
press "$AGENT"
eq "⌘R on an agent asks nothing" "$(asked)" "none"
check "⌘R reloads the agent" wait_is '[ "$(agent_line)" -gt "$BEFORE" ] && echo yes' yes
grep "$AGENT" "$(LOG)" | grep -i reload | tail -3

# --- the header ------------------------------------------------------------------------------------
app_post "/panemenu?action=open&pane=$SERVED&x=60&y=60" >/dev/null
sleep 1
shot mac-menu-plugin
app_post "/panemenu?action=close" >/dev/null
app_post "/paneheader?control=reload&placement=bar" >/dev/null
check "Settings moves Reload to the top bar" wait_st --arg p "$SERVED" '.panes[$p].header_buttons.reload.enabled'
sleep 1
shot mac-bar-plugin
app_post "/paneheader?reset=1" >/dev/null
finish
