#!/usr/bin/env bash
set -euo pipefail

RELEASE=0
if [[ "${1:-}" == "--release" ]]; then
    RELEASE=1
fi

echo "Building quest_stub (release, size-optimized)..."
cargo build --release -p quest-stub

if [[ "$RELEASE" -eq 1 ]]; then
    echo "Building questrunner (release)..."
    cargo build --release -p quest-runner
    OUT_DIR="target/release"
else
    echo "Building questrunner (debug)..."
    cargo build -p quest-runner
    OUT_DIR="target/debug"
    cp -f "target/release/quest_stub" "${OUT_DIR}/quest_stub"
    chmod 0755 "${OUT_DIR}/quest_stub"
fi

echo ""
echo "Build complete:"
echo "  GUI:  ${OUT_DIR}/questrunner"
echo "  Stub: ${OUT_DIR}/quest_stub"
