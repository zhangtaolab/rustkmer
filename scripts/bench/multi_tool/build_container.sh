#!/usr/bin/env bash
# Build the pinned Phase 19 multi-tool benchmark image for the native architecture.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TAG="${1:-rustkmer-p19-multitool:pinned}"
ARCH_FLAG=()
if [ -n "${2:-}" ]; then
  ARCH_FLAG=(--platform "linux/$2")
fi
docker build "${ARCH_FLAG[@]}" -t "$TAG" -f "$SCRIPT_DIR/Dockerfile" "$SCRIPT_DIR"
echo "Built pinned multi-tool image: $TAG"
