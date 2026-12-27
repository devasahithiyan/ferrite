#!/bin/sh
# Builds "Ferrite WebKit.app", which draws pages with macOS's WebKit.
set -eu
cd "$(dirname "$0")"
cargo build --release
app="Ferrite WebKit.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/ferrite "$app/Contents/MacOS/"
sed 's|<string>Ferrite</string>|<string>Ferrite WebKit</string>|' macos/Info.plist > "$app/Contents/Info.plist"
cp macos/icon.icns "$app/Contents/Resources/"
codesign --force --sign - "$app"
echo "Built $PWD/$app"
