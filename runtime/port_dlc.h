#ifndef BURNOUT_PORT_DLC_H
#define BURNOUT_PORT_DLC_H
/* Downloadable vehicle packs of the Ultimate Box (BurnoutParadise.exe 1.1.0.0).
 *
 * The game keeps one "owned" byte per store pack at 0x0100EFB4 (38 packs).
 * 0x006F8010 initialises it: the packs the Ultimate Box includes start owned,
 * the paid ones start at 0; 0x006F8CB0 later copies entitlements from EA's
 * online store into it. EA's store for this title is gone, so packs bought
 * back then can no longer be restored.
 *
 * Packs 23..37 are the 15 paid DLC cars, one pack per car (the car-to-pack
 * map is 0x006FC030; 0x004EBDA0 groups them as 23..26, 27..35 and 36..37).
 * The game awards the cars of owned packs itself in 0x0050C280. Pack 22
 * ("Time Savers", every base-game car) and the non-vehicle packs are left
 * alone.
 *
 * PORT_DLC_CARS=0 turns this off; the default is on. */

/* Reads PORT_DLC_CARS. Call once at start-up. */
void port_dlc_configure(void);

/* Marks the DLC car packs owned, when enabled. Called at the entry of the
 * game's grant routine 0x0050C280, before it reads the owned bytes. */
void port_dlc_own_car_packs(void);

#endif
