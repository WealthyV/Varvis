#!/usr/bin/env bash
# Build "Varvis.app": a proper macOS app with its own Dock icon and its
# own entries under Privacy & Security (Screen Recording, Accessibility,
# Microphone), instead of borrowing your terminal's permissions.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release
APP="target/Varvis.app"
BIN="target/release/varvis"
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"

# Start from a clean bundle (only paths inside target/ are removed).
rm -rf -- "target/Varvis.app" "target/Varvis.iconset"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/varvis"

# Icon: render the 1024px PNG, then build an .icns with sips + iconutil.
ICONSET="target/Varvis.iconset"
mkdir -p "$ICONSET"
"$BIN" --export-icon target/icon-1024.png >/dev/null
for s in 16 32 128 256 512; do
  sips -z "$s" "$s" target/icon-1024.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z "$d" "$d" target/icon-1024.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Varvis</string>
  <key>CFBundleDisplayName</key><string>Varvis</string>
  <key>CFBundleIdentifier</key><string>dev.varvis.app</string>
  <key>CFBundleExecutable</key><string>varvis</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleLocalizations</key><array><string>en</string><string>zh-Hant</string></array>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key><string>12.3</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>Varvis listens while you talk to it so it can start working right away.</string>
  <key>NSScreenCaptureUsageDescription</key>
  <string>Varvis watches a live feed of your screen so it can operate your computer for you.</string>
  <key>NSSpeechRecognitionUsageDescription</key>
  <string>Varvis turns what you say into text on this Mac, so you can talk to it.</string>
  <key>NSAppleEventsUsageDescription</key>
  <string>Varvis opens apps and links for you and, if you turn it on, reads where buttons are on a web page.</string>
</dict>
</plist>
PLIST

# The permission dialogs, in the languages the app speaks.
mkdir -p "$APP/Contents/Resources/zh-Hant.lproj" "$APP/Contents/Resources/en.lproj"
cat > "$APP/Contents/Resources/zh-Hant.lproj/InfoPlist.strings" <<'STRINGS'
"NSMicrophoneUsageDescription" = "Varvis 需要麥克風，才能聽到你說話並馬上開始做。";
"NSScreenCaptureUsageDescription" = "Varvis 需要看到你的畫面，才能替你操作電腦。";
"NSSpeechRecognitionUsageDescription" = "Varvis 會在這台 Mac 上把你說的話轉成文字。";
"NSAppleEventsUsageDescription" = "Varvis 會替你打開 App 和連結；如果你開啟相關設定，也會讀取網頁上按鈕的位置。";
STRINGS

# Sign with the stable local identity (scripts/make-signing-cert.sh) so macOS
# keeps the permissions across rebuilds; fall back to an ad-hoc signature.
# VARVIS_SIGN_IDENTITY picks another one (an Apple Development certificate).
IDENTITY="${VARVIS_SIGN_IDENTITY:-Varvis Local Signing}"
if security find-identity -p codesigning | grep -qF "$IDENTITY" \
  && codesign --force --deep --sign "$IDENTITY" "$APP" >/dev/null 2>&1; then
  echo "Signed with $IDENTITY"
else
  codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
  echo "Signed ad-hoc (run scripts/make-signing-cert.sh to keep permissions across rebuilds)"
fi
echo "Built $APP"
echo "Install with: cp -R \"$APP\" /Applications/"
