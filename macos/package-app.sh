#!/bin/sh
# Self-contained app: the macOS build plus the game files, the NLS tables and
# MoltenVK, so it runs on a Mac with nothing else installed.
#   ./package-app.sh --game DIR [--nls DIR] [--moltenvk DYLIB] [--out APP]
# --game      folder with BurnoutParadise.exe (your own copy of the game)
# --nls       folder with c_1252.nls and sortdefault.nls; default: the first
#             Wine/CrossOver install that has both
# --moltenvk  default /opt/homebrew/lib/libMoltenVK.dylib (brew install molten-vk)
# --out       default out/macos/Burnout Paradise.app
# First: ./macos/build-macos.sh (make-app.sh's checks say what is missing).
# The game files are copied with APFS clones where the volume allows, so on
# the same disk the bundle takes almost no extra space.
# LEGAL: the result holds EA's copyrighted game files. Build it only from a
# copy you bought, use it only on your own Macs, and never send, upload or
# share it. See "Legal" in README.md.
set -e
cd "$(dirname "$0")/.."
ROOT=$(pwd)
GAME= NLS= MVK=/opt/homebrew/lib/libMoltenVK.dylib
APP="$ROOT/out/macos/Burnout Paradise.app"
usage() { echo "usage: $0 --game DIR [--nls DIR] [--moltenvk DYLIB] [--out APP]" >&2; exit 2; }
while [ $# -gt 0 ]; do
    [ $# -ge 2 ] || usage
    case "$1" in
        --game) GAME=$2 ;;
        --nls) NLS=$2 ;;
        --moltenvk) MVK=$2 ;;
        --out) APP=$2 ;;
        *) usage ;;
    esac
    shift 2
done
[ -n "$GAME" ] || usage
[ -f "$GAME/BurnoutParadise.exe" ] || [ -f "$GAME/BurnoutPR.exe" ] ||
    { echo "no BurnoutParadise.exe in $GAME" >&2; exit 1; }
[ -f "$MVK" ] || { echo "no MoltenVK at $MVK (brew install molten-vk, or pass --moltenvk)" >&2; exit 1; }

# Same search order as find_nls in macos/mac_host.m.
if [ -z "$NLS" ]; then
    for d in \
        "/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/share/wine/nls" \
        "/Applications/Wine Stable.app/Contents/Resources/wine/share/wine/nls" \
        "/Applications/Wine Devel.app/Contents/Resources/wine/share/wine/nls" \
        "/Applications/Wine Staging.app/Contents/Resources/wine/share/wine/nls" \
        /opt/homebrew/share/wine/nls /usr/local/share/wine/nls; do
        if [ -f "$d/c_1252.nls" ] && [ -f "$d/sortdefault.nls" ]; then NLS=$d; break; fi
    done
    [ -n "$NLS" ] || { echo "no c_1252.nls + sortdefault.nls found: pass --nls DIR" >&2; exit 1; }
fi

# Base bundle (executable, DXVK, Info.plist, NLS), then move it into place.
sh macos/make-app.sh --nls "$NLS"
rm -rf "$APP"
mkdir -p "$(dirname "$APP")"
mv "$ROOT/out/macos/BurnoutPR.app" "$APP"
C="$APP/Contents"

echo "copying game files from $GAME"
# -c: APFS clone; falls back to a plain copy on other file systems.
cp -Rc "$GAME/" "$C/Resources/game" 2>/dev/null || {
    rm -rf "$C/Resources/game"; cp -R "$GAME/" "$C/Resources/game"; }
# DirectX redistributable installers: Windows-only, never read by the game.
rm -rf "$C/Resources/game/DirectX"

# MoltenVK: mac_host.m loads Contents/Frameworks/libMoltenVK.dylib by path.
mkdir -p "$C/Frameworks"
cp "$(realpath "$MVK")" "$C/Frameworks/libMoltenVK.dylib"
chmod u+w "$C/Frameworks/libMoltenVK.dylib"
install_name_tool -id @rpath/libMoltenVK.dylib "$C/Frameworks/libMoltenVK.dylib" 2>/dev/null

# App icon from the game's own icon; the app works without one.
if sips -s format icns "$GAME/Burnout.ico" --out "$C/Resources/AppIcon.icns" >/dev/null 2>&1; then
    /usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string AppIcon" "$C/Info.plist"
fi

# Re-sign: the copies above changed what make-app.sh signed.
codesign --force --sign - "$C/Frameworks/libMoltenVK.dylib"
codesign --force --sign - "$C/MacOS/libdxvk_d3d9.dylib"
codesign --force --sign - "$APP"
echo "BUILT $APP ($(du -sh "$APP" | cut -f1) apparent size)"
echo "This app contains EA's copyrighted game files. Play it on your own Macs;"
echo "do not share, upload or sell it. See \"Legal\" in README.md."
