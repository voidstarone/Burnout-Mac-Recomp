/* macOS Game Mode while any copy of the game runs. */
#ifndef MAC_GAME_MODE_H
#define MAC_GAME_MODE_H

/* Forces Game Mode on for as long as this process or another copy of the game
 * runs, then gives the system back its automatic choice. Does nothing when
 * the policy was not automatic (the user chose on or off), without Xcode's
 * gamepolicyctl, or with PORT_GAME_MODE=0. Returns at once. */
void mac_game_mode_begin(void);

#endif
