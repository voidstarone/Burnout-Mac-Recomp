#!/bin/sh
# Wrap the macOS build in an app bundle: out/macos/BurnoutPR.app
#   ./make-app.sh [--nls DIR]
# --nls DIR copies c_1252.nls and sortdefault.nls from DIR into the bundle;
# without it the app looks for them at run time (see find_nls in mac_host.m).
# First: ./macos/build-macos.sh
# The bundle holds no game files: the launcher shown at start asks for the
# game folder.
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
# The launcher moves the player's game into Contents/Resources/game: keep it
# across rebuilds (it was moved, not copied, so it may be the only copy).
KEEP=$OUT/.BurnoutPR-game
if [ -d "$APP/Contents/Resources/game" ]; then
    [ ! -e "$KEEP" ] || { echo "$KEEP is in the way: move it back into $APP/Contents/Resources/game or away" >&2; exit 1; }
    mv "$APP/Contents/Resources/game" "$KEEP"
fi
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [ -d "$KEEP" ]; then
    mv "$KEEP" "$APP/Contents/Resources/game"
    echo "kept the game in $APP/Contents/Resources/game"
fi
cp "$OUT/burnout-mac" "$OUT/libdxvk_d3d9.dylib" "$APP/Contents/MacOS/"
cp macos/Info.plist "$APP/Contents/Info.plist"
# Split screen from the launcher: the script, and the local server when it
# has been built (cd server && cargo build --release).
cp macos/splitscreen.sh "$APP/Contents/Resources/splitscreen.sh"
# The licences travel with the program (AGPL-3.0-or-later; MIT for the
# original port; third-party notices).
cp LICENSE LICENSE-MIT THIRD_PARTY_NOTICES.md "$APP/Contents/Resources/"
SERVER=server/target/release/paradise-server
if [ -x "$SERVER" ]; then
    cp "$SERVER" "$APP/Contents/MacOS/paradise-server"
    codesign --force --sign - "$APP/Contents/MacOS/paradise-server"
else
    echo "note: no $SERVER; split screen in this app can use a remote server only"
fi
if [ -n "$NLS" ]; then
    mkdir "$APP/Contents/Resources/nls"
    cp "$NLS/c_1252.nls" "$NLS/sortdefault.nls" "$APP/Contents/Resources/nls/"
fi
# Ad-hoc signature: arm64 macOS does not run unsigned code.
codesign --force --sign - "$APP/Contents/MacOS/libdxvk_d3d9.dylib"
codesign --force --sign - "$APP"
echo "BUILT $APP"
