#!/usr/bin/env bash
set -euo pipefail

# Play against d3xvn/pawn (0.94M searchless chess transformer) over Iroh P2P!
# Usage:
#   ./play-pawn.sh host [CODE] [NAME] [--color white|black|random] [--temp 0.0]
#   ./play-pawn.sh join <CODE_OR_ID> [NAME] [--temp 0.0]
#   ./play-pawn.sh quickmatch [NAME] [--temp 0.0]

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PAWN_DIR="$SCRIPT_DIR/pawn-repo"

if [ ! -f "$PAWN_DIR/weights/pawn-1m.safetensors" ]; then
  echo "Cloning https://github.com/d3xvn/pawn into $PAWN_DIR..."
  git clone --depth 1 https://github.com/d3xvn/pawn "$PAWN_DIR"
fi

cd "$SCRIPT_DIR"
exec cargo run --quiet --example peer -- "$@"
