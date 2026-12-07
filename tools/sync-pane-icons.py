#!/usr/bin/env python3
"""Copy the desktop pane glyphs into the iOS asset catalog. Called by tab-icons gen."""

import argparse
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GLYPHS = ROOT / "clients/gpui/core/src/tab_glyphs.rs"
ASSETS = ROOT / "apple/AgentLogos.xcassets"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    check = parser.parse_args().check
    entries = GLYPHS.read_text().splitlines()
    for name in ("terminal", "claude", "codex", "pi"):
        line = next(line for line in entries if f'id: "{name}"' in line)
        bg, fg = re.search(r"bg: 0x(\w+), fg: 0x(\w+)", line).groups()
        shapes = re.findall(r'color: (?:None|Some\(0x(\w+)\)), even_odd: (\w+), d: "([^"]+)"', line)
        if not shapes:
            raise ValueError(f"{name} has no SVG paths")
        paths = "".join(
            f'<path fill="#{color or fg}" fill-rule="{"evenodd" if odd == "true" else "nonzero"}" d="{path}"/>'
            for color, odd, path in shapes
        )
        svg = (
            '<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24">'
            f'<rect width="24" height="24" rx="6" fill="#{bg}"/>'
            f'<g transform="translate(4.56 4.56) scale(.62)">{paths}</g></svg>\n'
        )
        folder = ASSETS / f"PaneTile-{name}.imageset"
        metadata = {
            "images": [{"filename": "tile.svg", "idiom": "universal"}],
            "info": {"author": "xcode", "version": 1},
            "properties": {"preserves-vector-representation": True, "template-rendering-intent": "original"},
        }
        for filename, content in (("tile.svg", svg), ("Contents.json", json.dumps(metadata, indent=2) + "\n")):
            path = folder / filename
            if check:
                if not path.exists() or path.read_text() != content:
                    raise SystemExit(f"Stale asset: {path.relative_to(ROOT)}")
            else:
                folder.mkdir(parents=True, exist_ok=True)
                path.write_text(content)


if __name__ == "__main__":
    main()
