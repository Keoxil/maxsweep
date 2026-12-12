#!/usr/bin/env bash
# Builds dist/MaxSweep.app: release binary, app icon, Info.plist, ad-hoc signature.
# Usage: scripts/build-app.sh
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)   # e.g. 2026.12.0-beta.1
SHORT=${VERSION%%-*}                                          # 2026.12.0 (macOS wants numbers)
BUILD=$(echo "$VERSION" | sed -n 's/.*[.-]\([0-9][0-9]*\)$/\1/p'); BUILD=${BUILD:-1}
APP=dist/MaxSweep.app
BUNDLE_ID=app.maxsweep.MaxSweep

echo "▸ Building MaxSweep $VERSION (release)…"
cargo build --release -p maxsweep

echo "▸ App icon…"
[ -f assets/icon-1024.png ] || swift scripts/make-icon.swift assets/icon-1024.png
ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon-1024.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/icon-1024.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done

echo "▸ Bundle…"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/maxsweep "$APP/Contents/MacOS/MaxSweep"
# Layered icon (assets/AppIcon.icon) so macOS 26+ draws it properly in the
# Clear / Tinted icon styles; plain .icns from the PNG if actool isn't there.
if xcrun --find actool >/dev/null 2>&1; then
  [ -f assets/AppIcon.icon/Assets/grid.png ] || swift scripts/make-icon.swift assets/AppIcon.icon/Assets/grid.png layer
  xcrun actool assets/AppIcon.icon --compile "$APP/Contents/Resources" --app-icon AppIcon \
    --platform macosx --minimum-deployment-target 13.0 \
    --output-partial-info-plist "$(dirname "$ICONSET")/partial.plist" >/dev/null
else
  iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
fi

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>                 <string>MaxSweep</string>
  <key>CFBundleDisplayName</key>          <string>MaxSweep</string>
  <key>CFBundleIdentifier</key>           <string>$BUNDLE_ID</string>
  <key>CFBundleExecutable</key>           <string>MaxSweep</string>
  <key>CFBundleIconFile</key>             <string>AppIcon</string>
  <key>CFBundleIconName</key>             <string>AppIcon</string>
  <key>CFBundlePackageType</key>          <string>APPL</string>
  <key>CFBundleShortVersionString</key>   <string>$SHORT</string>
  <key>CFBundleVersion</key>              <string>$BUILD</string>
  <key>LSMinimumSystemVersion</key>       <string>13.0</string>
  <key>LSApplicationCategoryType</key>    <string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key>      <true/>
  <key>NSHumanReadableCopyright</key>     <string>MaxSweep — fast native disk cleaner</string>
</dict>
</plist>
PLIST

# Sign every build with the SAME local certificate. macOS ties permissions (Full Disk
# Access, App Management, Automation) to the signature: with ad-hoc signing every build
# looked like a new app and lost them. The certificate lives in its own keychain file
# in .signing/ (not in git, not in your login keychain) and is created once.
# A Developer ID certificate + notarization would be the definitive fix.
SIGN_DIR=.signing
KC="$PWD/$SIGN_DIR/maxsweep-signing.keychain-db"
IDENTITY="MaxSweep Local Signing"
if [ ! -f "$KC" ]; then
  echo "▸ Creating the local signing certificate (once)…"
  mkdir -p "$SIGN_DIR"; chmod 700 "$SIGN_DIR"
  openssl rand -hex 24 > "$SIGN_DIR/keychain-password"; chmod 600 "$SIGN_DIR/keychain-password"
  TMP=$(mktemp -d)
  openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=$IDENTITY" \
    -keyout "$TMP/key.pem" -out "$TMP/cert.pem" \
    -addext "basicConstraints=critical,CA:false" \
    -addext "keyUsage=critical,digitalSignature" \
    -addext "extendedKeyUsage=critical,codeSigning" 2>/dev/null
  P12PW=$(openssl rand -hex 12)
  openssl pkcs12 -export -inkey "$TMP/key.pem" -in "$TMP/cert.pem" -out "$TMP/id.p12" -passout "pass:$P12PW"
  security create-keychain -p "$(cat "$SIGN_DIR/keychain-password")" "$KC"
  security set-keychain-settings "$KC"   # no auto-lock
  security import "$TMP/id.p12" -k "$KC" -P "$P12PW" -T /usr/bin/codesign >/dev/null
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$(cat "$SIGN_DIR/keychain-password")" "$KC" >/dev/null
  rm -rf "$TMP"
fi
security unlock-keychain -p "$(cat "$SIGN_DIR/keychain-password")" "$KC"

echo "▸ Signing with '$IDENTITY'…"
codesign --force --deep --keychain "$KC" --sign "$IDENTITY" "$APP"
codesign --verify --verbose=1 "$APP"
codesign -d -r- "$APP" 2>&1 | grep designated

echo "✓ $APP ($(du -sh "$APP" | cut -f1))"
