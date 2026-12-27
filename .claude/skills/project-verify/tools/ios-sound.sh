#!/usr/bin/env bash
# The iPhone's speaker beside a pane or a space that plays sound off screen: home's space rows and the
# panes list, for a browser page and an artifact page that keep a silent AudioWorklet running, driven with real taps by
# WheelPhoneUITests/SoundUITests. The tone is under -60 dB. Shots go to $WHEEL_SHOTS: sound-*.png.
#
# Needs WHEEL_IOS_DERIVED_DATA, a build-for-testing of WheelPhone (project-verify § iPhone home).
# Run as `turnstile run -- bash <this>`: a test queued on its own can outlive its pairing code.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

mkdir -p "$SCR/site" "$SCR/tones"
cat >"$SCR/site/index.html" <<'HTML'
<!doctype html><meta name="viewport" content="width=device-width"><title>tone</title>
<body style="background:#223"><button style="font-size:28px;margin:60px;padding:30px" >tone</button><script src="tone.js"></script>
HTML
# A page wheeld serves runs script and worklets from files only (ADR-0084).
echo "registerProcessor('silent', class extends AudioWorkletProcessor { process() { return true } })" >"$SCR/site/silent.js"
cat >"$SCR/site/tone.js" <<'JS'
// The first tap leaves a silent worklet running, so WebKit calls the page playing after the tone stops.
let ctx, o;
function flip() {
  if (o) { o.stop(); o = null; return; }
  if (!ctx) {
    ctx = new AudioContext(); ctx.resume();
    ctx.audioWorklet.addModule('silent.js').then(() => {
      new AudioWorkletNode(ctx, 'silent').connect(ctx.destination); new Image().src = '/worklet-' + ctx.state;
    });
  }
  o = ctx.createOscillator(); const g = ctx.createGain(); g.gain.value = 0.0005; o.connect(g).connect(ctx.destination); o.start();
}
document.querySelector('button').addEventListener('click', flip);
JS
SPORT="$(PORT=$((RPORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
python3 -m http.server "$SPORT" --bind 127.0.0.1 --directory "$SCR/site" >"$SCR/site.log" 2>&1 &
BG_PIDS+=($!)
check "the page serves on 127.0.0.1:$SPORT" poll 20 curl -sf "http://127.0.0.1:$SPORT/"

S="$(w space new --dir "$SCR/tones" --name tones)"
w session rename "$(w session ls --json | jq -r '.[0].id')" Main >/dev/null
P1="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
P2="$(w pane split "$P1" right)"
w pane kind "$P1" browser --page "http://localhost:$SPORT/index.html" >/dev/null
cp "$SCR/site/index.html" "$SCR/site/tone.js" "$SCR/site/silent.js" "$(w artifact new tone --space "$S" | tail -1)/"
w pane kind "$P2" web --artifact tone >/dev/null

ios_ui_start SoundUITests/testSoundMarks "WHEEL_BROWSER=$P1" "WHEEL_WEB=$P2"
# It ends by itself, and takes longer than ios_ui_finish waits.
while kill -0 "$TPID" 2>/dev/null; do sleep 1; done
check "the browser page's silent worklet was running" grep -q /worklet-running "$SCR/site.log"
ios_ui_finish sound
finish
