#!/bin/sh
# Wrap the macOS build in an app bundle: out/macos/BurnoutPR.app
#   ./make-app.sh [--nls DIR]
# --nls DIR copies c_1252.nls and sortdefault.nls from DIR into the bundle;
# without it the app looks for them at run time (see find_nls in mac_host.m).
# First: ./macos/build-macos.sh
# The bundle holds no game files: on first start it asks for the game folder.
# MoltenVK is not bundled (brew install molten-vk).
set -e
cd "$(dirname "$0")/.."
OUT=$(pwd)/out/macos
NLS=
while [ $# -gt 0 ]; do
    case "$1" in
        --nls) NLS=$2; shift 2 ;;
        *) echo "usage: $0 [--nls DIR]" >&2; exit 2 ;;
    esac
done
[ -x "$OUT/burnout-mac" ] || { echo "no $OUT/burnout-mac: run macos/build-macos.sh" >&2; exit 1; }
[ -f "$OUT/libdxvk_d3d9.dylib" ] || { echo "no $OUT/libdxvk_d3d9.dylib: run macos/build-dxvk-macos.sh" >&2; exit 1; }

APP=$OUT/BurnoutPR.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$OUT/burnout-mac" "$OUT/libdxvk_d3d9.dylib" "$APP/Contents/MacOS/"
cp macos/Info.plist "$APP/Contents/Info.plist"
if [ -n "$NLS" ]; then
    mkdir "$APP/Contents/Resources/nls"
    cp "$NLS/c_1252.nls" "$NLS/sortdefault.nls" "$APP/Contents/Resources/nls/"
fi
# Ad-hoc signature: arm64 macOS does not run unsigned code.
codesign --force --sign - "$APP/Contents/MacOS/libdxvk_d3d9.dylib"
codesign --force --sign - "$APP"
echo "BUILT $APP"
