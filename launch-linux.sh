#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")"

GAME_DIR="${1:-${TOTK_GAME_DIR:-}}"
if [[ -z "$GAME_DIR" ]]; then
  echo "Usage: $0 <path-to-totk-dir> [extra server.py args...]" >&2
  echo "   or: TOTK_GAME_DIR=/path/to/totk $0" >&2
  exit 1
fi
shift || true

PYTHON=".venv/bin/python"
if [[ ! -x "$PYTHON" ]]; then
  PYTHON="python3"
fi

exec "$PYTHON" server.py --launch --lan --game-dir "$GAME_DIR" "$@"
