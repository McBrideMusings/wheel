#!/usr/bin/env bash
# § 4 Switching spaces by click: `POST /spacetap` runs what a click on a sidebar row runs, the space
# is shown in the reply to that call, and every one of ten switches takes under 100 ms. The window
# opens with the sidebar closed (ADR-0060), so the script opens it first; the title row has no space
# tabs to click. A space renames through the same debug route Return and Escape use.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
IDS=($(mkspaces 3))
S1=${IDS[0]} S2=${IDS[1]} S3=${IDS[2]}
launch_app
wait_st '.window_info.windows.windows | length == 1 and (.[0].spaces | length == 3)' 20

# tap <space>: POST /spacetap; prints the milliseconds the call took, then the active space its reply shows.
tap() {
  local out="$SCR/tap.json" s
  s="$(curl -s -o "$out" -w '%{time_total}' -X POST -H "Authorization: Bearer $(TOKEN)" "http://127.0.0.1:$DEBUG_PORT/spacetap?space=$1")"
  awk -v s="$s" 'BEGIN { printf "%d ", s * 1000 }'
  jq -r '.active' "$out"
}

# timings <mode>: ten switches, each timed from the press to its reply.
timings() {
  local mode="$1" i target r all=()
  for i in $(seq 1 10); do
    target=$([ $((i % 2)) = 0 ] && echo "$S2" || echo "$S3")
    tap "$S1" >/dev/null
    r="$(tap "$target")"
    all+=("${r% *}")
    eq "$mode: switch $i shows the clicked space" "${r#* }" "$target"
    eq "$mode: the window's state agrees" "$(st '.window_info.windows.windows[0].active')" "$target"
  done
  echo "$mode: ms over 10 switches: ${all[*]}"
  check "$mode: every switch is under 100 ms" test "$(printf '%s\n' "${all[@]}" | sort -n | tail -1)" -lt 100
}

eq "a window opens with the sidebar closed" "$(st '.sidebar.open')" "false"
app_post "/sidebar?open=true" >/dev/null
check "the sidebar is open" wait_st '.sidebar.open == true' 5
timings "sidebar row"

app_post "/rename?kind=space&id=$S1&action=begin" >/dev/null
eq "rename begins on a space" "$(st .sidebar.renaming.space)" "$S1"
app_post "/rename?kind=space&id=$S1&action=commit&name=renamed" >/dev/null
wait_st '.sidebar.renaming == null'
eq "and Return renames it in wheeld" "$(w space ls | jq -r --arg s "$S1" '.spaces[] | select(.id==$s) | .name')" "renamed"

finish
