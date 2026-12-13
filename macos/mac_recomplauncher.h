/* What RecompLauncher (https://recomplauncher.com) tells a game it starts,
 * through the environment. See recomplauncher.json at the top of the tree. */
#ifndef MAC_RECOMPLAUNCHER_H
#define MAC_RECOMPLAUNCHER_H

/* 1 when RecompLauncher started this process (RECOMPLAUNCHER=1). It installs
 * and updates the app, and keeps everything the game writes in its data
 * folder, so the game remembers nothing in the user defaults then. */
int mac_recomplauncher_active(void);

/* The folder for everything the game writes (RECOMPLAUNCHER_DATA), or NULL
 * when it is not set. */
const char *mac_recomplauncher_data(void);

/* 1 when Play was pressed in the launcher's Big Picture mode, which players
 * expect to open in full screen (RECOMPLAUNCHER_MODE=bigpicture). */
int mac_recomplauncher_big_picture(void);

#endif
