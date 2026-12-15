#!/usr/bin/env python3
"""Read an 8-bit PNG (no interlace) and print facts the capture checks compare, as JSON:
`width`, `height`, `colours` (distinct colours on a 64 x 64 grid, capped at 50) and `box`, the
first x on row `--row` whose pixel is the fixture's orange (#ff8000), or null.

    png-probe.py <file.png> [--row N]
"""
import json, struct, sys, zlib


def read(path):
    data = open(path, 'rb').read()
    assert data[:8] == b'\x89PNG\r\n\x1a\n', f'{path} is not a PNG'
    at, idat, head = 8, b'', None
    while at < len(data):
        length, kind = struct.unpack('>I4s', data[at:at + 8])
        body = data[at + 8:at + 8 + length]
        if kind == b'IHDR':
            head = struct.unpack('>IIBBBBB', body)
        elif kind == b'IDAT':
            idat += body
        at += 12 + length
    width, height, depth, colour, _, _, interlace = head
    assert depth == 8 and interlace == 0 and colour in (2, 6), f'{path}: depth {depth} colour {colour} interlace {interlace}'
    bpp = 4 if colour == 6 else 3
    raw, stride, rows, prev = zlib.decompress(idat), width * bpp, [], bytearray(width * bpp)
    for y in range(height):
        kind, line = raw[y * (stride + 1)], bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - bpp] if i >= bpp else 0
            b = prev[i]
            c = prev[i - bpp] if i >= bpp else 0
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
        rows.append(line)
        prev = line
    return width, height, bpp, rows


def main():
    path = sys.argv[1]
    row = int(sys.argv[sys.argv.index('--row') + 1]) if '--row' in sys.argv else 0
    width, height, bpp, rows = read(path)
    pixel = lambda x, y: tuple(rows[y][x * bpp:x * bpp + 3])  # noqa: E731
    colours = {pixel(x, y) for y in range(0, height, max(1, height // 64)) for x in range(0, width, max(1, width // 64))}
    y = min(row, height - 1)
    box = next((x for x in range(width) if pixel(x, y)[0] > 220 and 100 <= pixel(x, y)[1] <= 160 and pixel(x, y)[2] < 60), None)
    print(json.dumps({'width': width, 'height': height, 'colours': min(len(colours), 50), 'box': box}))


if __name__ == '__main__':
    main()
