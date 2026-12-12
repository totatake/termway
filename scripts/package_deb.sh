#!/usr/bin/env bash
set -euo pipefail

# Build a Debian/Ubuntu (.deb) package from a compiled termway binary.
# Usage: ./scripts/package_deb.sh <binary_path> <version> <deb_arch> [output_dir]

if [[ $# -lt 3 || $# -gt 4 ]]; then
  echo "Usage: $0 <binary_path> <version> <deb_arch> [output_dir]" >&2
  exit 1
fi

BINARY_PATH="$1"
RAW_VERSION="$2"
RAW_ARCH="$3"
OUTPUT_DIR="${4:-.}"

if [[ ! -f "${BINARY_PATH}" ]]; then
  echo "Error: binary not found: ${BINARY_PATH}" >&2
  exit 1
fi

if ! command -v dpkg-deb >/dev/null 2>&1; then
  echo "Error: dpkg-deb is required to build .deb packages" >&2
  exit 1
fi

# Strip leading 'v' from tag versions (e.g. v0.28.0 -> 0.28.0) and validate Debian policy chars.
DEB_VERSION="${RAW_VERSION#v}"
if [[ -z "${DEB_VERSION}" ]]; then
  echo "Error: invalid empty version" >&2
  exit 1
fi

case "${RAW_ARCH}" in
  x86_64 | x86_64-unknown-linux-gnu | amd64)
    DEB_ARCH="amd64"
    ;;
  aarch64 | aarch64-unknown-linux-gnu | arm64)
    DEB_ARCH="arm64"
    ;;
  *)
    DEB_ARCH="${RAW_ARCH}"
    ;;
esac

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mkdir -p "${OUTPUT_DIR}"

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

PKG_ROOT="${WORK_DIR}/pkg"
mkdir -p -m 0755 "${PKG_ROOT}" "${PKG_ROOT}/DEBIAN" "${PKG_ROOT}/usr" "${PKG_ROOT}/usr/bin" "${PKG_ROOT}/usr/share" "${PKG_ROOT}/usr/share/doc" "${PKG_ROOT}/usr/share/doc/termway"

install -m 0755 "${BINARY_PATH}" "${PKG_ROOT}/usr/bin/termway"
if [[ -f "${REPO_ROOT}/LICENSE" ]]; then
  install -m 0644 "${REPO_ROOT}/LICENSE" "${PKG_ROOT}/usr/share/doc/termway/copyright"
fi
if [[ -f "${REPO_ROOT}/README.md" ]]; then
  install -m 0644 "${REPO_ROOT}/README.md" "${PKG_ROOT}/usr/share/doc/termway/README.md"
fi
if [[ -f "${REPO_ROOT}/README.ja.md" ]]; then
  install -m 0644 "${REPO_ROOT}/README.ja.md" "${PKG_ROOT}/usr/share/doc/termway/README.ja.md"
fi

INSTALLED_KB="$(du -sk "${PKG_ROOT}/usr" | awk '{print $1}')"

cat > "${PKG_ROOT}/DEBIAN/control" <<EOF
Package: termway
Version: ${DEB_VERSION}
Section: x11
Priority: optional
Architecture: ${DEB_ARCH}
Maintainer: termway developers <noreply@github.com>
Installed-Size: ${INSTALLED_KB}
Depends: libc6, libpixman-1-0, libxkbcommon0
Recommends: xwayland, dbus-daemon | dbus, policykit-1-gnome | lxpolkit | mate-polkit
Homepage: https://github.com/totatake/termway
Description: In-terminal Wayland and X11 GUI bridge powered by Smithay
 termway embeds and renders Wayland and X11 GUI applications directly inside
 modern terminal emulators using the Kitty Graphics Protocol or Sixel.
 It integrates a headless Smithay Wayland compositor, XWayland bridge,
 hybrid D-Bus session routing, SGR mouse tracking, and OSC 52 clipboard sync.
EOF

chmod 0755 "${PKG_ROOT}" "${PKG_ROOT}/DEBIAN"
chmod 0644 "${PKG_ROOT}/DEBIAN/control"

DEB_NAME="termway_${DEB_VERSION}_${DEB_ARCH}.deb"
DEB_PATH="${OUTPUT_DIR}/${DEB_NAME}"

if dpkg-deb --help 2>&1 | grep -q -- '--root-owner-group'; then
  dpkg-deb --root-owner-group --build "${PKG_ROOT}" "${DEB_PATH}" >/dev/null
else
  dpkg-deb --build "${PKG_ROOT}" "${DEB_PATH}" >/dev/null
fi

(
  cd "${OUTPUT_DIR}"
  sha256sum "${DEB_NAME}" > "${DEB_NAME}.sha256"
)

echo "Built ${DEB_PATH} (and ${DEB_PATH}.sha256)"
