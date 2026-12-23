#!/usr/bin/env bash
# Bookmarks: a browser pane's ⋯ lists them with the whole popover cut out of the web page, and an
# empty pane's picker lists them and opens one. Hidden GPUI app on a throwaway wheeld.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

PROJ="$SCR/proj"
SHOTS="${SHOTS:-/private/tmp/claude/wheel/bookmarks}"
mkdir -p "$SHOTS"
mkdir -p "$PROJ"
printf '<html><body style="background:#c33">page</body></html>\n' >"$PROJ/page.html"
printf '[[bookmarks]]\ntitle = "Machine mark"\nurl = "file://%s/page.html"\n' "$PROJ" >"$INST/wheel.toml"
printf '[[bookmarks]]\ntitle = "Project mark"\nurl = "https://project.invalid/"\n' >"$PROJ/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

S="$(w space new --dir "$PROJ")"
P="$(w pane ls | awk -v s="$S" '$1 == s {print $2}')"
w pane kind "$P" browser --page "file://$PROJ/page.html" >/dev/null
launch_app
wait_st --arg p "$P" '.panes[$p].bridge != null' 20

# The ⋯ at the right end of the browser row, pressed as a pointer presses it.
read -r X Y < <(st --arg p "$P" '.panes[$p].frame | "\(.[0] + .[2] - 21) \(.[1] + 42)"')
app_post "/pane/click?x=$X&y=$Y" >/dev/null
check "the popover lists both bookmarks" wait_st '(.pane_menu.items | map(select(startswith("bookmark:"))) | length) == 2'
hole() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" -d '{"op":"status"}' "http://127.0.0.1:$DEBUG_PORT/native" | jq '.overlay[3] | round'; }
sleep 1
eq "the hole in the page is as tall as the popover" "$(hole)" "$(st '.pane_menu.bounds[3] | round')"
app_post "/window/snapshot?path=$SCR/popover.png" >/dev/null
cp "$SCR/popover.png" "$SHOTS/popover.png"
app_post "/panemenu?action=close" >/dev/null

E="$(w pane split "$P" right)"
check "the empty pane's picker lists both bookmarks" wait_st --arg p "$E" '([.panes[$p].picker.rows[]? | select(.kind == "bookmark") | .name]) == ["Machine mark", "Project mark"]'
app_post "/window/snapshot?path=$SCR/picker.png" >/dev/null
cp "$SCR/picker.png" "$SHOTS/picker.png"
check "the empty pane takes the keyboard" app_post "/pane/focused?pane=$E"
app_post "/type?text=machine" >/dev/null
check "typing narrows the picker to the bookmark" wait_st --arg p "$E" '.panes[$p].picker | .query == "machine" and .rows[0].name == "Machine mark"'
app_key enter >/dev/null
opened() { [ "$(w space ls | grep -c "\"url\": \"file://$PROJ/page.html\"")" = 2 ]; }
check "Return on a typed bookmark makes the pane a browser at its address" poll 10 opened
finish
