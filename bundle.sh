#!/bin/sh
# Builds Ferrite.app next to this script.
set -eu
cd "$(dirname "$0")"
cargo build --release
app=Ferrite.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/ferrite "$app/Contents/MacOS/"
cp macos/Info.plist "$app/Contents/"
cp macos/icon.icns "$app/Contents/Resources/"
codesign --force --sign - "$app"
echo "Built $PWD/$app"
