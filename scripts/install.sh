#!/usr/bin/env sh
set -eu

REPO="${BREVITY_REPO:-malayh/brevity}"
INSTALL_DIR="${BREVITY_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${BREVITY_VERSION:-}"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Linux)
    case "$ARCH" in
      x86_64|amd64) TARGET="x86_64-unknown-linux-gnu" ;;
      aarch64|arm64) TARGET="aarch64-unknown-linux-gnu" ;;
      *) echo "Unsupported Linux architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  Darwin)
    case "$ARCH" in
      arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
      *) echo "Unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  *)
    echo "Unsupported OS: $OS" >&2
    exit 1
    ;;
esac

if [ -z "$VERSION" ]; then
  VERSION="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases" \
    | grep -o '"tag_name":[[:space:]]*"core-v[^"]*"' \
    | head -n 1 \
    | sed 's/.*"core-v\([^"]*\)".*/\1/')"
fi
VERSION="${VERSION#core-v}"
VERSION="${VERSION#v}"
if [ -z "$VERSION" ]; then
  echo "Failed to resolve latest Brevity release version" >&2
  exit 1
fi

TAG="core-v${VERSION}"
ARCHIVE="brevity-${VERSION}-${TARGET}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading brevity ${VERSION} (${TARGET})..."
curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "${TMP_DIR}/${ARCHIVE}"
curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt"

EXPECTED="$(grep " ${ARCHIVE}\$" "${TMP_DIR}/SHA256SUMS.txt" | awk '{print $1}')"
if [ -z "$EXPECTED" ]; then
  echo "Checksum entry not found for ${ARCHIVE}" >&2
  exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL="$(sha256sum "${TMP_DIR}/${ARCHIVE}" | awk '{print $1}')"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL="$(shasum -a 256 "${TMP_DIR}/${ARCHIVE}" | awk '{print $1}')"
else
  echo "Neither sha256sum nor shasum found" >&2
  exit 1
fi

if [ "$EXPECTED" != "$ACTUAL" ]; then
  echo "Checksum mismatch for ${ARCHIVE}" >&2
  exit 1
fi

tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "${TMP_DIR}"
mkdir -p "${INSTALL_DIR}"
STAGE="${TMP_DIR}/brevity-${VERSION}-${TARGET}"

install_bin() {
  src="$1"
  name="$2"
  tmp="${INSTALL_DIR}/.${name}.tmp.$$"
  cp "$src" "$tmp"
  chmod 755 "$tmp"
  mv -f "$tmp" "${INSTALL_DIR}/${name}"
}

install_bin "${STAGE}/brevity" "brevity"

if [ "${BREVITY_INSTALL_SERVER:-0}" = "1" ] && [ -f "${STAGE}/brevityd" ]; then
  install_bin "${STAGE}/brevityd" "brevityd"
fi

echo "Installed brevity ${VERSION} to ${INSTALL_DIR}/brevity"
case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *) echo "Add to PATH: export PATH=\"${INSTALL_DIR}:\$PATH\"" ;;
esac
echo "Next steps: brevity login && brevity machine setup"
