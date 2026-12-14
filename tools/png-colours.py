#!/usr/bin/env python3
"""Count the pixels of a PNG that match each colour asked for, within a tolerance per channel.

    tools/png-colours.py [--rows] <file.png> <r,g,b> [<r,g,b> ...]

Prints one line per colour: `r,g,b <count> of <total>`. With `--rows` first, prints instead
`r,g,b rows <first> <last> of <height> width <width>`: the first and last pixel rows holding the
colour (-1 -1 when none does). Reads 8-bit RGB or RGBA PNGs with the
standard library only, so a check can run it with no image package installed.
"""
import struct
import sys
import zlib

TOLERANCE = 6


def pixels(path):
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
    pos, idat, width, height, channels = 8, b"", 0, 0, 0
    while pos < len(data):
        length, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + length]
        if kind == b"IHDR":
            width, height, depth, colour, _, _, interlace = struct.unpack(">IIBBBBB", body)
            assert depth == 8 and colour in (2, 6) and interlace == 0, "only 8-bit RGB/RGBA, not interlaced"
            channels = 4 if colour == 6 else 3
        elif kind == b"IDAT":
            idat += body
        pos += 12 + length
    raw = zlib.decompress(idat)
    stride = width * channels
    prev = bytearray(stride)
    for y in range(height):
        start = y * (stride + 1)
        kind, line = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        for i in range(stride):
            a = line[i - channels] if i >= channels else 0
            b, c = prev[i], prev[i - channels] if i >= channels else 0
            if kind == 1:
                line[i] = (line[i] + a) & 255
            elif kind == 2:
                line[i] = (line[i] + b) & 255
            elif kind == 3:
                line[i] = (line[i] + (a + b) // 2) & 255
            elif kind == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        prev = line
        for x in range(width):
            yield tuple(line[x * channels:x * channels + 3])


def size(path):
    width, height = struct.unpack(">II", open(path, "rb").read(24)[16:24])
    return width, height


def main():
    args = sys.argv[1:]
    rows = args[:1] == ["--rows"]
    if rows:
        args = args[1:]
    path, wanted = args[0], [tuple(int(v) for v in arg.split(",")) for arg in args[1:]]
    width, height = size(path)
    counts, total = [0] * len(wanted), 0
    spans = [[-1, -1] for _ in wanted]
    for px in pixels(path):
        y = total // width
        total += 1
        for i, w in enumerate(wanted):
            if all(abs(p - q) <= TOLERANCE for p, q in zip(px, w)):
                counts[i] += 1
                if spans[i][0] < 0:
                    spans[i][0] = y
                spans[i][1] = y
    for w, n, (first, last) in zip(wanted, counts, spans):
        if rows:
            print("%d,%d,%d rows %d %d of %d width %d" % (*w, first, last, height, width))
        else:
            print("%d,%d,%d %d of %d" % (*w, n, total))


if __name__ == "__main__":
    main()
