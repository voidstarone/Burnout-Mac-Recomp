#!/bin/sh
# DXVK v3.1.1 d3d9 for macOS arm64 (MoltenVK): third_party/dxvk-macos/lib/libdxvk_d3d9.dylib
#   ./macos/build-dxvk-macos.sh
# Needs: meson, ninja, glslangValidator, MoltenVK (brew install meson ninja glslang molten-vk).
# third_party/dxvk is cloned and patched on first use: the shared build patch
# (dxvk-android-wsi-and-build.patch: native build without SDL, exports, logging),
# then the macOS patch (its own WSI driver in src/wsi/macos, MoltenVK fixes),
# the memory keeper patch (never frees device memory during the run; switch
# with PORT_DXVK_KEEP_CHUNKS=0/1/2, see DxvkMemoryKeeper in dxvk_memory.h),
# plus one for the dxbc-spirv submodule. The macOS library contains no Android
# code: the Android WSI sources compile to nothing without DXVK_WSI_ANDROID.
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
  git -C "$DXVK" apply "$ROOT/patches/dxvk-macos-keep-memory.patch"
  git -C "$DXVK/subprojects/dxbc-spirv" apply "$ROOT/patches/dxvk-dxbc-spirv-macos-shadow-compare.patch"
fi
[ -f "$DXVK/build-macos/build.ninja" ] || meson setup "$DXVK/build-macos" "$DXVK" \
    --native-file "$ROOT/macos/dxvk-native-macos.txt" \
    --prefix "$ROOT/third_party/dxvk-macos" --libdir lib -Dbuildtype=release \
    -Denable_d3d8=false -Denable_d3d10=false -Denable_d3d11=false -Denable_dxgi=false
ninja -C "$DXVK/build-macos" install
