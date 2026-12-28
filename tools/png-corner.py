#!/usr/bin/env python3
"""Whether the lower right corner of a PNG is one flat colour: its last third across and last
quarter down, inside a 16 px margin that holds the pane's own edge. A notice drawn there is not flat.

    tools/png-corner.py <file.png>

Prints the share of the corner's pixels that are not its commonest colour, and exits 1 past 0.2%.
"""
import collections
import importlib.util
import pathlib
import sys

spec = importlib.util.spec_from_file_location("colours", pathlib.Path(__file__).with_name("png-colours.py"))
colours = importlib.util.module_from_spec(spec)
spec.loader.exec_module(colours)

MARGIN = 16
width, height = colours.size(sys.argv[1])
corner = [p for i, p in enumerate(colours.pixels(sys.argv[1]))
          if width * 2 // 3 <= i % width < width - MARGIN and height * 3 // 4 <= i // width < height - MARGIN]
common = collections.Counter(corner).most_common(1)[0][0]
# A JPEG's flat areas vary by a few levels.
other = sum(any(abs(a - b) > 10 for a, b in zip(p, common)) for p in corner) / len(corner)
print("%.2f%% of the corner differs from %d,%d,%d" % (100 * other, *common))
sys.exit(0 if other < 0.002 else 1)
