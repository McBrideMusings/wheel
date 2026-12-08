#!/usr/bin/env bash
# § iPhone Files pane (wheel-vta02.5, wheel-grl9.2.17, ADR-0068): the phone lists a Files pane's folder in the Racks
# tree with git's letters and the All files / Changed · N filter (`fs_changes`), highlights the open file, opens a folder,
# opens a text file in the Runestone editor, saves an edit back through PUT /file, reloads the file when the Mac writes
# it, and shows a PDF in Quick Look. Driven with real taps and typing by apple/iOS/UITests/FilesUITests.swift against
# this script's own wheeld; the test writes `$SYNC/step-<name>` after each step and waits for `$SYNC/ack-<name>`.
# Shots go to $WHEEL_SHOTS (default $SCR/shots).
#
# Needs WHEEL_IOS_DERIVED_DATA: a derived data folder holding a `build-for-testing` of the WheelPhone scheme for the
# simulator. Run with `env -u WHEEL_SPACE -u WHEEL_PANE`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
source "$(dirname "${BASH_SOURCE[0]}")/ios-ui-lib.sh"

PORT="$(pick_port)"; RPORT="$(PORT=$((PORT + 1)); while ! port_free "$PORT"; do PORT=$((PORT + 1)); done; echo "$PORT")"
use_fake_agent
printf '[remote]\nlisten = "127.0.0.1:%s"\n' "$RPORT" >>"$INST/wheel.toml"
start_daemon --state-file "$SCR/spaces.json"

PROJ="$SCR/proj"
mkdir -p "$PROJ/sub"
printf 'hello from the mac\n' >"$PROJ/notes.txt"
printf 'fn main() {}\n' >"$PROJ/sub/inner.rs"
printf 'export const answer: number = 42;\n' >"$PROJ/app.ts"
# A 64x64 red PNG.
python3 -c 'import struct, sys, zlib
c = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
raw = b"".join(b"\0" + b"\xff\0\0" * 64 for _ in range(64))
open(sys.argv[1], "wb").write(b"\x89PNG\r\n\x1a\n" + c(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 2, 0, 0, 0)) + c(b"IDAT", zlib.compress(raw)) + c(b"IEND", b""))' "$PROJ/pic.png"
# make_pdf <file> <text>: a one-page PDF showing <text>, offsets computed so its xref table is exact.
make_pdf() { python3 - "$1" "$2" <<'EOF'
import sys
objs = [b"<< /Type /Catalog /Pages 2 0 R >>", b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
        None, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
text = b"BT /F1 24 Tf 40 100 Td (%s) Tj ET" % sys.argv[2].encode()
objs[3] = b"<< /Length %d >>\nstream\n" % len(text) + text + b"\nendstream"
out = bytearray(b"%PDF-1.4\n")
offsets = []
for i, body in enumerate(objs, 1):
    offsets.append(len(out))
    out += b"%d 0 obj\n" % i + body + b"\nendobj\n"
xref = len(out)
out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1) + b"".join(b"%010d 00000 n \n" % o for o in offsets)
out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, xref)
open(sys.argv[1], "wb").write(out)
EOF
}
make_pdf "$PROJ/doc.pdf" "Wheel PDF"
g() { git -C "$PROJ" -c user.name=t -c user.email=t@t "$@"; }
g init -q -b main && g add -A && g commit -q -m first
printf 'export const answer: number = 43;\n' >"$PROJ/app.ts"
printf 'fn new() {}\n' >"$PROJ/sub/new.rs"
W="$(w space new "$PROJ")"
P1="$(w space ls | jq -r --arg s "$W" '.spaces[] | select(.id==$s) | [.root | .. | select(.node? == "pane")][0].id')"
w pane kind "$P1" files --dir "$PROJ" >/dev/null
check "the pane is a Files pane" test "$(w space ls | jq -r --arg p "$P1" '.. | objects | select(.id? == $p) | .kind')" = files

ios_ui_start FilesUITests/testFilesPane

if step tree; then
  check "phone.log records the folder listed" plog "files pane $P1: listed \"\": 6 entries"
  check "phone.log records sub listed" plog "files pane $P1: listed \"sub\": 2 entries"
  check "phone.log records git's two changes" plog "files pane $P1: changes: repo true, 2 files \[M app.ts, A sub/new.rs\]"
  # git status must not touch .git itself, or the pane's own watch hears it and asks again without end.
  plog . || true
  asked="$(grep -c "files pane $P1: changes:" "$PLOG")"; sleep 3
  check "an idle tree asks git nothing more ($asked before 3 s idle)" test "$asked" -gt 0 -a "$(grep -c "files pane $P1: changes:" "$PLOG")" = "$asked"
  ack tree
fi
if step saved; then
  check "phone.log records notes.txt opened as text" plog "files pane $P1: opened notes.txt as text, 19 bytes"
  check "phone.log records the save answered 200" plog "files pane $P1: saved notes.txt: status 200"
  check "the file on the Mac holds the phone's typing" grep -q "phone " "$PROJ/notes.txt"
  check "the phone hears its own save as a change" poll 15 plog "files pane $P1: changed \[.*\"notes.txt\""
  # Its own save comes back from wheeld as the version it holds (304), so the editor neither reloads nor raises the bar.
  sleep 2
  quiet_after_save() { plog . && ! awk -v m="files pane $P1: saved notes.txt" 'index($0, m) { seen = 1; next } seen && /opened notes.txt/ { found = 1 } END { exit !found }' "$PLOG"; }
  check "the phone's own save does not reload the editor" quiet_after_save
  ack saved
fi
# after <marker> <text>: phone.log holds <text> on a line after the last line holding <marker>.
after() { plog . && awk -v m="$1" -v t="$2" 'index($0, m) { seen = 1; found = 0; next } seen && index($0, t) { found = 1 } END { exit !found }' "$PLOG"; }
if step reloaded; then
  # 27 bytes, a length neither earlier version had, so the reload it causes is told apart from the save's own.
  printf 'written on the mac, longer\n' >"$PROJ/notes.txt"
  check "the phone hears the Mac's write and reloads the unedited file" poll 15 after "files pane $P1: changed" "files pane $P1: opened notes.txt as text, 27 bytes"
  ack reloaded
fi
if step left; then
  check "the prompt's Save wrote the edits" grep -q "kept " "$PROJ/notes.txt"
  check "phone.log records the save as a third change" plog "files pane $P1: changes: repo true, 3 files \[M app.ts, M notes.txt, A sub/new.rs\]"
  check "phone.log records the tree shown over the open file" plog "files pane $P1: tree over notes.txt"
  ack left
fi
if step reshown; then
  check "phone.log records the open file shown again with no read" plog "files pane $P1: back to notes.txt"
  ack reshown
fi
if step pdf; then
  check "phone.log records the PDF in Quick Look" plog "files pane $P1: quick look doc.pdf"
  ack pdf
fi
if step pdf-changed; then
  make_pdf "$PROJ/doc.pdf" "Rewritten on the Mac"
  check "the Mac's rewrite of the PDF reaches Quick Look as a new copy" poll 15 after "files pane $P1: changed" "files pane $P1: quick look doc.pdf"
  ack pdf-changed
fi
if step image; then
  check "phone.log records the PNG opened as an image" plog "files pane $P1: opened pic.png as image"
  ack image
fi
if step ts; then
  check "phone.log records app.ts opened as text" plog "files pane $P1: opened app.ts as text"
  ack ts
fi
if step committed; then
  g add -A && g commit -q -m second
  check "phone.log records no changes after the commit" poll 15 plog "files pane $P1: changes: repo true, 0 files \[\]"
  ack committed
fi
ios_ui_finish files
