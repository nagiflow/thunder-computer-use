#!/bin/sh
# Build and publish a release from this Mac (CI only tests; releases are built and signed here).
#   scripts/release.sh            check, build and package into dist/
#   scripts/release.sh --publish  ...then tag vX.Y.Z and upload to GitHub with gh
set -eu
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TAG="v$VERSION"

if [ "${1:-}" = "--publish" ] && [ -n "$(git status --porcelain)" ]; then
  echo "Commit your changes before publishing." >&2; exit 1
fi

cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test -q
node --test tests/*.test.mjs

rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin

rm -rf dist && mkdir -p dist/pkg
lipo -create -output dist/pkg/thunder-cu \
  target/aarch64-apple-darwin/release/thunder-cu target/x86_64-apple-darwin/release/thunder-cu
codesign --force --sign - dist/pkg/thunder-cu
cp -R extension README.md LICENSE dist/pkg/
tar -czf dist/thunder-cu-macos-universal.tar.gz -C dist/pkg .
(cd dist/pkg && zip -qr ../thunder-cu-extension.zip extension)
scripts/store_zip.sh
(cd dist && shasum -a 256 thunder-cu-macos-universal.tar.gz thunder-cu-extension.zip > SHA256SUMS)
echo "Built $TAG: $(lipo -archs dist/pkg/thunder-cu)"
ls -la dist/*.tar.gz dist/*.zip dist/SHA256SUMS

if [ "${1:-}" = "--publish" ]; then
  git tag -a "$TAG" -m "$TAG"
  git push origin "$TAG"
  sed -n "/^## $VERSION/,/^## /p" CHANGELOG.md | sed '1d;$d' > dist/NOTES.md
  gh release create "$TAG" dist/thunder-cu-macos-universal.tar.gz dist/thunder-cu-extension.zip dist/SHA256SUMS \
    --title "$TAG" --notes-file dist/NOTES.md
fi
