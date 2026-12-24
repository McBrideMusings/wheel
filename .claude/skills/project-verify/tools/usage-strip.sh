#!/usr/bin/env bash
# § 3f The usage strip and window (wheel-9jv0.1): the strip draws each login's metered windows from
# its own reading (a Pro Lite Codex login has one weekly window and no 5-hour one), the Usage window
# offers an Off/Meter/Full picker per window, `full` adds the pace tick and the reset clock, and the
# labels come from usage.labels (the folder only when an agent has two or more logins). Drives the
# real Mac app (the GPUI client) through its debug server against this script's own daemon. Window
# shots go to $WHEEL_SHOTS (default $SCR/shots).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

FIX="$SCR/usage.json"
# Resets in the future, so the pace tick and the clock have something to draw.
SOON="$(date -u -v+2H +%Y-%m-%dT%H:%M:%SZ)"
LATER_EPOCH="$(( $(date +%s) + 3 * 86400 ))"
LATER="$(date -u -r "$LATER_EPOCH" +%Y-%m-%dT%H:%M:%SZ)"
two_logins() {
  printf '{"accounts":[
    {"name":".claude","dirs":["/h/.claude"],"five_hour":{"utilization":42,"resets_at":"%s"},"seven_day":{"utilization":73.5,"resets_at":"%s"},"limits":[{"kind":"weekly_scoped","group":"weekly","percent":30,"resets_at":"%s","scope":{"model":{"display_name":"Fable"}}}],"billing":"Max 20x","email":"a@b.c"},
    {"name":".claude-work","dirs":["/h/.claude-work"],"five_hour":{"utilization":3,"resets_at":"%s"},"seven_day":{"utilization":86,"resets_at":"%s"},"billing":"Pro","email":"w@b.c"},
    {"name":".codex","agent":"codex","plan_type":"plus","email":"a@b.c","rate_limit":{"primary_window":{"used_percent":20,"limit_window_seconds":18000,"reset_at":%s},"secondary_window":{"used_percent":85,"limit_window_seconds":604800,"reset_at":%s}}},
    {"name":".codex-work","agent":"codex","plan_type":"prolite","email":"w@b.c","rate_limit":{"primary_window":{"used_percent":92,"limit_window_seconds":604800,"reset_at":%s},"secondary_window":null}}
  ]}\n' "$SOON" "$LATER" "$LATER" "$SOON" "$LATER" "$(( $(date +%s) + 7200 ))" "$LATER_EPOCH" "$LATER_EPOCH" >"$FIX"
}
one_login() {
  printf '{"accounts":[
    {"name":".claude","dirs":["/h/.claude"],"five_hour":null,"seven_day":{"utilization":90,"resets_at":"%s"},"limits":[{"kind":"weekly_all","group":"weekly","percent":90,"scope":null},{"kind":"weekly_scoped","group":"weekly","percent":41,"resets_at":"%s","scope":{"model":{"display_name":"Fable"}}}],"billing":"Ultra","email":"a@b.c"},
    {"name":".codex-work","agent":"codex","plan_type":"prolite","email":"w@b.c","rate_limit":{"primary_window":{"used_percent":92,"limit_window_seconds":604800,"reset_at":%s},"secondary_window":null}}
  ]}\n' "$LATER" "$LATER" "$LATER_EPOCH" >"$FIX"
}
two_logins

start_daemon --state-file "$SCR/spaces.json" --usage-fixture "$FIX"
w config set usage.agents claude,codex --machine >/dev/null
w config set usage.labels folder,billing --machine >/dev/null
mkdir -p "$SCR/a"
w space new --dir "$SCR/a" >/dev/null

# strip_rows <agent> <account>: the windows the strip draws a line for on that account.
strip_rows() { st -c --arg a "$1" --arg n "$2" '[.usage.strip[] | select(.agent==$a and .account==$n) | .lines[] | .label]'; }
strip_labels() { st -c --arg a "$1" --arg n "$2" '[.usage.strip[] | select(.agent==$a and .account==$n) | .top, .bottom]'; }
shot() { app_post "/window/snapshot?path=$SHOTS/usage-$1.png" >/dev/null && echo "     shot $SHOTS/usage-$1.png"; }

launch_app
check "the app connects" wait_st '.connection == "connected"' 20
check "the board arrives with every login" wait_st '(.usage.strip | length) == 4' 20
eq ".claude meters its 5h and weekly windows by default" "$(strip_rows claude .claude)" '["5h","weekly"]'
eq ".codex-work has one weekly window, so the codex:5h meter draws nothing for it" "$(strip_rows codex .codex-work)" '["weekly"]'
eq ".codex meters both of its windows" "$(strip_rows codex .codex)" '["5h","weekly"]'
eq "two Claude logins: the folder and the billing print" "$(strip_labels claude .claude)" '[".claude","Max 20x"]'
eq "two Codex logins: the folder and the plan print" "$(strip_labels codex .codex-work)" '[".codex-work","Prolite"]'
check "a meter line carries its share, pace tick and time to reset" wait_st '.usage.strip[0].lines[0] | (.pct | endswith("%")) and .tick == true and (.countdown | length) > 0' 10
# What the window's bottom row drew: the logins that fit, and `+N` for the rest.
check "the bottom row draws the logins that fit and counts the rest" wait_st '(.title.strip.entries | length) >= 1 and ((.title.strip.entries | length) + .title.strip.more) == 4' 10
check "a drawn login carries its lines: label, share, pace and time to reset" wait_st '.title.strip.entries[0] | .top == ".claude" and .bottom == "Max 20x" and ([.lines[] | .label] | index("5h")) != null and (.lines[0] | (.pct | endswith("%")) and (.countdown | length) > 0)' 10
echo "     $(st -c '.title.strip')"
shot "two"

app_post "/usage?action=meter&row=claude:weekly&level=full" >/dev/null
check "Full still stores its level and keeps the line's pace and countdown" wait_st '(.usage.meters | index("claude:weekly:full")) != null and ([.usage.strip[] | select(.agent=="claude" and .account==".claude") | .lines[] | select(.label=="weekly")][0] | .tick == true and (.countdown | length) > 0)' 10
echo "     $(st -c '[.usage.strip[] | select(.agent=="claude" and .account==".claude") | .lines[] | select(.label=="weekly")][0]')"
eq "usage.meters holds the change in strip order" "$(w config get usage.meters)" "claude:5h:meter,claude:weekly:full,codex:5h:meter,codex:weekly:meter"
shot "two-full"

app_post "/usage?action=meter&row=claude:5h&level=off" >/dev/null
check "Off takes the 5h row off every Claude login" wait_st '[.usage.strip[] | select(.agent=="claude") | .lines[] | select(.label=="5h")] | length == 0' 10
app_post "/usage?action=meter&row=claude:5h&level=meter" >/dev/null
check "Meter puts it back, last" wait_st '.usage.meters == ["claude:weekly:full","codex:5h:meter","codex:weekly:meter","claude:5h:meter"]' 10

app_post "/usage?action=open" >/dev/null
check "the Usage window opens" wait_st '.usage.window_open == true' 10
eq "the window lists each window of .codex-work with its level" "$(st -c '[.usage.agents[] | select(.id=="codex") | .accounts[] | select(.name==".codex-work") | .rows[] | [.id, .level]]')" '[["weekly","meter"]]'
eq "...and .claude's three windows" "$(st -c '[.usage.agents[] | select(.id=="claude") | .accounts[] | select(.name==".claude") | .rows[] | [.id, .level]]')" '[["5h","meter"],["weekly","full"],["weekly-fable","off"]]'
sleep 0.5
app_post "/usage?action=close" >/dev/null

app_post "/usage?action=label&label=email&on=true" >/dev/null
check "the email label prints" wait_st '[.usage.strip[] | select(.agent=="claude" and .account==".claude") | .top, .bottom] == [".claude","Max 20x · a@b.c"]' 10
app_post "/usage?action=label&label=email&on=false" >/dev/null
app_post "/usage?action=label&label=billing&on=false" >/dev/null
check "without the billing label the chip goes" wait_st '[.usage.strip[] | select(.agent=="claude" and .account==".claude") | .top, .bottom] == [".claude",null]' 10
app_post "/usage?action=label&label=billing&on=true" >/dev/null

one_login
app_post "/usage?action=refresh" >/dev/null
check "one login per harness arrives" wait_st '(.usage.strip | length) == 2' 20
eq "one Claude login: the folder does not print, the billing does" "$(strip_labels claude .claude)" '["Claude","Ultra"]'
eq "an idle Claude login has no 5h row" "$(strip_rows claude .claude)" '["weekly"]'
shot "one"

has_log "usage read account=.codex-work source=wham/usage via Codex logins windows=weekly=92%/604800s billing=Prolite" "log: the Codex read names its one window"
finish
