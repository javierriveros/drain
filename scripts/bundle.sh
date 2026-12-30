#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release
app=dist/Drain.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp Info.plist "$app/Contents/"
cp target/release/drain "$app/Contents/MacOS/"
codesign --force --sign - "$app"
