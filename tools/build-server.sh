#!/bin/bash
# Build wheeld, wheel and wheel-commands for one configuration: build-server.sh Release|Debug.
# clients/gpui/tools/embed-wheeld.sh runs it before packaging the server, and tools/install-app.sh
# runs it beside the client's Rust build so the embed step finds the binaries already built.
set -euo pipefail
case "${1:-}" in
  Release) CARGO_FLAGS=(--release) ;;
  Debug) CARGO_FLAGS=() ;;
  *) echo "usage: build-server.sh Release|Debug" >&2; exit 2 ;;
esac
REPO="$(cd "$(dirname "$0")/.." && pwd)"
# wheeld builds into the repo's own target directory, which the embed step reads.
env -u CARGO_TARGET_DIR cargo build --manifest-path "$REPO/Cargo.toml" -p wheeld --bin wheeld --bin wheeld-tty -p wheel-cli --bin wheel -p wheel-commands --bin wheel-commands ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"}
