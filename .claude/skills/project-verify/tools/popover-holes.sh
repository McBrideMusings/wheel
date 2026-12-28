#!/usr/bin/env bash
# A popover over the window cuts only its own card out of the native views: asking before a pane
# closes, and the shortcut sheet, leave a browser pane on screen and take its presses away.
# Driven in the hidden app with real keys. WHEEL_SHOTS keeps window snapshots.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
D="$SCR/proj"
mkdir -p "$D"
printf '<body style="background:#2a7;margin:0;height:100vh">page</body>' >"$D/page.html"
w space new --dir "$D" >/dev/null
T="$(w space ls | jget spaces.0.root.id)"
w pane kind "$T" terminal >/dev/null
B="$(w pane split "$T" right)"
expect_exit 0 "a browser pane beside the terminal" w pane kind "$B" browser --page "file://$D/page.html"
TERM_ID="$(w space ls | jget spaces.0.root.a.term)"
w term send "$TERM_ID" 'sleep 601' --enter >/dev/null

launch_app
check "the app connects" wait_st '.connection == "connected"' 20
V=".panes[\"$B\"].bridge"
check "the browser's view is placed" wait_st "$V != null and $V.hidden == false" 20
sleep 1
# The view always has holes of its own (its card's corners and edges): a popover's are on top of those.
BASE="$(st -c "$V.holes")"
# Whether no added hole is larger than a card: the largest, the shortcut sheet, is 820 by 520.
# One added hole is a card, so a popover that cuts nothing and draws under the view fails too.
partly() { wait_st --argjson base "$BASE" "($V.holes - \$base) | any(.[2] > 200 and .[3] > 50) and all(.[2] <= 820 and .[3] <= 520)" 5; }
whole() { wait_st --argjson base "$BASE" "$V.shielded == false and $V.holes == \$base" 10; }
shot() { [ -z "${WHEEL_SHOTS:-}" ] || app_post "/window/snapshot?path=$WHEEL_SHOTS/$1.png" >/dev/null; }

app_post "/pane/focused?pane=$T" >/dev/null
app_key cmd+w >/dev/null
check "⌘W asks first" wait_st '.confirmation.button == "Close Pane"' 10
check "the browser takes no press while it asks" wait_st "$V.shielded" 5
check "the card does not cover the browser" partly
echo "     view while asking: $(st -c "$V | {holes, mask_rects, shielded, hidden}")"
shot popover-confirm
app_key escape >/dev/null
check "Esc: the browser takes presses again, whole" whole

app_key cmd+slash >/dev/null
check "⌘/ opens the sheet" wait_st '.shortcuts.open' 10
check "the sheet takes the browser's presses" wait_st "$V.shielded" 5
check "the sheet cuts its card, not the window" partly
shot popover-shortcuts
app_key escape >/dev/null
check "Esc: the browser is whole again" whole

finish
