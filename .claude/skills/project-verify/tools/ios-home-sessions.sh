#!/usr/bin/env bash
# Session headings on iPhone home: held for their menu, dragged to reorder, renamed, given a space and closed. Driven
# with real touches by WheelPhoneUITests/HomeUITests/testHomeSessions against this script's own wheeld, checking
# wheeld's sessions after each gesture.
#
# Needs WHEEL_IOS_DERIVED_DATA, as ios-home.sh. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

for d in wheel app chess; do mkdir -p "$SCR/$d"; done
w space new --dir "$SCR/wheel" >/dev/null
w session rename "$(w session ls --json | jq -r '.[0].id')" Main >/dev/null
w session new Mobile >/dev/null
w space new --dir "$SCR/app" --session Mobile >/dev/null
w session new Games >/dev/null
w space new --dir "$SCR/chess" --session Games >/dev/null
chess="$(w space ls | jq -r '.spaces[] | select(.name == "chess") | .id')"
pane="$(w status --json | jq -r --arg s "$chess" '.spaces[] | select(.id == $s) | .. | objects | select(.node? == "pane") | .id' | head -1)"
w pane kind "$pane" terminal >/dev/null
term="$(w status --json | jq -r --arg p "$pane" '.. | objects | select(.node? == "pane" and .id == $p) | .term')"
w term send "$term" 'sleep 3600' --enter >/dev/null

names() { w session ls --json | jq -r '[.[].name] | join(",")'; }
spaces_in() { w session ls --json | jq -r --arg n "$1" '[.[] | select(.name == $n) | .spaces[]] | length'; }

ios_ui_start HomeUITests/testHomeSessions

if step raised; then eq "a heading dragged up takes that place" "$(names)" "Games,Main,Mobile"; ack raised; fi
if step lowered; then eq "a heading dragged down onto a row takes that place" "$(names)" "Main,Mobile,Games"; ack lowered; fi
if step folded; then eq "a heading dragged onto a folded one follows it" "$(names)" "Mobile,Games,Main"; ack folded; fi
if step renamed; then eq "Rename Session renames it" "$(names)" "Pocket,Games,Main"; ack renamed; fi
if step made; then eq "New Space adds a space to that session" "$(spaces_in Pocket)" 2; ack made; fi
if step kept; then eq "Cancel keeps the session" "$(names)" "Pocket,Games,Main"; ack kept; fi
if step closed; then
  eq "Close Session closes it" "$(names)" "Pocket,Main"
  check "phone.log has the drag" plog "home drag: "
  ack closed
fi

ios_ui_finish home
finish
