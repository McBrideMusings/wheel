#!/usr/bin/env bash
# Dragging spaces on iPhone home: reorder within a session, move to another session by a row or a header, and into a new
# one; a held press still opens the menu. Driven with real touches by WheelPhoneUITests/HomeUITests/testHomeDrag against
# this script's own wheeld, checking wheeld's sessions after each drop.
#
# Needs WHEEL_IOS_DERIVED_DATA, as ios-home.sh. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

for d in wheel alpha beta app chess; do mkdir -p "$SCR/$d"; done
w space new --dir "$SCR/wheel" >/dev/null
w session rename "$(w session ls --json | jq -r '.[0].id')" Main >/dev/null
w space new --dir "$SCR/alpha" --session Main >/dev/null
w space new --dir "$SCR/beta" --session Main >/dev/null
w session new Mobile >/dev/null
w space new --dir "$SCR/app" --session Mobile >/dev/null
w session new Games >/dev/null
w space new --dir "$SCR/chess" --session Games >/dev/null

# Each session with its spaces' names, in order: "Main=wheel,alpha;Mobile=app".
layout() {
  local names
  names="$(w space ls | jq -c '[.spaces[] | {(.id): .name}] | add')"
  w session ls --json | jq -r --argjson n "$names" '[.[] | "\(.name)=\([.spaces[] | if type == "object" then .id else . end | $n[.]] | join(","))"] | join(";")'
}

ios_ui_start HomeUITests/testHomeDrag

if step reordered; then
  eq "a drag within Main reorders it" "$(layout)" "Main=beta,wheel,alpha;Mobile=app;Games=chess"
  ack reordered
fi
if step moved; then
  eq "a drop on a row of Mobile moves alpha after it" "$(layout)" "Main=beta,wheel;Mobile=app,alpha;Games=chess"
  ack moved
fi
if step headed; then
  check "a drop on Mobile's header moves chess to its end" bash -c '[[ "$1" == "Main=beta,wheel;Mobile=app,alpha,chess"* ]]' _ "$(layout)"
  ack headed
fi
if step split; then
  check "the new session target makes Split holding wheel alone" bash -c '[[ "$1" == "Main=beta;Mobile=app,alpha,chess"*";Split=wheel" ]]' _ "$(layout)"
  check "phone.log has the drag" plog "home drag: "
  for i in $(seq 1 14); do mkdir -p "$SCR/more$i"; w space new --dir "$SCR/more$i" --session Mobile >/dev/null; done
  ack split
fi
if step footed; then
  check "a row released near the foot of a long list lands among Mobile's spaces" bash -c '[[ "$1" == *"Mobile="*"beta"* ]]' _ "$(layout)"
  ack footed
fi
if step scrolled; then
  ack scrolled
fi

ios_ui_finish home
finish
