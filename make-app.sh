#!/bin/sh
# Builds the release binary and wraps it in FolderSize.app, which Finder opens with a
# double-click. A bare Mach-O executable cannot be launched that way: Finder hands it to
# Terminal instead, because only a bundle carries the Info.plist macOS needs.
set -eu

cd "$(dirname "$0")"

APP_NAME="FolderSize"
BIN_NAME="foldersize"
BUNDLE_ID="com.kylebyun.foldersize"
APP="dist/$APP_NAME.app"

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
VERSION=${VERSION:-0.0.0}
BUILD=$(printf '%s' "$VERSION" | tr -cd '0-9')
BUILD=${BUILD:-1}

if [ "${1:-}" = "--no-build" ]; then
    :
else
    cargo build --release
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "target/release/$BIN_NAME" "$APP/Contents/MacOS/$BIN_NAME"

# Regenerate with `python3 assets/make-icon.py` after editing the artwork.
if [ -f "assets/$APP_NAME.icns" ]; then
    cp "assets/$APP_NAME.icns" "$APP/Contents/Resources/$APP_NAME.icns"
else
    echo "warning: assets/$APP_NAME.icns is missing, the bundle gets the default icon" >&2
fi

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleExecutable</key>
	<string>$BIN_NAME</string>
	<key>CFBundleIconFile</key>
	<string>$APP_NAME</string>
	<key>CFBundleIdentifier</key>
	<string>$BUNDLE_ID</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>$APP_NAME</string>
	<key>CFBundleDisplayName</key>
	<string>$APP_NAME</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$VERSION</string>
	<key>CFBundleVersion</key>
	<string>$BUILD</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.utilities</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
PLIST

printf 'APPL????' > "$APP/Contents/PkgInfo"

plutil -lint "$APP/Contents/Info.plist" > /dev/null

# Apple Silicon refuses to start unsigned code, so sign ad-hoc. Intel builds are fine
# either way, and the signature is regenerated on every run.
if command -v codesign > /dev/null 2>&1; then
    codesign --force --sign - "$APP" || echo "warning: ad-hoc signing failed" >&2
fi

# Rebuilding at the same path leaves LaunchServices holding the previous record, which
# is why a fresh icon can still show up as the old one in the Dock. Touch the bundle and
# re-register it so the next launch reads the new Info.plist.
touch "$APP"
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [ -x "$LSREGISTER" ]; then
    "$LSREGISTER" -f "$APP" > /dev/null 2>&1 || true
fi

echo "Built $APP"
echo "Launch it with: open $APP"
