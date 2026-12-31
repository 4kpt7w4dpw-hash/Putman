#!/usr/bin/env bash
set -euo pipefail

# Build macOS (arm64), Linux (x86_64 via Docker), and Windows (x86_64 via cargo-xwin)
# locally, generate SHA256SUMS, and upload to GitHub Releases via `gh`.
#
# Usage:
#   ./scripts/release-local.sh            # builds + uploads tag from Cargo.toml (vX.Y.Z)
#   ./scripts/release-local.sh --build-only  # builds dist/ without uploading

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

BUILD_ONLY=false
if [[ "${1:-}" == "--build-only" ]]; then
  BUILD_ONLY=true
fi

VERSION="$(awk -F'"' '/^version =/{print $2; exit}' Cargo.toml)"
TAG="v${VERSION}"
DIST_DIR="${ROOT_DIR}/dist"

echo "PutMan local 3-OS release build for ${TAG}"
rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

# 1. macOS (native arm64)
echo ""
echo "=== [1/4] Building macOS Apple Silicon (aarch64-apple-darwin) ==="
cargo build --release --locked
make dmg-only
cp target/PutMan.dmg "${DIST_DIR}/PutMan-macos-arm64.dmg"
cp target/release/putman "${DIST_DIR}/putman"
tar -czf "${DIST_DIR}/putman-macos-arm64.tar.gz" -C "$DIST_DIR" putman
rm -f "${DIST_DIR}/putman"

# 1b. macOS Intel (x86_64-apple-darwin)
echo ""
echo "=== [2/4] Building macOS Intel (x86_64-apple-darwin) ==="
rustup target add x86_64-apple-darwin
cargo build --release --locked --target x86_64-apple-darwin
make dmg-only RELEASE_BIN="target/x86_64-apple-darwin/release/putman"
cp target/PutMan.dmg "${DIST_DIR}/PutMan-macos-x86_64.dmg"
cp target/x86_64-apple-darwin/release/putman "${DIST_DIR}/putman"
tar -czf "${DIST_DIR}/putman-macos-x86_64.tar.gz" -C "$DIST_DIR" putman
rm -f "${DIST_DIR}/putman"

# 2. Windows (x86_64-pc-windows-msvc via cargo-xwin + Homebrew LLVM)
echo ""
echo "=== [3/4] Building Windows (x86_64-pc-windows-msvc) ==="
if [[ -d /opt/homebrew/opt/llvm/bin ]]; then
  export PATH="/opt/homebrew/opt/llvm/bin:${PATH}"
elif [[ -d /usr/local/opt/llvm/bin ]]; then
  export PATH="/usr/local/opt/llvm/bin:${PATH}"
fi
cargo xwin build --release --locked --target x86_64-pc-windows-msvc
cp target/x86_64-pc-windows-msvc/release/putman.exe "${DIST_DIR}/putman.exe"
(cd "$DIST_DIR" && zip -q -9 putman-windows-x86_64.zip putman.exe)
rm -f "${DIST_DIR}/putman.exe"

# 3. Linux (x86_64 via cached Ubuntu 24.04 Docker builder image)
echo ""
echo "=== [4/4] Building Linux (x86_64-unknown-linux-gnu via Docker) ==="
LINUX_BUILDER_IMAGE="putman-linux-builder:24.04"
if ! docker image inspect "$LINUX_BUILDER_IMAGE" >/dev/null 2>&1; then
  echo "Building cached Docker image ${LINUX_BUILDER_IMAGE} (one-time setup)..."
  docker build --platform linux/amd64 -t "$LINUX_BUILDER_IMAGE" -f scripts/Dockerfile.linux-builder scripts
fi
docker run --rm --platform linux/amd64 \
  -v "${ROOT_DIR}:/work" \
  -v putman-linux-cargo-cache:/root/.cargo/registry \
  -v putman-linux-target-cache:/work/target-linux \
  -w /work \
  "$LINUX_BUILDER_IMAGE" bash -lc '
    set -euo pipefail
    CARGO_TARGET_DIR=/work/target-linux cargo build --release --locked
    if readelf -d /work/target-linux/release/putman | grep -qi "libxdo"; then
      echo "ERROR: Linux putman binary must not have a DT_NEEDED entry for libxdo" >&2
      exit 1
    fi
    cp /work/target-linux/release/putman /work/dist/putman
    tar -czf /work/dist/putman-linux-x86_64.tar.gz -C /work/dist putman
    rm -f /work/dist/putman
  '

# 4. Checksums
echo ""
echo "=== Generating SHA256SUMS ==="
(
  cd "$DIST_DIR"
  shasum -a 256 PutMan-macos-arm64.dmg putman-macos-arm64.tar.gz PutMan-macos-x86_64.dmg putman-macos-x86_64.tar.gz putman-linux-x86_64.tar.gz putman-windows-x86_64.zip > SHA256SUMS
  cat SHA256SUMS
)

if [[ "$BUILD_ONLY" == true ]]; then
  echo ""
  echo "✓ Build complete (--build-only). Artifacts in ${DIST_DIR}:"
  ls -lh "$DIST_DIR"
  exit 0
fi

# 5. Upload to GitHub Releases
echo ""
echo "=== Uploading ${TAG} to GitHub Releases ==="
if ! git rev-parse "$TAG" >/dev/null 2>&1; then
  git tag "$TAG"
fi
git push origin main
git push origin "$TAG"

if gh release view "$TAG" >/dev/null 2>&1; then
  gh release upload "$TAG" \
    "${DIST_DIR}/PutMan-macos-arm64.dmg" \
    "${DIST_DIR}/putman-macos-arm64.tar.gz" \
    "${DIST_DIR}/PutMan-macos-x86_64.dmg" \
    "${DIST_DIR}/putman-macos-x86_64.tar.gz" \
    "${DIST_DIR}/putman-linux-x86_64.tar.gz" \
    "${DIST_DIR}/putman-windows-x86_64.zip" \
    "${DIST_DIR}/SHA256SUMS" \
    --clobber
else
  gh release create "$TAG" \
    "${DIST_DIR}/PutMan-macos-arm64.dmg" \
    "${DIST_DIR}/putman-macos-arm64.tar.gz" \
    "${DIST_DIR}/PutMan-macos-x86_64.dmg" \
    "${DIST_DIR}/putman-macos-x86_64.tar.gz" \
    "${DIST_DIR}/putman-linux-x86_64.tar.gz" \
    "${DIST_DIR}/putman-windows-x86_64.zip" \
    "${DIST_DIR}/SHA256SUMS" \
    --title "PutMan ${TAG}" \
    --generate-notes
fi

echo ""
echo "✓ Released ${TAG} with all 3 OS builds!"
