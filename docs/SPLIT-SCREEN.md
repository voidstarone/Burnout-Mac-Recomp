# Split screen on one Mac (macOS)

Burnout Paradise on PC has no split screen; its Party mode passes one
controller around. The port gets close by running one copy of the game per
player on the same Mac. Each copy has a borderless window on part of the
screen and reads its own controller. All copies sign in to the online server
and join the same online Freeburn.

Status (December 2026):

| Piece | State |
|---|---|
| Several copies on one Mac (`--user`) | works |
| Game controllers on macOS (`--pad`) | works (tested with a DualSense) |
| Borderless tiles, 2 to 4 players (`--tile`) | works; frame rate was fine with 2 copies |
| Sound from player 1 only (`--mute`) | works |
| Launcher (`macos/splitscreen.sh`) | works |
| Copies in the same online game | they join it; see [ONLINE-CLIENTS.md](ONLINE-CLIENTS.md) |
| Seeing each other's cars, challenges, races | **not yet**: the peer connection between two copies does not come up ([ONLINE-PROGRESS.md](ONLINE-PROGRESS.md), "Two game copies") |

Until the peer connection works, each player drives alone in the same game.

## Quick start

```sh
macos/splitscreen.sh 2 --game "<game folder>"                 # 2 to 4 players
macos/splitscreen.sh 2 --game "<game folder>" --online-server 127.0.0.1   # local server
```

1. Connect one controller per player before you start, or plan on one
   player using the keyboard (see [Controllers](#controllers)).
2. Each window shows a separate game. Sign each copy in with a **different
   account**: the same account twice gives both copies one user ID and relay
   address, and they lose each other (see ONLINE-CLIENTS.md).
3. In each copy, pick online Freeburn. The first copy hosts and the others
   join it.
4. Stop with Ctrl-C in the terminal (closes every copy), or quit the copies
   one at a time (Command-Q in the copy in front).

Any other `burnout-mac` options (`--game`, `--skip-intro`,
`--online-server`, `--nls`) are passed to every copy. `--user`, `--pad`,
`--tile` and `--mute` are set per copy by the script and refused on its
command line.

## What each copy gets

| | Player 1 | Player *i* (2 to 4) |
|---|---|---|
| User folder | `~/Library/Application Support/BurnoutPR` (your normal one) | `~/Library/Application Support/BurnoutPR-p<i>` |
| Save, sign-in token, shader caches, log | your own | its own (new folder: new profile, no progress) |
| Controls | yours | a copy of player 1's `controls.ini`, made once if the folder has none |
| Controller | `--pad 1` | `--pad <i>` |
| Window | `--tile 1/<n>` | `--tile <i>/<n>` |
| Sound | on | `--mute` |
| Log | `BurnoutPR/port.log` | `BurnoutPR-p<i>/port.log` |

The script starts the copies 4 seconds apart so that they don't all load at
the same moment.

## Screen layout

| Players | Layout |
|---|---|
| 2 | top half, bottom half |
| 3 | quarters: top left, top right, bottom left (bottom right stays empty) |
| 4 | quarters: top left, top right, bottom left, bottom right |

Two players get wide halves rather than tall ones because a 16:9 picture
fills more of a wide half.

- Tiles cover the whole main screen except the camera housing on screens
  that have one. The menu bar and Dock hide themselves and come back when
  the pointer reaches them.
- The game is told the tile is the desktop, so a new profile starts at the
  tile's size in pixels. Each copy can pick another resolution in its own
  options; the picture keeps its aspect ratio, with black bars when it
  doesn't match the tile.
- Tiled windows remember nothing: no saved position, no full-screen state.
  Your normal window settings stay as they were.

## Controllers

- Copy *i* reads the *i*-th controller connected, counting in the order the
  system lists them (normally the order they connected). Pads with a player
  light (Xbox, DualShock, DualSense) show the player number.
- Each copy reads its controller even when its window is not in front.
- A copy with no controller yet logs `PORT_NOTE gamepad: waiting for pad <i>`
  and takes it as soon as it connects. Once it reads a pad it logs
  `PORT_NOTE gamepad: reading "<name>" (<type>) as pad <i>`.
- If a copy's controller disconnects, that copy waits for the next
  controller that **connects**. It never takes a pad another copy already
  reads.
- Rumble is not supported yet.

### Keyboard

The keyboard goes only to the window in front. Click a window to give it
the keyboard. The other copies keep reading their controllers.

With one controller, two people can play: player 1 on the pad, player 2 on
the keyboard with the bottom window clicked.

**Driving keys need a `controls.ini`.** Every copy shows the game an Xbox
360 pad, whether or not a real one is connected. With no `controls.ini` in
the user folder, the game picks its `DefaultConfig_XBOX 360 For Windows
(Controller)` layout, which binds no driving keys (`K(KEY_INVALID)`).
Menus have their own fixed keys and still work, so the keyboard seems fine
until you reach the world. The launcher copies player 1's `controls.ini`
into new player folders for this reason. If player 1 has none either, set
the keys once in the game's controls options in player 1's copy.

## Running the copies by hand

The launcher only puts together these `burnout-mac` options:

| Option | Effect |
|---|---|
| `--user <dir>` | user folder: save, sign-in, caches, log |
| `--pad <1-8>` \| `off` | which controller this copy reads (default 1); `off` reads none |
| `--tile <i>/<n>` | borderless window on part *i* of the screen split *n* ways (*n* up to 4) |
| `--mute` | the mixer still runs (so the game's timing is unchanged) but plays silence; same as `PORT_AUDIO_MUTE=1` |

```sh
out/macos/burnout-mac --game "<game folder>" --pad 1 --tile 1/2 &
out/macos/burnout-mac --game "<game folder>" --user "$HOME/Library/Application Support/BurnoutPR-p2" \
  --pad 2 --tile 2/2 --mute &
```

## Troubleshooting

| What you see | Why, and what to do |
|---|---|
| A copy doesn't react to the controller | Its log says `waiting for pad <i>`: fewer controllers are connected than players. Connect another, or use the keyboard in that window. |
| Keyboard works in menus but the car doesn't move | No `controls.ini` in that user folder (see [Keyboard](#keyboard)). |
| Both copies follow the same controller | The two processes listed the pads in different orders. Check each log's `reading "<name>"` line and report it; choosing a pad by name is not built yet. |
| Copies can't sign in, log says `online server '…' does not resolve` | The server's name doesn't resolve from this Mac. Use `--online-server <host>` for another server, or `127.0.0.1` with a local one (ONLINE-CLIENTS.md). |
| Other players are listed in the game but you never see their cars | The peer connection is not working yet (status table at the top). |
| Stutter | Every copy runs a whole game. Lower the resolution or the quality in each copy's options. |

## Code

| File | What it does |
|---|---|
| `macos/mac_gamepad.m` | GameController framework reader: picks pad *n*, reads it in the background, feeds `port_set_gamepad_state` (the game's XInput pad 0) |
| `macos/mac_game_window.m` | `GameTileFrame` (tile geometry), the borderless `GameTileWindow`, `GameDisplayModes` for a screen or a tile |
| `macos/mac_host.m` | `--pad`, `--tile`, `--mute`; hides menu bar and Dock for tiles; offers the tile size as the desktop |
| `macos/mac_audio_out.c` | `PORT_AUDIO_MUTE` |
| `macos/splitscreen.sh` | the launcher |
| `runtime/static_bridges.c` | the virtual Xbox 360 pad every copy shows the game (`PORT_GAMEPAD=0` hides it) |

Still to do for real split-screen play, in order: the peer connection
between copies (ONLINE-PROGRESS.md), then rumble, choosing a pad by name,
and a starting `controls.ini` with keys and pad bound for every new
profile (also needed outside split screen).
