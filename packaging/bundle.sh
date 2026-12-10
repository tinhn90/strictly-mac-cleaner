#!/bin/bash
# Builds a universal (Apple silicon + Intel) Strictly Mac Cleaner.app and zips it into dist/.
# Usage: packaging/bundle.sh [version]   (run on macOS)
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}"
BIN=strictly-mac-cleaner
APP="dist/Strictly Mac Cleaner.app"

rustup target add aarch64-apple-darwin x86_64-apple-darwin
for target in aarch64-apple-darwin x86_64-apple-darwin; do
	MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --locked --release --target "$target"
done

rm -rf dist
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/$BIN" \
	"target/aarch64-apple-darwin/release/$BIN" "target/x86_64-apple-darwin/release/$BIN"
sed "s/@VERSION@/$VERSION/g" packaging/Info.plist > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"

# Ad-hoc signature: not notarized, but Apple silicon refuses to run unsigned code at all.
codesign --force --deep --sign - "$APP"

(cd dist && ditto -c -k --keepParent "Strictly Mac Cleaner.app" Strictly-Mac-Cleaner.zip \
	&& shasum -a 256 Strictly-Mac-Cleaner.zip > Strictly-Mac-Cleaner.zip.sha256)
lipo -info "$APP/Contents/MacOS/$BIN"
echo "Built dist/Strictly-Mac-Cleaner.zip ($VERSION)"
