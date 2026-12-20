#!/bin/sh
# Package Lapang.app into dist/Lapang-<version>-<arch>.dmg.
set -e
cd "$(dirname "$0")"
./bundle.sh
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
stage=$(mktemp -d)
cp -R Lapang.app "$stage/"
ln -s /Applications "$stage/Applications"
mkdir -p dist
out="dist/Lapang-$version-$(uname -m).dmg"
hdiutil create -quiet -ov -volname Lapang -srcfolder "$stage" -format UDZO "$out"
rm -rf "$stage"
echo "$out"
