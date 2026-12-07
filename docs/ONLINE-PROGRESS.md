# Online mode: progress and next steps

Where the port's online mode stands against the local server (`server/`),
and how to continue. Security rules: [ONLINE-SECURITY.md](ONLINE-SECURITY.md).

## Running it

```sh
# server, from the repo root
(cd server && cargo build --release)
server/target/release/paradise-server serve --accounts server/accounts.txt --captures server/captures
# create an account (server stopped; password read from stdin, never logged)
server/target/release/paradise-server add-account <name> --accounts server/accounts.txt
# game
PORT_ONLINE_SERVER=127.0.0.1 PORT_TRACE_NET=1 out/macos/burnout-mac --game <game folder> --skip-intro
```

The server prints every packet (password fields are never shown). An
unattended `--skip-intro` run signs in by itself about two times in three
(saved credentials plus the automatic Enter presses), so the sign-in can be
tested without anyone at the keyboard. Run it under `script -q <log> ...` so
stderr is a terminal; otherwise the log goes to
`~/Library/Application Support/BurnoutPR/port.log`.

Debug aids in `runtime/static_entry.c` (off unless set):
- `PORT_WATCH_ONLINE=1`: the sign-in flow (update 0x006541F0, state at +0x48C)
  and its four lobby requests, printed on change.
- `PORT_WATCH_QOS=1`: the QoS module's state machine.

## Done: sign-in, staying online

Server sequence that works (lobby on 10901):

| Client sends | Server answers | Notes |
| --- | --- | --- |
| `@tic`, `@dir` (redirector 21841) | `@dir` ADDR/PORT/SESS/MASK | `@tic` never answered (keeps RC4 off) |
| `addr`, `skey`, `news NAME=client.cfg` | `skey`, `news` | QoS HTTP 17552, UDP pings 17553 |
| `sele` | `sele` echo + `MORE=0` | |
| `auth` | `auth` NAME/ADDR/PERSONAS | Argon2id, throttled |
| `pers` | `pers` PERS/LKEY, then push `+who I=<user id> N=<persona>` | flow state 8 waits for `I` != 0 |
| `fget TAG=F` | `fget F=` | friends list, empty |
| `news NAME=8` | command `news`, **code `new8`**, BUDDY_SERVER/BUDDY_PORT | replies match requests by command (0x0087BF30) |
| `usld` / `ussv` | settings text / ok | in memory |
| `slst LOC=..` | `COUNT=0` | stats views |
| `rent` | empty | handler 0x006838C0 reads optional `GFIDS` |
| (quiet 20 s) | `~png`; client echoes with `TIME` | idle drop after 60 s |

Runtime fixes this needed: registry query/close on an invalid handle returns
`ERROR_INVALID_HANDLE` (the game's hardware survey reads
`CentralProcessor\0` keys the projection lacks); a child `CreateWindowEx`
(the game's embedded IE browser, ATL `AtlAxWin80`) fails with NULL and the
game backs out; `DestroyWindow` on a non-window returns FALSE/1400.

## Next: Freeburn online play

The first unhandled command is **`gqwk`** (quick match, 116-byte body), sent
when the player picks online play; the server rejects it and the connection
closes. After that, expect the game-session commands and peer traffic.

Leads:
- Lobby requests the game can send (cmd, reply callback): `gjoi`, `gqwk`,
  `gsta` (no callback, game-session family near 0x00885500..0x00885900),
  `onln` 0x881DE0, `snap` 0x87E0B0, `sviw` 0x87F360, `sdta` 0x87F7C0,
  `cate` 0x87DB50, `rank` 0x8004D0, `ucre`/`ujoi`/`uadm`/`ulea` 0x8043C0
  (user rooms), `fupd`/`fupr`/`fflu` 0x805230 (friends).
- Server pushes are dispatched by the table at 0x00B16AA8 (tag, handler):
  `+ses` 0x8849B0, `+mgm` 0x884400, `+msg` 0x884460, `+who` 0x885090,
  `+rom` 0x884770, `+rpt` 0x884740, `+pop` 0x8844E0, `+usr` 0x884D50,
  `+uss` 0x884F30, `+ust` 0x885010, `+usm` 0x884BE0, `+snp` 0x8849E0,
  `+agm` 0x883ED0, `+gam` 0x8840B0, `+sst` 0x884AF0, `+bud` 0x884020,
  `+mlg` 0x884430, `+koh` 0x8843A0, `+kik` 0x8843D0, `+ctl` 0x884050,
  `+ils` 0x884220, `+oli` 0x884250, `+olu` 0x884280. A quick match most
  likely ends in `+gam`/`+mgm`/`+ses` pushes: read those parsers first.
- Game-specific commands on handler 0x006838C0: `gelo` (RACE, ROADRAGE,
  BURNINGHOMERUN ratings), `evup`, `hchk`, `ocup`, `pent`, road rules
  `rrlc`/`rrgt`/`rrup`.
- Buddy server: news 8 points at 127.0.0.1:13505 (capture-only listener);
  the game has not connected to it yet.
- Rule 5: peer-to-peer game traffic must go through the server's relay;
  plan the session addresses the server hands out accordingly.
- Reconnect: after a rejected command the game reconnected and sent `rent`
  before signing in again; the server refuses that (not logged in).

Not finished: settings are lost when the server restarts; TLS 1.3 tunnel
(needed before any public server); `burnout.ratbum.com` is not pointed
anywhere yet.

Tools: disassembly with `llvm-objdump -d` of `BurnoutParadise.exe`
(Steam 1.1.0.0) and a small PE address helper; build with
`macos/build-macos.sh`; fuzz targets type-check with `cargo check` in
`server/fuzz` (running cargo-fuzz needs a nightly toolchain called
directly, not through an asdf `cargo` shim).
