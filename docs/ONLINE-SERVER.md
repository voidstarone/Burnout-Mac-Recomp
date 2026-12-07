# Running a public online server

How to put `paradise-server` on the internet (for example at
`burnout.example.com`) so anyone with the port can play online. Security
rules it is built against: [ONLINE-SECURITY.md](ONLINE-SECURITY.md). Local
development without TLS: [ONLINE-PROGRESS.md](ONLINE-PROGRESS.md).

## How players reach it

```text
game ──plain TCP──▶ port's TLS proxy ══TLS 1.3══▶ server tcp/21841 ─┬─ redirector
(127.0.0.1)          (on the player's machine)                      ├─ lobby
                                                                    └─ QoS HTTP
game ──UDP──────────────────────────────────────▶ server udp/17553-17555 (QoS)
game ──UDP──────────────────────────────────────▶ server udp/17560 (relay to other players)
```

- Every TCP connection the game makes to the server goes through one TLS 1.3
  port. The runtime sends the game's socket to the front end's local proxy
  (`macos/mac_tunnel.m`), which checks the server certificate like a browser
  (system trust store, host name) and carries the bytes. The first 6 bytes
  inside TLS (`PTN1` + port) tell the server which service the game asked for
  (`server/src/tunnel/mod.rs`).
- UDP goes straight to the server: QoS latency probes, and game traffic
  between players through the relay. Players never see each other's IP
  addresses. The relay ticket that authorises a player's datagrams arrives
  over the TLS lobby connection.
- Players sign up from the game's own sign-up screen. The server keeps
  Argon2id hashes only, and allows 3 new accounts per address per day (1000 in
  total).

## What you need

- A Linux host with a public IPv4 address. 1 CPU and 512 MB RAM are plenty for
  dozens of players (one thread per connection, everything in memory).
- A DNS `A` record: `burnout.example.com` → that address. IPv6 is not used:
  the game only speaks IPv4.
- Firewall openings (cloud security group and host firewall):

  | Protocol | Port | What |
  | --- | --- | --- |
  | TCP | 21841 | TLS tunnel (redirector, lobby, QoS HTTP) |
  | UDP | 17553 | QoS latency probes |
  | UDP | 17554, 17555 | QoS firewall test |
  | UDP | 17560 | relay (game traffic between players) |
  | TCP | 80 | only if certbot uses `--standalone` (certificate issue/renewal) |

- Docker with the compose plugin, and certbot.

## Install

On the server, as root:

```sh
git clone <this repository> /opt/burnout-port
cd /opt/burnout-port/server/deploy

# 1. Data folder, owned by the server's user (uid 10001 in the container).
install -d -m 0750 -o 10001 -g 10001 /srv/paradise

# 2. Certificate. --standalone needs port 80 free; with a web server already
#    on the host use --webroot -w <its root> or --nginx instead.
certbot certonly --standalone -d burnout.example.com

# 3. Hand the certificate to the server, now and after every renewal.
sed -e 's/burnout.example.com/YOUR.DOMAIN/' certbot-deploy-hook.sh \
    > /etc/letsencrypt/renewal-hooks/deploy/paradise-server.sh
chmod 755 /etc/letsencrypt/renewal-hooks/deploy/paradise-server.sh
/etc/letsencrypt/renewal-hooks/deploy/paradise-server.sh

# 4. Settings: the public IPv4 address the DNS name points at.
cp .env.example .env && $EDITOR .env

# 5. Build and start.
docker compose up -d --build
docker compose logs -f
```

The server prints `TLS tunnel listening tcp/0.0.0.0:21841`. Renewals need no
restart: the server rereads the certificate files within a minute of the hook
replacing them, and a half-written pair is refused (the old certificate stays
in use).

## Check it from another machine

```sh
python3 server/deploy/smoke-test.py burnout.example.com
```

It checks the certificate as the game's proxy does, talks to the redirector
and QoS through the tunnel, and sends one UDP probe:

```text
ok   TLS: TLSv1.3, certificate valid for burnout.example.com
ok   redirector: lobby at 203.0.113.10:10901
ok   qos http: probe ticket 2081805490
ok   udp: probe answered, the server sees this machine as 198.51.100.7:54892
all checks passed
```

The smoke test does not reach the relay (UDP 17560): the relay ignores
datagrams without a valid ticket, so there is nothing to answer. Behind a home
router, forward every UDP port in the table above as **UDP** (a TCP-only
forward passes the smoke test's QoS checks and still drops all game traffic).
With two players in a game, `sudo tcpdump -ni any udp port 17560` on the
server shows 44-byte datagrams coming in and 26-byte ones going out; nothing
at all means the port is not forwarded. Symptom in the game: players join,
never see each other, and the host kicks the other player after about 10 s
(`gset KICK=... KICK_REASON=3` in the server log).

A `WARN` about the handed-out address means `PUBLIC_ADDRESS` in `.env` does
not match DNS.

## Players

macOS app: online play uses `burnout.ratbum.com` (the project's server) with
no setup. Another server, or none:

```sh
out/macos/burnout-mac --online-server burnout.example.com   # this run
defaults write dev.plum.burnoutport.macos OnlineServer burnout.example.com   # BurnoutPR.app, for good
defaults write dev.plum.burnoutport.macos OnlineServer off   # stay offline
```

`PORT_ONLINE_SERVER` works too and wins over the user default. A port other
than 21841 goes after a colon (`burnout.example.com:443`). In the game:
Online → sign up, then sign in ("remember me" works).

Android: not yet. The Android front end needs the same TLS proxy (an
`SSLSocket` pump in Java) and a setting for the server name.

## Operating it

- **Data**: `/srv/paradise/accounts.txt` (names, user IDs, Argon2id hashes;
  split-screen companion accounts end with `companion=<owner ID>/<player>`)
  and `login-tokens.txt` (hashes of "remember me" tokens). Back up
  `accounts.txt`; losing `login-tokens.txt` only makes players type their
  password once. Game lists, player settings and keep-alive state are in
  memory and reset on restart.
- **Logs** (`docker compose logs`): connections, the command name of each
  packet a client sends, why connections closed, and `security:` lines for
  failed or throttled logins and refused sign-ups. Never packet contents,
  passwords or tokens (rule 13).
- **Limits**: 1024 TCP connections at once, 16 per address; lobby packets per
  minute, idle timeouts and the relay's rate limits as in local development.
- **Update**: `git pull && docker compose up -d --build` (players are
  disconnected and the game reconnects at its next online action).
- **Accounts by hand**: `docker compose run --rm paradise-server add-account
  NAME --accounts /data/accounts.txt` with the password on standard input,
  while the server is stopped (it does not reread the file).

## Known gaps

- Two players in one Freeburn session: the peer link comes up through the
  relay, but a few seconds later one copy crashes (stack corruption on the
  game's main thread; ONLINE-PROGRESS.md, "Two game copies"). Sign-in,
  sign-up, remember me and solo online Freeburn work.
- "Remember me" keeps one token per user folder whatever the server: a token
  from another server is sent again at every sign-in and refused, which soon
  locks the address out for up to 15 minutes. Workaround: zero
  `Save/AutoLogin.BurnoutParadiseSave` in the user folder.
- Road Rules times and stats are answered but not stored (they need the
  plausibility checks of rule 15).
- The relay is plain UDP; a relayed datagram carries the player's ticket in
  the clear, so someone on the path between a player and the server could
  send datagrams as that player to the same game until the ticket changes at
  the next sign-in.
