#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

DO_PACKAGE=0
if [[ "${1:-}" == "--package" ]]; then
  DO_PACKAGE=1
fi

echo "==> bash -n"
bash -n launch-linux.sh scripts/check.sh

echo "==> cargo fmt --check"
cargo fmt --check

echo "==> cargo clippy --all-targets -- -D warnings"
cargo clippy --all-targets -- -D warnings

echo "==> cargo test --release"
cargo test --release

echo "==> cargo build --release"
cargo build --release

if [[ "$DO_PACKAGE" -eq 1 ]]; then
  BIN="${CARGO_TARGET_DIR:-$ROOT/target}/release/purah-pad"
  if [[ ! -x "$BIN" ]]; then
    echo "Release binary not found at $BIN" >&2
    exit 1
  fi
  STAGE="$ROOT/dist/purah-pad-linux-x86_64"
  ARCHIVE="$ROOT/dist/purah-pad-linux-x86_64.tar.gz"
  rm -rf "$STAGE" "$ARCHIVE"
  mkdir -p "$STAGE/docs/rust-rewrite"
  cp "$BIN" "$STAGE/purah-pad"
  chmod +x "$STAGE/purah-pad"
  cp -a "$ROOT/web" "$STAGE/web"
  cp "$ROOT/launch-linux.sh" "$ROOT/LICENSE" "$ROOT/README.md" "$STAGE/"
  cp "$ROOT/docs/rust-rewrite/README.md" "$STAGE/docs/rust-rewrite/README.md"
  tar -C "$ROOT/dist" -czf "$ARCHIVE" "purah-pad-linux-x86_64"
  echo "==> packaged: $ARCHIVE"
  ls -lh "$ARCHIVE"
fi

echo "==> all local checks passed"
