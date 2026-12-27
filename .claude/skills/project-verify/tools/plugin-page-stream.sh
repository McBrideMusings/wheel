#!/usr/bin/env bash
# § Page live streams (.wheel/stream.js): a plugin page plays its backend's never-ending response through wheeld's proxy,
# in the Mac app and, with WHEEL_IOS_APP set, on an iPhone simulator with no tap.
#
# One pane plays H.264 and one HEVC, each 60 fps with sound, looped from the repo's demo clips. The page posts what its
# player counted to its backend, and the checks read it through the agent action the manifest grants. A data frame
# carries the time it was sent: the page's clock at its arrival says how long the bytes took through wheeld and the app.
#
# Needs a built Mac app (mac-lib.sh). WHEEL_SHOTS=<dir> keeps the pictures.
# WHEEL_IOS_DEVICE=<udid> also runs on that iPhone (unlocked, on the tailnet): WHEEL_IOS_DEVICE_APP is the app
# built for it under the bundle id WHEEL_IOS_DEVICE_BUNDLE, one of its own so the installed Wheel is untouched.
# A run with a device leaves out the simulator, whose reports would be mistaken for the phone's.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$CHECKS_DIR/mac-lib.sh"
UDID=""
SIM=~/.local/share/kennel/vault/skills/swarm/tool/sim
trap '[ -n "$UDID" ] && "$SIM" release >/dev/null 2>&1; app_cleanup; cleanup' EXIT
SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"

PORT="$(pick_port)"
RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
ADDR=127.0.0.1
[ -z "${WHEEL_IOS_DEVICE:-}" ] || ADDR="$(tailscale ip -4)"
printf '[remote]\nlisten = "%s:%s"\n' "$ADDR" "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
PKG="$PROJ/.wheel/plugins/streams"
mkdir -p "$PKG/web"
cp "$REPO/plugins/gallery/demo.h264" "$PKG/demo.h264"
cp "$REPO/tools/fixtures/streams/demo.hevc" "$PKG/demo.hevc"
cp "$CHECKS_DIR/plugin-page-stream.py" "$PKG/backend.py"
cat >"$PKG/wheel-plugin.toml" <<'TOML'
[plugin]
id = "streams"
version = "1.0.0"

[[pane]]
id = "h264"
title = "H.264"
page = "web/h264.html"

[[pane]]
id = "hevc"
title = "HEVC"
page = "web/hevc.html"

[backend]
command = "exec python3 backend.py"

[agent]
actions = ["seen"]
TOML
for c in h264 hevc; do
  cat >"$PKG/web/$c.html" <<HTML
<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>$c stream</title>
<style>html,body{margin:0;background:#000;color:#fff;font:14px system-ui}video{display:block;width:100%}pre{padding:8px;white-space:pre-wrap}</style>
<video></video>
<pre></pre>
<script src="../.wheel/stream.js"></script>
<script src="$c.js"></script>
</html>
HTML
  cat >"$PKG/web/$c.js" <<JS
const codec = "$c", video = document.querySelector("video");
const lags = [];
let state = "", why = "", presented = 0;
const stream = wheelStream("stream?codec=" + codec, {
  video,
  onState: (s, w) => { state = s; why = w || ""; },
  onData: (d) => { lags.push(performance.timeOrigin + performance.now() - d.sent); if (lags.length > 100) lags.shift(); },
});
const tick = () => { presented++; video.requestVideoFrameCallback(tick); };
video.requestVideoFrameCallback(tick);
setInterval(async () => {
  const stats = await stream.stats();
  const sorted = [...lags].sort((a, b) => a - b);
  const report = { codec, phone: /iPhone/.test(navigator.userAgent), state, why, presented, ...stats, paused: video.paused,
    at_ms: Date.now(), lag_p50: Math.round(sorted[sorted.length >> 1] ?? -1), lag_max: Math.round(sorted[sorted.length - 1] ?? -1), lags: lags.length };
  document.querySelector("pre").textContent = JSON.stringify(report, null, 1);
  fetch("seen", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(report) });
}, 500);
JS
done

w space new --dir "$PROJ" >/dev/null
export WHEEL_SPACE="$(w space ls | jget spaces.0.id)"
H264="$(w space ls | jget spaces.0.root.id)"
HEVC="$(w pane split "$H264" right)"
AGENT="$(w pane split "$HEVC" down)"
w pane start "$AGENT" agent --agent claude >/dev/null || fail "pane start agent"
for c in h264:"$H264" hevc:"$HEVC"; do
  w pane kind "${c##*:}" plugin --plugin streams --plugin-pane "${c%%:*}" >/dev/null || fail "pane kind ${c%%:*}"
done
seen() { w plugin action "$AGENT" streams.seen 2>/dev/null | jq -r "$1" 2>/dev/null; }

# plays <desc> <key>: the player under <key> goes on showing 60 frames and 100 audio packets a second.
plays() {
  local i a b
  for i in $(seq 1 100); do [ "$(seen ".$2.video // 0 | . > 60")" = true ] && break; sleep 0.3; done
  a="$(seen ".$2")"; sleep 5; b="$(seen ".$2")"
  echo "     $2: $b"
  jq -en --argjson a "${a:-null}" --argjson b "${b:-null}" '
    ($b.at_ms - $a.at_ms) / 1000 as $s | ($b.video - $a.video) / $s as $fps
    | $b.state == "live" and $fps > 50 and ($b.audio - $a.audio) / $s > 40 and $b.width == 320 and $b.sound == "running"' >/dev/null \
    && ok "$1: $(jq -rn --argjson a "$a" --argjson b "$b" '(($b.at_ms - $a.at_ms) / 1000) as $s | "\((($b.video - $a.video) / $s) | floor) frames/s decoded, \((($b.presented - $a.presented) / $s) | floor) presented/s, \((($b.audio - $a.audio) / $s) | floor) audio packets/s, sound \($b.sound)"')" \
    || fail "$1" "$b"
}

# --- the Mac app ---------------------------------------------------------------------------------
launch_app && ok "the hidden app starts" || { fail "the hidden app starts"; finish; }
# The hidden app's window is never shown, so its pages read hidden and the player stops; hold them visible.
held() { app_post "/web/hold?pane=$1&seconds=60" >/dev/null; }
poll 20 held "$H264" && poll 20 held "$HEVC" || fail "the app holds the pages visible"
plays "1: the Mac app plays H.264 as it arrives" mac_h264
plays "3: and HEVC" mac_hevc
check "4: a data frame of the unending response reaches the Mac page within 100 ms of being sent" test "$(seen '.mac_h264 | .lags > 3 and .lag_p50 >= -5 and .lag_p50 < 100')" = true
w pane shot "$H264" "$SHOTS/mac-h264.png" >/dev/null && echo "     shot $SHOTS/mac-h264.png"
w pane shot "$HEVC" "$SHOTS/mac-hevc.png" >/dev/null && echo "     shot $SHOTS/mac-hevc.png"
kill_app

# --- an iPhone simulator, with no tap -------------------------------------------------------------
if [ -z "${WHEEL_IOS_DEVICE:-}" ] && [ -d "${WHEEL_IOS_APP:-}" ]; then
  BUNDLE=com.piercemakes.wheel.phone
  UDID="$("$SIM" acquire)"
  xcrun simctl uninstall "$UDID" "$BUNDLE" >/dev/null 2>&1
  xcrun simctl install "$UDID" "$WHEEL_IOS_APP"
  code="$(w remote pair --address "$ADDR")"
  SIMCTL_CHILD_WHEEL_PAIR_JSON="$code" SIMCTL_CHILD_WHEEL_START_SPACE=proj xcrun simctl launch "$UDID" "$BUNDLE" >/dev/null
  sleep 8
  plays "2: the iPhone simulator plays H.264 inline with no tap, with sound" phone_h264
  xcrun simctl io "$UDID" screenshot "$SHOTS/ios-stream.png" >/dev/null 2>&1 && echo "     shot $SHOTS/ios-stream.png"
  check "4: and its data frames arrive within 100 ms" test "$(seen '.phone_h264 | .lags > 3 and .lag_p50 >= -5 and .lag_p50 < 100')" = true
else
  echo "skip the iPhone simulator: set WHEEL_IOS_APP to the built Wheel.app"
fi
# --- a real iPhone, with no tap -------------------------------------------------------------------
if [ -n "${WHEEL_IOS_DEVICE:-}" ]; then
  D="$WHEEL_IOS_DEVICE" DB="${WHEEL_IOS_DEVICE_BUNDLE:?}"
  xcrun devicectl device install app --device "$D" "${WHEEL_IOS_DEVICE_APP:?}" >/dev/null || fail "install on the iPhone"
  env="$(jq -cn --arg c "$(w remote pair --address "$ADDR")" '{WHEEL_PAIR_JSON: $c, WHEEL_START_SPACE: "proj"}')"
  if xcrun devicectl device process launch --device "$D" --terminate-existing --environment-variables "$env" "$DB"; then
    sleep 8
    plays "2: a real iPhone plays H.264 inline with no tap, with sound" phone_h264
    check "4: and its data frames arrive within 1 s" test "$(seen '.phone_h264 | .lags > 3 and .lag_p50 > -1000 and .lag_p50 < 1000')" = true
    xcrun devicectl device uninstall app --device "$D" "$DB" >/dev/null && ok "the test app is removed from the iPhone"
  else
    fail "launch on the iPhone (is it unlocked?)"
  fi
fi
[ "$FAIL" -eq 0 ] || { echo "--- wheeld.log"; grep -E "plugin|artifact" "$(LOG)" | tail -20 | cut -c1-300; }
finish
