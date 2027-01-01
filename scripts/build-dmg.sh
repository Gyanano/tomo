#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_PATH=""
BG_SVG="$REPO_ROOT/desktop/dmg/background.svg"
VOLUME_ICON="$REPO_ROOT/desktop/src-tauri/icons/icon.icns"
OUT_DIR="/tmp/tomo-release"
VERSION="$(sed -n 's/^  "version": "\(.*\)",/\1/p' "$(dirname "$0")/../desktop/src-tauri/tauri.conf.json")"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --app)
      APP_PATH="$2"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="$2"
      shift 2
      ;;
    --version)
      VERSION="$2"
      shift 2
      ;;
    *)
      echo "Unknown argument: $1" >&2
      echo "Usage: $0 [--app <Tomo.app>] [--out-dir <dir>] [--version <semver>]" >&2
      exit 1
      ;;
  esac
done

for cmd in rsvg-convert tiffutil hdiutil osascript ditto shasum; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    echo "Missing required tool: $cmd" >&2
    exit 1
  fi
done

# Without an app of its own, it builds one, so that a package never holds an older program.
if [[ -z "$APP_PATH" ]]; then
  APP_PATH="$REPO_ROOT/desktop/src-tauri/target/release/bundle/macos/Tomo.app"
  echo "Building Tomo.app..."
  pnpm --dir "$REPO_ROOT/web" run build
  pnpm --dir "$REPO_ROOT/web" run build:desktop
  pnpm --dir "$REPO_ROOT/desktop" run build:app
fi

if [[ ! -d "$APP_PATH" ]]; then
  echo "App bundle not found: $APP_PATH" >&2
  exit 1
fi
if [[ ! -f "$BG_SVG" ]]; then
  echo "DMG background SVG not found: $BG_SVG" >&2
  exit 1
fi

# Signed for nobody in particular. The linker signs the program alone, and macOS calls an app broken
# whose other files are not covered.
codesign --force --sign - "$APP_PATH"
codesign --verify --deep --strict "$APP_PATH"

VOL_NAME="Tomo $VERSION"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/tomo-dmg-build.XXXXXX")"
STAGE_DIR="$WORK_DIR/stage"
RW_DMG="$WORK_DIR/rw.dmg"
OUT_DMG="$OUT_DIR/Tomo-$VERSION-macos-arm64.dmg"
OUT_ZIP="$OUT_DIR/Tomo-$VERSION-macos-arm64.zip"
MOUNT_DEV=""
MOUNT_DIR=""

cleanup() {
  if [[ -n "$MOUNT_DIR" && -d "$MOUNT_DIR" ]]; then
    hdiutil detach "$MOUNT_DIR" -quiet || hdiutil detach "$MOUNT_DEV" -force -quiet || true
  elif [[ -n "$MOUNT_DEV" ]]; then
    hdiutil detach "$MOUNT_DEV" -force -quiet || true
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

mkdir -p "$OUT_DIR" "$STAGE_DIR/.background"

echo "Rendering Retina DMG background from $BG_SVG..."
rsvg-convert -w 660 -h 400 "$BG_SVG" -o "$WORK_DIR/background.png"
rsvg-convert -w 1320 -h 800 "$BG_SVG" -o "$WORK_DIR/background@2x.png"
tiffutil -cathidpicheck "$WORK_DIR/background.png" "$WORK_DIR/background@2x.png" -out "$STAGE_DIR/.background/background.tiff"

echo "Staging Tomo.app and Applications symlink..."
ditto "$APP_PATH" "$STAGE_DIR/Tomo.app"
ln -s /Applications "$STAGE_DIR/Applications"

echo "Creating temporary read-write DMG..."
hdiutil create \
  -volname "$VOL_NAME" \
  -srcfolder "$STAGE_DIR" \
  -fs HFS+ \
  -format UDRW \
  -ov \
  "$RW_DMG" >/dev/null

if [[ -e "/Volumes/$VOL_NAME" ]]; then
  echo "Volume '/Volumes/$VOL_NAME' is already mounted. Please eject it first so Finder writes .DS_Store to the new DMG." >&2
  exit 1
fi

echo "Mounting temporary DMG to configure Finder layout..."
ATTACH_OUTPUT="$(hdiutil attach -readwrite -noverify -noautoopen "$RW_DMG")"
MOUNT_DEV="$(echo "$ATTACH_OUTPUT" | awk '/\/Volumes\// {print $1; exit}')"
MOUNT_DIR="$(echo "$ATTACH_OUTPUT" | sed -n 's/.*\(\/Volumes\/.*\)$/\1/p' | head -n 1)"

if [[ -z "$MOUNT_DIR" || ! -d "$MOUNT_DIR" ]]; then
  echo "Failed to mount temporary DMG:" >&2
  echo "$ATTACH_OUTPUT" >&2
  exit 1
fi

if [[ -f "$VOLUME_ICON" ]]; then
  cp "$VOLUME_ICON" "$MOUNT_DIR/.VolumeIcon.icns"
  if command -v SetFile >/dev/null 2>&1; then
    SetFile -a C "$MOUNT_DIR" || true
  elif xcrun --find SetFile >/dev/null 2>&1; then
    "$(xcrun --find SetFile)" -a C "$MOUNT_DIR" || true
  fi
fi

# Apply Finder icon view, Retina background, and exact Concept 01 icon positions.
# Bounds: {200, 140, 860, 568} => 660x400 content area + ~28px titlebar.
osascript <<EOF
tell application "Finder"
  tell disk "$VOL_NAME"
    open
    set w to container window
    set current view of w to icon view
    set toolbar visible of w to false
    set statusbar visible of w to false
    try
      set pathbar visible of w to false
    end try
    delay 0.5
    set bounds of w to {200, 140, 860, 568}
    set viewOptions to the icon view options of w
    set arrangement of viewOptions to not arranged
    set icon size of viewOptions to 108
    set text size of viewOptions to 13
    set background color of viewOptions to {3341, 3598, 4369}
    set background picture of viewOptions to file ".background:background.tiff"
    set position of item "Tomo.app" to {185, 188}
    set position of item "Applications" to {475, 188}
    set bounds of w to {200, 140, 860, 568}
    update without registering applications
    delay 1
    set actualBounds to bounds of w
    close w
    return "Finder configured bounds=" & actualBounds
  end tell
end tell
EOF

sync
sleep 1

echo "Detaching temporary DMG..."
hdiutil detach "$MOUNT_DIR" -quiet || hdiutil detach "$MOUNT_DEV" -force -quiet
MOUNT_DIR=""
MOUNT_DEV=""

echo "Compressing final DMG -> $OUT_DMG..."
rm -f "$OUT_DMG" "$OUT_ZIP"
hdiutil convert "$RW_DMG" -format UDZO -imagekey zlib-level=9 -ov -o "$OUT_DMG" >/dev/null

echo "Packaging ZIP -> $OUT_ZIP..."
ditto -c -k --sequesterRsrc --keepParent "$APP_PATH" "$OUT_ZIP"

(
  cd "$OUT_DIR"
  shasum -a 256 "Tomo-$VERSION-macos-arm64.dmg" "Tomo-$VERSION-macos-arm64.zip" > SHA256SUMS.txt
)

echo "Done:"
ls -lh "$OUT_DMG" "$OUT_ZIP" "$OUT_DIR/SHA256SUMS.txt"
cat "$OUT_DIR/SHA256SUMS.txt"
