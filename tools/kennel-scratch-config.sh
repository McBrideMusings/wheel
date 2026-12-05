#!/bin/bash
# kennel-scratch-config.sh <dest dir>: copies this machine's kennel config.toml into <dest dir> without the [vault]
# section's home, so a check's kennel starts an empty vault and never syncs with (pushes to) the real one. Exits 1 if
# the copy still names a home.
set -u
DEST=$1
awk '/^\[/ { in_vault = ($0 == "[vault]") } !(in_vault && /^home[ \t]*=/)' \
  "${KENNEL_CONFIG_DIR:-$HOME/.config/kennel}/config.toml" > "$DEST/config.toml"
if grep -q '^home[ \t]*=' "$DEST/config.toml"; then
  echo "the scratch kennel config still names a vault home" >&2
  exit 1
fi
