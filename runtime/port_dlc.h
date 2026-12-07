#ifndef BURNOUT_PORT_DLC_H
#define BURNOUT_PORT_DLC_H
#include <stdint.h>

/* Downloadable vehicle packs of the Ultimate Box (BurnoutParadise.exe 1.1.0.0).
 *
 * The game keeps one "owned" byte per store pack at 0x0100EFB4 (38 packs).
 * 0x006F8010 initialises it: the packs the Ultimate Box includes start owned,
 * the paid ones start at 0; 0x006F8CB0 later copies entitlements from EA's
 * online store into it and adds to the entitlement counter 0x0100F010. EA's
 * store for this title is gone, so packs bought back then can no longer be
 * restored.
 *
 * Packs 23..37 are the 15 paid DLC cars, one pack per car (the car-to-pack
 * map is 0x006FC030; 0x004EBDA0 groups them as 23..26, 27..35 and 36..37):
 * the Legendary, Toy and Boost Special cars. The game awards the cars of
 * owned packs itself in 0x0050C280(game): when a profile is loaded
 * (0x00508A5B) and whenever the counter 0x0100F010 differs from the one the
 * profile last saw (game+0x22EB0, checked at 0x00507FFB). Pack 22
 * ("Time Savers", every base-game car) and the non-vehicle packs are left
 * alone.
 *
 * Licence rank: signed byte game+0x210, saved with the profile (0 Learner,
 * 1 D, 2 C, 3 B, 4 A, 5 Burnout, 6 Elite; PROGRESSION.DAT holds the wins each
 * rank needs). The rank-up routine 0x005085C0 stores it there and then calls
 * 0x0050BE90 with the game object in ESI. The rank never goes down, so once a
 * profile holds the Burnout License the packs are owned on every later start
 * and the cars stay in the garage.
 *
 * PORT_DLC_CARS chooses when the packs are owned:
 *   unset, "licence"  once the profile holds the Burnout License (default)
 *   "1", "always"     from the start
 *   "0"               never: the game's own ownership */

/* Reads PORT_DLC_CARS. Call once at start-up. */
void port_dlc_configure(void);

/* Marks the DLC car packs owned when the mode allows it for this profile.
 * Called at the entry of the game's grant routine 0x0050C280, before it reads
 * the owned bytes; game is its stack argument. */
void port_dlc_own_car_packs(uint32_t game);

/* Called at the entry of 0x0050BE90, right after a licence rank-up (game in
 * ESI). On reaching the Burnout License it bumps the entitlement counter, so
 * the game's next update runs 0x0050C280 and awards the cars. */
void port_dlc_licence_changed(uint32_t game);

#endif
