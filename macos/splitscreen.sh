#!/bin/sh
# Several copies of the macOS port on one screen, one controller each.
#
#   macos/splitscreen.sh [--server local|<host>] [--new-logins] [--names <p2>,<p3>,...] <2-8> [burnout-mac options...]
#   e.g. macos/splitscreen.sh 2 --game "<game folder>" --skip-intro
#
# Copy i gets tile i of the screen (--tile i/n: halves for 2, a 2x2 grid for
# 3-4, 3x2 for 5-6, 4x2 for 7-8), controller i (--pad i) and its own user
# folder: copy 1 your normal one, copy i
# ~/Library/Application Support/BurnoutPR-p<i>. Only copy 1 plays music: the
# others start with the music volume at 0 (--music-off) and the Tips option
# off, which quiets the radio DJ (--tips-off); they keep their sound effects. Each copy logs to <user folder>/port.log.
#
# Server: by default (--server local) every copy plays on a server on this
# Mac. The script starts server/target/release/paradise-server with the
# accounts in server/accounts.txt, unless a server already listens on
# 127.0.0.1, and stops the one it started when the copies end; its log is
# <player 1's user folder>/splitscreen-server.log. --server <host> (for
# example burnout.ratbum.com) plays on that server instead. SPLITSCREEN_SERVER
# sets the default.
#
# On the local server player 1 needs its own login there: the script swaps
# player 1's saved login for the one kept in AutoLogin.BurnoutParadiseSave.local-server
# while the copies run, and swaps the normal one back afterwards.
#
# Before starting, every extra player gets a copy of player 1's save
# (Profile.BurnoutParadiseSave: cars, progress, licence), so they drive with
# player 1's cars in player 1's world. Their own saves are overwritten at
# every start; the first one replaced is kept as Profile.BurnoutParadiseSave.own.
#
# Extra players sign in by themselves as companions of player 1's account
# (player 2 of "rat" is "rat-2"). A player folder with no saved login for
# this server gets a companion request: once player 1 has signed in with
# "remember me", the script writes player 1's new login token plus the player
# number into that folder's saved login, and the server answers it with the
# companion's own token. --new-logins makes the request again for every extra
# player (when a companion keeps failing to sign in).
#
# --names gives the extra players' online names, player 2's first, comma
# separated; an empty entry keeps the server's choice ("rat-2"). A name is 3
# to 16 letters, digits, '_' or '-', starting with a letter. The name rides
# along in the companion request (<token>-<player>-<name>): the server names
# a new companion that, or renames the existing one, unless another account
# has the name. A player whose name changed since the last run gets a new
# companion request.
#
# A new player folder also gets a copy of player 1's controls (controls.ini).
# Without one the game picks its default for the Xbox pad every copy is
# shown, which binds no driving keys: the keyboard would work in menus only.
#
# BURNOUT_MAC overrides the executable (default out/macos/burnout-mac);
# SPLITSCREEN_SERVER_EXE and SPLITSCREEN_ACCOUNTS the local server and its
# accounts file (default server/target/release/paradise-server and
# server/accounts.txt; the login tokens live beside the accounts file).
# Stop with Ctrl-C (closes every copy) or quit the copies one by one.
set -eu

usage() {
    echo "usage: $0 [--server local|<host>] [--new-logins] [--names <p2>,<p3>,...] <2-8> [burnout-mac options...]" >&2
    exit 2
}
new_logins=0
names=
server=${SPLITSCREEN_SERVER:-local}
while [ $# -ge 1 ]; do
    case $1 in
        --new-logins) new_logins=1; shift ;;
        --server) [ $# -ge 2 ] || usage; server=$2; shift 2 ;;
        --names) [ $# -ge 2 ] || usage; names=$2; shift 2 ;;
        *) break ;;
    esac
done
[ $# -ge 1 ] || usage
count=$1
shift
case $count in [2-8]) ;; *) usage ;; esac
for arg in "$@"; do
    case $arg in
        --user|--pad|--tile|--music-off|--tips-off) echo "$0: $arg is set per copy by this script" >&2; exit 2 ;;
        --online-server) echo "$0: use --server before the player count" >&2; exit 2 ;;
    esac
done
case $server in
    local) server_address=127.0.0.1 ;;
    ""|-*|*[!A-Za-z0-9.:-]*) echo "$0: bad --server '$server'" >&2; exit 2 ;;
    *) server_address=$server ;;
esac

# player_name <player>: the name --names gives player <player> (2..8), or empty.
player_name() {
    printf '%s\n' "$names" | awk -F, -v field=$(($1 - 1)) '{ print $field }'
}
i=2
while [ "$i" -le "$count" ]; do
    name=$(player_name "$i")
    case $name in
        "") ;;
        [A-Za-z]*[!A-Za-z0-9_-]*) echo "$0: player $i's name '$name' may only have letters, digits, '_' and '-'" >&2; exit 2 ;;
        [A-Za-z]??*) [ ${#name} -le 16 ] || { echo "$0: player $i's name '$name' is longer than 16" >&2; exit 2; } ;;
        *) echo "$0: player $i's name '$name' must start with a letter and have 3 to 16 characters" >&2; exit 2 ;;
    esac
    i=$((i + 1))
done

root=$(cd "$(dirname "$0")/.." && pwd)
exe=${BURNOUT_MAC:-$root/out/macos/burnout-mac}
[ -x "$exe" ] || { echo "$0: $exe not found; build with macos/build-macos.sh" >&2; exit 1; }
support="$HOME/Library/Application Support"
game_dir="AppData/Local/Criterion Games/Burnout Paradise"
player1="$support/BurnoutPR"
profile_name="Save/Profile.BurnoutParadiseSave"
login_name="Save/AutoLogin.BurnoutParadiseSave"
# The game's saved login: the token as text, zero-padded to this size.
login_size=1024
# How long player 1 gets to sign in before the others start without logins.
sign_in_wait=180
# The server's redirector port: the first one the game connects to.
redirector_port=21841
# Which server an extra player's saved login is for, and the name it asked for.
server_marker=splitscreen-server
name_marker=splitscreen-name

user_dir() {
    if [ "$1" -eq 1 ]; then echo "$player1"; else echo "$support/BurnoutPR-p$1"; fi
}

# The token saved in a login file, empty when there is none.
saved_token() {
    [ -f "$1" ] || return 0
    LC_ALL=C tr -d '\000' <"$1" | head -c "$login_size"
}

write_login() {
    mkdir -p "$(dirname "$1")"
    tmp="$1.tmp"
    (umask 077; { printf '%s' "$2"; head -c $((login_size - ${#2})) /dev/zero; } >"$tmp")
    mv "$tmp" "$1"
}

listening() {
    nc -z 127.0.0.1 "$redirector_port" >/dev/null 2>&1
}

# --- cleanup: copies first, then player 1's login, then the server ---------

pids=
server_pid=
player1_login="$player1/$game_dir/$login_name"
local_login="$player1_login.local-server"
# Player 1's normal saved login while the local one is in place.
normal_login="$player1_login.normal"

restore_player1_login() {
    [ -f "$normal_login" ] || return 0
    if [ -f "$player1_login" ]; then mv "$player1_login" "$local_login"; fi
    mv "$normal_login" "$player1_login"
    echo "player 1: normal saved login restored"
}

cleanup() {
    trap - EXIT INT TERM
    # shellcheck disable=SC2086
    if [ -n "$pids" ]; then
        kill $pids 2>/dev/null || true
        # The game writes its saved login while running: wait before swapping.
        wait $pids 2>/dev/null || true
    fi
    restore_player1_login
    if [ -n "$server_pid" ]; then
        kill "$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
        echo "local server stopped"
    fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# --- server ----------------------------------------------------------------

if [ "$server" = local ]; then
    if listening; then
        existing=$(lsof -nP -iTCP:"$redirector_port" -sTCP:LISTEN -t 2>/dev/null | head -n 1 || true)
        echo "using the server already running on 127.0.0.1 (pid ${existing:-?}); restart it after rebuilding the server"
    else
        server_exe=${SPLITSCREEN_SERVER_EXE:-$root/server/target/release/paradise-server}
        accounts=${SPLITSCREEN_ACCOUNTS:-$root/server/accounts.txt}
        [ -x "$server_exe" ] || {
            echo "$0: $server_exe not found; build it with: (cd server && cargo build --release)" >&2
            exit 1
        }
        server_log="$player1/splitscreen-server.log"
        mkdir -p "$player1"
        mkdir -p "$(dirname "$accounts")"
        (cd "$root" && exec "$server_exe" serve --accounts "$accounts") >"$server_log" 2>&1 &
        server_pid=$!
        waited=0
        until listening; do
            if ! kill -0 "$server_pid" 2>/dev/null; then
                server_pid=
                echo "$0: the local server did not start; see $server_log" >&2
                exit 1
            fi
            [ "$waited" -lt 100 ] || { echo "$0: the local server did not open port $redirector_port" >&2; exit 1; }
            sleep 0.1
            waited=$((waited + 1))
        done
        echo "local server: pid $server_pid, log $server_log"
    fi
    # Player 1 signs in to the local server with its own saved login. A
    # normal login left by an interrupted run is already stashed.
    if [ ! -f "$normal_login" ]; then
        mkdir -p "$(dirname "$player1_login")"
        if [ -f "$player1_login" ]; then mv "$player1_login" "$normal_login"; else write_login "$normal_login" ""; fi
        if [ -f "$local_login" ]; then mv "$local_login" "$player1_login"; fi
    fi
fi

# --- player folders --------------------------------------------------------

# Gives player $1 a copy of player 1's controls (new folders only) and save.
prepare_player() {
    game="$(user_dir "$1")/$game_dir"
    mkdir -p "$game/Save"
    if [ -f "$player1/$game_dir/controls.ini" ] && [ ! -f "$game/controls.ini" ]; then
        cp "$player1/$game_dir/controls.ini" "$game/controls.ini"
        echo "player $1: controls copied from player 1"
    fi
    source_profile="$player1/$game_dir/$profile_name"
    target_profile="$game/$profile_name"
    if [ ! -f "$source_profile" ]; then
        echo "player $1: player 1 has no save yet; keeping player $1's own"
        return
    fi
    if [ -f "$target_profile" ] && [ ! -f "$target_profile.own" ] && ! cmp -s "$source_profile" "$target_profile"; then
        mv "$target_profile" "$target_profile.own"
        echo "player $1: own save kept as $target_profile.own"
    fi
    cp "$source_profile" "$target_profile"
    echo "player $1: save copied from player 1"
}

# start_player <player> [burnout-mac options...]
start_player() {
    player=$1
    shift
    user=$(user_dir "$player")
    if [ "$player" -eq 1 ]; then
        "$exe" --user "$user" --online-server "$server_address" --pad 1 --tile "1/$count" "$@" >/dev/null 2>&1 &
    else
        "$exe" --user "$user" --online-server "$server_address" --pad "$player" --tile "$player/$count" --music-off --tips-off "$@" >/dev/null 2>&1 &
    fi
    pids="$pids $!"
    echo "player $player: pid $!, log $user/port.log"
}

# Players 2..n that need a companion request: no saved login, one for
# another server (which the game would retry for ever), or a new name.
needs_login=
i=2
while [ "$i" -le "$count" ]; do
    prepare_player "$i"
    user=$(user_dir "$i")
    login="$user/$game_dir/$login_name"
    marker=$(cat "$user/$server_marker" 2>/dev/null || true)
    old_name=$(cat "$user/$name_marker" 2>/dev/null || true)
    if [ "$new_logins" -eq 1 ] || [ "$marker" != "$server" ] || [ -z "$(saved_token "$login")" ] ||
       [ "$old_name" != "$(player_name "$i")" ]; then
        needs_login="$needs_login $i"
    fi
    i=$((i + 1))
done

token_before=$(saved_token "$player1_login")
start_player 1 "$@"
player1_pid=$!

if [ -n "$needs_login" ]; then
    # Player 1's sign-in uses up the token it starts with and saves a new
    # one; that new token proves the owner for the companion requests.
    echo "waiting for player 1 to sign in (up to ${sign_in_wait} s; tick \"remember me\" if asked)"
    waited=0
    token=
    while [ "$waited" -lt "$sign_in_wait" ] && kill -0 "$player1_pid" 2>/dev/null; do
        current=$(saved_token "$player1_login")
        if [ -n "$current" ] && [ "$current" != "$token_before" ]; then
            token=$current
            break
        fi
        sleep 1
        waited=$((waited + 1))
    done
    for i in $needs_login; do
        user=$(user_dir "$i")
        name=$(player_name "$i")
        if [ -n "$token" ]; then
            write_login "$user/$game_dir/$login_name" "$token-$i${name:+-$name}"
            echo "$name" >"$user/$name_marker"
            echo "player $i: signs in as player 1's companion${name:+ $name}"
        elif [ "$(cat "$user/$server_marker" 2>/dev/null || true)" != "$server" ]; then
            # A login for another server would be retried for ever.
            write_login "$user/$game_dir/$login_name" ""
        fi
        echo "$server" >"$user/$server_marker"
    done
    [ -n "$token" ] || echo "player 1 did not sign in; players$needs_login sign in by hand" >&2
fi

i=2
while [ "$i" -le "$count" ]; do
    # Copies starting at the same moment compete for CPU and disk while
    # loading; a short gap lets each get going.
    sleep 4
    start_player "$i" "$@"
    i=$((i + 1))
done

# shellcheck disable=SC2086
wait $pids || true
