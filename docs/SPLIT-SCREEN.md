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
| Borderless tiles, 2 to 8 players (`--tile`) | works; frame rate was fine with 2 copies |
| Music from player 1 only, effects from all (`--music-off`) | built, not yet heard |
| Radio DJ from player 1 only (`--tips-off`) | built, not yet heard |
| Launcher (`macos/splitscreen.sh`) | works |
| Extra players get player 1's save (cars, progress) | launcher copies it at every start |
| Extra players sign in by themselves (companion accounts) | built; needs the server from December 2026 or later |
| Copies in the same online game | they join it; see [ONLINE-CLIENTS.md](ONLINE-CLIENTS.md) |
| Seeing each other's cars, challenges, races | **not yet**: the peer connection between two copies does not come up ([ONLINE-PROGRESS.md](ONLINE-PROGRESS.md), "Two game copies") |

Until the peer connection works, each player drives alone in the same game.

## Quick start

From the launcher (start the app, or `out/macos/burnout-mac` with no options): set the group
once in the Split Screen tab (2 to 8 players, the extra players' names; both are kept), pick the
server in the Game tab and the split-screen graphics in the Graphics tab, then press **Play Split
Screen**. **Play** next to it still starts one game, so the same group is one click away every
time without getting in the way of playing alone. The launcher writes each copy's
graphics into its `config.ini` and runs this script for you; the script's output goes to
`~/Library/Application Support/BurnoutPR/splitscreen.log`. In the app bundle (`make-app.sh`) the
script is `Contents/Resources/splitscreen.sh` and the local server `Contents/MacOS/paradise-server`
(copied when `server/target/release/paradise-server` is built); that server keeps its accounts in
`~/Library/Application Support/BurnoutPR/server/accounts.txt`, so player 1 needs an account there.

From a terminal:

```sh
macos/splitscreen.sh 2 --game "<game folder>"                                # 2 to 8 players, local server
macos/splitscreen.sh --server burnout.ratbum.com 2 --game "<game folder>"   # a remote server
```

### Server

By default the copies play on a server on this Mac (`--server local`). The
launcher starts `server/target/release/paradise-server serve --accounts
server/accounts.txt` (build it with `cd server && cargo build --release`),
waits for it to listen, and stops it when the copies end. Its log is
`~/Library/Application Support/BurnoutPR/splitscreen-server.log`. If a
server already listens on 127.0.0.1 the launcher uses that one and leaves it
running; restart it yourself after rebuilding the server.

`--server <host>` (before the player count) plays on another server
instead, for example `--server burnout.ratbum.com`. `SPLITSCREEN_SERVER`
sets the default. Either way every copy gets `--online-server`, so the
launcher refuses that option on its command line.

The local server has its own accounts, so player 1 needs an account there
(`paradise-server add-account <name> --accounts server/accounts.txt`, or
create one in the game). Player 1's saved login for the local server is kept
in `Save/AutoLogin.BurnoutParadiseSave.local-server`: while the copies run,
the launcher puts it in place of player 1's normal saved login (kept as
`.normal`) and swaps them back when the copies end, so a normal start still
signs in to the usual server.

1. Connect one controller per player before you start, or plan on one
   player using the keyboard (see [Controllers](#controllers)).
2. Sign player 1 in with "remember me" ticked (once; later starts sign in
   by themselves). The launcher waits for that sign-in, then the other copies
   start and sign in by themselves as player 1's companions (see
   [Logins](#logins)).
3. In each copy, pick online Freeburn. The first copy hosts and the others
   join it.
4. Stop with Ctrl-C in the terminal (closes every copy), or quit the copies
   one at a time (Command-Q in the copy in front).

`--new-logins`, given before the player count, makes every extra player
ask for its companion login again (see [Logins](#logins)). `--names
Sam,Alex,,Kim` (also before the count) names players 2, 3 and 5; see
[Names](#names).

Any other `burnout-mac` options (`--game`, `--skip-intro`,
`--online-server`, `--nls`) are passed to every copy. `--user`, `--pad`,
`--tile`, `--music-off` and `--tips-off` are set per copy by the script and
refused on its command line.

## What each copy gets

| | Player 1 | Player *i* (2 to 8) |
|---|---|---|
| User folder | `~/Library/Application Support/BurnoutPR` (your normal one) | `~/Library/Application Support/BurnoutPR-p<i>` |
| Save (`Profile.BurnoutParadiseSave`: cars, progress, licence) | your own | a copy of player 1's, made at every start |
| Online account | yours | your companion account, `<your name>-<i>` |
| Sign-in token, shader caches | your own | its own |
| Controls | yours | a copy of player 1's `controls.ini`, made once if the folder has none |
| Controller | `--pad 1` | `--pad <i>` |
| Window | `--tile 1/<n>` | `--tile <i>/<n>` |
| Music | on | off at start (`--music-off`); effects on |
| Tips (the radio DJ) | as saved | off at start (`--tips-off`) |
| Log | `BurnoutPR/port.log` | `BurnoutPR-p<i>/port.log` |

The script starts the copies 4 seconds apart so that they don't all load at
the same moment.

### Player 1's save

Before any copy starts, the launcher copies player 1's
`Save/Profile.BurnoutParadiseSave` into every extra player's folder, so all
players have player 1's cars (DLC cars too, once player 1 has the Burnout
License), progress and unlocked world. Whatever an extra player earns is
lost at the next start, when player 1's save is copied over it again. The
first time an extra player's own save is replaced, it is kept beside it as
`Profile.BurnoutParadiseSave.own`.

### Logins

Each extra player signs in to its own **companion account** of player 1's
account: player 2 of `rat` is `rat-2` (`rat-2-1` and so on if another player
already has that name). Companion accounts have their own user ID, so the
copies see each other in a game. They have no password: they sign in only
through player 1.

How a player folder gets its login:

1. A folder with no saved login, or with one for another server than this
   run's (the launcher notes the server in `<player folder>/splitscreen-server`),
   needs a companion request; with `--new-logins`, every folder does.
2. The launcher starts player 1 and waits up to 180 s for it to sign in and
   save a new "remember me" token.
3. It writes that token, `-` and the player number into the extra player's
   `Save/AutoLogin.BurnoutParadiseSave`. The game sends it as its saved
   token (`auth TOKEN=<token>-2`).
4. The server checks player 1's token without using it up, creates or finds
   the companion account and answers with the companion's own token, which
   the game saves. From then on that folder signs in on its own, like any
   remembered login.

If player 1 doesn't sign in within 180 s (offline, or "remember me" not
ticked), the other copies start anyway with no saved login and sign in by
hand.

### Names

By default player *i*'s account is `<player 1's name>-<i>`. `--names` (or the launcher's name
fields) asks for other names: the companion request then carries the name
(`<token>-<i>-<name>`), and the server creates the companion with that name, or renames the
existing companion account (same user ID, same progress) when the name changed. A name is 3 to 16
letters, digits, `_` or `-`, starting with a letter. If another account already has it, a new
companion falls back to `<player 1's name>-<i>` and an existing one keeps its name (the server logs
why). The launcher remembers each folder's last name (`<player folder>/splitscreen-name`) and makes
a new request when it changes, so player 1 must sign in during that start. Works the same on the
local server and on a remote one, which needs the server from 11 December 2026 or later.

Use `--new-logins` when an extra player keeps failing to sign in, or to turn
a folder that had signed in to an ordinary account on the same server into a
companion.

## Screen layout

| Players | Layout |
|---|---|
| 2 | top half, bottom half |
| 3 | quarters: top left, top right, bottom left (bottom right stays empty) |
| 4 | 2x2 grid: top left, top right, bottom left, bottom right |
| 5-6 | 3x2 grid, left to right, top row first |
| 7-8 | 4x2 grid: 1 2 3 4 on top, 5 6 7 8 below |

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
| `--tile <i>/<n>` | borderless window on part *i* of the screen split *n* ways (*n* up to 8) |
| `--mute` | the mixer still runs (so the game's timing is unchanged) but plays silence; same as `PORT_AUDIO_MUTE=1` |
| `--music-off` | the music volume loaded from the profile is 0, other sound as saved; the options menu can raise it; same as `PORT_MUSIC_OFF=1` (port patch music-off) |
| `--tips-off` | the Tips option loaded from the profile is off, so the radio DJ is quiet; the options menu can turn it on; same as `PORT_TIPS_OFF=1` (port patch tips-off) |

```sh
out/macos/burnout-mac --game "<game folder>" --pad 1 --tile 1/2 &
out/macos/burnout-mac --game "<game folder>" --user "$HOME/Library/Application Support/BurnoutPR-p2" \
  --pad 2 --tile 2/2 --music-off --tips-off &
```

## Troubleshooting

| What you see | Why, and what to do |
|---|---|
| A copy doesn't react to the controller | Its log says `waiting for pad <i>`: fewer controllers are connected than players. Connect another, or use the keyboard in that window. |
| Keyboard works in menus but the car doesn't move | No `controls.ini` in that user folder (see [Keyboard](#keyboard)). |
| Both copies follow the same controller | The two processes listed the pads in different orders. Check each log's `reading "<name>"` line and report it; choosing a pad by name is not built yet. |
| An extra player is stuck signing in | Its saved login is for another server or expired. Start with `--new-logins`. |
| Copies can't sign in, log says `online server '…' does not resolve` | The server's name doesn't resolve from this Mac. Use `--online-server <host>` for another server, or `127.0.0.1` with a local one (ONLINE-CLIENTS.md). |
| Other players are listed in the game but you never see their cars | The peer connection is not working yet (status table at the top). |
| Stutter | Every copy runs a whole game. Lower the resolution or the quality in each copy's options. |

## Code

| File | What it does |
|---|---|
| `macos/mac_gamepad.m` | GameController framework reader: picks pad *n*, reads it in the background, feeds `port_set_gamepad_state` (the game's XInput pad 0) |
| `macos/mac_game_window.m` | `GameTileFrame` (tile geometry), the borderless `GameTileWindow`, `GameDisplayModes` for a screen or a tile |
| `macos/mac_host.m` | `--pad`, `--tile`, `--mute`, `--music-off`, `--tips-off`; hides menu bar and Dock for tiles; offers the tile size as the desktop |
| `macos/mac_audio_out.c` | `PORT_AUDIO_MUTE` |
| `macos/splitscreen.sh` | the split-screen script; copies player 1's save, writes companion requests (with names) |
| `macos/mac_launcher_window.m` | the launcher window shown when the game starts without options |
| `macos/mac_game_install.m`, `mac_game_drop_view.m` | the game inside the app, and the drop box that moves it there |
| `macos/mac_launcher_settings.m` | the launcher's saved settings, graphics per player count, player folders |
| `macos/mac_launch.m` | writes each copy's graphics, runs `splitscreen.sh` |
| `macos/mac_game_config.m` | graphics settings and the game's `config.ini` |
| `server/src/accounts.rs` | companion accounts (`AccountStore::companion`, `CompanionSlot`) |
| `server/src/lobby/session.rs` | `check_companion`: the companion login |
| `runtime/static_bridges.c` | the virtual Xbox 360 pad every copy shows the game (`PORT_GAMEPAD=0` hides it) |

Still to do for real split-screen play, in order: the peer connection
between copies (ONLINE-PROGRESS.md), then rumble, choosing a pad by name,
and a starting `controls.ini` with keys and pad bound for every new
profile (also needed outside split screen).
