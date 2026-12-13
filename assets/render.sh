#!/bin/sh
# Regenerate the extension icons and README banner from the SVG/HTML sources.
set -eu
cd "$(dirname "$0")/.."
rsvg-convert -w 128 -h 128 assets/icon.svg -o extension/icon128.png
rsvg-convert -w 48 -h 48 assets/icon.svg -o extension/icon48.png
rsvg-convert -w 32 -h 32 assets/icon-small.svg -o extension/icon32.png
rsvg-convert -w 16 -h 16 assets/icon-small.svg -o extension/icon16.png
CHROME="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
tmp=$(mktemp -d)
"$CHROME" --headless=new --disable-gpu --user-data-dir="$tmp" --allow-file-access-from-files \
  --force-device-scale-factor=2 --hide-scrollbars --window-size=1280,400 \
  --screenshot="$PWD/assets/banner.png" "file://$PWD/assets/banner.html" >/dev/null 2>&1
rm -rf "$tmp"
echo "rendered icons and assets/banner.png"
