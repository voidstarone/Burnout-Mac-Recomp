#!/bin/sh
# Release build: BurnoutPR.app without game files, with MoltenVK and the
# split-screen server inside, zipped for a GitHub release.
#   ./macos/release-app.sh [--moltenvk DYLIB]
# Result: out/release/BurnoutPR-macos-arm64.zip (and the app next to it):
# BurnoutPR.app and recomplauncher.json at the top, the layout RecompLauncher
# installs from.
# First: ./macos/build-dxvk-macos.sh and ./macos/build-vkd3d-macos.sh.
#
# Builds the committed HEAD, not the working tree: a clean worktree in
# out/release/src (third_party/ linked in from this tree), where the JIT, the
# server and the host built from scratch in out/release, so uncommitted edits
# never reach a release and the everyday builds in jit/target, server/target
# and out/macos are untouched.
# Rust writes source paths into the binaries (panic locations); they are
# remapped so the release does not carry this machine's home folder, and the
# script fails if the finished app still contains it.
# The release holds no game files and no NLS tables: never add either.
set -e
cd "$(dirname "$0")/.."
ROOT=$(pwd)
MVK=/opt/homebrew/lib/libMoltenVK.dylib
usage() { echo "usage: $0 [--moltenvk DYLIB]" >&2; exit 2; }
while [ $# -gt 0 ]; do
    [ $# -ge 2 ] || usage
    case "$1" in
        --moltenvk) MVK=$2 ;;
        *) usage ;;
    esac
    shift 2
done
[ -f "$MVK" ] || { echo "no MoltenVK at $MVK (brew install molten-vk, or pass --moltenvk)" >&2; exit 1; }

REL=$ROOT/out/release
SRC=$REL/src
BUILD=$REL/macos
APP=$BUILD/BurnoutPR.app
ZIP=$REL/BurnoutPR-macos-arm64.zip
CARGO_HOME_DIR=${CARGO_HOME:-$HOME/.cargo}
mkdir -p "$BUILD"

[ -d "$ROOT/third_party/dxvk-macos" ] && [ -d "$ROOT/third_party/vkd3d" ] ||
    { echo "no third_party/dxvk-macos or third_party/vkd3d: run the DXVK and vkd3d build scripts" >&2; exit 1; }
git worktree remove --force "$SRC" 2>/dev/null || rm -rf "$SRC"
git worktree prune
git worktree add --detach "$SRC" HEAD
ln -s "$ROOT/third_party" "$SRC/third_party"
echo "== building $(git -C "$SRC" log -1 --format='%h %s')"
cd "$SRC"

# rustc uses the last --remap-path-prefix that matches, so the most specific
# prefixes come last.
RUSTFLAGS="--remap-path-prefix=$HOME=/home --remap-path-prefix=$CARGO_HOME_DIR=/cargo --remap-path-prefix=$SRC=/src"
export RUSTFLAGS

echo "== JIT"
(cd jit && CARGO_TARGET_DIR=$SRC/target-jit cargo build --release --target aarch64-apple-darwin)
echo "== server"
(cd server && CARGO_TARGET_DIR=$SRC/target-server cargo build --release)
echo "== host"
sh macos/build-macos.sh "$SRC/third_party/dxvk/include" \
    "$SRC/target-jit/aarch64-apple-darwin/release/libubjit.a" "$BUILD"
echo "== app"
rm -rf "$APP"
sh macos/make-app.sh --out "$BUILD" --moltenvk "$MVK" \
    --server "$SRC/target-server/release/paradise-server"

# Nothing of the game and nothing that names this machine's user.
for path in "$APP/Contents/Resources/game" "$APP/Contents/Resources/nls"; do
    [ ! -e "$path" ] || { echo "release check: $path must not be in a release" >&2; exit 1; }
done
LEAKS=$(grep -rl -a -F -e "$HOME" -e "/Users/$(id -un)" "$APP" || true)
[ -z "$LEAKS" ] || { echo "release check: these files contain $HOME:" >&2; echo "$LEAKS" >&2; exit 1; }

# The zip's top: the app and, beside it, the committed recomplauncher.json.
STAGE=$REL/stage
rm -rf "$STAGE" "$ZIP"
mkdir "$STAGE"
ditto "$APP" "$STAGE/BurnoutPR.app"
cp "$SRC/recomplauncher.json" "$STAGE/"
ditto -c -k "$STAGE" "$ZIP"
rm -rf "$STAGE"
cd "$ROOT"
git worktree remove --force "$SRC"
echo "BUILT $ZIP"
shasum -a 256 "$ZIP"
