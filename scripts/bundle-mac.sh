#!/bin/sh
# Builds target/Sumi.app, and a zip of it with its checksum for a release.
set -eu
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=target/Sumi.app
cargo build --release --locked

# The disk may ignore case, and then an older sumi.app would keep its name.
rm -rf "$app" target/sumi.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/sumi "$app/Contents/MacOS/Sumi"
cp assets/sumi.icns "$app/Contents/Resources/sumi.icns"
cp LICENSE "$app/Contents/Resources/LICENSE.txt"
python3 scripts/third-party-licenses.py "$(uname -m | sed s/arm64/aarch64/)-apple-darwin" \
    "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>io.github.guan.sumi</string>
    <key>CFBundleName</key><string>Sumi</string>
    <key>CFBundleDisplayName</key><string>Sumi</string>
    <key>CFBundleExecutable</key><string>Sumi</string>
    <key>CFBundleIconFile</key><string>sumi</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleLocalizations</key><array><string>en</string><string>ja</string></array>
    <key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

# Ad-hoc signature: enough to run on this Mac, but not notarized by Apple.
codesign --force --sign - "$app"
codesign --verify --strict "$app"

zip="target/Sumi-$version-macos-$(uname -m).zip"
rm -f "$zip"
ditto -c -k --keepParent "$app" "$zip"
# Sumi checks a download against this before installing it as an update.
shasum -a 256 "$zip" | cut -d ' ' -f 1 > "$zip.sha256"
echo "$app"
echo "$zip"
