#!/bin/bash
# Build Livae on the Mac and install it to ~/Applications/Livae.app (menu-bar app, no Dock icon).
# `--package`: build a release zip in dist/ instead (ad-hoc signed, nothing installed or restarted).
# Build output stays outside the synced Code folder.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/cargo-target/livae}"
export PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null || { echo "Rust is missing: install it with https://rustup.rs (user-level, no sudo)"; exit 1; }
PACKAGE=0; LOCKED=""; [ "${1:-}" = "--package" ] && PACKAGE=1 && LOCKED=--locked
cargo build --release -p livae-mac $LOCKED
APP="$HOME/Applications/Livae.app"; [ $PACKAGE = 1 ] && mkdir -p dist && APP="$PWD/dist/Livae.app"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf "$APP.new"
mkdir -p "$APP.new/Contents/MacOS" "$APP.new/Contents/Resources"
cp assets/Livae.icns "$APP.new/Contents/Resources/Livae.icns"
mkdir -p "$APP.new/Contents/Resources/Fonts" && cp assets/fonts/LivaeSans-*.ttf "$APP.new/Contents/Resources/Fonts/"   # Livae Sans (OFL)
# The licences of what is inside go with every copy.
cp LICENSE THIRD_PARTY_*.md "$APP.new/Contents/Resources/"
cp assets/fonts/OFL.txt "$APP.new/Contents/Resources/Livae Sans OFL.txt"
# macOS draws an app's menus and switches by the SDK it was linked with. This one is the design's, whatever Xcode the
# machine has, so an update built on GitHub looks like a copy built here.
SAID=$(vtool -set-build-version macos 11.0 15.2 -replace -output "$APP.new/Contents/MacOS/Livae" "$CARGO_TARGET_DIR/release/livae" 2>&1) || { echo "vtool (Xcode command line tools) failed: $SAID"; exit 1; }
chmod 755 "$APP.new/Contents/MacOS/Livae"
cat > "$APP.new/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Livae</string>
  <key>CFBundleIdentifier</key><string>com.mateus.livae</string>
  <key>CFBundleExecutable</key><string>Livae</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleIconFile</key><string>Livae</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>15.0</string>
  <key>NSHumanReadableCopyright</key><string>Livae. App discovery ideas from RustCast (MIT).</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>ATSApplicationFontsPath</key><string>Fonts</string>
  <key>NSAudioCaptureUsageDescription</key><string>Livae plays what apps send to your output through your equaliser.</string>
  <key>NSMicrophoneUsageDescription</key><string>This output also has a microphone. Livae keeps it off and records nothing; macOS asks before Livae can play your equaliser through it.</string>
  <key>NSCameraUsageDescription</key><string>Livae checks whether you are looking away during a look-away break. Processing stays on this Mac and no frames are saved.</string>
</dict></plist>
PLIST
if [ $PACKAGE = 1 ]; then
  codesign --force --sign - "$APP.new" >/dev/null
  rm -rf "$APP"
  mv "$APP.new" "$APP"
  ZIP="dist/Livae-$VERSION-macos-apple-silicon.zip"; rm -f "$ZIP"; ditto -c -k --keepParent "$APP" "$ZIP"
  echo "packaged $ZIP"; exit 0
fi
# Sign with the local "Livae Local Signing" certificate (its own keychain), so macOS keeps the Accessibility
# permission across rebuilds. Without it, fall back to an ad-hoc signature (permission must be granted again).
KC="$HOME/Library/Keychains/livae-signing.keychain-db"
if [ -f "$KC" ] && [ -f "$HOME/.config/livae/keychain-pass" ]; then
  security unlock-keychain -p "$(cat "$HOME/.config/livae/keychain-pass")" "$KC"
  codesign --force --sign "Livae Local Signing" "$APP.new" >/dev/null
else
  codesign --force --sign - "$APP.new" >/dev/null
fi
# Stop only the everyday copy (no arguments; --test copies keep running), swap the bundle, then start it again.
MAIN=$(ps -eo pid=,args= | awk -v exe="$APP/Contents/MacOS/Livae" '$2 == exe && NF == 2 {print $1}')
[ -n "$MAIN" ] && kill $MAIN && for _ in $(seq 50); do kill -0 $MAIN 2>/dev/null || break; sleep 0.1; done
rm -rf "$APP"
mv "$APP.new" "$APP"
# -n: a running --test copy shares the bundle, and a plain open would only activate it.
[ -n "$MAIN" ] && open -n -g "$APP"
echo "installed $APP${MAIN:+ (restarted)}"
