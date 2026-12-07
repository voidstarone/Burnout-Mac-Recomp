#!/bin/sh
# macOS (arm64) build of the lazy-JIT image + AppKit host.
#   ./build-macos.sh [--dxvk-include DIR] [--jit-lib LIB] [--out DIR] [--jobs N]
# Result: out/macos/burnout-mac (+ libdxvk_d3d9.dylib next to it)
# First: cargo build --release --target aarch64-apple-darwin (in jit/) and
#        ./macos/build-dxvk-macos.sh
# Run:   out/macos/burnout-mac --game "<folder with BurnoutParadise.exe>"
set -e
cd "$(dirname "$0")/.."
ROOT=$(pwd)
DX=${1:-$ROOT/third_party/dxvk/include}
JIT=${2:-$ROOT/jit/target/aarch64-apple-darwin/release/libubjit.a}
OUT=${3:-$ROOT/out/macos}
JOBS=${4:-$(sysctl -n hw.ncpu)}
exec python3 macos/build-macos-lib.py --dxvk-include "$DX" --jit-lib "$JIT" --out "$OUT" -j "$JOBS"
