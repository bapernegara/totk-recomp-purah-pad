#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$APP_DIR"

GAME_DIR="${TOTK_GAME_DIR:-}"
if [[ -n "${1:-}" && "${1:-}" != -* ]]; then
  GAME_DIR="$1"
  shift
fi

if [[ -z "$GAME_DIR" ]]; then
  if [[ -x "$APP_DIR/../totk" ]]; then
    GAME_DIR="$(cd "$APP_DIR/.." && pwd)"
  elif [[ -x "$APP_DIR/totk" ]]; then
    GAME_DIR="$APP_DIR"
  else
    echo "Usage: $0 <path-to-totk-dir> [extra purah-pad args...]" >&2
    echo "   or: TOTK_GAME_DIR=/path/to/totk $0" >&2
    echo "   or: place this folder inside your game dir next to 'totk' (e.g. <game>/PurahPad/)." >&2
    exit 1
  fi
fi

if [[ ! -x "$GAME_DIR/totk" ]]; then
  echo "Game executable not found or not executable: $GAME_DIR/totk" >&2
  exit 1
fi

RUST_BIN=""
for cand in \
  "$APP_DIR/purah-pad" \
  "${CARGO_TARGET_DIR:-$APP_DIR/target}/release/purah-pad" \
  "$APP_DIR/target/release/purah-pad"; do
  if [[ -x "$cand" ]]; then
    RUST_BIN="$cand"
    break
  fi
done

if [[ -z "$RUST_BIN" ]]; then
  echo "[Purah Pad] Rust binary not found. Build it with: cargo build --release" >&2
  exit 1
fi

echo "[Purah Pad] Starting Rust backend: $RUST_BIN"
exec "$RUST_BIN" --launch --lan --game-dir "$GAME_DIR" "$@"
