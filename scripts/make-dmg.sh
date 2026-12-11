#!/usr/bin/env bash
# Builds dist/MaxSweep-<version>.dmg with the dark installer window.
# Usage: scripts/make-dmg.sh   (runs build-app.sh first)
set -euo pipefail
cd "$(dirname "$0")/.."

scripts/build-app.sh
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
DMG="dist/MaxSweep-$VERSION.dmg"

echo "▸ Background (1x + 2x)…"
python3 scripts/make-dmg-background.py assets/dmg-background
tiffutil -cathidpicheck assets/dmg-background.png assets/dmg-background@2x.png -out assets/dmg-background.tiff
if [ ! -x .venv-tools/bin/dmgbuild ]; then
  python3 -m venv .venv-tools
  .venv-tools/bin/pip install -q dmgbuild
fi

echo "▸ Disk image…"
rm -f "$DMG"
.venv-tools/bin/dmgbuild -s scripts/dmg-settings.py -D app=dist/MaxSweep.app "MaxSweep" "$DMG"
codesign --force --sign - "$DMG"
echo "✓ $DMG ($(du -h "$DMG" | cut -f1))"
