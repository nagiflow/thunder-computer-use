#!/bin/sh
# Install thunder-cu (macOS). Usage: curl -fsSL .../install.sh | sh
set -eu
REPO="nagiflow/thunder-computer-use"
BIN_DIR="${THUNDER_BIN_DIR:-$HOME/.local/bin}"
SHARE_DIR="${THUNDER_SHARE_DIR:-$HOME/.local/share/thunder-cu}"
URL="${THUNDER_URL:-https://github.com/$REPO/releases/latest/download/thunder-cu-macos-universal.tar.gz}"

[ "$(uname -s)" = "Darwin" ] || { echo "thunder-cu currently supports macOS only." >&2; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "Downloading $URL"
curl -fsSL "$URL" -o "$tmp/thunder.tar.gz"
tar -xzf "$tmp/thunder.tar.gz" -C "$tmp"

mkdir -p "$BIN_DIR" "$SHARE_DIR"
install -m 0755 "$tmp/thunder-cu" "$BIN_DIR/thunder-cu"
rm -rf "$SHARE_DIR/extension"
cp -R "$tmp/extension" "$SHARE_DIR/extension"

"$BIN_DIR/thunder-cu" install-browser >/dev/null 2>&1 || true

echo
echo "Installed $BIN_DIR/thunder-cu ($("$BIN_DIR/thunder-cu" --version))"
case ":$PATH:" in *":$BIN_DIR:"*) ;; *) echo "Add $BIN_DIR to your PATH." ;; esac
echo "Browser extension: chrome://extensions > Developer mode > Load unpacked > $SHARE_DIR/extension"
echo "Next: grant Accessibility to your terminal or MCP client, then run: thunder-cu doctor"
