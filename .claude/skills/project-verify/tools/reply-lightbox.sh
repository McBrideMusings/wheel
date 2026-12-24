#!/usr/bin/env bash
# A press on a Mac reply's picture or drawn diagram opens it over its pane; a click zooms, a drag
# pans, and Esc, the close button or a press outside it closes, the transcript where it was. Pass a
# folder to keep pictures.
T="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$T/../../../.." && pwd)"
SHOTS="${1:-}"
. "$T/lib.sh"
use_fake_agent
start_daemon --state-file "$SCR/spaces.json"
. "$T/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

mkdir -p "$SCR/work"
# A 1200x600 picture: two colours, side by side.
python3 -I - "$SCR/work/wide.png" <<'PY'
import struct, sys, zlib
w, h = 1200, 600
rows = b"".join(b"\0" + b"\x2a\x6f\xdb" * (w // 2) + b"\xe0\x8a\x2b" * (w // 2) for _ in range(h))
chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
open(sys.argv[1], "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
PY

launch_app
wait_st '.connection == "connected"' 20
S="$(w space new --dir "$SCR/work")"
P="$(w space ls | jq -r --arg s "$S" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane start "$P" agent --message 'Above.

```mermaid
flowchart LR
  A[Plan] --> B{Green?}
  B -->|yes| C[Land]
```

Between.

![wide](./wide.png)

Below.' >/dev/null
app_post "/focus?space=$S" >/dev/null

is() { [ "$(st "$1")" = "$2" ]; }
shot() { [ -z "$SHOTS" ] || app_post "/window/snapshot?path=$SHOTS/$1.png" >/dev/null; }
click() { app_post "/pane/click?x=$1&y=$2&kind=down" >/dev/null; app_post "/pane/click?x=$1&y=$2&kind=up" >/dev/null; }
open_label() { st '[.chat_lightbox[].label][0] // "none"'; }
opened() { [ "$(open_label)" = "$1" ]; }
box() { st "[.chat_lightbox[]][0].$1"; }
places() { st '[.chat_texts[].at] | tostring'; }
sum() { echo "$1" | bc -l; }

check "the diagram draws" poll 20 is '[.chat_diagrams[][] | select(.drawn)] | length' 1
check "the image draws" poll 20 is '[.chat_images[][] | select(.loaded)] | length' 1
sleep 1
app_post "/window/snapshot?path=$SCR/frame.png" >/dev/null
shot chat
read -r X BETWEEN BELOW < <(st '(.chat_texts[] | select(.text == "Between.").at) as $b | (.chat_texts[] | select(.text == "Below.").at) as $c | "\($b[0]) \($b[1]) \($c[1])"')
TOGGLE="$(st '[.chat_diagrams[][]][0].toggle[1]')"
DX="$(sum "$X + 60")"; DY="$(sum "($TOGGLE + $BETWEEN) / 2")"
IX="$(sum "$X + 60")"; IY="$(sum "$BELOW - 50")"
BEFORE="$(places)"

click "$DX" "$DY"
check "a press on the diagram opens it" poll 10 opened mermaid
shot diagram
check "it opens fitted and centred in the pane" poll 5 is '[.chat_lightbox[]][0] | def near(a; b): (a - b) | . > -1.5 and . < 1.5; .zoom == 1 and .picture[2] <= .pane[2] - 63 and .picture[3] <= .pane[3] - 63 and (near(.picture[2]; .pane[2] - 64) or near(.picture[3]; .pane[3] - 64)) and near(.picture[0] + .picture[2] / 2; .pane[0] + .pane[2] / 2) and near(.picture[1] + .picture[3] / 2; .pane[1] + .pane[3] / 2)' true
read -r CX CY < <(st '[.chat_lightbox[]][0].picture | "\(.[0] + .[2] / 2) \(.[1] + .[3] / 2)"')
click "$CX" "$CY"
check "a click on it zooms in" is '[.chat_lightbox[]][0].zoom >= 2' true
app_post "/pane/click?x=$CX&y=$CY&kind=down" >/dev/null
app_post "/pane/click?x=$(sum "$CX - 120")&y=$CY&kind=drag" >/dev/null
app_post "/pane/click?x=$(sum "$CX - 120")&y=$CY&kind=up" >/dev/null
check "a drag pans and keeps the zoom" is '[.chat_lightbox[]][0] | .pan[0] < -60 and .zoom >= 2' true
check "the drag selected nothing behind it" is '.selected_text // ""' ""
shot diagram-zoomed
app_key return >/dev/null
check "Return does not reach the covered composer" is '.chat_lightbox | length' 1
app_key escape >/dev/null
check "Esc closes it" poll 5 opened none
check "the transcript is where it was" test "$(places)" = "$BEFORE"

click "$IX" "$IY"
check "a press on the image opens it" poll 10 opened wide
shot image
read -r PX PY PW < <(st '[.chat_lightbox[]][0].pane | "\(.[0]) \(.[1]) \(.[2])"')
click "$(sum "$PX + $PW - 22")" "$(sum "$PY + 22")"
check "the close button closes it" poll 5 opened none
click "$IX" "$IY"
check "it opens again" poll 10 opened wide
click "$(sum "$PX + 10")" "$(sum "$PY + 10")"
check "a press outside the picture closes it" poll 5 opened none
check "the transcript is still where it was" test "$(places)" = "$BEFORE"
finish
