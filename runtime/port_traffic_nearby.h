#ifndef BURNOUT_PORT_TRAFFIC_NEARBY_H
#define BURNOUT_PORT_TRAFFIC_NEARBY_H
#include <stdint.h>

/* Port patch traffic-nearby (tools/port_patches.py): the 400 traffic cars go
 * to the roads around the player rather than evenly over the whole traffic
 * area (BurnoutParadise.exe 1.1.0.0). See port_traffic.h for the density.
 *
 * The game spawns traffic per road section of TrafficData ([+0x70DC8]; the
 * section with index i is [[+0x70DC8]+0xC][i]) at two places, both of which
 * ask 0x0074A7C0 (ecx = traffic system, eax = n, the lane's u16 at
 * [section+0x28]+lane*4+2) how many cars a lane gets, from n and the spawn
 * density +0x70DA4; nothing else calls 0x0074A7C0:
 *   0x0074AF50(traffic, section index, world)  stdcall, fills a section
 *       that joined the traffic area (called per section at 0x0074A8BD)
 *   0x00749A00 (esi = traffic, edx = section index, [esp+4] = lane)
 *       the time to the next car entering a lane (callers 0x007498DB,
 *       0x007499AC, 0x0074AA6C)
 * Both run from the frame's spawn pass 0x0074A880 (edi = traffic, [esp+4] =
 * new sections, [esp+8] = world; callers 0x0074316B, 0x00748D94).
 *
 * Positions:
 *   section  lanes [section+0x10] (0x30 bytes each; +0 first cross-section,
 *            u8 +4 cross-section count, read by 0x0073F740), cross-sections
 *            [section+0x14] (0x20 bytes: two edge points, vec4 each; the lane
 *            point is their middle, 0x00414740). The patch takes the middle
 *            of lane 0's first and last cross-sections.
 *   player   world+0xC490 + [world+0xECF0]*0x530 (index -1: none), or
 *            +0x71D50 when +0x71E60 has bit 0x4000: the point the game
 *            centres the traffic area on (0x007495EA..0x00749608).
 *   car      slot s (0..399, record +0x28500 + s*0x80) is at
 *            +0x372B0 + s*0x40, the last row of its matrix (the jam trimmer
 *            measures it against the player at 0x0074A308); free slots are
 *            the u16 ids at +0x3DDBC, count +0x3E0DC (taken at 0x0074BAFE).
 *
 * With the patch, on entry to 0x0074AF50 and 0x00749A00 the spawn density
 * is the game's (the value the density routine 0x0074A6E0 last stored)
 * times a factor for the section's distance from the player: 2 within
 * 100 m, 0.25 from 250 m, linear in between (distance across the ground).
 * Nearer sections then get more cars and their lanes refill sooner, far
 * ones fewer and later, so more of the pool is free for the roads in view.
 * The pool is still checked for empty (0x0074BAEB), and every lane keeps at
 * least one car where the game gives it one (0x0074A7C0). The only other
 * reader of +0x70DA4 (0x00742782) tests it for > 0, which the factor keeps. */

/* What limits traffic above about 500% (PORT_TRAFFIC_LOG shows it):
 *   lane entries  the entry loop in 0x0074A880 (0x0074A8F0..0x0074AA95) keeps
 *                 a timer per lane entry (+0x56068, list +0x55868, count
 *                 +0x56868). When it runs out a car is tried (0x0074BA00 at
 *                 0x0074AA60) only if the lane's newest car (+0x3EC88) is
 *                 at least 2.0 (.rdata 0x00A62020, shared by some 500
 *                 instructions) x lane+0x24 along (0x0074AA3E..0x0074AA49);
 *                 either way the timer restarts (0x00749A00 at 0x0074AA6C)
 *                 at 60 / max(n * d, 1e-15) x (0.8 + 0.4 x (r - 1)) for a
 *                 random r in [1, 2). lane+0x28 / lane+0x24 x n * d / 60 is
 *                 the fill count (0x0074B04B..0x0074B081), so n * d reads as
 *                 cars per minute, lane+0x24 as speed and lane+0x28 as
 *                 length: the gate is a 2 s headway, at most 30 cars a
 *                 minute per lane entry whatever the density. A section is
 *                 filled at the density only when it joins the traffic area.
 *   spacing       each frame (0x0074CFB3) 0x0074F440 marks a car for removal
 *                 (0x0074F557) when it is closer than a threshold held in
 *                 run-time data (0x01116230, not in the file) to the car
 *                 ahead of it (+0x34D00 + slot * 0x10).
 * The gate is mid-function and the macOS JIT patches only at function
 * entry, so the patch leaves both alone; the log counts entries held back:
 * 0x00749A00 returning to 0x0074AA71 (timer ran out) against 0x0074BA00
 * returning to 0x0074AA65 (car tried); 0x0074BA00 returning to 0x0074B214
 * is a fill.
 *
 * Reads PORT_TRAFFIC_NEARBY=1 (off by default). Call once at start-up,
 * after port_traffic_configure. */
void port_traffic_nearby_configure(void);

/* 1 when the spawn pass 0x0074A880 is hooked: the patch is on, or
 * PORT_TRAFFIC_LOG=1 (every 300 passes a line on how near the cars are). */
int port_traffic_nearby_watches(void);

/* 1 when 0x0074AF50 and 0x00749A00 scale the density (PORT_TRAFFIC_NEARBY=1). */
int port_traffic_nearby_enabled(void);

/* Log counters, while port_traffic_nearby_watches: at 0x00749A00 and at
 * 0x0074BA00, with the return address ([esp]). */
void port_traffic_nearby_lane_timer(uint32_t return_va);
void port_traffic_nearby_add_car(uint32_t return_va);

/* At 0x0074A880: notes where the player is for this frame's spawning.
 * traffic = edi, world = [esp+8]. */
void port_traffic_nearby_frame(uint32_t traffic, uint32_t world);

/* The spawn density +0x70DA4 as the game last stored it, without this
 * patch's per-section factor (the value in memory while the patch is off). */
float port_traffic_spawn_density(uint32_t traffic);

/* At 0x0074AF50 ([esp+4], [esp+8]) and 0x00749A00 (esi, edx): sets the
 * spawn density for the section about to be spawned on. */
void port_traffic_nearby_section(uint32_t traffic, uint32_t section_index);

#endif
