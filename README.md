# Burnout Paradise: The Ultimate Box – macOS port

<a href="https://recomplauncher.com"><picture><source media="(prefers-color-scheme: dark)" srcset="https://recomplauncher.com/assets/press/launcher/badge-light.svg"><img alt="Get it on RecompLauncher" src="https://recomplauncher.com/assets/press/launcher/badge-dark.svg" height="48"></picture></a>

The PC version of **Burnout Paradise: The Ultimate Box** as a native macOS app for Apple Silicon
(arm64). The game's x86-32 code is translated on the fly by a clean-room Cranelift JIT (`jit/`), a
Windows runtime written for this project replaces kernel32/user32/Winsock/DirectInput/XInput,
Direct3D 9 runs on Metal through DXVK and MoltenVK, shaders are compiled from HLSL with
`vkd3d-shader`, and sound goes through CoreAudio. No emulator, no Wine, no Rosetta.

This repository is a fork of the [Android port](https://github.com/zwaetschge/burnout-paradise-android);
the Android build path is still here (see [Android](#android)). You need **your own** Steam copy of
*Burnout Paradise: The Ultimate Box*. Nothing you build here contains game code or game files: the
app reads them from your game folder at run time.

Burnout Paradise is © Electronic Arts / Criterion Games; this project is not affiliated with or
endorsed by them.

## Status

Playable, experimental. Works on an Apple Silicon Mac: title screen, menus, saves, free roam through
Paradise City, junkyard, paint shop, map, the licence-photo booth (webcam), windowed and native full
screen with Retina resolutions. Online play against the project's own server (not EA's): sign-in,
lobby and Freeburn work; Freeburn with several players (split screen, up to 8 copies on one Mac)
runs but is experimental. See [Online play](#online-play).

## What you need

- A Mac with **Apple Silicon** and **macOS 13** or newer.
- Your Steam copy of **Burnout Paradise: The Ultimate Box**, exactly this build:
  `BurnoutParadise.exe` 1.1.0.0, SHA-256
  `fa55ff4d5b0f0f1e7a3dd861ec765d1d81c51554b588ae9872a3f923686f41be`. Only this build is supported:
  the function list and patches are pinned to it.
- Two Windows code-page tables, `c_1252.nls` and `sortdefault.nls`, from a Wine install. The app
  finds them by itself in CrossOver, Wine Stable/Devel/Staging (`/Applications`) or a Homebrew Wine;
  otherwise pass `--nls`, put them in `<user dir>/nls/`, or bundle them with `make-app.sh --nls`.
- To build: Xcode command line tools, Rust (`rustup target add aarch64-apple-darwin`), Python 3 and
  Homebrew packages:

  ```sh
  brew install meson ninja glslang molten-vk bison mingw-w64 spirv-headers vulkan-headers
  ```

  `make-app.sh` does not bundle MoltenVK; that app loads it from Homebrew at run time.
  `package-app.sh` (below) copies it into the app.

## Download

[Releases](https://github.com/voidstarone/Burnout-Mac-Recomp/releases) has `BurnoutPR.app` ready
to run: the launcher, MoltenVK and the split-screen server inside, no game files. Unzip it, move it
to Applications and open it. It is ad-hoc signed, not notarized: the first time, macOS refuses it;
click Open Anyway in System Settings > Privacy & Security, or run
`xattr -dr com.apple.quarantine /Applications/BurnoutPR.app`. Drop your game folder onto the
launcher's drop box. The NLS tables still come from a Wine install or
`~/Library/Application Support/BurnoutPR/nls/` (see [What you need](#what-you-need)).

[RecompLauncher](https://recomplauncher.com) installs and updates the release too, from the
`recomplauncher.json` in its zip: it asks for your game folder (used where it is, not moved) and,
optionally, `c_1252.nls`, then opens this launcher with them (`PORT_GAME_FOLDER`, `PORT_NLS`), and
keeps saves, graphics settings, caches and the log in its own data folder for the game
(`RECOMPLAUNCHER_DATA`).

## Build

```sh
git clone https://github.com/voidstarone/Burnout-Mac-Recomp.git
cd Burnout-Mac-Recomp
(cd jit && cargo build --release --target aarch64-apple-darwin)   # libubjit.a, the JIT
./macos/build-dxvk-macos.sh      # DXVK v3.1.1 d3d9 for MoltenVK -> third_party/dxvk-macos
./macos/build-vkd3d-macos.sh     # vkd3d 1.19 shader compiler   -> third_party/vkd3d
./macos/build-macos.sh           # runtime + AppKit host        -> out/macos/burnout-mac
./macos/make-app.sh              # out/macos/BurnoutPR.app (ad-hoc signed), with the launcher
```

`make-app.sh` also puts `macos/splitscreen.sh` and, when it has been built
(`cd server && cargo build --release`), the local server into the app, so **Play Split Screen** can
run its own server on this Mac. A game moved into the app by the launcher stays there across
rebuilds.

### All-in-one app (for your own Macs)

```sh
./macos/package-app.sh --game "/path/to/Burnout Paradise The Ultimate Box"
```

Builds `out/macos/Burnout Paradise.app` with your game files, the NLS tables and MoltenVK inside,
so it runs on a Mac that has no Homebrew, Wine or game folder. Options: `--nls DIR`,
`--moltenvk DYLIB`, `--out APP`. On the same disk the game files are APFS clones and take no extra
space; copied to another disk the app is about 3.2 GB. **This app contains EA's copyrighted game
files: never share it.** Read [Legal](#legal) first.

The DXVK and vkd3d scripts download their sources and apply the patches in `patches/` on the first
run only. After changing DXVK, delete `<user dir>/dxvk_cache`, or DXVK keeps using shaders it
generated earlier. After changing vkd3d, bump `kCompilerRevision` in `runtime/d3dx_thunk.cpp`, so
shaders compiled by the old build are dropped.

## Play

Open `out/macos/BurnoutPR.app` (or `out/macos/Burnout Paradise.app` from `package-app.sh`). The
launcher window comes up first, with two buttons: **Play** starts one game, **Play Split Screen**
starts the saved [split-screen](#split-screen) group. Its tabs:

- **Game:** the game lives inside the app (`Contents/Resources/game`). Until it is there, the tab
  shows a drop box: drag the folder with `BurnoutParadise.exe` (or a folder up to three levels above
  it) onto it, or click it to choose one. The folder is **moved** into the app, not copied. The tab
  also picks the online server (the public one, this Mac for split screen, another, or offline),
  skipping the intro videos, window or full screen, and the controller.
- **Split Screen:** 2 to 8 players and the extra players' online names, kept for next time.
- **Graphics:** resolution, aspect ratio, quality preset or custom shadows, motion blur, textures,
  reflections and SSAO, anti-aliasing, brightness, contrast. There is one set for Play and one per
  split-screen player count, so eight copies can run on Low while one game stays on High; the Play
  buttons write them into every copy's `config.ini`.

Untick "Show this launcher" to start straight away with what was played last; hold Option while
starting to get the launcher back.

### From a terminal

```sh
out/macos/burnout-mac                                                   # the launcher
out/macos/burnout-mac --game "/path/to/Burnout Paradise The Ultimate Box" # straight into the game
```

Any option skips the launcher. Started from RecompLauncher's Big Picture mode, the game opens in
full screen unless the window mode says otherwise. Without `--game` the game comes from the app, then the folder chosen
last time, then a folder picker.

| Option | Effect |
| --- | --- |
| `--game <dir>` | game folder (otherwise `PORT_GAME_FOLDER`, the one in the app, the remembered one, or a folder picker) |
| `--user <dir>` | saves, caches and log; default `RECOMPLAUNCHER_DATA` when RecompLauncher sets it, else `~/Library/Application Support/BurnoutPR` |
| `--nls <file>` | path to `c_1252.nls` (`sortdefault.nls` must sit next to it); otherwise `PORT_NLS`, then the places in [What you need](#what-you-need) |
| `--fullscreen`, `--windowed` | start in native full screen or in a window (the choice is remembered) |
| `--skip-intro` | skip the logo videos and the city tour |
| `--auto-enter` | press Enter every 1.5 s until a key is pressed or 75 s pass, through the start screens (unattended tests only: it also confirms car choice and entering the world) |
| `--online-server <host>[:<port>]` \| `off` | online server for this run; see [Online play](#online-play) |
| `--pad <1-8>` \| `off` | which game controller this copy reads: the n-th connected (default 1); `off` reads none |
| `--tile <i>/<n>` | borderless window on part <i> of the screen split <n> ways (n up to 8); see [Split screen](#split-screen) |
| `--mute` | play no sound |
| `--music-off`, `--tips-off` | start with the music volume at 0 / the Tips option off (the extra split-screen copies) |
| `--clear-music` | never muffle the music (the game filters it behind some cars, such as the Krieger Pioneer); the launcher's "Never muffle the music" |
| `--no-paint-shops` | driving through a paint shop leaves the car's colour as it is (gas stations, auto repair and junkyards work as usual); the launcher's "Paint shops keep my car's colour" |
| `--keep-speed-drive-throughs` | gas stations, auto repair and paint shops still refill, repair and paint, but no longer move the car onto the drive-through's line or set its speed (the game places it at 60 mph, then lets it out at least that fast); the launcher's "Drive-throughs keep my speed" |
| `--no-drive-through-slowmo` | gas stations, auto repair and paint shops play no slow motion and no camera cut (they still refill, repair and paint); this also keeps your speed, as with `--keep-speed-drive-throughs`; the launcher's "No slow motion at drive-throughs" |
| `--traffic <0-1000>` | traffic as a percentage of the game's (default 100, the game's own); above 100 goes past the game's limit for many car models; the launcher's Traffic slider |
| `--traffic-nearby` | spend the 400 traffic cars near you: roads within about 100 m get twice the traffic, roads beyond 250 m a quarter (experimental); `PORT_TRAFFIC_LOG=1` logs how many cars are within 75 m and 150 m; the launcher's "Keep the traffic near me" |
| `--traffic-close` | add traffic on the roads 30 to 200 m behind the camera, where you cannot see cars appear, up to the density of the traffic setting (experimental); `PORT_TRAFFIC_LOG=1` logs the cars added and the spots refused as in view; the launcher's "Add traffic around me, out of sight" |

The first start is slow: the JIT translates the game's code and every shader is compiled once. Both
are cached in the user folder, so later starts are fast. When the app is not started from a
terminal, the log goes to `~/Library/Application Support/BurnoutPR/port.log`.

**Controls:** keyboard, through the game's own keyboard bindings, which you can change in the game's
options. F1–F12 work (the pause menu pages switch with F1/F2); on Apple keyboards hold fn unless the
top row is set to standard function keys. Shift, Control and Option are delivered as keys.

## Online play

EA's servers are gone. This project has its own server (`server/`), and the macOS app uses the
project's public server `burnout.ratbum.com` by default. Every TCP connection leaves the Mac through
a TLS 1.3 tunnel with standard certificate checks (`macos/mac_tunnel.m`); the game's own SSL 3.0
never leaves the machine. Sign up from the game's own "create account" screen.

The launcher's Game tab picks the server for Play and Play Split Screen. From a terminal:

```sh
out/macos/burnout-mac --online-server burnout.example.com                # another server, this run
defaults write dev.plum.burnoutport.macos OnlineServer burnout.example.com # BurnoutPR.app, for good
defaults write dev.plum.burnoutport.macos OnlineServer off                 # stay offline
```

Running your own server: [docs/ONLINE-SERVER.md](docs/ONLINE-SERVER.md). Local development and
test clients: [docs/ONLINE-CLIENTS.md](docs/ONLINE-CLIENTS.md),
[docs/ONLINE-PROGRESS.md](docs/ONLINE-PROGRESS.md). Security rules:
[docs/ONLINE-SECURITY.md](docs/ONLINE-SECURITY.md).

### Split screen

The game itself has no split screen, so this runs one copy of the game per player, all signed in to
the online server and joined to the same online Freeburn. In the launcher, set the group once in the
Split Screen tab (2 to 8 players, their names), pick the server in the Game tab, and press **Play
Split Screen**. From a terminal:

```sh
macos/splitscreen.sh 2 --game "<game folder>"     # 2 to 8 players
```

Each copy gets a borderless window on its part of the screen, its own controller and its own user
folder. Extra players get a copy of player 1's save and sign in by themselves as companions of
player 1's account. The copies join the same game and drive together; this is still
experimental. Details, servers, controllers, keyboard and troubleshooting:
[docs/SPLIT-SCREEN.md](docs/SPLIT-SCREEN.md).

## Settings (`port.env`)

A `port.env` file in the game folder sets extra options as `KEY=VALUE` lines; the same keys also work
as environment variables.

| Key | Effect |
| --- | --- |
| `PORT_LANGUAGE=de` | game language (`de`, `fr_fr`, `en_uk`, …) |
| `PORT_SIM_HZ=120` | 120 Hz simulation step (default 60) |
| `PORT_MOD_ROOT=0` | disable the `port-mods` overlay (Remastered vehicles) |
| `PORT_DLC_CARS=always` | own the 15 paid DLC cars from the start (default: once the profile earns the Burnout License; `0`: never) |
| `PORT_ONLINE_SERVER=<host>` | online server, same as `--online-server` |

**Optional Remastered vehicles:** if you also own *Burnout Paradise Remastered*, its 41 extra vehicles
(33 cop cars, Big Surf Island cars, toy legends) can be converted into an overlay with its own
"Cop Cars" tab — see [docs/REMASTERED-CARS.md](docs/REMASTERED-CARS.md).

## What doesn't work yet

- Rumble.
- Intel Macs: the JIT emits ARM64 code only.

## Android

The upstream Android port still builds from this tree: a prebuilt clean-room Lazy JIT APK (launcher,
on-device JIT and shader compiler, no game code) or a static AOT build made with `./build.sh` in
Docker on an x86-64 machine. Its screenshots, device results, build and install steps are in the
[upstream README](https://github.com/zwaetschge/burnout-paradise-android#readme)
(German: [README.de.md](README.de.md)).

## For developers

- `jit/` clean-room x86-32 → ARM64 Cranelift Lazy JIT (`libubjit.a`), `runtime/` Windows runtime
  (memory, threads with a fair single-guest-CPU scheduler, files, registry, locale, Winsock,
  DirectInput/XInput/WMI, DirectSound → CoreAudio/AAudio, Direct3D 9 → DXVK, D3DX through the
  `vkd3d-shader` compiler & shader cache), `macos/` the AppKit host (window, keyboard, CoreAudio,
  camera, TLS tunnel) and macOS build scripts, `android/` bilingual EN/DE Launcher +
  NativeActivity app, `tools/` lifter driver, trampoline pass, port patches, dynamic-code pack, APK
  packaging, `tools/d3dxcc` (shader compiler host for AOT/Wine), `tools/remastered_cars` the
  vehicle converter, `seeds/` the function list, `patches/` pcrecomp, DXVK, and vkd3d changes,
  `docker/` the builder image, `scripts/` the build and device scripts, `server/` the online
  server.
- How it fits together: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
- Before pushing a fork or a pull request, run `python3 scripts/audit-clean-tree.py`: it fails on
  game files, binaries, private paths and keys.

## Legal

This repository contains no files and no code from Burnout Paradise, only original code, address
lists and tools. You build with your own, lawfully acquired copy; what you build is for you only.
The port starts the game's own code at its program entry point in `.text`; the Steam wrapper is
skipped, not run, and nothing is decrypted. Burnout, Burnout Paradise and Criterion are trademarks
of Electronic Arts Inc.; this project is not affiliated with Electronic Arts, Criterion Games or
Valve.

### What you may and may not do, in plain words

Not legal advice. The rules where you live decide; if unsure, ask a lawyer.

**OK:**

- Buy Burnout Paradise: The Ultimate Box on Steam with your own account, install it, and point
  the build scripts at that install.
- Build `Burnout Paradise.app` with `package-app.sh` and play it yourself, on Macs you own.
- Share **this repository** (source code only, no game files), for example as a fork or a pull
  request. Run `python3 scripts/audit-clean-tree.py` first.

**Not OK:**

- Sending, uploading or posting `Burnout Paradise.app`, a zip or disk image of it, or anything in
  its `Contents/Resources/game` folder. That is EA's game: sharing it is piracy, even for free,
  even to a friend who owns the game. Each person builds their own from their own copy.
- Using game files you did not buy: a friend's install, a download, a cracked copy, the `PROPHET`
  EXE on some ISOs. Besides being illegal, only the Steam build above works.
- Putting game files, `out/`, saves or logs in a git commit, an issue or a pull request.
- Selling the app or anything built from it, or presenting it as made or endorsed by EA or
  Criterion.

If you would not hand someone the game's install folder, do not hand them the app: it **is** the
install folder, plus a launcher.

## License

This project is free software under the **GNU Affero General Public License, version 3 or later**
([LICENSE](LICENSE)). You may share and change it, and anything you build on it and pass on, or run
as a service for others (such as a modified online server), must come with its source under the same
terms. The original port by zwaetschge, which this project grew from, was released under the MIT
License; that code keeps its MIT notice ([LICENSE-MIT](LICENSE-MIT)). Third-party software the build
fetches or installs at pinned versions: pcrecomp (MIT; the changes in `patches/` are under this
project's licence), DXVK (zlib), vkd3d (LGPL-2.1), MoltenVK (Apache-2.0; bundled only by `package-app.sh`, into an app for your own use), Wine (LGPL-2.1, build
machine only), Mesa lavapipe (MIT, build machine only), Android NDK/SDK (Apache-2.0). Details: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
