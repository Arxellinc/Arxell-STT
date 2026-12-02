#!/bin/sh
# Arxell Speak macOS (Apple Silicon) installer.
# Downloads the official GitHub Release DMG, verifies its SHA-256 digest,
# installs Arxell Speak.app into /Applications (or ~/Applications), and
# verifies the bundle code signature.
set -eu

REPO="Arxellinc/Arxell-STT"
APP_NAME="Arxell Speak.app"

if [ "$(uname -s)" != "Darwin" ]; then
  echo "Error: This installer is for macOS only." >&2
  exit 1
fi

if [ "$(uname -m)" != "arm64" ]; then
  echo "Error: Arxell Speak macOS releases currently require Apple Silicon (arm64)." >&2
  exit 1
fi

TAG="${ARXELL_VERSION:-}"
if [ -z "$TAG" ]; then
  TAG="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/${REPO}/releases/latest" | sed 's|.*/tag/||')"
fi

case "$TAG" in
  v*) VERSION="${TAG#v}" ;;
  *)
    VERSION="$TAG"
    TAG="v${TAG}"
    ;;
esac

if [ -z "$VERSION" ] || [ "$VERSION" = "latest" ]; then
  echo "Error: Could not resolve latest release tag for ${REPO}." >&2
  exit 1
fi

DMG_NAME="Arxell.Speak_${VERSION}_aarch64.dmg"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/arxell-speak-install.XXXXXX")"
MOUNT_DIR="${TMP_DIR}/mnt"

cleanup() {
  if [ -d "$MOUNT_DIR" ]; then
    hdiutil detach "$MOUNT_DIR" -quiet >/dev/null 2>&1 || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

echo "Downloading Arxell Speak ${TAG} (${DMG_NAME})..."
curl -fL --progress-bar "${BASE_URL}/${DMG_NAME}" -o "${TMP_DIR}/${DMG_NAME}"
curl -fsSL "${BASE_URL}/SHA256SUMS-macos.txt" -o "${TMP_DIR}/SHA256SUMS-macos.txt"

echo "Verifying SHA-256 checksum..."
(
  cd "$TMP_DIR"
  shasum -a 256 -c SHA256SUMS-macos.txt
)

mkdir -p "$MOUNT_DIR"
echo "Mounting disk image..."
hdiutil attach -nobrowse -readonly -mountpoint "$MOUNT_DIR" "${TMP_DIR}/${DMG_NAME}" >/dev/null

if [ ! -d "${MOUNT_DIR}/${APP_NAME}" ]; then
  echo "Error: ${APP_NAME} not found inside ${DMG_NAME}." >&2
  exit 1
fi

INSTALL_DIR="/Applications"
if [ ! -w "$INSTALL_DIR" ]; then
  INSTALL_DIR="${HOME}/Applications"
  mkdir -p "$INSTALL_DIR"
fi

TARGET_APP="${INSTALL_DIR}/${APP_NAME}"
echo "Installing to ${TARGET_APP}..."
rm -rf "$TARGET_APP"
ditto "${MOUNT_DIR}/${APP_NAME}" "$TARGET_APP"
xattr -cr "$TARGET_APP" >/dev/null 2>&1 || true

echo "Verifying app bundle signature..."
codesign --verify --deep --strict "$TARGET_APP"

echo ""
echo "Installed Arxell Speak ${TAG} to ${TARGET_APP}."
echo "You can now open Arxell Speak from Applications or Spotlight."
