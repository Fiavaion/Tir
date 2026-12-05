#!/usr/bin/env bash
# Build, sign and (optionally) notarise Tír.app and dist/Tir-<version>-arm64.dmg.
#   scripts/package-mac.sh            build + sign + DMG (unnotarised)
#   TIR_NOTARY_PROFILE=tir-notary scripts/package-mac.sh   also notarise + staple
# Override the signing identity with TIR_SIGN_IDENTITY.
# The DMG holds Tír.app and the TirBridge Unreal plugin folder (dist/TirBridge), prebuilt for Mac with RunUAT
# BuildPlugin (UE 5.8 at /Users/Shared/Epic Games/UE_5.8, or TIR_UE_ROOT) and its dylib signed like the app, so
# Gatekeeper accepts it after a student copies it into a project. Without Unreal, or with TIR_SOURCE_PLUGIN=1, the
# plugin ships as source (Unreal then compiles it when a C++ project opens with it). Unreal's build tools keep their
# own logs in ~/Library/Logs/Unreal Engine; everything else stays in dist/.
set -euo pipefail
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
cd "$(dirname "$0")/.."

IDENTITY="${TIR_SIGN_IDENTITY:-Developer ID Application: Mark Jones (9RWD38STJV)}"
VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml | head -1)"
[ -n "$VERSION" ] || { echo "cannot read version from Cargo.toml" >&2; exit 1; }
APP="dist/Tír.app"
DMG="dist/Tir-$VERSION-arm64.dmg"
ICON="packaging/macos/Tir.icns"
# CFBundleVersion must only ever go up; the commit count does.
BUILD="$(git rev-list --count HEAD)"

echo "== build (release) =="
cargo build --release -p tir-app -p tir-cli

echo "== assemble $APP =="
rm -rf dist && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/tir-app "$APP/Contents/MacOS/tir-app"
cp target/release/tir "$APP/Contents/MacOS/tir"
cp "$ICON" "$APP/Contents/Resources/Tir.icns"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.fiavaion.tir</string>
  <key>CFBundleName</key><string>Tír</string>
  <key>CFBundleDisplayName</key><string>Tír</string>
  <key>CFBundleExecutable</key><string>tir-app</string>
  <key>CFBundleIconFile</key><string>Tir</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$BUILD</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.graphics-design</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSDocumentsFolderUsageDescription</key><string>Tír saves your projects, scenes and settings in Documents/Tir.</string>
  <key>NSDesktopFolderUsageDescription</key><string>Tír opens and saves the projects and files you choose on your Desktop.</string>
  <key>NSDownloadsFolderUsageDescription</key><string>Tír opens and saves the projects and files you choose in Downloads.</string>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist"

# Hardened runtime with no entitlements: wgpu/Metal needs none, and the
# unsandboxed app may reach localhost Ollama and api.anthropic.com freely.
echo "== codesign =="
codesign --force --options runtime --timestamp --sign "$IDENTITY" "$APP/Contents/MacOS/tir"
codesign --force --options runtime --timestamp --sign "$IDENTITY" "$APP/Contents/MacOS/tir-app"
codesign --force --options runtime --timestamp --sign "$IDENTITY" "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

echo "== Unreal plugin =="
PLUGIN="dist/TirBridge"
UE_ROOT="${TIR_UE_ROOT:-/Users/Shared/Epic Games/UE_5.8}"
UAT="$UE_ROOT/Engine/Build/BatchFiles/RunUAT.sh"
if [ -z "${TIR_SOURCE_PLUGIN:-}" ] && [ -x "$UAT" ]; then
  BUILT="dist/work/TirBridgePkg"
  LOG="dist/work/plugin-build.log"
  mkdir -p dist/work
  echo "building the TirBridge plugin for Mac (log: $LOG)"
  if ! "$UAT" BuildPlugin -Plugin="$PWD/unreal/TirBridge/TirBridge.uplugin" -Package="$PWD/$BUILT" \
      -TargetPlatforms=Mac > "$LOG" 2>&1; then
    grep -i 'error' "$LOG" | head -20
    echo "the TirBridge plugin did not build (log: $LOG); TIR_SOURCE_PLUGIN=1 ships it as source instead" >&2
    exit 1
  fi
  DYLIB="Binaries/Mac/libUnrealEditor-TirBridge.dylib"
  [ -f "$BUILT/$DYLIB" ] || { echo "BuildPlugin made no Mac dylib (log: $LOG)" >&2; exit 1; }
  # Intermediate is a build leftover, not needed to load the plugin.
  rsync -a --exclude Intermediate "$BUILT/" "$PLUGIN/"
  codesign --force --options runtime --timestamp --sign "$IDENTITY" "$PLUGIN/$DYLIB"
  codesign --verify --strict --verbose=2 "$PLUGIN/$DYLIB"
  rm -rf dist/work
  echo "plugin: prebuilt for Mac (Unreal 5.8)"
else
  rsync -a --exclude Binaries --exclude Intermediate unreal/TirBridge/ "$PLUGIN/"
  echo "plugin: SOURCE only (no prebuilt binaries; Unreal 5.8 not found or TIR_SOURCE_PLUGIN given)"
fi

echo "== dmg =="
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cp -R "$APP" "$STAGE/"
cp -R "$PLUGIN" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "Tír" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DMG" >/dev/null
codesign --force --timestamp --sign "$IDENTITY" "$DMG"
codesign --verify --verbose=2 "$DMG"

if [ -n "${TIR_NOTARY_PROFILE:-}" ]; then
  echo "== notarise =="
  xcrun notarytool submit "$DMG" --keychain-profile "$TIR_NOTARY_PROFILE" --wait
  xcrun stapler staple "$DMG"
  xcrun stapler validate "$DMG"
else
  cat <<MSG
== notarisation skipped (TIR_NOTARY_PROFILE not set) ==
One-time setup (needs an app-specific password from appleid.apple.com):
  xcrun notarytool store-credentials tir-notary --apple-id <your Apple ID> --team-id 9RWD38STJV
Then:
  TIR_NOTARY_PROFILE=tir-notary scripts/package-mac.sh
MSG
fi
echo "done: $DMG"
