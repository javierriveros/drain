#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release
app=dist/Drain.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp Info.plist "$app/Contents/"
cp target/release/drain "$app/Contents/MacOS/"
# macOS refuses notifications from ad-hoc signed apps, so prefer a real certificate.
identity=$(security find-identity -v -p codesigning | awk '/Apple Development/ { print $2; exit }')
codesign --force --sign "${identity:--}" "$app"
