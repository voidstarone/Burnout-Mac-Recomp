#!/bin/sh
# DXVK v3.1.1 d3d9 for macOS arm64 (MoltenVK): third_party/dxvk-macos/lib/libdxvk_d3d9.dylib
#   ./macos/build-dxvk-macos.sh
# Needs: meson, ninja, glslangValidator, MoltenVK (brew install meson ninja glslang molten-vk).
# third_party/dxvk is cloned and patched on first use (Android WSI patch, then the
# macOS/MoltenVK patch on top of it, plus one for its dxbc-spirv submodule).
# After changing anything that affects generated shaders, delete
# <user dir>/dxvk_cache: DXVK reuses cached shaders from earlier builds.
set -e
cd "$(dirname "$0")/.."
ROOT=$(pwd)
DXVK=$ROOT/third_party/dxvk
if [ ! -d "$DXVK" ]; then
  git clone --depth 1 --branch v3.1.1 --recurse-submodules --shallow-submodules \
      https://github.com/doitsujin/dxvk "$DXVK"
  git -C "$DXVK" apply "$ROOT/patches/dxvk-android-wsi-and-build.patch"
  git -C "$DXVK" apply "$ROOT/patches/dxvk-macos-moltenvk.patch"
  git -C "$DXVK/subprojects/dxbc-spirv" apply "$ROOT/patches/dxvk-dxbc-spirv-macos-shadow-compare.patch"
fi
[ -f "$DXVK/build-macos/build.ninja" ] || meson setup "$DXVK/build-macos" "$DXVK" \
    --native-file "$ROOT/macos/dxvk-native-macos.txt" \
    --prefix "$ROOT/third_party/dxvk-macos" --libdir lib -Dbuildtype=release \
    -Denable_d3d8=false -Denable_d3d10=false -Denable_d3d11=false -Denable_dxgi=false
ninja -C "$DXVK/build-macos" install
