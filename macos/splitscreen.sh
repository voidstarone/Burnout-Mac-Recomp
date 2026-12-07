#!/bin/sh
# Several copies of the macOS port on one screen, one controller each.
#
#   macos/splitscreen.sh <2-4> [burnout-mac options...]
#   e.g. macos/splitscreen.sh 2 --game "<game folder>" --skip-intro
#
# Copy i gets tile i of the screen (--tile i/n: halves for 2, quarters for 3
# and 4), controller i (--pad i) and its own user folder: copy 1 your normal
# one, copy i ~/Library/Application Support/BurnoutPR-p<i> (its own save and
# sign-in; sign each copy in with a different account). Only copy 1 plays
# sound. Each copy logs to <user folder>/port.log.
#
# A new player folder gets a copy of player 1's controls (controls.ini).
# Without one the game picks its default for the Xbox pad every copy is
# shown, which binds no driving keys: the keyboard would work in menus only.
#
# BURNOUT_MAC overrides the executable (default out/macos/burnout-mac).
# Stop with Ctrl-C (closes every copy) or quit the copies one by one.
set -eu

usage() {
    echo "usage: $0 <2-4> [burnout-mac options...]" >&2
    exit 2
}
[ $# -ge 1 ] || usage
count=$1
shift
case $count in 2|3|4) ;; *) usage ;; esac
for arg in "$@"; do
    case $arg in
        --user|--pad|--tile|--mute) echo "$0: $arg is set per copy by this script" >&2; exit 2 ;;
    esac
done

root=$(cd "$(dirname "$0")/.." && pwd)
exe=${BURNOUT_MAC:-$root/out/macos/burnout-mac}
[ -x "$exe" ] || { echo "$0: $exe not found; build with macos/build-macos.sh" >&2; exit 1; }
support="$HOME/Library/Application Support"
game_dir="AppData/Local/Criterion Games/Burnout Paradise"
controls="$support/BurnoutPR/$game_dir/controls.ini"

pids=
stop() {
    trap - INT TERM
    # shellcheck disable=SC2086
    [ -n "$pids" ] && kill $pids 2>/dev/null || true
}
trap stop INT TERM

i=1
while [ "$i" -le "$count" ]; do
    if [ "$i" -eq 1 ]; then
        user="$support/BurnoutPR"
        "$exe" --user "$user" --pad 1 --tile "1/$count" "$@" >/dev/null 2>&1 &
    else
        user="$support/BurnoutPR-p$i"
        mkdir -p "$user/$game_dir"
        if [ -f "$controls" ] && [ ! -f "$user/$game_dir/controls.ini" ]; then
            cp "$controls" "$user/$game_dir/controls.ini"
            echo "player $i: controls copied from player 1"
        fi
        "$exe" --user "$user" --pad "$i" --tile "$i/$count" --mute "$@" >/dev/null 2>&1 &
    fi
    pids="$pids $!"
    echo "player $i: pid $!, log $user/port.log"
    i=$((i + 1))
    # Copies starting at the same moment compete for CPU and disk while
    # loading; a short gap lets each get going.
    [ "$i" -le "$count" ] && sleep 4
done

# shellcheck disable=SC2086
wait $pids
