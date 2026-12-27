#!/usr/bin/env bash
# The Voice row of the phone's Speech and voice: the speaker is a 44 pt target apart from the voice menu and the
# row is as tall as a plain one, driven with real taps by WheelPhoneUITests/SpeechVoiceUITests. Shots go to
# $WHEEL_SHOTS: speech-voice-*.png.
#
# Needs WHEEL_IOS_DERIVED_DATA, a build-for-testing of WheelPhone (project-verify § iPhone home).
# Run as `turnstile run -- bash <this>`: a test queued on its own can outlive its pairing code.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/a"
w space new --dir "$SCR/a" >/dev/null

spoken() { plog . && [ "$(grep -c 'speaking the sample reply' "$PLOG")" = "$1" ]; }
ios_ui_start SpeechVoiceUITests/testVoiceRow
step heard && { check "a tap on the speaker speaks the sample" poll 10 plog "speaking the sample reply"; ack heard; }
step menu && { check "a tap on the menu speaks nothing more" spoken 1; ack menu; }
ios_ui_finish speech-voice
grep -m1 'frames:' "$SCR/xcodebuild.log"
finish
