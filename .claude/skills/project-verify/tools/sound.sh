#!/usr/bin/env bash
# The speaker beside a pane or a space that plays sound where the window does not show it: sidebar
# rows (this machine's and another's), title tabs, the session pill, folded headings, the session
# switcher and the tray, for every source the Mac client plays: a browser page, an artifact page, a
# plugin's page, Video and WebView, a Files pane's audio, and a VideoStream. Every tone here is under
# -60 dB and the stream plays through a muted engine, so a run is silent.
#
# Needs a built app (python3 clients/gpui/tools/build.py). The other machine is a second wheeld over
# ssh to 127.0.0.1; without a password-free ssh those checks are skipped, and say so.
# Shots go to $WHEEL_SHOTS (default $SCR/shots): sound-*.png.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
BPID=""
sound_cleanup() { app_cleanup; [ -z "$BPID" ] || kill "$BPID" 2>/dev/null; cleanup; }
trap sound_cleanup EXIT

SHOTS="${WHEEL_SHOTS:-$SCR/shots}"
mkdir -p "$SHOTS"
native() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" -d "$1" "http://127.0.0.1:$DEBUG_PORT/native"; }
shot() { app_post "/window/snapshot?path=$SHOTS/sound-$1.png" >/dev/null && echo "     shot $SHOTS/sound-$1.png"; }

# ---- what makes the sound
# A page wheeld serves runs script from files only (ADR-0084), so tone.js goes wherever tone.html does.
cat >"$SCR/tone.html" <<'HTML'
<title>tone</title><body style="background:#223;color:#ccc;font:16px system-ui">a quiet tone<script src="tone.js"></script>
HTML
cat >"$SCR/tone.js" <<'JS'
let ctx;
function play() { ctx = new AudioContext(); const o = ctx.createOscillator(), g = ctx.createGain(); g.gain.value = 0.0005; o.connect(g).connect(ctx.destination); o.start(); }
function stop() { ctx.close(); }
play();
JS
python3 - "$SCR/tone.wav" <<'PY'
import math, struct, sys, wave
with wave.open(sys.argv[1], "wb") as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(48000)
    w.writeframes(b"".join(struct.pack("<h", int(16 * math.sin(i * 0.0576))) for i in range(48000 * 120)))
PY
# plugin <dir> <id> <component> [backend]: a plugin whose one pane is that component.
plugin() {
  local d="$1/.wheel/plugins/$2"; mkdir -p "$d"
  { printf '[plugin]\nid = "%s"\nversion = "1"\n' "$2"; [ -z "${4:-}" ] || printf '\n[backend]\ncommand = "%s"\n' "$4"
    printf '\n[[pane]]\nid = "main"\ntitle = "%s"\nscript = "main.luau"\n' "$2"; [ -z "${4:-}" ] || printf 'reads = ["%s.demo"]\n' "$2"; } >"$d/wheel-plugin.toml"
  printf 'return { init = function() return {} end, update = function() end, view = function() return ui.Column{ %s } end }\n' "$3" >"$d/main.luau"
}

use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
for d in quiet page agent art plug served files; do mkdir -p "$SCR/$d"; done
first_pane() { w space ls | jq -r --arg s "$1" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id'; }
QUIET="$(w space new --dir "$SCR/quiet" --name quiet)"
PAGE="$(w space new --dir "$SCR/page" --name page)"; PB="$(first_pane "$PAGE")"
ART="$(w space new --dir "$SCR/art" --name art)"; PW="$(first_pane "$ART")"
PLUG="$(w space new --dir "$SCR/plug" --name plug)"; PV="$(first_pane "$PLUG")"
SERVED="$(w space new --dir "$SCR/served" --name served)"; PS="$(first_pane "$SERVED")"
FILES="$(w space new --dir "$SCR/files" --name files)"; PF="$(first_pane "$FILES")"
QP="$(first_pane "$QUIET")"
cp "$SCR/tone.wav" "$SCR/files/a tone.wav"
w pane kind "$PF" files --file "$SCR/files/a tone.wav" >/dev/null
w pane start "$QP" terminal >/dev/null
w pane kind "$PB" browser --page "file://$SCR/tone.html" >/dev/null
PA="$(w pane split "$PB" right)"; w pane start "$PA" agent >/dev/null
FOLDER="$(w artifact new tone --space "$ART" | tail -1)"
cp "$SCR/tone.html" "$FOLDER/index.html"; cp "$SCR/tone.js" "$FOLDER/"
w pane kind "$PW" web --artifact tone >/dev/null
plugin "$SCR/plug" vid "ui.Video{ url = \"file://$SCR/tone.wav\", height = 120, playing = true, loop = true }"
# A WebView on an address: one on an artifact closes off screen, and its sound with it.
mkdir -p "$SCR/site"; cp "$SCR/tone.html" "$SCR/site/index.html"; cp "$SCR/tone.js" "$SCR/site/"
SPORT="$(pick_port)"
python3 -m http.server "$SPORT" --bind 127.0.0.1 --directory "$SCR/site" >"$SCR/site.log" 2>&1 &
BG_PIDS+=($!)
poll 20 curl -sf "http://127.0.0.1:$SPORT/"
plugin "$SCR/plug" web "ui.WebView{ url = \"http://127.0.0.1:$SPORT/\", height = 160 }"
w pane kind "$PV" plugin --plugin vid --plugin-pane main >/dev/null
PE="$(w pane split "$PV" right)"; w pane kind "$PE" plugin --plugin web --plugin-pane main >/dev/null
# A silent AudioWorklet: WebKit calls its page playing, and the level script calls it quiet.
cat >"$SCR/site/silent.html" <<'HTML'
<title>silent</title><body>a silent worklet<script>
let ctx;
(async () => { ctx = new AudioContext(); await ctx.audioWorklet.addModule('silent.js'); new AudioWorkletNode(ctx, 'silent').connect(ctx.destination); await ctx.resume(); document.title = 'running'; })();
function tone() { const o = ctx.createOscillator(), g = ctx.createGain(); g.gain.value = 0.0005; o.connect(g).connect(ctx.destination); o.start(); window.o = o; }
function hush() { window.o.stop(); }
</script>
HTML
echo "registerProcessor('silent', class extends AudioWorkletProcessor { process() { return true } })" >"$SCR/site/silent.js"
# A plugin pane that names a page (ADR-0080), served from its package.
mkdir -p "$SCR/served/.wheel/plugins/paged"; cp "$SCR/tone.html" "$SCR/served/.wheel/plugins/paged/index.html"; cp "$SCR/tone.js" "$SCR/served/.wheel/plugins/paged/"
printf '[plugin]\nid = "paged"\nversion = "1"\n\n[[pane]]\nid = "main"\ntitle = "paged"\npage = "index.html"\n' >"$SCR/served/.wheel/plugins/paged/wheel-plugin.toml"
w pane kind "$PS" plugin --plugin paged --plugin-pane main >/dev/null

# ---- the other machine: a wheeld of its own, holding a space whose pane streams video with sound
REMOTE=()
if ssh -o BatchMode=yes -o ConnectTimeout=5 127.0.0.1 true >/dev/null 2>&1; then
  B="$SCR/b"; mkdir -p "$B/support" "$B/logs" "$B/away" "$B/home"
  BL="$(pick_port)"; BR="$(PORT=$((BL + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
  printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$BR" >"$B/machine.toml"
  HOME="$B/home" "$WHEELD" --usage-fixture "$CHECKS_DIR/no-usage.json" --listen "127.0.0.1:$BL" --support-dir "$B/support" --machine-file "$B/machine.toml" --log-dir "$B/logs" --cli "$WHEEL" >"$B/out" 2>&1 &
  BPID=$!
  on_b() { "$WHEEL" --url "ws://127.0.0.1:$BL/ws" --token-file "$B/support/token" "$@"; }
  poll 20 on_b status
  AWAY="$(on_b space new --dir "$B/away" --name away)"
  AP="$(on_b space ls | jq -r --arg s "$AWAY" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
  plugin "$B/away" tones 'ui.VideoStream{ stream = "tones.demo", height = 160 }' "exec python3 backend.py"
  cp "$REPO/plugins/gallery/demo.h264" "$B/away/.wheel/plugins/tones/"
  # The gallery's stream with a tone for its silence, and, while the file `stall` exists, nothing sent.
  sed -e 's|^SILENCE = .*|SILENCE = struct.pack("<h", 16) * (2 * (RATE // FPS))|' \
    -e "s|^            conn.sendall(frame(2,|            while os.path.exists(\"$B/stall\"): time.sleep(0.05)\n&|" \
    "$REPO/plugins/gallery/backend.py" >"$B/away/.wheel/plugins/tones/backend.py"
  on_b pane kind "$AP" plugin --plugin tones --plugin-pane main >/dev/null
  B_ID="$(on_b status --json | jq -r .host.id)"
  printf '[{"id": "%s", "label": "viassh", "addresses": [{"route": "ssh", "url": "ssh://127.0.0.1"}], "enabled": true}]' "$B_ID" >"$SCR/servers.json"
  REMOTE=("WHEEL_GPUI_SERVERS_FILE=$SCR/servers.json" "WHEEL_SSH_REMOTE_WHEEL='$WHEEL' --url ws://127.0.0.1:$BL/ws --token-file '$B/support/token'")
fi

launch_app WHEEL_MUTE=1 "${REMOTE[@]}"
check "the app connects" wait_st '.connection == "connected"' 20
app_post "/window/size?w=1400&h=900" >/dev/null
app_post "/sidebar?open=true" >/dev/null

# ---- reading it back
row() { echo "(.sidebar.rows[] | select(.id == \"$1\") | .sound)"; }
unseen() { echo "([.sound.unseen[] | select(.server == \"local\") | .pane] | sort)"; }
show() { app_post "/focus?space=$1" >/dev/null; wait_st ".active == \"$1\"" 10; }
js() { curl -sf -X POST -H "Authorization: Bearer $(TOKEN)" --data "$(jq -cn --arg p "$1" --arg j "$2" '{pane: $p, js: $j}')" "http://127.0.0.1:$DEBUG_PORT/web/eval" >/dev/null; }

# drawn <space>: a hash of the pixels of that space's sidebar row, as the window draws it.
drawn() {
  local png="$SCR/row.png" x y w h
  app_post "/window/snapshot?path=$png" >/dev/null
  read -r x y w h < <(st ".sidebar.rows[] | select(.id == \"$1\") | .frame | map(. * 2 | floor) | join(\" \")")
  sips -s format bmp -c "$h" "$w" --cropOffset "$y" "$x" "$png" --out "$SCR/row.bmp" >/dev/null && shasum "$SCR/row.bmp" | cut -d' ' -f1
}

# ---- a browser page
show "$PAGE"
check "the page's sound is heard" wait_st ".sound.sounding | index(\"$PB\") != null" 20
eq "a pane on screen is not marked" "$(st "$(unseen) | index(\"$PB\")")" null
eq "nor is its space's row" "$(st "$(row "$PAGE")")" false
show "$QUIET"
check "its row is marked once another space shows" wait_st "$(row "$PAGE")" 3
eq "the shown, silent space's row is not" "$(st "$(row "$QUIET")")" false
# The row as drawn, not only as /state tells it: the sidebar is a cached view of its own.
LOUD="$(drawn "$PAGE")"
js "$PB" "stop()"; wait_st "$(row "$PAGE") | not" 3
SILENT="$(drawn "$PAGE")"
js "$PB" "play()"; wait_st "$(row "$PAGE")" 3
check "the drawn row changes when its sound stops" [ -n "$LOUD" -a "$LOUD" != "$SILENT" ]
eq "and is drawn as before when it returns" "$(drawn "$PAGE")" "$LOUD"
w agent send "$PA" "work slowly 600" >/dev/null 2>&1 &
BG_PIDS+=($!)
wait_st ".panes[\"$PA\"].status.kind == \"working\"" 20
sleep 1; shot working
app_post "/preview?space=$PAGE" >/dev/null; sleep 1; shot preview; app_post /preview >/dev/null
app_post "/sidebar?open=false" >/dev/null
check "its title tab is marked" wait_st ".title.row[] | select(.label == \"page\") | .sound" 3
sleep 0.5; shot tab
app_post "/switcher?action=open" >/dev/null
check "its session is marked in the switcher" wait_st '[.. | objects | select(has("heading") and .sound == true)] | length > 0' 5
app_post "/switcher?action=close" >/dev/null
app_post "/sidebar?open=true" >/dev/null
js "$PB" "stop()"
check "the mark goes within 2 s of the sound" wait_st "$(row "$PAGE") | not" 2
js "$PB" "play()"
check "and comes back with it" wait_st "$(row "$PAGE")" 3

# ---- a page that runs web audio and sends silence
w pane kind "$PB" browser --page "http://127.0.0.1:$SPORT/silent.html" >/dev/null
w pane page "$PB" "http://127.0.0.1:$SPORT/silent.html" >/dev/null
show "$PAGE"; sleep 4; show "$QUIET"; sleep 2
eq "a silent worklet's page is not marked" "$(st "$(row "$PAGE")")" false
js "$PB" "tone()"
check "it is marked once it sends a tone" wait_st "$(row "$PAGE")" 5
js "$PB" "hush()"
check "and not once it is silent again" wait_st "$(row "$PAGE") | not" 5
w pane page "$PB" "file://$SCR/tone.html" >/dev/null
wait_st "$(row "$PAGE")" 5

# ---- a zoomed pane covers its neighbours
show "$PAGE"
wait_st "$(row "$PAGE") | not" 3
app_post "/focus?pane=$PA" >/dev/null
app_post "/action?id=zoom-pane" >/dev/null
check "a sounding pane under a zoomed one is marked" wait_st "$(unseen) | index(\"$PB\") != null" 5
app_post "/action?id=zoom-pane" >/dev/null
check "and not once the zoom ends" wait_st "$(unseen) | index(\"$PB\") == null" 5

# ---- a folded session, and the pill for one the title row has no tab of
SIDE="$(w session new side)"
w session move "$PAGE" "$SIDE" >/dev/null
show "$QUIET"
app_post "/sidebarpress?id=fold-session&session=$SIDE" >/dev/null
check "a folded session's divider is marked" wait_st ".sidebar.sessions[] | select(.session == \"$SIDE\") | .sound" 5
sleep 0.5; shot folded
app_post "/sidebarpress?id=fold-session&session=$SIDE" >/dev/null
check "and not once it unfolds" wait_st ".sidebar.sessions[] | select(.session == \"$SIDE\") | .sound | not" 5
app_post "/sidebar?open=false" >/dev/null
check "the session pill is marked for another session's space" wait_st '.title.row[] | select(.id == "host") | .sound' 5
sleep 0.5; shot pill
app_post "/sidebar?open=true" >/dev/null
js "$PB" "stop()"

# ---- an artifact page, a plugin's Video and its WebView
show "$ART"
wait_st ".sound.sounding | index(\"$PW\") != null" 20
show "$PLUG"
check "an artifact page off screen is marked" wait_st "$(row "$ART")" 5
js "$PW" "stop()"
check "the plugin's Video and WebView are both heard" wait_st "[.sound.sounding[] | split(\"#\")[0]] | (index(\"$PV\") != null and index(\"$PE\") != null)" 20
show "$QUIET"
check "a plugin's Video and WebView are marked off screen" wait_st "$(row "$PLUG") and ($(unseen) == ([\"$PV\", \"$PE\"] | sort))" 5
before="$(drawn "$PLUG")"
read -r x y < <(st ".sidebar.rows[] | select(.id == \"$PLUG\") | .frame | \"\(.[0] + .[2] / 2) \(.[1] + .[3] / 2)\"")
app_post "/pane/click?kind=move&x=$x&y=$y" >/dev/null; sleep 0.5
eq "the pointer over a marked row draws its menu" "$([ "$(drawn "$PLUG")" != "$before" ] && echo yes)" yes
check "and keeps its mark" wait_st "$(row "$PLUG")" 2
shot hover
show "$PLUG"
w pane background "$PV" >/dev/null
check "a backgrounded one is marked on the tray's chip" wait_st '.tray.sound' 10
sleep 0.5; shot tray-chip
app_post /tray/toggle >/dev/null
check "and on its row in the tray" wait_st ".tray.rows[] | select(.pane == \"$PV\") | .sound" 5
sleep 0.5; shot tray

# ---- a plugin pane's page
show "$SERVED"
check "a plugin page's sound is heard" wait_st ".sound.sounding | index(\"$PS\") != null" 20
show "$QUIET"
check "a plugin page is marked off screen" wait_st "$(row "$SERVED")" 5
js "$PS" "stop()"

# ---- a Files pane's audio, started with the space key on the player, as a person does. The player lays its
# buttons over one another in a window never shown, so a click there cannot reach play.
show "$FILES"
check "a Files pane plays audio in the system player" wait_st ".panes[\"$PF\"].files.quick_look.video.status == \"ready\"" 15
w pane shot "$PF" "$SHOTS/sound-files.png" >/dev/null && echo "     shot $SHOTS/sound-files.png"
native "{\"op\":\"focus\",\"pane\":\"$PF#quicklook\"}" >/dev/null
native '{"op":"post_key","text":" ","code":49}' >/dev/null
check "its sound is heard" wait_st ".sound.sounding | index(\"$PF#quicklook\") != null or index(\"$PF\") != null" 5
show "$QUIET"
check "a Files pane's audio is marked off screen" wait_st "$(row "$FILES")" 5

# ---- another machine's space
if [ -n "$BPID" ]; then
  show "$QUIET"
  check "the other machine's row is listed" wait_st ".sidebar.away[] | select(.id == \"$AWAY\") | .host == \"$B_ID\"" 30
  away() { echo "(.sidebar.away[] | select(.id == \"$AWAY\") | .sound)"; }
  eq "it is silent until this app plays it" "$(st "$(away)")" false
  # A Files pane's player on screen through a switch to the other machine and back shows again.
  show "$FILES"
  check "the player shows" wait_st ".window_server == \"local\" and .panes[\"$PF\"].files.quick_look.hidden == false" 5
  app_post "/sidebarpress?host=$B_ID&space=$AWAY" >/dev/null
  wait_st ".window_server == \"$B_ID\"" 30
  app_post "/sidebarpress?host=local&space=$FILES" >/dev/null
  check "and shows again after a switch to the other machine and back" wait_st ".window_server == \"local\" and .panes[\"$PF\"].files.quick_look.hidden == false" 15
  show "$QUIET"
  app_post "/sidebarpress?host=$B_ID&space=$AWAY" >/dev/null
  heard() { echo "[.sound.sounding[] | split(\"#\")[0]] | index(\"$AP\") != null"; }
  check "its stream's sound is heard" wait_st ".window_server == \"$B_ID\" and ($(heard))" 30
  eq "a stream on screen is not marked" "$(st "[.sound.unseen[] | select(.server == \"$B_ID\")] | length")" 0
  touch "$B/stall"
  check "a stalled stream counts as silent" wait_st "$(heard) | not" 5
  rm "$B/stall"
  check "and as sounding once it resumes" wait_st "$(heard)" 5
  app_post "/sidebarpress?host=local&space=$QUIET" >/dev/null
  check "back on this machine, the other's row is marked" wait_st ".window_server == \"local\" and $(away)" 15
  sleep 0.5; shot away
  app_post "/sidebarpress?id=fold&host=$B_ID" >/dev/null
  check "so is its heading once folded" wait_st ".sidebar.hosts[] | select(.host == \"$B_ID\") | .sound" 5
  sleep 0.5; shot away-folded
else
  echo "SKIP the other machine's checks: ssh to 127.0.0.1 needs a prompt"
fi
check "the app logged what it heard" grep -rq "sound: $PB on local started" "$APP_HOME" "$LOGS"
finish
