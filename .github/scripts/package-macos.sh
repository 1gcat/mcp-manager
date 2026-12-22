#!/usr/bin/env bash
set -euo pipefail

if [[ "$#" -ne 6 ]]; then
  echo "Usage: $0 <binary-path> <version> <base-version> <tag> <target> <out-dir>" >&2
  exit 1
fi

BINARY_PATH="$1"
VERSION="$2"
BASE_VERSION="$3"
TAG="$4"
TARGET="$5"
OUT_DIR="$6"

if [[ ! -f "$BINARY_PATH" ]]; then
  echo "Error: binary not found at '$BINARY_PATH'" >&2
  exit 1
fi

APP_NAME="MCP Manager"
BUNDLE_ID="io.mcpmanager.app"
ICON_SRC="crates/mcp-app/assets/icon.png"
DMG_NAME="mcp-manager-${TAG}-${TARGET}.dmg"

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

DMG_STAGE="${WORK_DIR}/dmg-root"
APP_BUNDLE="${DMG_STAGE}/${APP_NAME}.app"
ICONSET_DIR="${WORK_DIR}/AppIcon.iconset"

mkdir -p \
  "${APP_BUNDLE}/Contents/MacOS" \
  "${APP_BUNDLE}/Contents/Resources" \
  "$ICONSET_DIR" \
  "$OUT_DIR"

# 1. Install executable into the bundle.
install -m 0755 "$BINARY_PATH" "${APP_BUNDLE}/Contents/MacOS/mcp-manager"

# 2. Generate AppIcon.icns from icon.png using macOS built-in sips + iconutil.
sips -z 16   16   "$ICON_SRC" --out "${ICONSET_DIR}/icon_16x16.png"      >/dev/null
sips -z 32   32   "$ICON_SRC" --out "${ICONSET_DIR}/icon_16x16@2x.png"   >/dev/null
sips -z 32   32   "$ICON_SRC" --out "${ICONSET_DIR}/icon_32x32.png"      >/dev/null
sips -z 64   64   "$ICON_SRC" --out "${ICONSET_DIR}/icon_32x32@2x.png"   >/dev/null
sips -z 128  128  "$ICON_SRC" --out "${ICONSET_DIR}/icon_128x128.png"    >/dev/null
sips -z 256  256  "$ICON_SRC" --out "${ICONSET_DIR}/icon_128x128@2x.png" >/dev/null
sips -z 256  256  "$ICON_SRC" --out "${ICONSET_DIR}/icon_256x256.png"    >/dev/null
sips -z 512  512  "$ICON_SRC" --out "${ICONSET_DIR}/icon_256x256@2x.png" >/dev/null
sips -z 512  512  "$ICON_SRC" --out "${ICONSET_DIR}/icon_512x512.png"    >/dev/null
sips -z 1024 1024 "$ICON_SRC" --out "${ICONSET_DIR}/icon_512x512@2x.png" >/dev/null
iconutil -c icns "$ICONSET_DIR" -o "${APP_BUNDLE}/Contents/Resources/AppIcon.icns"

# 3. Write Info.plist.
cat > "${APP_BUNDLE}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleExecutable</key>
  <string>mcp-manager</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${BASE_VERSION}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
</dict>
</plist>
EOF

# 4. Ad-hoc sign the app bundle (required for Apple Silicon execution).
codesign --force --deep --sign - "$APP_BUNDLE"
codesign --verify --deep --strict "$APP_BUNDLE"

# 5. Stage drag-to-Applications DMG layout alongside docs & license.
ln -s /Applications "${DMG_STAGE}/Applications"
cp README.md README.zh-CN.md LICENSE "${DMG_STAGE}/"

# 6. Build compressed read-only DMG (retry to avoid intermittent macOS runner Spotlight locks).
DMG_PATH="${OUT_DIR}/${DMG_NAME}"
rm -f "$DMG_PATH"

MAX_ATTEMPTS=5
for attempt in $(seq 1 "$MAX_ATTEMPTS"); do
  if hdiutil create \
    -volname "${APP_NAME} ${VERSION}" \
    -srcfolder "$DMG_STAGE" \
    -ov \
    -format UDZO \
    "$DMG_PATH"; then
    break
  fi
  if [[ "$attempt" -eq "$MAX_ATTEMPTS" ]]; then
    echo "Error: hdiutil create failed after ${MAX_ATTEMPTS} attempts" >&2
    exit 1
  fi
  echo "hdiutil create failed (attempt ${attempt}/${MAX_ATTEMPTS}); retrying in 5s..." >&2
  sleep 5
done

hdiutil verify "$DMG_PATH"
echo "Created macOS disk image: ${DMG_PATH}"
