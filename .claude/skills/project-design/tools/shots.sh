#!/usr/bin/env bash
# shots.sh [<surface>[:<state>] ...]: render every state of a Wheel surface in the real Mac app
# (the GPUI client, in the system's appearance), and print one PNG path per shot. No argument shoots every surface.
#
# Surfaces and states (DESIGN.md names each):
#   window : no-spaces, empty-pane, grid (a terminal beside an agent), sidebar-open,
#            sidebar-sessions (two sessions of two tabs, the second folded to its divider),
#            add-host (Settings > Connections as Add Remote Host opens it), add-host-error (it after Return with no address),
#            add-host-code (it after an https:// address, asking for the pairing code)
#   chat   : empty, finished, markdown (bold, heading, list, table, quote, alert, code), tags, tags-limited, tags-narrow and tags-wrapped
#            (the shared sample reply: cards, step boxes, chips, in a full pane, in the column of chat.limit_width, beside another
#            pane, and there with its code block's wrap button on), subagents and
#            subagents-limited (the line above the composer, the corner list beside a limited conversation), subagents-done and
#            subagents-done-limited (both once every one has finished), steps (three of six done while a turn runs), steps-open (all six),
#            steps-long (fourteen long ones, opened), steps-idle (no turn running), steps-tasks (over the task strip and the subagents' line), steps-done, working, request, request-long, request-short,
#            request-expanded,
#            pane-chip (a sent message and the draft under it, each naming a pane)
#
# Runs its own daemon and the GPUI app from `python3 clients/gpui/tools/build.py` (project-verify's mac-lib.sh),
# never touching the person's Wheel. PNGs go to $WHEEL_SHOTS, default
# /private/tmp/claude/wheel/shots/<surface>-<state>.png.
set -uo pipefail
VERIFY_TOOLS="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../project-verify/tools" && pwd)"
source "$VERIFY_TOOLS/lib.sh"
SHOTS="${WHEEL_SHOTS:-/private/tmp/claude/wheel/shots}"
mkdir -p "$SHOTS"

ALL="window:no-spaces window:empty-pane window:grid window:sidebar-open window:sidebar-sessions window:add-host window:add-host-error window:add-host-code chat:empty chat:finished chat:markdown chat:tags chat:tags-limited chat:tags-narrow chat:tags-wrapped chat:subagents chat:subagents-limited chat:subagents-done chat:subagents-done-limited chat:steps chat:steps-open chat:steps-long chat:steps-idle chat:steps-tasks chat:steps-done chat:working chat:request chat:request-long chat:request-short chat:request-expanded chat:pane-chip"
want=()
if [ $# -eq 0 ]; then want=($ALL); else
  for a in "$@"; do
    case "$a" in
      *:*) want+=("$a") ;;
      *) for s in $ALL; do [ "${s%%:*}" = "$a" ] && want+=("$s"); done ;;
    esac
  done
fi
[ ${#want[@]} -gt 0 ] || { echo "shots.sh: no such surface: $*" >&2; exit 2; }

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
source "$VERIFY_TOOLS/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
launch_app
wait_st '.connection == "connected"' 20 || { echo "shots.sh: the app did not connect" >&2; exit 1; }

pane_of() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }

# Each state builds its space on this script's own daemon and names the one to focus.
setup() {
  local state="$1" d s p p2
  d="$SCR/${state#*:}"; mkdir -p "$d"
  FOCUS=""; FOLD_SESSION=""
  case "$state" in
    window:no-spaces) ;;
    window:empty-pane) FOCUS="$(w space new --dir "$d")" ;;
    window:grid|window:sidebar-open|window:add-host|window:add-host-error|window:add-host-code)
      s="$(w space new --dir "$d")"; p="$(pane_of "$s")"
      w pane split "$p" right >/dev/null
      p2="$(w space ls | jq -r --arg s "$s" --arg p "$p" '[.spaces[] | select(.id==$s) | .root | .. | objects | select(.node=="pane") | .id | select(. != $p)] | first')"
      w pane start "$p" terminal >/dev/null
      w pane start "$p2" agent --message "hello" >/dev/null
      FOCUS="$s" ;;
    window:sidebar-sessions)
      s="$(w space new --dir "$d")"; w space new --dir "$d" >/dev/null
      n2="$(w session new second | tr -d '[:space:]')"
      for _ in 1 2; do w session move "$(w space new --dir "$d")" "$n2" >/dev/null; done
      FOLD_SESSION="$n2"; FOCUS="$s" ;;
    chat:empty)    s="$(w space new --dir "$d")"; w pane start "$(pane_of "$s")" agent >/dev/null; FOCUS="$s" ;;
    chat:finished) s="$(w space new --dir "$d")"; w pane start "$(pane_of "$s")" agent --message "hello" >/dev/null; FOCUS="$s" ;;
    chat:markdown) s="$(w space new --dir "$d")"; w pane start "$(pane_of "$s")" agent --message $'**My deploy shipped unfinished work.** I told you it was a clean build of `main`. It was not.\n\n## What happened\n\n- Agents on both **restarted once**. Terminals kept running.\n- [a link](https://example.com)\n\n| Machine | State |\n|---|---|\n| mac | **current** |\n| dev | mixed |\n\n> quoted **bold** line' >/dev/null; FOCUS="$s" ;;
    chat:tags|chat:tags-limited|chat:tags-narrow|chat:tags-wrapped)
      [ "$state" = chat:tags-limited ] && printf '[chat]\nlimit_width = true\n' > "$d/wheel.toml"
      s="$(w space new --dir "$d")"; p="$(pane_of "$s")"; w pane start "$p" agent --message "$(cat "$(dirname "${BASH_SOURCE[0]}")/tags-reply.md")" >/dev/null
      if [ "$state" = chat:tags-narrow ] || [ "$state" = chat:tags-wrapped ]; then w pane split "$p" right >/dev/null; w pane split "$p" right >/dev/null; fi; FOCUS="$s" ;;
    chat:pane-chip) s="$(w space new --dir "$d")"; p="$(pane_of "$s")"; w pane start "$p" agent >/dev/null
      p2="$(w pane split "$p" right)"; w pane start "$p2" terminal >/dev/null; w pane rename "$p2" Beads >/dev/null; FOCUS="$s" ;;
    chat:subagents|chat:subagents-limited|chat:subagents-done|chat:subagents-done-limited)
      [[ "$state" = *-limited ]] && printf '[chat]\nlimit_width = true\n' > "$d/wheel.toml"
      s="$(w space new --dir "$d")"; p="$(pane_of "$s")"; w pane start "$p" agent --message "start background$([[ "$state" = *-done* ]] && echo ", end background")" >/dev/null; FOCUS="$s" ;;
    chat:steps*)
      s="$(w space new --dir "$d")"; p="$(pane_of "$s")"; w pane start "$p" agent --message "$([ "$state" = chat:steps-tasks ] && echo "start background" || echo "hello")" >/dev/null
      w agent wait "$p" --timeout 20 >/dev/null
      case "$state" in chat:steps|chat:steps-open|chat:steps-long) bg w agent send "$p" "work slowly 600" >/dev/null 2>&1; sleep 1 ;; esac
      w agent steps --agent "$p" --at 4 "Read how the strip is drawn" "Write the shared rules" "Add the command" "Draw it on the Mac" "Draw it on the iPhone" "Run the checks" >/dev/null
      if [ "$state" = chat:steps-long ]; then
        long=(); for i in $(seq 14); do long+=("Step $i reads every caller of the shared layout and writes down which of them keeps a height of its own, on the Mac and on the iPhone"); done
        w agent steps --agent "$p" --at 4 "${long[@]}" >/dev/null
      fi
      [ "$state" = chat:steps-done ] && w agent steps --agent "$p" --done >/dev/null
      FOCUS="$s" ;;
    chat:working)  s="$(w space new --dir "$d")"; p="$(pane_of "$s")"; w pane start "$p" agent >/dev/null
                   bg w agent send "$p" "work slowly 600" >/dev/null 2>&1; FOCUS="$s" ;;
    chat:request)  s="$(w space new --dir "$d")"; p="$(pane_of "$s")"; w pane start "$p" agent >/dev/null
                   bg w agent send "$p" "permission please" >/dev/null 2>&1; FOCUS="$s" ;;
    chat:request-long|chat:request-short|chat:request-expanded) s="$(w space new --dir "$d")"; p="$(pane_of "$s")"; w pane start "$p" agent >/dev/null
                   bg w agent send "$p" "permission described long" >/dev/null 2>&1; FOCUS="$s" ;;
  esac
}

for state in "${want[@]}"; do
  setup "$state"
  [ -n "$FOCUS" ] && app_post "/focus?space=$FOCUS" >/dev/null
  case "$state" in
    window:sidebar-open|window:sidebar-sessions) app_post "/sidebar?open=true" >/dev/null ;;
    *) app_post "/sidebar?open=false" >/dev/null ;;
  esac
  [ -n "$FOLD_SESSION" ] && app_post "/sidebarpress?id=fold-session&session=$FOLD_SESSION" >/dev/null
  case "$state" in
    window:add-host) app_post "/rename?kind=server&action=begin" >/dev/null ;;
    window:add-host-error) app_post "/rename?kind=server&action=begin" >/dev/null; app_post "/rename?kind=server&action=commit&name=" >/dev/null ;;
    window:add-host-code) app_post "/rename?kind=server&action=begin" >/dev/null; app_post "/rename?kind=server&action=commit&name=https%3A%2F%2Fbox.local" >/dev/null ;;
  esac
  # The new chat states name their window: wide enough for the subagents' corner, or tall enough for the whole reply.
  case "$state" in
    chat:tags|chat:tags-limited|chat:tags-narrow|chat:tags-wrapped) app_post "/window/size?w=1360&h=1250" >/dev/null ;;
    chat:subagents|chat:subagents-limited|chat:subagents-done|chat:subagents-done-limited) app_post "/window/size?w=1360&h=800" >/dev/null ;;
    chat:steps*) app_post "/window/size?w=760&h=620" >/dev/null ;;
    chat:request-long) app_post "/window/size?w=900&h=800" >/dev/null ;;
    chat:request-short|chat:request-expanded) app_post "/window/size?w=640&h=460" >/dev/null ;;
  esac
  sleep 2
  # The step list, pressed where the app says its first line is.
  if [ "$state" = chat:steps-open ] || [ "$state" = chat:steps-long ]; then
    at="$(st '[.. | .steps? | select(.at?)][0].at | "x=\(.[0])&y=\(.[1])"')"
    app_post "/pane/click?$at" >/dev/null; sleep 1
    [ "$(st '[.. | .steps? | select(.at?)][0].open')" = true ] || { echo "shots.sh: the step list at $at did not open" >&2; FAIL=$((FAIL + 1)); }
  fi
  if [ "$state" = chat:request-expanded ]; then
    at="$(st '[.. | .perm_card? | objects | .expand | select(.)][0] | "x=\(.[0] + .[2] / 2)&y=\(.[1] + .[3] / 2)"')"
    app_post "/pane/click?$at" >/dev/null; sleep 1
    [ "$(st '[.. | .perm_card? | objects][0].expanded')" = true ] || { echo "shots.sh: the expand button at $at did not open the request" >&2; FAIL=$((FAIL + 1)); }
  fi
  # Picked from the `@` list and typed on, sent once, then left in the composer.
  if [ "$state" = chat:pane-chip ]; then
    a="$(w space ls | jq -r --arg s "$FOCUS" '[.spaces[] | select(.id==$s) | .root | .. | objects | .agent? // empty] | first')"
    app_post "/agent/focus?agent=$a" >/dev/null
    for send in yes no; do
      curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" --data-binary 'Can the @Beads' "http://127.0.0.1:$DEBUG_PORT/agent/draft?agent=$a" >/dev/null
      sleep 1; app_key tab >/dev/null; sleep 1
      app_post "/type?text=plugin%20add%20labels%20to%20a%20bead%3F" >/dev/null; sleep 1
      if [ "$send" = yes ]; then app_key enter >/dev/null; sleep 2; fi
    done
    app_get /state | jq -c '[.. | objects | select(has("chips")) | .chips] | unique' >&2
  fi
  # The wrap button of the reply's code block, pressed where the app says it is.
  if [ "$state" = chat:tags-wrapped ]; then
    at="$(st '.code_wraps[-1].at | "x=\(.[0])&y=\(.[1])"')"
    app_post "/pane/click?$at" >/dev/null
    sleep 1
    [ "$(st '[.code_wraps[].pressed] == [true]')" = true ] || { echo "shots.sh: the wrap button at $at did not turn on" >&2; FAIL=$((FAIL + 1)); }
  fi
  out="$SHOTS/${state%%:*}-${state#*:}.png"
  of=""; case "$state" in window:add-host*) of="&of=settings" ;; esac
  app_post "/window/snapshot?path=$out$of" >/dev/null
  # The covered composer: typing shows it with the text kept; Return over a draft shows it and sends nothing.
  if [ "$state" = chat:request-expanded ]; then
    card() { st '[.. | .perm_card? | objects][0]'; }
    a="$(w space ls | jq -r --arg s "$FOCUS" '[.spaces[] | select(.id==$s) | .root | .. | objects | .agent? // empty] | first')"
    app_post "/agent/focus?agent=$a" >/dev/null; app_post "/type?text=hold" >/dev/null; sleep 1
    [ "$(card | jq .expanded)" = false ] || { echo "shots.sh: typing did not shut the card" >&2; FAIL=$((FAIL + 1)); }
    at="$(card | jq -r '.expand | "x=\(.[0] + .[2] / 2)&y=\(.[1] + .[3] / 2)"')"
    app_post "/pane/click?$at" >/dev/null; sleep 1
    [ "$(card | jq .expanded)" = true ] || { echo "shots.sh: the card did not open over a draft" >&2; FAIL=$((FAIL + 1)); }
    app_post "/agent/focus?agent=$a" >/dev/null; app_key enter >/dev/null; sleep 1
    [ "$(card | jq .expanded)" = false ] && [ "$(w perm list | jq length)" = 1 ] || { echo "shots.sh: Return over a covered draft sent or answered" >&2; FAIL=$((FAIL + 1)); }
    app_post "/window/snapshot?path=$SHOTS/chat-request-collapsed.png" >/dev/null
  fi
  if [ -s "$out" ]; then echo "$out"; else echo "shots.sh: no snapshot for $state" >&2; FAIL=$((FAIL + 1)); fi
  app_post "/rename?kind=server&action=cancel" >/dev/null 2>&1 || true
  app_post "/settings?action=close" >/dev/null 2>&1 || true
  for s in $(w space ls | jq -r '.spaces[].id'); do w space close "$s" >/dev/null 2>&1 || true; done
  [ -n "$FOLD_SESSION" ] && { w session close "$FOLD_SESSION" >/dev/null 2>&1 || true; }
done
exit $(( FAIL > 0 ))
