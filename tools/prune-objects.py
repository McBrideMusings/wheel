#!/usr/bin/env python3
"""Delete the object files in target/debug/deps that no binary there reads.

    prune-objects.py [deps folder]

On macOS a debug binary holds no line tables: it names the object files that do. Every rebuild
leaves the previous build's behind, and a test binary starts slower from a folder of tens of
thousands of them.
"""
import concurrent.futures
import fcntl
import os
import pathlib
import subprocess
import sys

if sys.platform != 'darwin':
    sys.exit()

repo = pathlib.Path(__file__).resolve().parent.parent
deps = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else
                    pathlib.Path(os.environ.get('CARGO_TARGET_DIR', repo / 'target')) / 'debug/deps').resolve()
if not deps.is_dir():
    sys.exit()

# Cargo's own locks: a build running in this folder has objects it has not linked yet.
# Taken in cargo's order: the other way round, this and a queued cargo wait on each other forever.
locks = [open(deps.parent / name, 'a') for name in ('.cargo-build-lock', '.cargo-lock')]
for lock in locks:
    fcntl.flock(lock, fcntl.LOCK_EX)

objects, binaries = [], []
for entry in os.scandir(deps):
    if entry.name.endswith('.o'):
        objects.append(entry.path)
    elif entry.is_file() and os.access(entry.path, os.X_OK):
        binaries.append(entry.path)

# `nm -ap` lists each object file a binary reads as an OSO entry.
def reads(binary):
    listing = subprocess.run(['nm', '-ap', binary], check=True, capture_output=True).stdout
    return {os.path.basename(os.fsdecode(path)) for _, found, path in
            (line.partition(b' OSO ') for line in listing.splitlines()) if found}

with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
    read = set().union(*pool.map(reads, binaries))

stale = [path for path in objects if os.path.basename(path) not in read]
for path in stale:
    os.unlink(path)
print(f'prune-objects: removed {len(stale)} of {len(objects)} object files from {deps}')
