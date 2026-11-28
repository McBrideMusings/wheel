#!/usr/bin/env bash
# Images in a reply (wheel-e916.10.2), the daemon's half: `wheel file image` sends an image's bytes
# whole (one WebSocket frame up to 14 MB), resolves a relative path against --cwd, and refuses a
# text file or a missing one. The GPUI app drawing them is clients/gpui/src/bin/check.rs
# `inline_image`.
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
trap cleanup EXIT

start_daemon --state-file "$SCR/spaces.json"
mkdir -p "$SCR/alpha"
# A 400x300 PNG of two flat colours, and a file that is not an image.
python3 - "$SCR/alpha/shot.png" <<'EOF'
import struct, sys, zlib
w, h = 400, 300
rows = b"".join(b"\x00" + (b"\x0a\x84\xff" * (w // 2) + b"\xff\x9f\x0a" * (w // 2)) for _ in range(h))
def chunk(t, d): return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
open(sys.argv[1], "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
EOF
echo hello >"$SCR/alpha/notes.txt"

# The daemon side: the bytes arrive whole, and a text file is refused.
w file image "$SCR/alpha/shot.png" --out "$SCR/fetched.png" >/dev/null
eq "file image sends the PNG's bytes" "$(cmp -s "$SCR/alpha/shot.png" "$SCR/fetched.png" && echo same)" "same"
eq "file image resolves a relative path against --cwd" "$(w file image shot.png --cwd "$SCR/alpha" --json | jq -r '.mime')" "image/png"
expect_exit 6 "file image refuses a text file" w file image "$SCR/alpha/notes.txt"
expect_exit 6 "file image reports a missing file" w file image "$SCR/alpha/none.png"

# 14 MB of bytes named .png is 18.7 MB as base64: past the 16 MiB a WebSocket frame holds by default.
head -c 14000000 /dev/zero >"$SCR/alpha/big.png"
eq "file image fetches a 14 MB image over one frame" "$(w file image "$SCR/alpha/big.png" --json | jq -r '.bytes')" "14000000"

finish
