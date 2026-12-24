#!/bin/bash
# Build the `agenthub` CLI and stage it as a Tauri sidecar for the current host
# target triple so `pnpm tauri build` bundles it into AgentHub.app as
# Contents/MacOS/agenthub-cli (giving DMG-only users access to `mcp serve`,
# `collab bootstrap`, `collab register-mcp`, `handoff`, etc.).
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

. "$REPO/scripts/cargo-env.sh"

TARGET_TRIPLE="${TAURI_ENV_TARGET_TRIPLE:-${AGENTHUB_TARGET_TRIPLE:-}}"
if [ -z "$TARGET_TRIPLE" ]; then
  TARGET_TRIPLE="$(rustc -vV | sed -n 's/^host: //p')"
fi
if [ -z "$TARGET_TRIPLE" ]; then
  echo "cannot determine host target triple" >&2
  exit 1
fi

PROFILE="${AGENTHUB_SIDECAR_PROFILE:-release}"
if [ "$PROFILE" = "debug" ]; then
  cargo build -p agenthub-cli
  SRC="$REPO/target/debug/agenthub"
else
  cargo build -p agenthub-cli --release
  SRC="$REPO/target/release/agenthub"
fi

if [ ! -x "$SRC" ]; then
  echo "CLI binary not found after build: $SRC" >&2
  exit 1
fi

DEST_DIR="$REPO/src-tauri/binaries"
mkdir -p "$DEST_DIR"
DEST="$DEST_DIR/agenthub-cli-$TARGET_TRIPLE"
cp "$SRC" "$DEST"
chmod +x "$DEST"
echo "staged sidecar: $DEST"
