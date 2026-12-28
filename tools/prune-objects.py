#!/usr/bin/env python3
"""Delete the object files in target/debug/deps that no binary there reads.

    prune-objects.py [deps folder]

On macOS a debug binary holds no line tables: it names the object files that do. Every rebuild
leaves the previous build's behind, and a test binary starts slower from a folder of tens of
thousands of them.
"""
import fcntl
import mmap
import os
import pathlib
import re
import struct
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

# The symbol table's OSO entries name the object files a binary reads. Read here, in place: `nm -ap`
# takes 1.4 GB to list the largest test binary.
def reads(binary):
    with open(binary, 'rb') as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as image:
        magic, commands = struct.unpack_from('<I12xI', image)
        offset = 32
        for _ in range(commands if magic == 0xfeedfacf else 0):
            command, size = struct.unpack_from('<II', image, offset)
            if command == 2:  # LC_SYMTAB
                break
            offset += size
        else:
            sys.exit(f'prune-objects: no symbol table read from {binary}, removed nothing')
        symbols, count, strings, length = struct.unpack_from('<4I', image, offset + 8)
        types = image[symbols + 4:symbols + count * 16:16]  # one byte of each 16-byte entry
        if len(types) != count or strings + length > len(image):
            sys.exit(f'prune-objects: {binary} is cut short, removed nothing')
        names = set()
        for entry in re.finditer(b'\x66', types):  # N_OSO
            start = strings + struct.unpack_from('<I', image, symbols + entry.start() * 16)[0]
            end = image.find(b'\0', start, strings + length)
            if end < 0:
                sys.exit(f'prune-objects: {binary} is cut short, removed nothing')
            names.add(os.path.basename(os.fsdecode(image[start:end])))
        return names

read = set().union(*map(reads, binaries))

stale = [path for path in objects if os.path.basename(path) not in read]
for path in stale:
    os.unlink(path)
print(f'prune-objects: removed {len(stale)} of {len(objects)} object files from {deps}')
