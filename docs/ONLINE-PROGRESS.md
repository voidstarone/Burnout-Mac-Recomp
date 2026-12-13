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
PORT_ONLINE_SERVER=127.0.0.1 PORT_TRACE_NET=1 out/macos/burnout-mac --game <game folder> --skip-intro --auto-enter
```

Second game copies (`--user`) and bot players (`paradise-bot`):
[ONLINE-CLIENTS.md](ONLINE-CLIENTS.md).

The server prints every packet (password fields are never shown). An
unattended `--skip-intro --auto-enter` run signs in by itself about two times in three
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
| `fget TAG=F` | `fget F=name,status,...` | friends list (section Friends below) |
| `news NAME=8` | command `news`, **code `new8`**, BUDDY_SERVER/BUDDY_PORT, NEWS_URL/NEWS_DATE | replies match requests by command (0x0087BF30); news text: section News below |
| `usld` / `ussv` | settings text / ok | in memory |
| `slst LOC=..` | `COUNT=0` | stats views |
| `rent` | empty | handler 0x006838C0 reads optional `GFIDS` |
| (quiet 20 s) | `~png`; client echoes with `TIME` | idle drop after 60 s |

Runtime fixes this needed: registry query/close on an invalid handle returns
`ERROR_INVALID_HANDLE` (the game's hardware survey reads
`CentralProcessor\0` keys the projection lacks); a child `CreateWindowEx`
(the game's embedded IE browser, ATL `AtlAxWin80`) fails with NULL and the
game backs out; `DestroyWindow` on a non-window returns FALSE/1400.

## Done: Freeburn online, one player (2026-12-07)

The game runs in GPS mode (`GPS=1`): the server owns games and takes part
in each as a bot persona `@brobot<id>` (participant 0, `HOST`); the creating
player is `GPSHOST`. Live-tested: create, enter Freeburn, stay online.

| Client sends | Server answers | Notes |
| --- | --- | --- |
| `gqwk` (GS0..5, USERPARAMS, GPS=1) | `gqwk` code 0 + `+who G=` + `+mgm`, or code `nfnd` | error codes per request: table 0x00A5D8E0 |
| `sele INGAME=1 MESGTYPES=GPY ASYNC=0` | echo | MESGTYPES is letters here, a number at sign-in |
| `gpsc` (NAME, PASS, PARAMS, MIN/MAXSIZE, CUST/SYSFLAGS, PRIV, SEED, USERPARAMS) | `gpsc` code 0, `+who … G=<id>`, `+mgm` | game accepts `+mgm` only if IDENT equals `G` of its own `+who` (0x00882D63) |
| `fupr PRES=1 JOIN=1` | code 0 | presence, not stored |
| `hchk` | code 0, no `HASHn` | hashes' meaning unknown |
| `rrlc`/`rrgt`/`rrup`, `gelo`, `evup`, `ocup`, `pent` | code 0, empty | Road Rules lists/records/uploads: nothing stored yet |
| `gdel SET=0 FORCE=1` | code 0 | leave the game; the others get a fresh `+mgm` |
| `gsea CANCEL=1` | code 0 | cancel a search; the server runs none |

`+mgm` layout (parser 0x00885380): IDENT NAME HOST GPSHOST PARAMS ROOM
CUSTFLAGS SYSFLAGS COUNT PRIV MINSIZE MAXSIZE NUMPART PARTSIZE0 SEED, then per
participant OPIDn OPPOn ADDRn LADDRn OPPARTn OPPARAMn OPFLAGn. COUNT is not
bounds-checked by the game (record holds 9): the server caps players at 8.

Server pieces: `server/src/games.rs` (game directory), `lobby/game_messages.rs`,
`lobby/mailboxes.rs` (pushes to other players' connections; the connection
loop polls every 100 ms), `relay.rs`.

## Relay (rule 5), built, not yet tested with two players

- `+mgm` lists players only by virtual address 100.64.0.0/10 + user ID.
- `pers` reply carries `RELAY=<32 hex>` (game ignores it); the runtime
  (`runtime/port_relay.c`) reads it from the lobby stream.
- Runtime: UDP `sendto` to 100.64/10 becomes
  `PRY1 ticket[16] src_port dst_addr dst_port payload` to server UDP 17560;
  datagrams from the relay (`PRY1 src_addr src_port payload`) are unwrapped
  so the game sees the peer's virtual address. The game's peer socket is UDP
  7673; with the relay on, a second copy on one machine binds a free port.
- Server forwards only between players of the same game, to each player's
  last source endpoint; unknown tickets, strangers, floods are dropped and
  counted. Fuzz target `relay`.
- Joins and leaves push a fresh `+mgm` to the other players.

Next: a two-player test (second account, second `--user` folder); watch
`[relay]` drop counts and whether peers connect (`PORT_TRACE_NET=1`). Then
`+ses` (the `play` event, handler 0x008826E0) if races need it, `glea`.

## Kicks and the peer connection request (2026-12-07)

First test with bots in a real player's game (docs/ONLINE-CLIENTS.md): the
game, as session host, sent each bot a 16-byte UDP datagram through the relay
about 10 times a second, the same bytes every time, e.g.

```text
00000001 c6bf0316 0001 c454 0030 b2b1     (to bot1)
00000001 b73f4b25 0001 c454 0030 b2b2     (to bot2)
```

(4 bytes always 1, 4 bytes different for each peer, 6 bytes the same for
every peer, then a last byte numbering the peer: 1, 2, 3). After about 9 s
with no answer it sent `gset KICK=bot1 KICK_REASON=3 KICK_SET=0`. The server
did not know `gset`, closed the host's connection, and the player was signed
out. Now handled: only the session host may kick; the kicked player gets a
`+who` without `G`, the others a fresh `+mgm`; any other `gset` form gets
`invp` instead of a closed connection.

Next: the answer to that connection request. Record it from two game copies
(the relay sees both directions), then let `paradise-bot` answer it so bots
stay in a real game.

## Two game copies: peer link does not come up (2026-12-07, open)

Recorded with `serve --relay-dump DIR` (every relayed payload, both ways).

Peer packets (DirtySock CommUDP-like), all big-endian, 16-byte header:

```text
word0  type (1, 2, 4, 5 in the handshake) or, for data, (extra << 28) | seq
word1  session id (handshake; the same on both sides) or ack (data)
word2  sender's name hash      word3  receiver's name hash
```

Name hash, confirmed for rat, riv, bot1..3 (game loop at 0x00882820):
`h = 0; for c in persona: h = ((h << 5) ^ (h >> 27, arithmetic)) ^ c`.
Seen: 1 is answered with 5, then both send 2; data starts at seq 0x100 with
ack 0xff; `extra` = older unacked packets bundled after the current one;
type 4 appears to ask for a resend.

Fixed on the way:
- Runtime: datagrams through the relay named the socket's real port, which
  differs for a second copy on one Mac; the peer then ignored them. The
  relay now carries the port the game asked to bind
  (`port_relay_note_bind`). The game's peer traffic is on UDP port 1000
  (socket bound with port 1000), not 7673.
- Server: `rvup` (rivals update, `RIVAL0=,,,,,,,,,,,,<persona>`) answered;
  unknown, it closed both players' connections after a kick.

Still broken: with ports right and every datagram delivered intact, both
copies keep resending handshake types 1 and 2 for the whole session and
neither accepts the other's data packets (the acks never move past the
peer's first, empty data packet). The host kicks the other player after
about 9 s (`gset KICK=<persona> KICK_REASON=3`). No `+ses` is ever sent:
next, find what the game needs before it treats a peer as connected. Leads:
the player-list update routine 0x008826E0 adds each new player to the
connection manager (0x0085D280) with a value from game-record field +0x27D8,
used when +0x27D4 is set (always 1, set at 0x00882F4B); +0x27D8 is written
by game code at 0x00651F62 (0) and 0x006520F8 (1). Then the `+ses` push
(handler for the `play` event).

## Two copies through the public server: linked, playing, leaving (2026-12-07)

Tested with `macos/splitscreen.sh 2` against burnout.ratbum.com (Raspberry Pi
behind a home router). Debug aid `PORT_WATCH_COMM=1` prints each CommUDP link
record on change (list at [0x010F80B4], next +0x84; +0x9C state, +0xA0
session id, +0xA4/+0xA8 own/peer name hashes, +0x88 socket, +0x8C peer
sockaddr, +0xF4/+0xF8 send/receive times).

CommUDP update 0x008647C0, read from the disassembly:
- Link states: 1 new, 2 connecting (the creator; sends INIT every 1 s),
  3 listening (the joiner), 4 open, 5 INIT seen with another session id.
- A packet belongs to a link when its sender/receiver hashes equal +0xA8/+0xA4
  and its source sockaddr (family, port, address) equals +0x8C; a state-3 link
  instead accepts an INIT/CONN carrying its session id (+0xA0) from its peer's
  address, then goes to 2. Control handler 0x008640C0: INIT/POKE answered
  with CONN; CONN in state 2 opens the link; DATA (0x80/0x100) in state 2
  opens it too.
- DirtySock socket layer: one-packet buffer per socket (+0xAC length, +0xB0
  data, +0x9A from-address), overlapped WSARecvFrom 0x0086E810 polled with
  WSAGetOverlappedResult by thread 0x0086E8F0; SocketRecvfrom 0x0086F250. The
  receive time goes into the from-address's sin_zero (0x0086E7B0). The
  WSABUF it passes lives in 0x0086E810's own stack frame (see the receive
  fix below).
- Data: receive 0x00864520 puts a packet into the link's ring (+0xAC entry
  size, +0xB0 ring size, +0xB4 write, +0xB8 read; the link's Recv 0x00865BB0
  reads) and advances +0xC0 (next reliable seq expected). It drops without
  acknowledging a packet with no payload, an old seq, or when the ring is
  full; a seq ahead of +0xC0 is answered with type 4 (resend). The ack sent
  is +0xC0 - 1.

First run: no link ever left state 2/3, and the host kicked the joiner after
10 s. Cause: the router forwarded the UDP ports as TCP, so nothing reached the
relay (docs/ONLINE-SERVER.md now says how to check). With UDP forwarded,
**both links reached state 4** and traffic flowed both ways for about 6 s.

Then the joiner crashed: the main-thread function 0x004EE980 (frame 0x348,
`ret 0xC`) returned to 0x00000004, its return address overwritten. An earlier
run crashed the host the same way (returned into heap 0x49B80894; same stack
layout, esp 0x3007F5A8/AC). So something writes past a stack buffer below
0x004EE980 once a second player is linked; its callees 0x004F57F0 and
0x004F5930 are the place to start. Suspects: a mistranslated instruction,
jump table or call cleanup in code only multiplayer runs; or peer data the
game trusts arriving altered.

**Crash cause: a corrupt JIT disk cache.** `PORT_HOST_FAULT=1` caught the
next crash in the compiled code of 0x0064519E (a switch case). In the cache
file that record held, at code offset 0x580, the header and code of another
record (0x00837951): two processes had appended to one cache file, each at
its own idea of the end. Every later run loaded the mixed code and crashed
whenever multiplayer reached it. Fixed in `jit/src/cache.rs`: the first
process takes an exclusive `flock` on the file and is its only writer (a
second process loads but does not extend it), and writes use append mode.
Damaged files can be found by looking for the record magic (bytes
`31 43 45 52`) inside another record's body.

**Kick cause: lost data packets.** With the crash gone the link opened and
both sides sent data, but neither ever acknowledged any (ack stayed 0xFF,
send window stuck at seq 0x106); after 15 s the link timed out (host state 5)
and the host kicked the joiner (`KICK_REASON=3`). `PORT_HOOK_VAS` on the
update loop showed the packet record holding a data packet's length with the
header of an old 16-byte handshake packet: the bytes never arrived. The
runtime's overlapped `WSARecvFrom` read the caller's WSABUF array when the
datagram arrived, but DirtySock builds it on its stack (0x0086E810), long
reused by then, so packets went to a stale address. Windows copies the
array when the call is made; `runtime/orig_winsock.c` now does too (and no
longer writes lpFlags at completion). The stray writes are the likely
source of the earlier overwritten return addresses as well.

After both fixes two copies joined Freeburn, saw each other and played. The
server then needed two more messages: the host's settings form of `gset`
(sent when the host leaves: `NAME PASS PARAMS MINSIZE MAXSIZE CUSTFLAGS
SYSFLAGS ROOM IDENT SESS PRIV SEED FORCE_LEAVE`, PARAMS `,,,d800b87` became
`,,,d900b87`; the game waits for the reply, so refusing it froze the leave
button) and `glea`, which a player who is not the host sends to leave (same
body as `gdel`; unknown, it closed the connection and showed "unable to
connect"). Both are handled; `glea` not yet confirmed live.

Debug aid: `PORT_WATCH_RET=0x004EE980` (any list of VAs, `jit/src/watch.rs`)
records each watched function's return-address slot on entry and compares
it at every dispatch event (function entered or returned, host thunk,
dispatch loop left) and after overlapped receive completions. The first
change prints `PORT_WATCH_RET HIT` with registers, the stack around the slot
and the thread's last 32 dispatch events: the store ran between the last
two events. `PORT_WATCH_RET armed` lines confirm the watch was live.

Debug aid: `PORT_HOST_FAULT=1` turns a SIGSEGV/SIGBUS in host code into a
`PORT_HOST_FAULT` report: fault address, the guest function whose compiled
code faulted and the offset into it (`ub_jit_guest_func_at`), guest
registers, and with `PORT_WATCH_RET` the recent dispatch events. The
compiled code of a function can be read from the JIT cache file
(`<user>/jit_cache/ubjit-v3-*.bin`: 24-byte header, then records `REC1`, va,
flags, code length, reloc count, relocs, code).

Debug aid: `PORT_HOOK_VAS=<va>,...` (hex, up to 32) logs `PORT_HOOK` with
the registers and the dwords at eax, esi and `PORT_HOOK_MEM=<va>` each time
the listed guest instructions run. Hooks change the JIT cache key, so the
first hooked start compiles everything again.

`PORT_WATCH_COMM` also prints the link's receive ring and expected seqs.

## Remember me (2026-12-07)

The game signs in with a saved token instead of name and password:

- `auth` reply carries `TOKEN` (read at 0x00803040 from the stored `auth`
  body, conn+0x150, at most 512 bytes). The sign-in flow keeps it at flow+4.
- Once online (flow state 0x10/0x11) the flow posts message 0x31 with it;
  the front end (0x005D4090) writes it to `Save\AutoLogin.BurnoutParadiseSave`
  when the remember flag (+0x23160) is set, else writes 1024 zero bytes.
  The flag is `token not empty` when the login screen opens (0x005D2490),
  so with no token from the server the file was always zeroed.
- Next start: `auth TOKEN=<hex>` (builder 0x007FF090; `NAME`/`PASS` only
  when the token is empty). Live-tested: the second launch signed in by
  itself.
- Server: `server/src/login_tokens.rs`, file `server/login-tokens.txt`
  (hashes only, `--login-tokens`). Single use, 30 days, 4 per account
  (security rule 7).
- The "Welcome" popup after every sign-in was not the reconnect: see
  "First sign-in popup" below.

Debug aid: `PORT_WATCH_AUTOLOGIN=1` prints the login screen's state, remember
flag and the saved token's length (never its text).

Debug aid: `PORT_WATCH_GAME=1` prints the lobby game manager's state
(+0x27B8) once a `+mgm` arrived.

## Public server: TLS tunnel (2026-12-07)

`serve --tls-cert … --tls-key … --public-address …` serves every TCP service
behind one TLS 1.3 port (21841); the macOS front end runs the matching proxy
when `PORT_ONLINE_SERVER` is a host name. Deployment, ports and the smoke
test: [ONLINE-SERVER.md](ONLINE-SERVER.md). Test a TLS server on a LAN with
`PORT_ONLINE_TLS=1 PORT_ONLINE_CA=<root.pem>`.

Not finished: Road Rules and stats are answered but not stored (needs the
plausibility checks of rule 15); settings are lost when the server restarts;
the Android front end has no TLS proxy or server setting yet.

Tools: disassembly with `llvm-objdump -d` of `BurnoutParadise.exe`
(Steam 1.1.0.0) and a small PE address helper; build with
`macos/build-macos.sh`; fuzz targets type-check with `cargo check` in
`server/fuzz` (running cargo-fuzz needs a nightly toolchain called
directly, not through an asdf `cargo` shim).

## Kicks for a poor connection (reason 4): cause and scheduler fix (2026-12-11)

With 3-4 copies the host kicked players with `gset KICK_REASON=4` while the
links stayed open. Read from the disassembly:

- Kick: the host's periodic check 0x00655F00 kicks a player whose flag
  player+0xD40 is set (call 0x00800F40 at 0x00655FEF, reason 4).
- Flag: set at 0x007FB00F when sending a game message to that player
  (0x007F94F0 -> NetGameLinkSend 0x00866E10) returns <= 0.
- CommUDPSend 0x00865940 returns 0 when the link's reliable send ring is full,
  before it looks at the unreliable flag: unreliable sends are refused too.
  The "lost" outgoing packets of the 4-player run were never sent.
- The ring fills when acks are read late. DirtySock holds one received
  datagram per socket (all peers share the port-1000 socket); its receive
  thread 0x0086E8F0 asks for the next one only after the slot is read.
  CommUDP's receive callback 0x00864FF0 only tries the link lock 0x010EA664
  (NetCritTry 0x00869E40: InterlockedExchange on a busy flag, then
  EnterCriticalSection); if busy it counts a miss (0x010EA160) and leaves the
  datagram in the slot until the 100 ms idle callback
  (`SocketCallback(sock, 2, 100, ref, 0x00864FF0)`) or a Send drains it.

On Windows the receive thread runs on another core and the lock is held for
microseconds. In the port a thread woken from a wait took the guest CPU at
the running thread's next API call, and the main thread makes several while
it holds the link lock (InterlockedExchange, EnterCriticalSection,
GetCurrentThreadId, sendto): the receive thread nearly always found the lock
taken.

Fix (runtime/static_threads.c, static_bridges.c, static_entry.c): a thread
holding a guest critical section is not pre-empted until it leaves the last
one, for at most 1 ms per hold (`PORT_LOCK_DEFER_US`, 0 restores the old
behaviour); the Interlocked atomics are no longer reschedule points. Check:
`PORT_HOOK_VAS=0x0086507C` logs each missed callback.

## Friends menu (2026-12-12, server built, not yet tried in the game)

The PC Friends menu uses the lobby connection, not the DirtySock BuddyApi.
The BuddyApi is linked in (0x0086F000..0x00874400: uppercase `AUTH`, `PSET`,
`RGET`, `ROST`, `RADD`, `SEND`, `GINV`, ... on `BUDDY_SERVER`:`BUDDY_PORT`
from news item 8), but no recorded run ever connected to port 13505, and
the friends manager (vtable 0x00AA6C78, state machine 0x008083A0) only
sends lobby requests. All replies are matched by command; code 0 means
success, the game also knows `miss`, `invp`, `nfnd`, `maut` (0x00A5DE1C..).

| Client sends | Builder | Meaning | Server reply |
| --- | --- | --- | --- |
| `fget TAG=F` | 0x008053F0 | the list, after sign-in and on `FLUP=1` | `F=name,status,name,status` (parser 0x008052A0: 100 entries, 19-char names, `atoi` status), then `+fup PRES=` for online friends |
| `fupd TAG=F ADD=a DELETE=b` | 0x00805470 | add (friend request) / remove | code 0, `miss` for an unknown name, `invp` for oneself or a full list |
| `fupd TAG=F SET=a,b` | 0x008059A0 | replace the list | same |
| `fflu TAG=F ACPT= INV= CINV= BLCK= UBLK=` | 0x00805710 (queue 0x0080A680) | accept, game invite (only sent in a game, 0x00800E00), cancel invite, block, unblock | same |
| `fupr PRES=n JOIN=0/1` | 0x008058F0 | own presence (`PRES=1 JOIN=1` on entering a game) | code 0; passed to friends |

Server push `+fup` (push table 0x00B16B10, handler 0x00805100):
`FLUP=1` makes the game fetch the list again (state 5 to 1, 0x00808618);
`PRES=name,n,...` sets a friend's presence (0x0080BF00): `n & ~8` the
presence, bit 8 "may join". Names not in the list yet are kept until they
appear.

Status bits in `fget` are copied into the friend record (0x0080BA84). What
the code shows: neither 1 nor 2 = a real friend (count 0x0080B650); 4 or 8
= an invite `CINV` can cancel (0x0080B0A0, 0x0080B0E0); 0x10 or 0x20 =
presence hidden (online count 0x0080B6A0). **Which bit of each pair is
"mine" and which "theirs" is inferred, not seen**; the server uses 1 =
request received, 2 = request sent, 4 = invite sent, 8 = invite received,
0x10 = I blocked, 0x20 = blocked me (`server/src/lobby/friend_messages.rs`,
module `status`: swap there if the menu shows them the wrong way round).

Server: `server/src/friends.rs` (friendships, requests, blocks, saved to
`friends.txt` beside the accounts, `--friends FILE`), `lobby/friend_activity.rs`
(presence and invites, memory only), `lobby/friend_service.rs` (requests,
pushes through the mailboxes), `lobby/friend_messages.rs` (wire format).
Adding someone who already asked you makes you friends; a blocked player
is not told and their requests are dropped. No runtime change was needed.

## News (2026-12-12, served, not yet seen in the game)

Only news item 8 is requested (0x008035A0; callback 0x00803660). The text
is not in it: `NEWS_URL` names an HTTP page the game fetches with ProtoHttp
when its news screen opens (UI message 0x127, 0x00661ED2 / 0x00668C10). The
URL is used as a printf format (picker 0x00802CD0), so no `%`; without it the
game falls back to a dead EA terms-of-service URL. The page parser
(0x006674F0) wants `%}` before the text and stops at `%{`; it skips a UTF-8
BOM and leading newlines and passes the rest as the UI event `NEWS_TEXT`.
`NEWS_DATE` >= `LAST` (from `pers`) marks the news as new.

The server sends `NEWS_URL=http://<public address>:17552/news` and
`NEWS_DATE=<server start, Unix seconds>`; the QoS HTTP service answers
`GET /news` with `%}communism will win%{` (`--news TEXT` to change it,
`server/src/news.rs`). Through the TLS tunnel the runtime carries port 17552
like the QoS requests.

## First sign-in popup (2026-12-13, fixed server-side, not yet seen in the game)

The popup after every sign-in was the EA account introduction, not the news.
The game keeps the `pers` reply in its online store (+0x350) and reads `LAST`
from it (0x0085F160: a number; absent or 0 reads as 1). 0x007FF7E0 returns
`LAST == 1` ("first sign-in"); the online flow puts it in byte +0x414 of UI
message 0x31 (0x00666C64, 0x006691AA) next to the news-is-new byte +0x415
(0x008030E0). The front end's handler (0x005D4090 -> 0x005EBC10) opens
0x005EACB0 (`ONLINE_LOGIN_NUCLEUS_NEW_ACCOUNT_INTRO` /
`ONLINE_LOGIN_NUCLEUS_EXISTING_ACCOUNT_INTRO`) when +0x414 is set. The server
sent no `LAST`, so every sign-in was a first one.

The `pers` reply now carries `LAST` (never below 2): the news date (server
start) when there is news, else the sign-in time, so the news still counts as
new as before. Previous sign-ins are not stored.

## Website and "friend started playing" notifications (2026-12-13, built, not deployed)

`serve --web-origin https://HOST` (with `--tls-cert`) adds the website (`server/src/web/`) on
443 and the HTTP redirect / ACME webroot on 80, in the same process as the lobby: sign up, log
in, change password, friends (through `FriendService`, the same store and mailboxes as the game,
so changes reach a signed-in game at once), notification settings. `FriendService::sign_on`
(called at `pers`) tells a `PresenceObserver`; `push::FriendNotifier` debounces (5 minutes) and
queues Web Push messages for friends who see the player's presence and have notifications on;
a worker thread sends them (`web-push-native` for RFC 8291 encryption, own ES256 VAPID JWT,
`ureq`). Deployment and the security measures: ONLINE-SERVER.md, "Website".

Tested: unit tests (sign-up, log-in look-alike failures and throttling, CSRF/origin refusals,
session rotation, friends shared with the lobby, password change ending other sessions and
game tokens, push encryption decrypted with the RFC 8291 test key, 404/410 removal, debounce),
fuzzing (`web_http`, `web_form`), and a live run on the LAN address with curl (41 checks) plus
a mock push service that decrypted both the test message and the "Alpha is playing" message
sent when `paradise-bot` signed Alpha in through the TLS tunnel; the reconnect sent none.
Not yet tried: a real browser's push service (FCM/Mozilla/Apple) and an iPhone home-screen app.

After an independent security review: connection deadlines on every socket read and write
(`serving::DeadlineStream`; a byte-at-a-time TLS client was held open for hours before, now cut
at 10 s in the handshake and 20 s per request, checked live), port 80 with its own connection
limits, push subscriptions ended with the sessions, secret blocks (shadow requests), a login
guard no stranger can use to lock a player out (`login_guard.rs`, shared with the game), atomic
sign-up places, a change budget per player, one spelling per push endpoint, private addresses
refused after DNS, a 3 s connect timeout for push services, no unknown typed names in the log.
