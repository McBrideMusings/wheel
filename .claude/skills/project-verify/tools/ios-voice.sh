#!/usr/bin/env bash
# Voice mode in the phone's composer: the keyboard closes, the words show as they are spoken, a pill carries
# it away from the pane, dictation elsewhere is refused, a failed start says why and X ends it, driven
# with real taps by WheelPhoneUITests/VoiceComposerUITests with a spoken clip for the microphone. Shots go to
# $WHEEL_SHOTS: voice-*.png. The speech models download into $WHEEL_IOS_SPEECH_MODELS, kept between runs when set.
#
# Needs WHEEL_IOS_DERIVED_DATA, a build-for-testing of WheelPhone (project-verify § iPhone home).
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/wheel"
S="$(w space new --dir "$SCR/wheel")"
P1="$(w space ls | jq -r --arg s "$S" '[.spaces[] | select(.id==$s) | .root | .. | select(.node? == "pane")][0].id')"
w pane start "$P1" agent >/dev/null
P2="$(w pane split "$P1" right)"
w pane start "$P2" agent >/dev/null

say -o "$SCR/clip.wav" --data-format=LEI16@16000 "Please check why the build failed. [[slnc 1500]] Then update the changelog and add a short note about the fix to the release page before you finish."
# FluidAudio puts the pause detector in <parent>/Models, so the folder the app is given carries that name.
MODELS="${WHEEL_IOS_SPEECH_MODELS:-$SCR/speech-models}/Models"
mkdir -p "$MODELS"

ios_ui_start VoiceComposerUITests WHEEL_SECOND_PANE="$P2" WHEEL_VOICE_FILE="$SCR/clip.wav" WHEEL_DICTATION_MODELS="$MODELS"
wait "$TPID"; code=$?
check "the UI test passes" test "$code" = 0
grep -E "error:" "$SCR/xcodebuild.log" | head -5
plog "voice" && grep "voice" "$PLOG" | tail -20
finish
