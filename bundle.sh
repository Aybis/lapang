#!/bin/sh
# Build Lapang.app in this folder.
set -e
cd "$(dirname "$0")"
# Keep the builder's folder names out of the binary.
# The encoded form splits on a unit separator, so folders with spaces survive.
export CARGO_ENCODED_RUSTFLAGS="$(printf -- '--remap-path-prefix=%s=~\037--remap-path-prefix=%s=.' "$HOME" "$PWD")"
cargo build --release
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
mkdir -p Lapang.app/Contents/MacOS
cp target/release/lapang Lapang.app/Contents/MacOS/lapang
cat > Lapang.app/Contents/Info.plist <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Lapang</string>
<key>CFBundleIdentifier</key><string>local.lapang</string>
<key>CFBundleExecutable</key><string>lapang</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSDesktopFolderUsageDescription</key><string>Lapang menghitung ukuran file di Desktop.</string>
<key>NSDocumentsFolderUsageDescription</key><string>Lapang menghitung ukuran file di Documents.</string>
<key>NSDownloadsFolderUsageDescription</key><string>Lapang menghitung ukuran file di Downloads.</string>
<key>NSRemovableVolumesUsageDescription</key><string>Lapang menghitung ukuran file di disk eksternal.</string>
<key>NSNetworkVolumesUsageDescription</key><string>Lapang menghitung ukuran file di disk jaringan.</string>
</dict></plist>
PLIST
# Ad-hoc signing changes on every code change, and macOS then forgets granted permissions.
# Set LAPANG_SIGN_ID to a code-signing certificate name to keep them across rebuilds.
codesign --force --sign "${LAPANG_SIGN_ID:--}" Lapang.app
