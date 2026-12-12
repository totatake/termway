#!/usr/bin/env bash
set -euo pipefail

# Build a statically linked x86_64-unknown-linux-musl termway binary via Docker or Podman.
# Usage: ./scripts/build_musl_static.sh [output_dir]

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${1:-${REPO_ROOT}/target/x86_64-unknown-linux-musl/release}"

if command -v docker >/dev/null 2>&1; then
  CONTAINER_CLI="docker"
elif command -v podman >/dev/null 2>&1; then
  CONTAINER_CLI="podman"
else
  echo "Error: docker or podman is required to run the Alpine musl static build." >&2
  exit 1
fi

mkdir -p "${OUT_DIR}"

echo "[musl] Building static binary with ${CONTAINER_CLI} (Alpine 3.20)..."
"${CONTAINER_CLI}" build \
  --file "${REPO_ROOT}/packaging/musl/Dockerfile" \
  --target export \
  --output "type=local,dest=${OUT_DIR}" \
  "${REPO_ROOT}"

chmod +x "${OUT_DIR}/termway"
echo "[musl] Built static binary at ${OUT_DIR}/termway"
file "${OUT_DIR}/termway" || true
