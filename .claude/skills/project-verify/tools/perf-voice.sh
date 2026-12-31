#!/usr/bin/env bash
# § Performance: what voice mode costs while its agent thinks and the waveform ripples. One space of PANES
# agent panes (default 3), REPLIES replies each (default 20). Voice mode opens on the first, a spoken turn starts
# saying "slow voice", which holds the fake voice agent 3 s. POST /metrics records SECS seconds while voice
# mode listens to silence and THINK while it thinks and the waveform ripples. Needs the speech models Wheel downloads (WHEEL_SPEECH_MODELS,
# default the installed app's). Limits are in project-perf.
models="${WHEEL_SPEECH_MODELS:-$HOME/Library/Application Support/Wheel/Speech}"
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
PANES="${PANES:-3}"; REPLIES="${REPLIES:-20}"; SECS="${SECS:-8}"; THINK="${THINK:-2}"
[ -d "$models/smart-turn" ] || { echo "no voice models in $models: set WHEEL_SPEECH_MODELS to a folder holding parakeet, silero-vad and smart-turn" >&2; exit 2; }
MSG='## Reply N

Prose with `inline code` and **bold** text long enough to wrap across lines in a narrow pane.'
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
first() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
mkdir -p "$SCR/proj"; S="$(w space new --dir "$SCR/proj")"; A="$(first "$S")"; P=("$A"); last="$A"
for _ in $(seq 2 "$PANES"); do last="$(w pane split "$last" right)"; P+=("$last"); done
for p in "${P[@]}"; do w pane start "$p" agent >/dev/null; for i in $(seq 1 "$REPLIES"); do w agent send "$p" "${MSG//N/$i}" >/dev/null; done; done
# A silent microphone while it listens; "slow voice" holds the fake voice agent 3 s, so voice mode stays thinking.
/usr/bin/say -o "$SCR/turn.wav" --data-format=LEI16@16000 "[[slnc 25000]] Please use a slow voice now. [[slnc 90000]]"
launch_app "WHEEL_SPEECH_MODELS=$models" "WHEEL_VOICE_FILE=$SCR/turn.wav" "WHEEL_VOICE_SILENT=1"
check "the app connects" wait_st '.connection == "connected"' 30
app_post "/window/size?w=1800&h=1000" >/dev/null
app_post "/focus?space=$S&quiet=1" >/dev/null
sleep 5
AG="$(st --arg p "$A" '.panes[$p].agent')"
app_post "/agent/focus?agent=$AG" >/dev/null; sleep 2
read -r X Y <<<"$(st --arg p "$A" '.panes[$p].zones.voice | "\(.x + .w / 2) \(.y + .h / 2)"')"
app_post "/pane/click?x=$X&y=$Y" >/dev/null
check "voice mode opens and listens" wait_st '.voice.phase == "listening"' 60
sleep 2
app_post "/metrics?action=start" >/dev/null; sleep "$SECS"; LISTEN="$(app_post "/metrics?action=stop")"
jq -c '{listening: {frames, bodies, conversations, cpu_ms:(.main_cpu_ms | floor)}}' <<<"$LISTEN"
beside="$(jq -r --arg p "$A" '[.bodies, .conversations | to_entries[] | select(.key != $p) | .value] | max // 0' <<<"$LISTEN")"
check "listening draws each chat beside voice mode at most 5 times ($beside)" test "$beside" -le 5
check "the spoken turn leaves voice mode thinking" wait_st '.voice.phase == "thinking"' 60
app_post "/metrics?action=start" >/dev/null; sleep "$THINK"; GOT="$(app_post "/metrics?action=stop")"
jq -c '{thinking: {frames, bodies, conversations, cpu_ms:(.main_cpu_ms | floor), frame_ms}}' <<<"$GOT"
check "voice mode is still thinking after the reading" wait_st '.voice.phase == "thinking"' 1
frames="$(jq -r .frames <<<"$GOT")"
beside="$(jq -r --arg p "$A" '[.bodies, .conversations | to_entries[] | select(.key != $p) | .value] | max // 0' <<<"$GOT")"
talked="$(jq -r --arg p "$A" '.conversations[$p] // 0' <<<"$GOT")"
cpu="$(jq -r '.main_cpu_ms | floor' <<<"$GOT")"
check "the ripple moves (frames $frames)" test "$frames" -ge $((THINK * 5))
check "the ripple draws at most 18 frames a second ($frames in $THINK s)" test "$frames" -le $((THINK * 18))
check "the ripple draws each chat beside it at most 5 times ($beside)" test "$beside" -le 5
check "the conversation above the ripple draws at most 5 times ($talked)" test "$talked" -le 5
check "voice mode thinking keeps the main thread under 400 ms in $THINK s ($cpu ms)" test "$cpu" -le 400
finish
