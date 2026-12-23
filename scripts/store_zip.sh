#!/bin/sh
# Package extension/ for the Chrome Web Store: files at the zip root, and no
# manifest "key" (the store rejects it on a new item).
set -eu
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp extension/*.js extension/*.png "$tmp/"
python3 -c 'import json, sys
m = json.load(open("extension/manifest.json")); m.pop("key")
json.dump(m, open(sys.argv[1], "w"), indent=2)' "$tmp/manifest.json"
mkdir -p dist
rm -f dist/thunder-cu-webstore.zip
(cd "$tmp" && zip -qr "$OLDPWD/dist/thunder-cu-webstore.zip" .)
echo "Built dist/thunder-cu-webstore.zip"
