#ifndef BURNOUT_PORT_AUTOLOGIN_H
#define BURNOUT_PORT_AUTOLOGIN_H
/* Clears a saved login the online server refused.
 *
 * With "remember me" ticked the game keeps the server's login token in
 * Save\AutoLogin.BurnoutParadiseSave and, at the next start, signs in with
 * `auth TOKEN=<token>` instead of asking for name and password. The server
 * ends every token of an account when its password is changed or reset
 * (server/src/web/account.rs), and refuses a token it no longer knows with
 * reply code `pass`. The game then shows "username & password combination
 * doesn't exist" and keeps signing in with the same token: the player never
 * gets the prompt back, and every retry counts in the server's login
 * throttle.
 *
 * The runtime sees the lobby stream it carries (plain text between the game
 * and the runtime; the TLS tunnel is outside it). When an `auth` request
 * that carried a TOKEN is answered with `pass`, it overwrites the saved
 * login with zeros, as the game itself does when "remember me" is off
 * (message 0x31, 0x005D4090), so the next sign-in asks for the password.
 * Only the token form is acted on: a mistyped password leaves the file
 * alone. Companion sign-ins of split screen (`TOKEN=<owner token>-<n>`)
 * count too: their file holds a dead token as well. */
#include <stddef.h>

/* The host folder that holds the guest user's AppData (the port's user
 * root). Called once at start-up; until then nothing is cleared. */
void port_autologin_configure(const char *user_root);

/* Data the game sent on stream socket `fd`. */
void port_autologin_observe_sent(int fd, const void *data, size_t length);

/* Data the game received on stream socket `fd`. */
void port_autologin_observe_received(int fd, const void *data, size_t length);

/* The socket was closed: forget its partial packets. */
void port_autologin_forget(int fd);

#endif
