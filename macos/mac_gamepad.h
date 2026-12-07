#ifndef BURNOUT_MAC_GAMEPAD_H
#define BURNOUT_MAC_GAMEPAD_H
/* Game controllers on macOS (GameController framework) for the image's
 * XInput controller 0 (port_set_gamepad_state, android/jni/port_host_api.h).
 *
 * Each copy of the game reads one controller: the `slot`-th one connected
 * (1 = first). Two copies started with --pad 1 and --pad 2 each drive their
 * own game, which is what side-by-side windows on one Mac need. Controllers
 * are read while the window is in the background too.
 *
 * A copy keeps the controller it took until that controller disconnects;
 * then it takes whatever controller is `slot`-th at the next change. Pads
 * are numbered in the order the system lists them, which is the order they
 * connected. */

/* Starts watching controllers. slot 0 = read none (keyboard only). Call on
 * the main thread, once. */
void mac_gamepad_start(unsigned slot);

#endif
