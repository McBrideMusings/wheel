#!/usr/bin/env bash
# § 2c-files, Mac (wheel-vta02.2): a Files pane in the hidden app, driven with real clicks and keys
# through the debug server: the tree lists and expands, a .rs file opens in the code editor, an
# edit saves to disk, an outside write reloads a clean buffer and shows the bar over unsaved edits
# (Keep Mine, Take Theirs, Diff), unsaved edits hold a click on another file, Markdown draws and
# toggles to its source, pictures draw, binary and non-UTF-8 files never open in the editor, a PDF
# and a .docx show in Quick Look, a file of no known type gets the card and downloads, a
# file over 10 MB opens read-only, and --file shows the viewer alone. It times the open of a 5 MB
# .rs file and the frames while paging through it. WHEEL_SHOTS=<dir> saves a snapshot per state.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/mac-lib.sh"
trap 'app_cleanup; cleanup' EXIT

start_daemon --state-file "$SCR/spaces.json"
D="$SCR/proj"
mkdir -p "$D/src" "$D/docs"
printf 'fn main() {\n    println!("hello");\n}\n' >"$D/src/main.rs"
printf '# Notes\n\nSome **bold** text.\n\n- one\n- two\n' >"$D/README.md"
cp "$REPO/clients/gpui/Assets.xcassets/AppIconDev.appiconset/64.png" "$D/docs/icon.png"
printf 'ab\0cd' >"$D/blob"
printf 'Quick Look docx check\n' >"$SCR/doc.txt"
textutil -convert docx "$SCR/doc.txt" -output "$D/doc.docx"
python3 -c "
import sys
objs = [b'<< /Type /Catalog /Pages 2 0 R >>', b'<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
        b'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>',
        None, b'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>']
text = b'BT /F1 24 Tf 40 100 Td (Quick Look PDF) Tj ET'
objs[3] = b'<< /Length %d >>\nstream\n' % len(text) + text + b'\nendstream'
out, offsets = b'%PDF-1.4\n%\xe2\xe3\xcf\xd3\n', []
for i, o in enumerate(objs, 1):
    offsets.append(len(out)); out += b'%d 0 obj\n' % i + o + b'\nendobj\n'
xref = len(out)
out += b'xref\n0 %d\n0000000000 65535 f \n' % (len(objs) + 1) + b''.join(b'%010d 00000 n \n' % o for o in offsets)
out += b'trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n' % (len(objs) + 1, xref)
open(sys.argv[1], 'wb').write(out)
" "$D/doc.pdf"
printf 'caf\xe9\n' >"$D/latin1.txt"
python3 -c "
import sys
line = 'pub fn f_%06d(x: u64) -> u64 { x.wrapping_mul(31).wrapping_add(7) } // padding padding\n'
out = ''.join(line % i for i in range(5 * 1024 * 1024 // len(line % 0) + 1))
open(sys.argv[1], 'w').write(out[:5 * 1024 * 1024])
open(sys.argv[2], 'w').write('log line\n' * (11 * 1024 * 1024 // 9 + 1))
" "$D/big.rs" "$D/huge.log"
w space new --dir "$D" >/dev/null
P="$(w space ls | jget spaces.0.root.id)"
expect_exit 0 "the pane shows the folder" w pane kind "$P" files --dir "$D"

launch_app
check "the app connects" wait_st '.connection == "connected"' 20
F=".panes[\"$P\"].files"
shot() { [ -z "${WHEEL_SHOTS:-}" ] || { sleep 1; app_post "/window/snapshot?path=$WHEEL_SHOTS/files-$1.png" >/dev/null; }; }
# click <frame id>: a real left click at the middle of the control the pane drew last frame.
click() {
  local f; f="$(st "$F.frames[\"$1\"] // empty | @tsv")"
  [ -n "$f" ] || { fail "no frame for $1"; return; }
  read -r x y fw fh <<<"$f"
  app_post "/pane/click?x=$(echo "$x + $fw / 2" | bc -l)&y=$(echo "$y + $fh / 2" | bc -l)" >/dev/null
}
key() { app_key "$1" >/dev/null; }
type_text() { app_post "/type?text=$1" >/dev/null; }
open_text() { st "$F.open.text_head // \"\""; }

check "the tree lists the folder, folders first" wait_st "$F.listings[\"\"] | map(.name) == [\"docs\",\"src\",\"README.md\",\"big.rs\",\"blob\",\"doc.docx\",\"doc.pdf\",\"huge.log\",\"latin1.txt\"]" 20
check "the pane watches its folder" wait_st "$F.watched" 10
check "the src row is drawn" wait_st "$F.frames[\"files-row:src\"] != null" 10
shot tree
click files-row:src
check "a click on src lists it" wait_st "$F.listings.src != null and ($F.expanded | index(\"src\")) != null" 10
check "its file row is drawn" wait_st "$F.frames[\"files-row:src/main.rs\"] != null" 10
click files-row:src/main.rs
check "main.rs opens in the editor" wait_st "$F.open.path == \"src/main.rs\" and $F.open.shows == \"text\" and ($F.open.text_head | startswith(\"fn main\"))" 10
eq "the editor colours it as rust" "$(st "$F.open.language")" rs
check "the editor has the keyboard" wait_st "$F.open.editor_focused" 10
shot editor

# Edit and save.
type_text "//edit%20"
check "typing marks it unsaved" wait_st "$F.open.dirty and ($F.open.text_head | startswith(\"//edit fn main\"))" 10
key cmd+s
check "cmd+s saves it" wait_st "($F.open.dirty | not) and ($F.open.saving | not)" 10
echo "     after cmd+s: $(st -c "$F.open | {dirty, saving, etag, note, editor_focused}")"
st '.log[]' | grep 'files \|key' | tail -12 | sed 's/^/     log: /'
eq "the file on disk has the edit" "$(head -c 14 "$D/src/main.rs")" "//edit fn main"
check "its own save raises no bar" sh -c "sleep 1; [ \"\$(curl -sf -H 'Authorization: Bearer $(TOKEN)' http://127.0.0.1:$DEBUG_PORT/state | jq -r '$F.open.conflict')\" = false ]"

# An outside write reloads a clean buffer.
printf 'fn main() { println!("outside"); }\n' >"$D/src/main.rs"
check "an outside write reloads the clean buffer" wait_st "($F.open.text_head | contains(\"outside\")) and ($F.open.dirty | not)" 10

# An outside write under unsaved edits shows the bar.
type_text "x"
check "typing marks it unsaved again" wait_st "$F.open.dirty" 10
printf 'fn main() { println!("outside 2"); }\n' >"$D/src/main.rs"
check "the bar shows" wait_st "$F.open.conflict and $F.frames[\"files-theirs\"] != null" 10
eq "the buffer keeps the edit" "$(open_text | head -c 1)" x
shot conflict
click files-diff
check "Diff shows theirs against yours" wait_st "($F.open.diff // \"\") | (contains(\"+xfn main\") and contains(\"-fn main() { println!(\\\"outside 2\\\"); }\"))" 10
shot diff
click files-theirs
check "Take Theirs loads the disk's text" wait_st "($F.open.text_head | startswith(\"fn main() { println!(\\\"outside 2\\\")\")) and ($F.open.dirty | not) and ($F.open.conflict | not)" 10

type_text "y"
check "unsaved again" wait_st "$F.open.dirty" 10
printf 'fn main() { println!("outside 3"); }\n' >"$D/src/main.rs"
check "the bar shows again" wait_st "$F.open.conflict" 10
click files-mine
check "Keep Mine keeps the edit" wait_st "($F.open.conflict | not) and $F.open.dirty and ($F.open.text_head | startswith(\"yfn main\"))" 10
key cmd+s
check "the save over theirs goes through" wait_st "($F.open.dirty | not) and ($F.open.saving | not)" 10
eq "the disk has mine" "$(head -c 22 "$D/src/main.rs")" 'yfn main() { println!('

# Unsaved edits hold a click on another file until discarded.
type_text "z"
check "unsaved" wait_st "$F.open.dirty" 10
click files-row:README.md
check "the click is held with a note" wait_st "$F.open.path == \"src/main.rs\" and (($F.open.note // \"\") | contains(\"unsaved edits\")) and $F.frames[\"files-discard\"] != null" 10
click files-discard
check "Discard opens README.md drawn" wait_st "$F.open.path == \"README.md\" and $F.open.shows == \"markdown\" and ($F.open.source | not)" 10
eq "the discarded edit never reached the disk" "$(head -c 1 "$D/src/main.rs")" y
shot markdown
click files-source
check "Source shows the Markdown text in the editor" wait_st "$F.open.source and ($F.open.text_head | startswith(\"# Notes\"))" 10

click files-row:docs
check "docs lists" wait_st "$F.frames[\"files-row:docs/icon.png\"] != null" 10
click files-row:docs/icon.png
check "a picture opens as one" wait_st "$F.open.path == \"docs/icon.png\" and $F.open.shows == \"image\"" 10
check "the picture loads" wait_st '[.log[] | select(test("image .*docs/icon.png.*: [0-9]+x[0-9]+"))] | length > 0' 10
shot image
# Quick Look: a PDF and a .docx draw in a QLPreviewView on the viewer.
QL="$F.quick_look"
for doc in doc.pdf doc.docx; do
  click "files-row:$doc"
  check "$doc shows in Quick Look" wait_st "$F.open.path == \"$doc\" and $F.open.shows == \"quicklook\" and $F.open.local == \"$D/$doc\"" 10
  check "$doc's Quick Look view sits on the viewer" wait_st "$QL.quick_look.class == \"QLPreviewView\" and $QL.quick_look.path == \"$D/$doc\" and ($QL.hidden | not) and $QL.frame_top[2] > 100 and $QL.frame_top[3] > 100" 10
  echo "     $doc: $(st -c "$QL | {quick_look, frame_top, hidden}")"
  # Quick Look draws a PDF in another process (an NSRemoteView), whose pixels no snapshot in the app can read: the
  # remote view being attached is what shows it drew. Every other type draws in the app and lands in the pane shot.
  if [ "$doc" = doc.pdf ]; then
    check "$doc's Quick Look view hosts the PDF viewer's remote view" wait_st "any($QL.quick_look.views[]; contains(\"NSRemoteView\"))" 10
    shot "quicklook-$doc"
    continue
  fi
  # `wheel pane shot` draws the pane with its Quick Look view pasted in: the view's rect must hold a drawing, not one flat colour.
  sleep 2
  SHOT="$SCR/shot-$doc.png"
  expect_exit 0 "wheel pane shot draws the $doc pane" w pane shot "$P" "$SHOT"
  check "$doc's Quick Look view drew into the pane shot" python3 -c "
import sys, json, zlib, struct
d = open(sys.argv[1], 'rb').read()
i, idat, w, h = 8, b'', 0, 0
while i < len(d):
    n, t = struct.unpack('>I4s', d[i:i+8]); c = d[i+8:i+8+n]; i += 12 + n
    if t == b'IHDR': w, h, depth, ctype = struct.unpack('>IIBB', c[:10])
    if t == b'IDAT': idat += c
bpp = {6: 4, 2: 3}[ctype]
raw, stride = zlib.decompress(idat), w * bpp
rows, prev = [], bytearray(stride)
for y in range(h):
    f, line = raw[y * (stride + 1)], bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
    for x in range(stride):
        a = line[x - bpp] if x >= bpp else 0; b = prev[x]; cc = prev[x - bpp] if x >= bpp else 0
        if f == 1: line[x] = (line[x] + a) & 255
        elif f == 2: line[x] = (line[x] + b) & 255
        elif f == 3: line[x] = (line[x] + (a + b) // 2) & 255
        elif f == 4:
            p = a + b - cc; pa, pb, pc = abs(p - a), abs(p - b), abs(p - cc)
            line[x] = (line[x] + (a if pa <= pb and pa <= pc else b if pb <= pc else cc)) & 255
    rows.append(bytes(line)); prev = line
pane, ql = json.loads(sys.argv[2]), json.loads(sys.argv[3])
scale = w / pane[2]
x0, y0 = int((ql[0] - pane[0]) * scale), int((ql[1] - pane[1]) * scale)
x1, y1 = int(x0 + ql[2] * scale), int(y0 + ql[3] * scale)
colours = {rows[y][x * bpp:x * bpp + 3] for y in range(y0 + 4, y1 - 4, 3) for x in range(x0 + 4, x1 - 4, 3)}
print('     ', w, 'x', h, 'shot;', len(colours), 'colours inside the Quick Look rect')
sys.exit(0 if len(colours) > 4 else 1)
" "$SHOT" "$(st -c ".panes[\"$P\"].frame")" "$(st -c "$QL.frame_top")"
  [ -z "${WHEEL_SHOTS:-}" ] || cp "$SHOT" "$WHEEL_SHOTS/files-pane-shot-$doc.png"
  shot "quicklook-$doc"
done
# A file of no type this Mac knows: the card, with Open and Download.
click files-row:blob
check "a file of no known type gets the card" wait_st "$F.open.path == \"blob\" and $F.open.shows == \"card\" and $F.open.text_len == null and $F.frames[\"files-card-download\"] != null" 10
check "the Quick Look view is gone" wait_st "$F.quick_look == null" 10
shot card
click files-card-open
check "Open asks for the file's app (skipped in the test app)" wait_st "[.log[] | select(contains(\"files $P: open: \") and contains(\"\\\"opened\\\":\\\"system\\\"\") and contains(\"$D/blob\\\"\") and contains(\"\\\"skipped\\\":true\"))] | length > 0" 10
click files-card-download
check "Download copies it to Downloads" wait_st "$F.open.downloaded.path == \"$APP_HOME/Downloads/blob\"" 10
check "the download holds the file's bytes" cmp "$D/blob" "$APP_HOME/Downloads/blob"
click files-card-download
check "a second Download never overwrites the first" wait_st "$F.open.downloaded.path == \"$APP_HOME/Downloads/blob 2\"" 10
click files-row:latin1.txt
check "a file that is not UTF-8 is never edited: Quick Look shows it" wait_st "$F.open.path == \"latin1.txt\" and $F.open.shows == \"quicklook\" and $F.open.text_len == null" 10
printf 'caf\xe9!\n' >"$D/latin1.txt"
check "an outside write that is still not UTF-8 keeps it out of the editor" sh -c "sleep 1.5; [ \"\$(curl -sf -H 'Authorization: Bearer $(TOKEN)' http://127.0.0.1:$DEBUG_PORT/state | jq -r '$F.open.shows + \",\" + ($F.open.text_len | tostring)')\" = 'quicklook,null' ]"
printf 'cafe\n' >"$D/latin1.txt"
check "an outside write of UTF-8 opens it as text" wait_st "$F.open.shows == \"text\" and ($F.open.text_head | startswith(\"cafe\"))" 10
click files-row:huge.log
check "a file over 10 MB opens read-only at 10 MB" wait_st "$F.open.path == \"huge.log\" and $F.open.read_only and $F.open.text_len == 10485760" 30

# The 5 MB source file: open time, and frames while paging through it.
click files-row:big.rs
check "the 5 MB file opens" wait_st "$F.open.path == \"big.rs\" and $F.open.shown_ms != null and $F.open.text_len == 5242880" 60
echo "     big.rs (5 MB): read $(st "$F.open.read_ms") ms, editor shown $(st "$F.open.shown_ms") ms after the click"
echo "     open: $(st -c "$F.open | {path, shows, text_len, read_only, dirty, note, read_ms, shown_ms}")"
check "the editor has the keyboard" wait_st "$F.open.editor_focused" 10
app_post "/metrics?action=start" >/dev/null
for _ in $(seq 1 40); do key page_down; done
key cmd+arrow_down
sleep 1
METRICS="$(app_post "/metrics?action=stop")"
echo "     paging big.rs: $(echo "$METRICS" | jq -c '{frames, frame_ms}')"
shot big

# One file: the viewer alone.
expect_exit 0 "the pane shows one file" w pane kind "$P" files --file "$D/src/main.rs"
check "the one-file pane opens it with no tree" wait_st "$F.file == \"main.rs\" and $F.open.path == \"main.rs\" and $F.open.shows == \"text\" and ([$F.frames | keys[] | select(startswith(\"files-row:\"))] | length) == 0" 20
shot one-file

check "the app is still up" app_get /state
finish
