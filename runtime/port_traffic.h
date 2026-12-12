#ifndef BURNOUT_PORT_TRAFFIC_H
#define BURNOUT_PORT_TRAFFIC_H
#include <stdint.h>

/* Port patch traffic-density (tools/port_patches.py): more or less traffic
 * than the game chooses (BurnoutParadise.exe 1.1.0.0).
 *
 * Every frame 0x00511BF0 picks a traffic density (free roam: 0.1 at midnight
 * to 0.4 at noon, 0.25 in one online-looking branch at 0x00511C75; events use
 * their own values). It travels 0x00511C4B -> +0x2ECE0 -> 0x0052401D ->
 * +0x49150 -> 0x0077E800, which stores it at obj+0x13AB4 on every path.
 *
 * 0x0074A6E0 (ecx = traffic system, eax = obj; only caller 0x00742DD5, plain
 * ret, result only in memory) turns it into the density the spawner uses:
 *   +0x70D68 = d == 0                     no traffic: the update (0x00748D7C)
 *                                         then clears it (0x00744990)
 *   if +0x70D67 == 0 and |d| > FLT_EPSILON
 *       d = min(d, 0.7 - 0.4 * (N - 9) / 63)   N = +0x3EA10
 *   +0x70D94 = +0x70DA4 = d               effective density
 * N is the number of distinct traffic vehicle models in use (0x00748EBF
 * gathers the u16 ids of 8 lists at +0x557A0 into +0x3E980, at most 72): the
 * more models, the lower the cap (0.7 at 9 models, 0.3 at 72). +0x70D67 is a
 * traffic mode flag read in some 30 places (0x0074880E: !+0x70D5C or
 * +0x70D5D), so the patch leaves it alone.
 *
 * Spawning (0x0074AF50 -> 0x0074BA00) puts about max(n * d, 1) cars on each
 * road section (0x0074A7C0, n from TrafficData) and takes each car from a
 * free list of 400 slots (+0x3DDBC, count +0x3E0DC, filled at 0x00741C2B);
 * with the list empty no car is added. A higher density can therefore never
 * write past the pool: at worst the extra cars are not spawned.
 *
 * With the patch 0x0074A6E0 runs as above and then multiplies the effective
 * density by the percentage, so 100 is the game's own traffic and 200 twice
 * what the game would put on the road, above the model cap. */

#define PORT_TRAFFIC_MAX_PERCENT 1000
#define PORT_TRAFFIC_LOG_PERIOD 300u   /* frames between log lines, 5 s at 60 Hz */

/* Reads PORT_TRAFFIC_PERCENT (0..PORT_TRAFFIC_MAX_PERCENT, default 100) and
 * PORT_TRAFFIC_LOG=1 (every 300 frames: the game's density, the density
 * used, and how many of the 400 pool slots hold a car). Call once at
 * start-up. */
void port_traffic_configure(void);

/* 1 when the percentage differs from 100 or the log is on, and the game's
 * density routine 0x0074A6E0 is replaced by port_traffic_set_density (at
 * 100 it computes exactly what the game does). */
int port_traffic_replaces_density(void);

/* 1 with PORT_TRAFFIC_LOG=1. */
int port_traffic_logging(void);

/* Log only: one car removed by 0x00749C50, called from return_va. */
void port_traffic_car_removed(uint32_t return_va);

/* Does what 0x0074A6E0 does, with the effective density scaled.
 * traffic = ecx, source = eax at the routine's entry. */
void port_traffic_set_density(uint32_t traffic, uint32_t source);

#endif
