# Online play: security and anti-cheat

This is the plan every part of the online server (`server/`) and the port's online runtime
(`runtime/port_online.c`, `runtime/orig_sspi.c`) is built against. A change that conflicts with it
changes this document first.

## The starting fact: the client is not trustworthy

The port is open source. Anyone can change the runtime, the JIT, the translated game code or game
memory while it runs. Client-side anti-cheat (integrity checks, obfuscation, memory scanning) can be
removed by the same person it is meant to stop, so it is not relied on for anything. At most it is a
speed bump that raises the cost of casual cheating, and it is never the only defence.

Security therefore comes from what the **server** decides and checks.

## What we protect, and from whom

| Asset | Threat |
| --- | --- |
| Accounts (login, persona names) | credential stuffing, guessing, takeover, impersonation |
| Players' network addresses | exposure to other players, DoS against a player |
| The server | DoS, malformed packets, resource exhaustion, remote code execution |
| Leaderboards and records (Road Rules times, crash scores, stats) | forged or impossible results |
| Progression and unlocks synced online | forged values |
| Live races and Freeburn sessions | speed/physics hacks, forged results from a modified host, griefing |
| Traffic on the wire | eavesdropping, tampering, server impersonation |

## What the game does on the network (observed)

- Lobby: `pcburnout08.ea.com:21841`, TCP. The game connects at start-up, before any login. With
  the game's SSL switched off the traffic is EA's Lobby framing: 12-byte header (4-character
  command, 4-byte code, 4-byte big-endian total length) and a body of `KEY=value` lines. The first
  two packets are `@tic` (`RC4+MD5-V2`) and the `@dir` redirector request (`VERS`, `SKU=PC`,
  `SLUS`, `SDKVERS=6.4.0.0`, `BUILDDATE`). The `@dir` reply (`ADDR`, `PORT`, `SESS`, `MASK`) sends
  the game to the lobby server proper, an IP address and port. There it sends `addr` (its own
  address and port), `skey` (`SKEY=$` + hex of the constant "Public Key") and `news`
  (`NAME=client.cfg`). The server answers `skey` with its own `SKEY` (16 bytes) and `news` with the
  client configuration (`QOS_PORT`, `QOS_LOBBY`, both optional); the game then reports the lobby as
  connected.
- The connection to the lobby server proper is plain TCP (the game connects to the IP address `@dir`
  gave, not through ProtoSSL's secure mode). The game's RC4+MD5 packet cipher is switched on only
  when the server answers `@tic` with an 84-byte key (code at 0x0087C668); our server never does,
  so no lobby traffic is RC4-encrypted. The connection is therefore unprotected on its own and is
  carried inside the runtime's TLS 1.3 tunnel (rule 3), never sent to the internet as it is.
- That connection uses the game's **own** TLS code (EA DirtySDK ProtoSSL), not Windows Schannel.
  Its ClientHello is **SSL 3.0** offering only **RC4-SHA and RC4-MD5**. Both are broken; neither may
  be used on the internet. rustls (and any maintained TLS library) rightly refuses them.
- After the handshake the game sends `sele` (space-separated fields) and then, on sign-up, `acct`:
  name, e-mail, birth date, gender, country, language, marketing choices, the machine ID (`MAC`)
  and `PASS=~...`. The password is only obfuscated, not encrypted: a keystream keyed by the
  server's `skey` (sent in the clear on the same connection) shifts each character (encoder at
  0x00984AE0, decoder in `server/src/lobby/password.rs`). Anyone who sees the connection can
  recover it, which is one more reason the lobby connection must stay inside TLS (rule 1).
- The machine ID is read through `Netbios` (`NCBASTAT`) as well as `UuidCreateSequential`; the
  runtime answers both with the same random per-run address (`runtime/orig_bridges.c`).
- UPnP: the game multicasts SSDP discovery (239.255.255.250:1900) to have the router open ports.
- The login hashes the UUID node (on Windows the network card's MAC address) with MD5 as a machine ID.
  The runtime gives a random node instead (`UuidCreateSequential` in `runtime/orig_bridges.c`).

## Rules

### Transport

1. **TLS on every connection that leaves the machine.** Every TCP connection to a public server
   goes through the front end's TLS proxy: TLS 1.3 only, from the platform's own TLS stack
   (Network.framework on macOS, `macos/mac_tunnel.m`), with standard certificate verification:
   the certificate must chain to a root in the system trust store and match the configured host
   name, as a browser checks it. The server end is rustls, TLS 1.3 only (`server/src/tunnel/`).
   A Let's Encrypt certificate works and renews without a port update or a server restart.
   Pinning was considered and dropped: a pinned certificate or key breaks every player at renewal
   unless the key is reused. `PORT_ONLINE_CA` replaces the trust store with one given root, for
   test servers; the host name is still checked.
2. The **plaintext development transport** is refused unless `PORT_ONLINE_SERVER` is a
   loopback or private-network IP literal (127/8, 10/8, 172.16/12, 192.168/16). It cannot be pointed
   at a public host by accident. Any other server is reached only through the TLS proxy; without
   it the runtime refuses the connection. `PORT_ONLINE_TLS=1` uses the proxy for a local server
   too.
3. The game's SSL 3.0/RC4 never leaves the machine. Its ProtoSSL connection, and the lobby
   connection to the lobby server proper, are taken over inside the port and carried by the
   front end's TLS 1.3 connection to the server (one per game connection, a 6-byte header inside
   TLS naming the service). The server never speaks SSL 3.0 and never
   answers `@tic`, so the game's RC4 packet cipher stays off.
4. UPnP port mapping is disabled in the port: the relay (next rule) makes open router ports
   unnecessary, and the game should not change the player's router.
5. Game peer-to-peer traffic (UDP) goes **through the server's relay** by default, so players never
   learn each other's IP addresses. Relay sessions carry a per-session key issued by the server;
   unknown or expired keys are dropped.

### Accounts

6. Passwords are stored only as Argon2id hashes. Login is rate-limited per account and per source
   address, with exponential back-off after failures.
7. Sessions use random 256-bit tokens with an expiry, bound to one connection. A token is never
   accepted from a different connection.
   The one exception is the game's "remember me" **login token**, which must outlive the
   connection (the game keeps it in `Save\AutoLogin.BurnoutParadiseSave` and signs in with it,
   instead of a name and password, at the next start). It is a random 256-bit value issued in the
   `auth` reply; the server stores only its hash, never the token. Each token signs in once: using
   it issues a new one and the old one stops working. Tokens expire after 30 days, an account keeps
   at most 4 (the oldest is dropped), and failed token logins are throttled like failed passwords.
   Split screen adds the **companion login** (docs/SPLIT-SCREEN.md): `TOKEN=<token>-<n>` (n 2 to 4)
   signs in to the token owner's companion account for player n, created on first use, and leaves
   the owner's token unused, so the owner's next start still signs in. Companion accounts have no
   usable password, cannot have companions of their own, and each owner has at most three.
   Failed companion logins are throttled like failed token logins.
8. Account and persona names are validated (length, character set, reserved words) on the server.
   Sign-up fields the server does not need (e-mail, birth date, gender) are checked for form and
   not stored.

### Server code

9. `#![forbid(unsafe_code)]` in the server crate. Dependencies are kept few, pinned in `Cargo.lock`
   and audited (`cargo audit`) in CI.
10. Every parser of game traffic has a hard size limit per message and per connection, rejects unknown
   fields instead of guessing, and is fuzzed (`cargo fuzz`) before it is exposed to the internet.
11. Limits on connections per address, messages per second, open sessions and bytes buffered. Above a
   limit the connection is closed, not queued.
12. Servers bind to loopback by default; listening on a public interface is an explicit choice.
13. Logs record security events (failed logins, rejected messages, limit hits, kicks, bans) without
    passwords, tokens or full packet contents. Even the development `serve` log, which dumps
    packets, prints only the field names of `acct`, `auth` and `pass`.

### Anti-cheat (server side)

14. **The server is authoritative for everything it stores**: accounts, friends, progression,
    leaderboards. Nothing the client reports is stored unchecked.
15. **Plausibility checks on every submitted result**, from data extracted from the game's own files
    (road lengths, vehicle top speeds and boost, event layout): a Road Rules time below the physical
    minimum for that road and car class, a crash score above what the vehicle can reach, or stats
    that move faster than gameplay allows are rejected and flagged.
16. **Results from a live session need agreement.** A race result counts only when the participants'
    reports agree; disagreement flags the session. The host is not trusted alone.
17. **Telemetry sampling.** During relayed sessions the server samples position/velocity updates and
    checks them against vehicle limits (top speed, acceleration, teleport distance).
18. **Flags, not instant bans.** Checks add to a per-account trust score. Automatic action is limited
    to rejecting the record; suspensions are a human decision, logged with the evidence.
19. Players can report a session; the report attaches the server's samples of that session.

### Client-side measures (deterrence only)

20. The port reports its build ID and a hash of the translated code at login. The server can refuse
    builds that are known to be broken or cheating. This is easy to fake and only filters casual
    modifications.

## Status

| Item | State |
| --- | --- |
| Plaintext transport restricted to loopback/private addresses (2) | done |
| Capture server binds to loopback, size and connection limits (11, 12) | done |
| `forbid(unsafe_code)` (9) | done |
| TLS 1.3 tunnel, standard certificate verification (1, 3): macOS proxy (Network.framework), server (rustls, certificate reload) | done; Android proxy to do |
| ProtoSSL takeover, game side: `ProtoSSLConnect` (0x00868A40) gets iSecure = 0 for our server (3) | done (development transport and TLS tunnel) |
| Connections per address, in total (11) | done (16 per address, 1024 in all) |
| Sign-ups per address and in total (11) | done (3 per address per day, 1000 per day) |
| Public server log without packet contents (13) | done (`serve --tls-cert`: command names only) |
| UPnP disabled (4) | to do |
| Machine ID from a random UUID node, not the MAC address | done |
| Lobby framing and `KEY=value` parser: size limits, strict grammar, fuzzed (10) | done (`server/src/lobby`, `server/fuzz`) |
| Redirector (`@tic`, `@dir`), lobby handshake (`addr`, `skey`, `news`), connection and packet limits (10, 11) | done |
| Account creation (`acct`): password decoded and stored only as an Argon2id hash, names validated, attempts per connection capped (6, 8) | done |
| Login rate limiting per account and source address (6) | done (`server/src/throttle.rs`) |
| Persistent account storage | done (file, Argon2id hashes and user IDs, mode 0600) |
| Per-user settings (`usld`/`ussv`): form and size checked (10) | done, in memory only (lost on restart) |
| Lobby keep-alive (`~png`), idle timeout, packets per minute (11) | done |
| Relay (5): virtual addresses, per-connection ticket, same-game only, rate limit, fuzzed | built (plain UDP, ticket from the TLS lobby connection); two-player peer link not up yet |
| Game directory, join/leave updates between players | done (`server/src/games.rs`, `lobby/mailboxes.rs`) |
| Sessions, result checks (7, 13–20) | to do, built in with each server component |
