# Online clients: how to run each kind

Three kinds of client can talk to the local online server (`server/`):

| Client | What it is | Tests |
|---|---|---|
| Game copy, normal folder | The port, with your own save and sign-in | Everything a player does |
| Game copy, `--user` folder | A second (third, ...) copy of the port on the same Mac, with its own save | Two real players: peer traffic, Freeburn challenges |
| `paradise-bot` | A small program that speaks the lobby protocol only | Joins, leaves, host passing, the 8-player cap, staying online, relay registration |

All three need the server running first. Progress notes and protocol
details: [ONLINE-PROGRESS.md](ONLINE-PROGRESS.md).

## The server

```sh
(cd server && cargo build --release)      # builds paradise-server and paradise-bot
server/target/release/paradise-server serve --accounts server/accounts.txt --captures server/captures
```

It listens on 127.0.0.1: redirector 21841, lobby 10901, QoS 17552-17555,
buddy 13505, relay UDP 17560. It prints every packet; password and token
values are never shown.

Each player needs an account. Either let the game sign up (its "create
account" screen sends `acct`), let the bot sign up (`--create`, below), or
add one by hand with the server **stopped**, as it reads the file only at
start:

```sh
server/target/release/paradise-server add-account <name> --accounts server/accounts.txt   # password on stdin
```

Rebuild and restart the server after pulling server changes: a server
started from an older build answers newer commands with "unknown command"
and closes the connection, which the game shows as being signed out.

## Game copy, normal folder

```sh
PORT_ONLINE_SERVER=127.0.0.1 PORT_TRACE_NET=1 \
  out/macos/burnout-mac --game "<game folder>" --skip-intro --windowed
```

- Uses `~/Library/Application Support/BurnoutPR`: your save
  (`AppData/Local/Criterion Games/Burnout Paradise/Save/Profile.BurnoutParadiseSave`)
  and the remember-me token (`.../Save/AutoLogin.BurnoutParadiseSave`).
- With a saved token it signs in by itself; otherwise type name and password
  and tick "remember me".
- Online play starts only when someone picks it in the menus; an unattended
  run never joins a game.
- Log: run under `script -q <log> ...` so stderr is a terminal, else it goes
  to `<user folder>/port.log`.

## Game copy, separate `--user` folder

Same command plus `--user <folder>`; start it a few seconds after the first:

```sh
PORT_ONLINE_SERVER=127.0.0.1 PORT_TRACE_NET=1 \
  out/macos/burnout-mac --game "<game folder>" --user "$HOME/Library/Application Support/BurnoutPR-rival" \
  --skip-intro --windowed --pad 2
```

- The folder gets its own save, sign-in token, shader caches and log. A new
  folder starts with a new profile: this copy has no progress, by design.
- **Sign it in with a different account** from the first copy. Signing two
  copies in as the same account gives both the same user ID and relay
  address; the server keeps one relay ticket per user, so the first copy
  silently loses its relay and the two cannot see each other.
- The windows look the same and each takes keyboard focus when it opens;
  the one opened last is usually in front.
- With the relay on, the second copy binds a free UDP port instead of the
  game's 7673, so both fit on one Mac.
- Two copies are heavy for one Mac; lower the resolution if it stutters.
- `macos/splitscreen.sh <2-4> --game "<game folder>"` starts every copy at
  once, tiled borderless on one screen ([SPLIT-SCREEN.md](SPLIT-SCREEN.md)); pass
  `--online-server 127.0.0.1` for the local server.
- Give each copy its own controller: `--pad 1` for the first copy (the
  default) and `--pad 2` for this one. Controllers are numbered in the order
  they connected; each copy prints `PORT_NOTE gamepad: reading "<name>" as
  pad <n>`. A copy reads its pad even when its window is in the background,
  so one player can use the keyboard (front window) and the other a pad.

To test challenges: copy 1 picks online Freeburn (no game open, so it
creates one and hosts), then copy 2 picks it and joins. Watch the server log
for `+mgm` going to both, and `[relay]` lines for drop counts.

## `paradise-bot`

```sh
server/target/release/paradise-bot --name <name> [--count N] [--create]
    [--mode join-or-create|join|create] [--stay SECONDS]
    [--server ADDR] [--lobby-port PORT] [--relay-port PORT] [--dump DIR] [--verbose]
```

The password is read from the first line of standard input, never from the
command line:

```sh
printf '%s\n' "$BOT_PASSWORD" | server/target/release/paradise-bot --name bot --count 3 --create --stay 120
```

What it does, in order:

1. Signs in with the same requests the game sends (`addr`, `skey`, `news`,
   `sele`, optionally `acct`, `auth`, `pers`, `fget`, `news 8`, `usld`,
   `slst`, `rent`). `--create` signs the account up first; an existing name
   is fine.
2. Registers with the relay using the ticket from the `pers` reply, so real
   players' peer traffic can reach it.
3. Joins online Freeburn. `--mode`:
   - `join-or-create` (default): like the game, `gqwk`, and `gpsc` when no
     game is open;
   - `join`: `gqwk` only; fails with `nfnd` if no game is open, so it never
     starts a game of its own (use this to join a real player's game);
   - `create`: always `gpsc`, so the bot hosts.
4. Stays, answering the server's `~png` keep-alive and printing each game
   update: `game 1: host bot1, players bot1, bot2, bot3`.
5. After `--stay` seconds, leaves with `gdel`. Without `--stay` it stays until
   stopped; Ctrl-C closes the connection, which the server also treats as
   leaving.

Options:

- `--count N` (1 to 8): N bots in one process, named `<name>1`..`<name>N`,
  sharing the password, joining half a second apart. `--count 7` with one
  real player fills a game.
- `--dump DIR`: saves every peer datagram the bot receives as
  `DIR/<bot>-<n>-<from>.bin`. The first 10 are also printed in hex, then a
  count every 10 s. This records the game's peer protocol.
- `--verbose`: prints every lobby packet (bodies of `acct`, `auth` and
  `pers`, which hold the encoded password and relay ticket, are left out).
- `--server`, `--lobby-port`, `--relay-port`: defaults 127.0.0.1, 10901, 17560.

Exit status is 0 when every bot signed in, joined and left cleanly.

What a bot cannot do: it does not speak the game's peer protocol (UDP
between players, which carries car positions and Freeburn challenges). A
real game lists it as a player from `+mgm` but gets no answer to its peer
connection requests, and as session host **kicks each bot after about 9
seconds** (`gset KICK=<bot> KICK_REASON=3`). The server removes the kicked
bot and the bot exits with "removed from the game". So bots in a real
player's game test joins and kicks, not staying in. Bot-only games (no real
game copy in them) keep their bots. Challenges need two game copies.

Example: three bots, one hosting, the host passing on as they leave:

```text
[bot1] game 1: host bot1, players bot1, bot2, bot3
[bot1] left the game; 0 peer datagrams received
[bot2] game 1: host bot2, players bot2, bot3
[bot3] game 1: host bot3, players bot3
```

Code: `server/src/bot/` (request builders, lobby link, relay client, the
`Bot` itself) and `server/src/bin/paradise-bot.rs`. `server/src/bot/tests.rs`
runs bots against the real lobby session in memory.
