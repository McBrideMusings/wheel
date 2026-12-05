"""Prints the `rows.list` feed: ROWS generated rows as one JSON array, over 1 MiB in all."""
import json
import os

ROWS = int(os.environ.get("ROWS", "2500"))
WORDS = ["wheel", "pane", "space", "feed", "table", "canvas", "agent", "shell", "theme", "layout", "server", "client"]

rows = []
for i in range(ROWS):
    words = " ".join(WORDS[(i * 7 + k) % len(WORDS)] for k in range(6))
    rows.append({
        "id": f"row-{i:04d}",
        "title": f"{words} {i}",
        "state": "open" if i % 3 else "closed",
        # Padding so the whole value passes 1 MiB, as a real project's beads do.
        "body": ("detail " * 64).strip(),
    })
print(json.dumps(rows))
