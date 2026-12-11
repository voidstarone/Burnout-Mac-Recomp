/* macOS Game Mode while any copy of the game runs (macos/mac_game_mode.h).
 *
 * macOS turns Game Mode on by itself only for a game in native full screen;
 * the tiled split-screen copies and windowed play never get it. Xcode's
 * gamepolicyctl can force it ("set on") and hand the choice back ("set
 * auto"), without administrator rights.
 *
 * Several copies run at once, and any of them may be the last to quit, crash
 * or be killed (macos/splitscreen.sh ends them with SIGTERM). So each copy
 * starts a detached helper shell that
 *   1. under a lock, notes this copy in <state>/pids/<pid> and, when no copy
 *      forced Game Mode yet and the policy is automatic, forces it on and
 *      leaves <state>/forced;
 *   2. waits for this copy's process to end;
 *   3. under the lock, removes its note and those of copies that died, and
 *      when none is left and <state>/forced exists, sets the policy back to
 *      automatic.
 * <state> is $TMPDIR/burnout-game-mode. A policy the user set (on or off) is
 * never changed. xcrun runs only when a developer directory is selected, so a
 * Mac without Xcode never sees an install prompt. */
#include "mac_game_mode.h"

#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

extern char **environ;

static const char kHelper[] =
    "dir=$1; pid=$2\n"
    "ctl() { /usr/bin/xcrun gamepolicyctl game-mode \"$@\" 2>/dev/null; }\n"
    "/usr/bin/xcode-select -p >/dev/null 2>&1 || exit 0\n"
    "/usr/bin/xcrun --find gamepolicyctl >/dev/null 2>&1 || exit 0\n"
    "mkdir -p \"$dir/pids\" || exit 0\n"
    "prune='for f in \"$1\"/pids/*; do [ -e \"$f\" ] || continue; kill -0 \"${f##*/}\" 2>/dev/null || rm -f \"$f\"; done'\n"
    "/usr/bin/lockf \"$dir/lock\" /bin/sh -c \"$prune\"'\n"
    "  : >\"$1/pids/$2\"\n"
    "  [ -f \"$1/forced\" ] && exit 0\n"
    "  /usr/bin/xcrun gamepolicyctl game-mode status 2>/dev/null | grep -q \"currently automatic\" || exit 0\n"
    "  /usr/bin/xcrun gamepolicyctl game-mode set on >/dev/null 2>&1 && : >\"$1/forced\"' sh \"$dir\" \"$pid\"\n"
    "while kill -0 \"$pid\" 2>/dev/null; do sleep 2; done\n"
    "/usr/bin/lockf \"$dir/lock\" /bin/sh -c 'rm -f \"$1/pids/$2\"; '\"$prune\"'\n"
    "  [ -n \"$(ls -A \"$1/pids\")\" ] && exit 0\n"
    "  [ -f \"$1/forced\" ] || exit 0\n"
    "  rm -f \"$1/forced\"\n"
    "  /usr/bin/xcrun gamepolicyctl game-mode set auto >/dev/null 2>&1' sh \"$dir\" \"$pid\"\n";

void mac_game_mode_begin(void) {
    const char *off = getenv("PORT_GAME_MODE");
    if (off && off[0] == '0') return;
    const char *tmp = getenv("TMPDIR");
    char dir[1024], pid[32];
    snprintf(dir, sizeof dir, "%s/burnout-game-mode", tmp && *tmp ? tmp : "/tmp");
    snprintf(pid, sizeof pid, "%d", (int)getpid());
    char *argv[] = { "sh", "-c", (char *)kHelper, "sh", dir, pid, NULL };

    /* Own session: a Ctrl-C in the terminal must not stop the helper before
     * it has handed the policy back. */
    posix_spawnattr_t attr;
    posix_spawnattr_init(&attr);
    posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSID | POSIX_SPAWN_SETSIGDEF);
    sigset_t all;
    sigfillset(&all);
    posix_spawnattr_setsigdefault(&attr, &all);
    pid_t child;
    if (posix_spawn(&child, "/bin/sh", NULL, &attr, argv, environ))
        fprintf(stderr, "PORT_NOTE Game Mode helper did not start\n");
    posix_spawnattr_destroy(&attr);
}
