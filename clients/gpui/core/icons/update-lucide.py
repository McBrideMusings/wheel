#!/usr/bin/env python3
"""Rewrite lucide.txt and LICENSE-lucide from one lucide-static release on npm.

    python3 -I clients/gpui/core/icons/update-lucide.py 1.91.0

lucide.txt holds one icon per line, `name<TAB>body`, sorted by name, where body is the markup inside
the icon's <svg> element. Every Lucide icon shares one root (a 24-point view box, round caps and
joins, a stroke in the current colour), which icons.rs puts back.
"""
import io
import re
import sys
import tarfile
import urllib.request
from pathlib import Path

ROOT = '<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">'


def main() -> None:
    version = sys.argv[1]
    url = f"https://registry.npmjs.org/lucide-static/-/lucide-static-{version}.tgz"
    data = urllib.request.urlopen(url).read()
    here = Path(__file__).parent
    icons = {}
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        for member in tar.getmembers():
            path = member.name
            if path == "package/LICENSE":
                (here / "LICENSE-lucide").write_bytes(tar.extractfile(member).read())
            m = re.fullmatch(r"package/icons/([a-z0-9-]+)\.svg", path)
            if not m:
                continue
            svg = tar.extractfile(member).read().decode()
            svg = re.sub(r"<!--.*?-->", "", svg, flags=re.S)
            root = re.search(r"<svg([^>]*)>", svg).group(1)
            attrs = dict(re.findall(r'([A-Za-z-]+)="([^"]*)"', root))
            if (attrs.get("viewBox"), attrs.get("stroke-width"), attrs.get("fill")) != ("0 0 24 24", "2", "none"):
                sys.exit(f"{m.group(1)}: a root unlike every other icon's: {attrs}")
            body = re.search(r"<svg[^>]*>(.*)</svg>", svg, re.S).group(1)
            icons[m.group(1)] = re.sub(r"\s+", " ", body).strip()
    lines = [f"# lucide-static {version}, ISC (LICENSE-lucide). Root: {ROOT}"]
    lines += [f"{name}\t{body}" for name, body in sorted(icons.items())]
    (here / "lucide.txt").write_text("\n".join(lines) + "\n")
    print(f"{len(icons)} icons from lucide-static {version}")


if __name__ == "__main__":
    main()
