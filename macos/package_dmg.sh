#!/bin/bash
# Builds a universal Release TerraLink.app and packages it into dist/TerraLink.dmg.
set -euo pipefail
cd "$(dirname "$0")"
DERIVED=build/ReleaseData
APP="$DERIVED/Build/Products/Release/TerraLink.app"
OUT=dist
command -v xcodegen >/dev/null && xcodegen generate --quiet
xcodebuild -project TerraLink.xcodeproj -scheme TerraLink -configuration Release \
  -derivedDataPath "$DERIVED" ARCHS="arm64 x86_64" ONLY_ACTIVE_ARCH=NO build | grep -E '(error|warning): |\*\* BUILD' || true
[ -d "$APP" ] || { echo "Release build failed"; exit 1; }

# Sign with an Apple Development certificate when one is available (override with SIGN_ID=...).
# macOS treats ad-hoc signed apps as anonymous, e.g. Notification Centre shows a blank icon for them.
SIGN_ID="${SIGN_ID:-$(security find-identity -v -p codesigning 2>/dev/null | awk -F'"' '/Apple Development/{print $2; exit}')}"
if [ -n "$SIGN_ID" ]; then
  codesign --force --options runtime --timestamp=none \
    --entitlements TerraLink/Resources/TerraLink.entitlements --sign "$SIGN_ID" "$APP"
  echo "Signed: $SIGN_ID"
else
  echo "Signed: ad hoc (no Apple Development certificate found)"
fi
codesign --verify --strict "$APP"
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
mkdir -p "$OUT"
rm -f "$OUT/TerraLink.dmg"
hdiutil create -quiet -volname TerraLink -srcfolder "$STAGE" -fs HFS+ -format ULMO "$OUT/TerraLink.dmg"
echo "App: $(du -sh "$APP" | cut -f1)  ($(lipo -archs "$APP/Contents/MacOS/TerraLink"))"
echo "DMG: $(du -h "$OUT/TerraLink.dmg" | cut -f1)  -> $OUT/TerraLink.dmg"
