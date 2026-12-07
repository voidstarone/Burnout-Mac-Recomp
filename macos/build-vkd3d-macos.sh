#!/bin/sh
# vkd3d 1.19 libvkd3d-shader (static) for macOS arm64: the HLSL -> D3D bytecode
# compiler behind D3DXCompileShader (runtime/d3dx_thunk.cpp, PORT_VKD3D_SHADER).
#   ./macos/build-vkd3d-macos.sh
# Result: third_party/vkd3d/build-macos/.libs/libvkd3d-shader.a
# Needs: brew install bison mingw-w64 spirv-headers vulkan-headers  (mingw-w64 for widl)
set -e
cd "$(dirname "$0")/.."
ROOT=$(pwd)
SRC=$ROOT/third_party/vkd3d
PATH="$(brew --prefix bison)/bin:$PATH"; export PATH
BREW=$(brew --prefix)
if [ ! -d "$SRC" ]; then
  mkdir -p "$SRC"
  curl -sSL https://dl.winehq.org/vkd3d/source/vkd3d-1.19.tar.xz | tar -xJ -C "$SRC" --strip-components=1
  git -C "$SRC" apply --recount --whitespace=nowarn "$ROOT/patches/vkd3d-sm1-post-deref-cast.patch"
  git -C "$SRC" apply --recount --whitespace=nowarn "$ROOT/patches/vkd3d-ctab-uniform-semantics.patch"
fi
mkdir -p "$SRC/build-macos"
cd "$SRC/build-macos"
[ -f Makefile ] || ../configure --disable-shared --enable-static --disable-tests --disable-demos \
    --disable-doxygen-doc --with-pic WIDL=x86_64-w64-mingw32-widl \
    CPPFLAGS="-I$BREW/include" LDFLAGS="-L$BREW/lib" CFLAGS="-O2 -w"
make -j"$(sysctl -n hw.ncpu)" include/private/vkd3d_version.h
make -j"$(sysctl -n hw.ncpu)" libvkd3d-shader.la
