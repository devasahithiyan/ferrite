#!/bin/sh
# Builds "Ferrite Servo.app" next to this script.
set -eu
cd "$(dirname "$0")"
cargo build --release -j 4
app="Ferrite Servo.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/ferrite-servo "$app/Contents/MacOS/"
cp ../macos/icon.icns "$app/Contents/Resources/"
# Its own name and identity. It doesn't offer to open web links.
sed -e 's|<string>Ferrite</string>|<string>Ferrite Servo</string>|' \
    -e 's|local.ferrite.browser|local.ferrite.servo|' \
    -e 's|<string>ferrite</string>|<string>ferrite-servo</string>|' \
    -e '/CFBundleURLTypes/d' -e '/UsageDescription/d' \
    ../macos/Info.plist > "$app/Contents/Info.plist"
codesign --force --sign - "$app"
echo "Built $PWD/$app"
