#!/usr/bin/env bash
# § Performance: what recording a dictation costs. One space of PANES agent panes (default 3), REPLIES replies
# each (default 20). Starts dictation into the first pane's composer (`say` stands in for the microphone),
# records SECS seconds with POST /metrics, then stops it. Needs the speech models Wheel downloads
# (WHEEL_SPEECH_MODELS, default the installed app's). Limits are in project-perf.
models="${WHEEL_SPEECH_MODELS:-$HOME/Library/Application Support/Wheel/Speech}"
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT
PANES="${PANES:-3}"; REPLIES="${REPLIES:-20}"; SECS="${SECS:-8}"
[ -d "$models" ] || { echo "no speech models in $models" >&2; exit 2; }
MSG='## Reply N

Prose with `inline code` and **bold** text long enough to wrap across lines in a narrow pane.'
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
first() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
mkdir -p "$SCR/proj"; S="$(w space new --dir "$SCR/proj")"; A="$(first "$S")"; P=("$A"); last="$A"
for _ in $(seq 2 "$PANES"); do last="$(w pane split "$last" right)"; P+=("$last"); done
for p in "${P[@]}"; do w pane start "$p" agent >/dev/null; for i in $(seq 1 "$REPLIES"); do w agent send "$p" "${MSG//N/$i}" >/dev/null; done; done
words=""; for _ in $(seq 1 8); do words="$words Please check why the build failed and add a short note to the release page."; done
/usr/bin/say -o "$SCR/clip.wav" --data-format=LEI16@16000 "$words"
launch_app "WHEEL_SPEECH_MODELS=$models" "WHEEL_DICTATION_FILE=$SCR/clip.wav"
check "the app connects" wait_st '.connection == "connected"' 30
app_post "/window/size?w=1800&h=1000" >/dev/null
app_post "/focus?space=$S&quiet=1" >/dev/null
sleep 5
AG="$(st --arg p "$A" '.panes[$p].agent')"
app_post "/agent/focus?agent=$AG" >/dev/null; sleep 1
app_post "/action?id=dictate" >/dev/null
check "dictation records" wait_st '.dictation.phase == "recording"' 30
check "words are heard" wait_st '(.dictation.settled + .dictation.open) != ""' 60
app_post "/metrics?action=start" >/dev/null; sleep "$SECS"; GOT="$(app_post "/metrics?action=stop")"
jq -c '{frames, bodies, conversations, cpu_ms:(.main_cpu_ms | floor), frame_ms}' <<<"$GOT"
check "dictation still records after the reading" wait_st '.dictation.phase == "recording"' 1
beside="$(jq -r --arg p "$A" '[.bodies, .conversations | to_entries[] | select(.key != $p) | .value] | max // 0' <<<"$GOT")"
talked="$(jq -r --arg p "$A" '.conversations[$p] // 0' <<<"$GOT")"
cpu="$(jq -r '.main_cpu_ms | floor' <<<"$GOT")"
check "the waveform moves (frames $(jq -r .frames <<<"$GOT"))" test "$(jq -r .frames <<<"$GOT")" -ge $((SECS * 5))
check "recording draws each chat beside it at most 5 times ($beside)" test "$beside" -le 5
check "recording keeps the main thread under $((SECS * 150)) ms in ${SECS} s ($cpu ms)" test "$cpu" -le $((SECS * 150))
finish
