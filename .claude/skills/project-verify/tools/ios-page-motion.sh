#!/usr/bin/env bash
# The phone's page transitions, recorded: WheelPhoneUITests/PageMotionUITests walks them with real
# taps while `simctl` records the screen to $WHEEL_SHOTS/page-motion.mp4. Look at the video.
# `REDUCE_MOTION=1` turns the simulator's Reduce Motion on for the run.
#
# Needs WHEEL_IOS_DERIVED_DATA: a build-for-testing of the WheelPhone scheme for the simulator (see
# project-verify § iPhone home). Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/wheel"
S="$(w space new --dir "$SCR/wheel")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
P2="$(w pane split "$P1" right)"
A1="$(w pane start "$P1" agent | jq -r '.agent')"
w pane start "$P2" terminal >/dev/null
w agent send "$A1" "where did the session store land?" >/dev/null
w pane background "$P2" >/dev/null
w pane focus "$P1" >/dev/null

# Set both ways each run: a pool simulator keeps the setting.
ios_before_test() {
  xcrun simctl spawn "$UDID" defaults write com.apple.Accessibility ReduceMotionEnabled -bool "$([ -n "$REDUCE_MOTION" ] && echo true || echo false)"
  # A booted simulator does not read the setting again, so it restarts.
  xcrun simctl shutdown "$UDID"
  xcrun simctl bootstatus "$UDID" -b >/dev/null
}

ios_ui_start PageMotionUITests/testPageMotion
REC=""
if step ready; then
  xcrun simctl io "$UDID" recordVideo --codec h264 --force "$SHOTS/page-motion.mp4" >"$SCR/record.log" 2>&1 &
  REC=$!
  sleep 1
  ack ready
fi
if step done; then
  ok "every page change ran"
  kill -INT "$REC" 2>/dev/null
  wait "$REC" 2>/dev/null
  REC=""
  ack done
fi
[ -n "$REC" ] && kill -INT "$REC" 2>/dev/null
check "the app saw Reduce Motion ${REDUCE_MOTION:+on}" plog "reduce motion $([ -n "$REDUCE_MOTION" ] && echo on || echo off)"
xcrun simctl spawn "$UDID" defaults write com.apple.Accessibility ReduceMotionEnabled -bool false
[ -n "$REDUCE_MOTION" ] && xcrun simctl shutdown "$UDID"
echo "video $SHOTS/page-motion.mp4"
ios_ui_finish page-motion
finish
