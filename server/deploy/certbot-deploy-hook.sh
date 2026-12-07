#!/bin/sh
# certbot deploy hook: copies the renewed certificate where paradise-server
# reads it, owned by its user (uid 10001 in the container). The server
# notices the new files within a minute; no restart, nobody is disconnected.
#
# Install: copy to /etc/letsencrypt/renewal-hooks/deploy/paradise-server.sh,
# chmod 755, and set DOMAIN and DATA_DIR below. Run it once by hand after the
# first `certbot certonly`.
set -eu
DOMAIN=${DOMAIN:-burnout.example.com}
DATA_DIR=${DATA_DIR:-/srv/paradise}
SERVER_UID=10001

case " ${RENEWED_DOMAINS:-$DOMAIN} " in
*" $DOMAIN "*) ;;
*) exit 0 ;;
esac
live=/etc/letsencrypt/live/$DOMAIN
mkdir -p "$DATA_DIR/tls"
# Key first, chain last: the server reloads when it sees either change, and a
# half-finished pair is refused (the old certificate stays in use).
install -m 0600 -o "$SERVER_UID" -g "$SERVER_UID" "$live/privkey.pem" "$DATA_DIR/tls/privkey.pem.new"
install -m 0644 -o "$SERVER_UID" -g "$SERVER_UID" "$live/fullchain.pem" "$DATA_DIR/tls/fullchain.pem.new"
mv "$DATA_DIR/tls/privkey.pem.new" "$DATA_DIR/tls/privkey.pem"
mv "$DATA_DIR/tls/fullchain.pem.new" "$DATA_DIR/tls/fullchain.pem"
