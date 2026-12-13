# Changelog

## Unreleased
- **RecompLauncher support**: `recomplauncher.json` at the top of the release zip, beside
  `BurnoutPR.app`. RecompLauncher asks for the game folder (and optionally `c_1252.nls`) and opens
  the app's own launcher with them, through `PORT_GAME_FOLDER` and `PORT_NLS`: the game folder is
  used where it is, not moved into the app. `RECOMPLAUNCHER_DATA` is the user folder when set (the
  launcher's graphics are written there too), and RecompLauncher backs up `Save`, `config.ini` and
  `controls.ini`. Big Picture mode opens in full screen; under RecompLauncher the window size and
  full-screen choice are not kept in the user defaults.
- **Licence: AGPL-3.0-or-later**: the project is now under the GNU Affero General Public License,
  version 3 or later (`LICENSE`), including the online server: whoever runs a changed server for
  others must offer its source. The original port by zwaetschge keeps its MIT notice
  (`LICENSE-MIT`); MIT allows its code to be part of an AGPL work.
- **macOS: launcher**: started without options, the game shows a launcher window first with Play
  (one game) and Play Split Screen (the saved group of 2 to 8 players and their online names).
  The game lives in the app (`Contents/Resources/game`); a drop box moves the dropped game folder
  there. Tabs set the online server, intro, window and controller, the split-screen group, and the
  graphics (resolution, aspect ratio, quality preset or custom effects, anti-aliasing, brightness,
  contrast), kept separately for one game and each split-screen player count and written into every
  copy's `config.ini`. Split screen runs
  `macos/splitscreen.sh`, which `make-app.sh` now puts into the app with the local server.
- **Split screen: player names**: `splitscreen.sh --names` and the launcher's name fields name the
  extra players' companion accounts; the server takes `TOKEN=<owner token>-<slot>-<name>` and
  creates or renames the companion (falls back to `<owner>-<slot>` when the name is taken).
- **macOS: `--skip-intro` no longer presses Enter**: it only skips the videos. The automatic Enter
  presses (which also confirmed car choice and entering the world) are now `--auto-enter`, for
  unattended tests.
- **Online: two players link up**: through the public server, two copies' peer links now open
  (the blocker was the server's router forwarding the UDP ports as TCP; docs/ONLINE-SERVER.md says
  how to check). One copy still crashes a few seconds later (docs/ONLINE-PROGRESS.md). Debug aid
  `PORT_WATCH_COMM=1` prints the game's CommUDP link records.
- **DLC cars unlock with the Burnout License**: the 15 paid DLC cars (Legendary, Toy and Boost
  Special cars) are no longer owned from the start. They are awarded when the profile earns the
  Burnout License, and stay: the licence rank is saved with the profile and never goes down, so every
  later start owns them again (`runtime/port_dlc.c`, new hook `dlc-cars-on-licence` at `0x0050BE90`).
  `PORT_DLC_CARS=always` gives them from the start as before, `PORT_DLC_CARS=0` never.
- **macOS: split screen windows**: `--tile <i>/<n>` puts the window borderless on part of the
  screen (halves for 2, quarters for 3 and 4, clear of the camera housing) and offers the game that
  part's size as its desktop resolution; `--mute` plays silence. `macos/splitscreen.sh <2-4>` starts
  one copy per player with its own tile, controller and user folder.
- **macOS: game controllers**: the AppKit host reads controllers through the GameController framework
  and feeds the game's XInput pad (`macos/mac_gamepad.m`). `--pad <n>` picks the n-th connected
  controller (default 1, `off` for none), and controllers are read while the window is in the
  background, so two copies side by side (`--user`, `--pad 1` / `--pad 2`) each drive their own game.
  A copy whose pad disconnects takes the next controller that connects, never one another copy reads.
- **World and cars invisible with on-device compiled shaders (fixed)**: `vkd3d-shader` left every
  uniform declared with a semantic (`float4x4 world : World`) out of the SM1 constant table, so the
  game never set the world matrix and drew all meshes off screen; only UI, particles and skid marks
  showed. New `patches/vkd3d-ctab-uniform-semantics.patch`. On start the D3DX bridge drops cached
  shaders an older vkd3d build made, and the game's own `ShaderCache`, once (stamp
  `port-shader-cache/compiler-revision`).
- **Frame drops while the game saves (fixed)**: the game runs its save thread at
  `THREAD_PRIORITY_IDLE`, but the single-guest-CPU scheduler ignored priorities, so the save thread
  took 4 ms turns alongside the game threads and a save cost about 5–13 fps for several seconds.
  `SetThreadPriority`/`GetThreadPriority` now keep one priority per thread (`guest_thread_api`, no
  longer one process-wide value in `guest_kernel_misc`), and threads below normal priority run only
  when no normal thread is ready, give way to one after 0.5 ms, and get a turn anyway after waiting
  250 ms.
- **macOS: F1–F12 and modifier keys**: the AppKit host now maps the function keys (the pause menu
  pages switch with F1/F2; on Apple keyboards hold fn unless the top row is set to standard function
  keys) and delivers Shift, Control and Option, which macOS reports through `flagsChanged:` rather
  than as key presses.

## 0.2.0 — 2026-12-05
Clean-room on-device **Lazy JIT** release — distributable APK with zero game code or assets.
- **On-device x86-32 Cranelift Lazy JIT (`jit/`, `libubjit.a`)**: translates `BurnoutParadise.exe`
  functions on demand to ARM64 machine code with inline NEON SIMD (`movaps`, `addps`/`mulps`/
  `subps`/`divps`, `shufps`, `pshufd`, `unpcklps`/`unpckhps`), persistent ASLR-safe relocatable disk
  cache (`ubjit-v2-<arch>-<sha16>.bin`), and cooperative single-guest-CPU yielding.
- **Dynamic heap AEMS sound-bank JIT**: automatically compiles relocated runtime audio x86 code in
  guest heap memory with fast sampled byte-fingerprint validation — eliminating the 45-minute PC
  capture run and `code-topup.sh` in Lazy JIT mode.
- **On-device HLSL → D3DBC shader compiler (`vkd3d 1.19` + `patches/vkd3d-sm1-post-deref-cast.patch`)**:
  compiles all 469 Burnout Paradise `vs_3_0`/`ps_3_0` shaders directly on the Android device and
  caches them under `files/user/port-shader-cache` — no Wine or `d3dx9_37.dll` required.
- **Automatic Vulkan 1.1+ DXVK fallback**: probes the physical device Vulkan API version at runtime,
  using DXVK v3.1.1 (`libdxvk_d3d9.so`) on Vulkan 1.3+ devices and automatically falling back to
  DXVK-native 1.9.2b (`libdxvk_d3d9_vk11.so`) on Vulkan 1.1/1.2 devices (verified on Adreno 710 /
  iPlay 60 Mini Turbo).
- **Bilingual EN/DE Android Launcher & Importer** (`LauncherActivity.java`, `GameImporter.java`):
  import PC game folder or ZIP/ZIP64 archive, auto-extract bundled LGPL Wine NLS tables
  (`c_1252.nls`, `sortdefault.nls`), auto-detect `BurnoutParadise.exe` and OEP `0x009AA04B` without
  manual `port.env` setup, and clear JIT/shader caches with live size indicators.
- Static AOT build path (`./build.sh <game folder>`) remains fully intact for maximum FPS.

## 0.1.0 — 2026-11-25
First build-it-yourself release.
- Static recompilation of `BurnoutParadise.exe` (Steam 1.1.0.0): 36,626 functions from `.text`,
  function list in `seeds/`, pcrecomp with the patches in `patches/`.
- Win32 runtime with a fair single-guest-CPU scheduler, Direct3D 9 on DXVK/Vulkan, DirectSound on
  AAudio, the gamepad through the game's own XInput path, offline Winsock.
- Docker build in one command (`./build.sh`): lift, a 45-minute headless capture drive (run-time code
  from the sound bundles, shaders compiled with the game's own `d3dx9_37.dll` under Wine), ARM64 build,
  signed APK with 16 KiB alignment.
- Device scripts: copy the game files and write `port.env`, top up missing shaders
  (`scripts/shader-topup.sh`) and missing run-time code (`scripts/code-topup.sh`).
- Optional converter for the 41 extra vehicles of *Burnout Paradise Remastered* (overlay with a
  "Cop Cars" tab, junkyard pictures and texts).
- Tested on the AYN Odin 3: menus and free roam, 56–60 fps driving (60 Hz mode), 92–105 fps in the
  120 Hz mode.
