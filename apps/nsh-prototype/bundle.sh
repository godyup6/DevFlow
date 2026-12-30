#!/bin/sh
set -eu
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo build --locked --target-dir target -j 4

bundle="target/DevFlow NSH.app"
contents="$bundle/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
cp target/debug/devflow-nsh "$contents/MacOS/devflow-nsh.new"
mv "$contents/MacOS/devflow-nsh.new" "$contents/MacOS/devflow-nsh"
cp ../desktop/src-tauri/icons/icon.icns "$contents/Resources/DevFlow.icns"
cat > "$contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>DevFlow NSH</string>
    <key>CFBundleDisplayName</key><string>DevFlow NSH</string>
    <key>CFBundleExecutable</key><string>devflow-nsh</string>
    <key>CFBundleIdentifier</key><string>local.devflow.nsh.prototype</string>
    <key>CFBundleIconFile</key><string>DevFlow.icns</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST
codesign --force --sign - "$bundle"
codesign --verify --strict "$bundle"
printf '%s\n' "$PWD/$bundle"
