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
- Players sign up from the game's own sign-up screen or on the website. The
  server keeps Argon2id hashes only, and allows 3 new accounts per address per
  day (1000 in total), counted together for both.
- The website at `https://burnout.example.com` (same process, same accounts
  and friends): sign up, log in, change or reset a forgotten password with a
  recovery code, manage friends, and turn on
  notifications for when a friend starts playing (see "Website" below).

## What you need

- A Linux host with a public IPv4 address. 1 CPU and 512 MB RAM are plenty for
  dozens of players (one thread per connection, everything in memory).
- A DNS `A` record: `burnout.example.com` → that address. IPv6 is not used:
  the game only speaks IPv4.
- Firewall openings (cloud security group and host firewall):

  | Protocol | Port | What |
  | --- | --- | --- |
  | TCP | 21841 | TLS tunnel (redirector, lobby, QoS HTTP) |
  | TCP | 443 | website (HTTPS) |
  | TCP | 80 | website redirect to HTTPS, and certbot's HTTP-01 challenges |
  | UDP | 17553 | QoS latency probes |
  | UDP | 17554, 17555 | QoS firewall test |
  | UDP | 17560 | relay (game traffic between players) |

  Behind a home router, forward **TCP** 21841, 443 and 80 and **UDP** 17553,
  17554, 17555 and 17560 to the server.

- Docker with the compose plugin, and certbot.

## Install

On the server, as root:

```sh
git clone <this repository> /opt/burnout-port
cd /opt/burnout-port/server/deploy

# 1. Data folder, owned by the server's user (uid 10001 in the container),
#    and certbot's webroot inside it.
install -d -m 0750 -o 10001 -g 10001 /srv/paradise
install -d -m 0755 /srv/paradise/acme

# 2. Let the server's unprivileged user bind ports 80 and 443 (the container
#    runs as uid 10001 with every capability dropped, so it cannot otherwise).
echo 'net.ipv4.ip_unprivileged_port_start=80' > /etc/sysctl.d/60-paradise-web.conf
sysctl --system

# 3. Certificate. The first one with --standalone (nothing on port 80 yet).
certbot certonly --standalone -d burnout.example.com

# 4. Hand the certificate to the server, now and after every renewal.
sed -e 's/burnout.example.com/YOUR.DOMAIN/' certbot-deploy-hook.sh \
    > /etc/letsencrypt/renewal-hooks/deploy/paradise-server.sh
chmod 755 /etc/letsencrypt/renewal-hooks/deploy/paradise-server.sh
/etc/letsencrypt/renewal-hooks/deploy/paradise-server.sh

# 5. Settings: the public IPv4 address and the DNS name.
cp .env.example .env && $EDITOR .env

# 6. Build and start.
docker compose up -d --build
docker compose logs -f

# 7. Renewals from now on go through the server's port 80 (webroot), since
#    --standalone can no longer bind it.
certbot certonly --webroot -w /srv/paradise/acme -d burnout.example.com --force-renewal
certbot renew --dry-run
```

The server prints `TLS tunnel listening tcp/0.0.0.0:21841`, `website
https://burnout.example.com listening tcp/0.0.0.0:443` and `website redirect
listening tcp/0.0.0.0:80`. Renewals need no restart: the server rereads the
certificate files within a minute of the hook replacing them (tunnel and
website alike), and a half-written pair is refused (the old certificate
stays in use).

If you would rather not lower `ip_unprivileged_port_start`, leave step 2
out, set `WEB_PORT=8443` and `WEB_REDIRECT_PORT=8080` in `.env`, and have the
router forward external TCP 443 to 8443 and 80 to 8080 (certbot's challenge
still arrives on external port 80).

### Adding the website to a running server

For a server installed before the website existed (as burnout.ratbum.com):

```sh
cd /opt/burnout-port && git pull && cd server/deploy
install -d -m 0755 /srv/paradise/acme
echo 'net.ipv4.ip_unprivileged_port_start=80' > /etc/sysctl.d/60-paradise-web.conf
sysctl --system
echo 'DOMAIN=burnout.example.com' >> .env      # plus WEB_PORT/WEB_REDIRECT_PORT if not 443/80
docker compose up -d --build                  # takes ports 443 and 80
certbot certonly --webroot -w /srv/paradise/acme -d burnout.example.com --force-renewal
certbot renew --dry-run
```

Then forward TCP 443 and 80 on the router to the server, and run the smoke
test below from outside. `--force-renewal` issues one new certificate so that
certbot records the webroot method for future renewals (with certbot 2.3 or
later, `certbot reconfigure --cert-name burnout.example.com --webroot
--webroot-path /srv/paradise/acme` does the same without a renewal).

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
ok   website: https://burnout.example.com/ with HSTS, CSP and frame protection
ok   website: service worker served
ok   http: port 80 redirects to https://burnout.example.com
all checks passed
```

`--no-web` skips the website checks, `--web-port`/`--http-port` test other
ports.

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

## Website

`https://burnout.example.com`, served by the same process
(`server/src/web/`, `--web-origin`). One account works in the game and on the
site: both use the same account, friends, login-token and push files, through
the same in-memory stores, so a friend request made on the site shows in the
game's Friends menu at once and the other way round.

- **Pages**: sign up, log in / log out, forgot password, account (change
  password, new recovery code, log out everywhere), friends (send, accept, decline, cancel, remove, block, unblock;
  who is online), notifications (on/off for the account, this device on/off,
  test, remove all devices). Server-rendered HTML; the one script,
  `/app.js`, handles the browser's Push API. A web app manifest and icons make
  it installable, which iPhone and iPad need for notifications (Share → Add to
  Home Screen, iOS 16.4 or later).
- **Notifications**: when a player signs in to the lobby in the game, each
  friend (friends both ways, no block either way) who has notifications on
  gets a Web Push message ("Rat is playing Burnout Paradise"). A reconnect
  within 5 minutes, or a second connection, sends nothing. Standard Web Push
  (RFC 8030, payload encrypted per RFC 8291, VAPID per RFC 8292), sent from a
  background thread so the lobby never waits. A push service answering 404 or
  410 has its subscription removed.
- **VAPID key**: made on first start in `/srv/paradise/vapid-key.txt`
  (mode 0600). Keep it and back it up: a new key makes every browser's
  subscription useless (players would have to turn notifications on again).
  It is never in the repository or the logs.

Security measures (rules in [ONLINE-SECURITY.md](ONLINE-SECURITY.md)):

- TLS 1.3 only, the tunnel's certificate; HSTS (2 years). Port 80 serves
  nothing but a redirect to the configured origin (never to the `Host` sent)
  and ACME challenge files.
- Only requests naming the site in `Host` are answered (421 otherwise).
- Passwords: Argon2id as in the game; web-set passwords 8 to 29 printable
  ASCII characters (the game's limit) and not the name. At most 2 hashes run
  at once (each takes about 19 MiB); more wait, then get 503.
- Sessions: a random 256-bit token in a `__Host-session` cookie (`Secure`,
  `HttpOnly`, `SameSite=Lax`, 14 days); only its BLAKE2s hash is stored
  (`web-sessions.txt`, 0600), at most 8 per player. A new token at every
  log-in (no session fixation); log-out ends it on the server. A password
  change or "log out everywhere" ends every other web session, the game's
  "remember me" tokens and every notification subscription of the account.
- Recovery codes (accounts keep no e-mail): 20 symbols of Crockford base 32
  (100 random bits), one per account, shown once at sign-up, after a reset,
  and when the player asks the account page for a new one (which needs the
  current password). Only the BLAKE2s hash is stored (`recovery-codes.txt`,
  0600). "Forgot password" takes name, code and new password; it ends
  everything a password change ends and replaces the code. Wrong codes count
  in the login throttle with wrong passwords, and a wrong code and an
  unknown name get the same answer.
- CSRF: every POST needs a token that is a keyed MAC of the visitor's own
  cookie, must come from the site's origin (`Origin`, else `Sec-Fetch-Site`)
  and must be a form; otherwise 403 and nothing happens.
- Rate limits: log-ins share the game's throttle (`login_guard.rs`: per
  address, per account and address, and per account with a large allowance;
  growing lockouts). An address the player logged in from in the last 30
  days is never locked out by other people's guesses, so nobody can keep a
  player out. Sign-ups share the game's limit (3 per address per day, places
  taken atomically). Taken names at sign-up and unknown names in friend
  requests count in a probe throttle. Each player may make 30 changes
  (friends, notifications) at once, then one per 10 s.
- Blocks stay secret: a blocked player's request shows as pending on their
  side and never reaches the blocker; another player's full list answers
  like any request.
- No account probing: a wrong password and an unknown name get the same
  answer, in the same time; "add friend" answers the same whether the name
  exists or not. (A sign-up must say a name is taken, and a sent request shows
  in one's own list, as in the game; both are throttled.)
- Strict HTTP: GET/HEAD/POST only, head ≤ 8 KiB, body ≤ 8 KiB, one
  `Content-Length`, no `Transfer-Encoding`, CRLF only; forms ≤ 12 fields;
  absolute deadlines checked on every socket read and write (TLS handshake
  10 s, each request 20 s), so slow-trickling clients are cut off; 512
  connections, 16 per address, and the same again for port 80. Fuzzed
  (`server/fuzz`: `web_http`, `web_form`).
- Headers: CSP (`default-src 'none'`, own script and style only, no inline
  code, `frame-ancestors 'none'`), `X-Frame-Options`, `nosniff`,
  `Referrer-Policy: no-referrer`, COOP/CORP, `Cache-Control: no-store` on
  pages. Every value in a page is HTML-escaped.
- Push endpoints (URLs the server POSTs to) must be HTTPS on port 443 at a
  known push service (FCM, Mozilla, Apple, Windows), spelled as browsers do
  (lowercase, no port); no redirects followed, no proxy, and host names that
  resolve to private, loopback, link-local or shared addresses are refused;
  this keeps the server from being pointed into its own network. A push
  service gets 3 s to accept a connection.
- Logs: method, path and status only; never passwords, tokens, cookies,
  push endpoints or keys. A failed log-in names the account only when it
  exists.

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
  split-screen companion accounts end with `companion=<owner ID>/<player>`),
  `login-tokens.txt` (hashes of "remember me" tokens), `friends.txt`,
  `push-subscriptions.txt`, `vapid-key.txt`, `web-sessions.txt` (hashes of
  website sessions) and `recovery-codes.txt` (hashes of forgotten-password
  codes). Back up `accounts.txt`, `friends.txt`, `recovery-codes.txt`,
  `push-subscriptions.txt` and `vapid-key.txt`; losing `login-tokens.txt` or
  `web-sessions.txt` only makes players log in once more. Game lists, player settings and keep-alive state are in
  memory and reset on restart.
- **Logs** (`docker compose logs`): connections, the command name of each
  packet a client sends, why connections closed, website requests (method,
  path, status), `[push]` deliveries, and `security:` lines for failed or
  throttled logins, refused sign-ups and refused website forms. Never packet contents,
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
