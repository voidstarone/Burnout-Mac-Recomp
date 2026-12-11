# Third-Party Notices & Legal Disclaimer

This project is under the GNU Affero General Public License, version 3 or later ([LICENSE](LICENSE));
the original port by zwaetschge it is based on keeps its MIT notice ([LICENSE-MIT](LICENSE-MIT)).
The components below keep their own licences.

## Game files and binaries (not included)

This repository contains **no** copyrighted files from *Burnout Paradise* or *Burnout Paradise Remastered*
(Criterion Games / Electronic Arts): no game executables, DLLs, bundles, textures, sounds, videos,
shaders, saves, language files, and no code translated from the game.

To build or run the Android application you must supply your own legally owned copy of
**Burnout Paradise: The Ultimate Box** (Steam, `BurnoutParadise.exe` version `1.1.0.0`).

- **Clean-room Lazy JIT APK (`BurnoutParadise-Android-Lazy-*.apk`)**: contains **zero** game code,
  zero lifted functions, zero pre-compiled shaders, and zero game assets. It compiles x86-32 code
  (including runtime AEMS sound-bank code) and HLSL shaders on-device from the user's own PC game
  files, and can therefore be freely distributed as a clean-room release artifact.
- **Static AOT APK (build it yourself)**: everything the AOT build produces from your game copy stays
  on your machine (`work/`, `out/`) and on your device. **Do not upload or redistribute AOT APKs,
  lifted C sources, the dynamic-code pack, the shader cache or converted vehicle files** — they are
  derived from your copy of the game.

The optional Remastered-vehicles tool (`tools/remastered_cars/`) reads a copy of *Burnout Paradise
Remastered* that you own and writes converted files into a local overlay folder. Those files are
derived from the Remastered game data and must not be redistributed either.

The port runs the game's own code starting at its program entry point. It does not decrypt anything,
does not contain any store, license or online-service component, and does not create or fake licenses
or DLC ownership.

---

## Open-source components & attribution

### 1. pcrecomp (static x86 recompiler)
- **Usage:** `tools/static_full_lift.py` drives the upstream lifter (`tools/lift/generate.py`) and the
  generated code uses its `runtime/recomp32` headers. Fetched at build time from
  <https://github.com/sp00nznet/pcrecomp> (commit `ef3f0da6e08a8eb7a3f869273f3df071ca8d7373`) and patched
  with `patches/pcrecomp-*.patch`.
- **License:** MIT.

### 2. DXVK (Direct3D 9 over Vulkan)
- **Usage:** `libdxvk_d3d9.so` (DXVK `v3.1.1`, commit `b1a1c99ab52b687cf950d62c88bc2fa316b41663`,
  patched with `patches/dxvk-android-wsi-and-build.patch`) on Vulkan 1.3+ Android devices and headless
  host capture, plus `libdxvk_d3d9_vk11.so` (DXVK-native `1.9.2b`, Vulkan 1.1+ fallback) for Android
  devices whose driver exposes Vulkan 1.1/1.2.
- **License:** zlib/libpng License.

### 3. Cranelift & iced-x86 (on-device Lazy JIT)
- **Usage:** `jit/` (`libubjit.a`) decodes x86-32 instructions with `iced-x86` and compiles them to
  ARM64 machine code on-device using `cranelift-codegen` / `cranelift-frontend`, caching relocatable
  code on disk (`ubjit-v1-*.bin`).
- **License:** Cranelift: Apache-2.0 with LLVM-exception; iced-x86: MIT.

### 4. vkd3d-shader (on-device HLSL → D3DBC shader compiler)
- **Usage:** `libvkd3d-shader.a` (upstream `vkd3d 1.19`, patched with
  `patches/vkd3d-sm1-post-deref-cast.patch` so all SM3 `vs_3_0`/`ps_3_0` shaders lower cleanly, and
  `patches/vkd3d-ctab-uniform-semantics.patch` so uniforms with a semantic appear in the constant table)
  compiles the game's HLSL shaders on-device in Lazy JIT mode without requiring Wine or `d3dx9_37.dll`.
- **License:** LGPL-2.1-or-later (<https://gitlab.winehq.org/wine/vkd3d>).

### 5. Wine (NLS tables + optional AOT capture host)
- **Usage:** In Lazy JIT mode, only Wine's `c_1252.nls` and `sortdefault.nls` locale tables are
  bundled in `assets/nls/` for Win32 code-page and string-comparison functions. In AOT build mode,
  Wine also runs Microsoft's `d3dx9_37.dll` on the build host.
- **License:** LGPL-2.1-or-later (<https://www.winehq.org/license>).

### 6. Mesa lavapipe (AOT build host only)
- **Usage:** software Vulkan driver for the headless capture run. Debian package `mesa-vulkan-drivers`.
- **License:** MIT.

### 7. MoltenVK (Vulkan on Metal)
- **Usage:** the macOS app loads `libMoltenVK.dylib` (from Homebrew `molten-vk`); the released
  `BurnoutPR.app` and the app from `macos/package-app.sh` carry it in `Contents/Frameworks`.
- **License:** Apache-2.0 (<https://github.com/KhronosGroup/MoltenVK>).

### 8. Build-time tooling (not bundled)
- **Android NDK r27 / SDK build-tools 36** — Apache-2.0 / Android SDK License
- **Zig** (MIT) via the `ziglang` Python package, **Meson** (Apache-2.0), **Ninja** (Apache-2.0)
- **Capstone** (BSD-3-Clause), **pefile** (MIT), **Unicorn Engine** (GPL-2.0, used by the upstream
  lifter's test tooling only; never linked into anything that runs on the device)
- **NumPy** (BSD-3-Clause), **Pillow** (HPND), **texture2ddecoder** (MIT), **etcpak** (BSD-3-Clause) —
  optional, Remastered-vehicles tool only

## Trademarks

*Burnout*, *Burnout Paradise* and *Criterion* are trademarks of Electronic Arts Inc. This project is an
independent, unofficial compatibility and recompilation tool. It is not affiliated with, endorsed or
sponsored by Electronic Arts, Criterion Games, or Valve.
