#!/bin/sh
# Builds "Ferrite Servo.app", which draws pages with Servo, next to this script.
# The first build takes over 10 minutes and about 5 GB. Later ones take seconds.
set -eu
cd "$(dirname "$0")"
(cd servo && cargo build --release -j 4)
app="Ferrite Servo.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "${CARGO_TARGET_DIR:-servo/target}/release/ferrite-servo" "$app/Contents/MacOS/"
cp macos/icon.icns "$app/Contents/Resources/"
# Its own identity. It can't use the camera or be the default browser.
sed -e 's|<string>Ferrite</string>|<string>Ferrite Servo</string>|' \
    -e 's|local.ferrite.browser|local.ferrite.servo|' \
    -e 's|<string>ferrite</string>|<string>ferrite-servo</string>|' \
    -e '/CFBundleURLTypes/d' -e '/UsageDescription/d' \
    macos/Info.plist > "$app/Contents/Info.plist"
codesign --force --sign - "$app"
echo "Built $PWD/$app"
