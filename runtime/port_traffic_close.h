#ifndef BURNOUT_PORT_TRAFFIC_CLOSE_H
#define BURNOUT_PORT_TRAFFIC_CLOSE_H
#include <stdint.h>

/* Port patch traffic-close (tools/port_patches.py): free-roam traffic is
 * topped up on the roads near the player, behind the camera, where no car
 * can be seen appearing (BurnoutParadise.exe 1.1.0.0). See port_traffic.h
 * for the density and port_traffic_nearby.h for the sections and the pool.
 *
 * Where the game places cars:
 *   0x0074BA00(traffic, type, section, lane, t)   stdcall, ret 0x14: adds
 *       one car on a lane of an active section at lane parameter t (cross-
 *       section index + fraction, [0, lane cross-sections - 1]). It takes a
 *       slot from the free list (empty: nothing, 0x0074BAEB), initialises
 *       the record +0x28500 + slot * 0x80 (0x0075EF00: +0 u16 section, +2 u8
 *       lane, +3 u8 int(t), +4 float t, +0x40 bit 0 live) and its matrix.
 *       With +0x70D61 and the traffic mode flag +0x70D67 (set in free roam
 *       too: the density log shows the model cap of 0x0074A6E0, skipped
 *       when it is set, not applied) it refuses a point within 100 m (0x01116350 = 100^2, set at 0x00A184D6
 *       from 0x011160C0) of the focus point +0x71D50 (0x0074BA94..0x0074BAE5).
 *       It does not link the car into its lane: 0x00750DF0 (from the per-car
 *       update, 0x0074D233) rebuilds the lane lists (+0x36600 + slot * 8:
 *       prev, next; head +0x3EC88) from the live records every frame.
 *   type: 0x0074BCC0 (esi = traffic, edx = the lane's u16 at
 *       [section+0x28] + lane * 4; plain ret) rolls the lane's vehicle mix
 *       and returns it in al. The fill and the lane entries both use it.
 *   Callers of 0x0074BA00: the section fill 0x0074AF50 (once, when a section
 *   joins the traffic area, 450-760 m away), the lane entries in 0x0074A880
 *   (at the area's edge) and 0x0074AAB0, the game's own near-player top-up.
 *
 * The game's own top-up, 0x0074AAB0 (eax = traffic; called at 0x00748DA4
 * only when +0x70D5D is set, and returning at once unless +0x70D67 is set;
 * it does not seem to run in free roam): every 2 s (+0x70DC0 += dt +0x70968) for each
 * active section (u16 ids +0x3E980, count +0x3EA10) and lane it counts the
 * lane's cars (0x0074C010) against a target from +0x70DAC, and for each
 * missing car tries an evenly spaced point that has 15 m of room on the lane
 * (0x00751320, .rdata 0x00A7A86C = 15.0) and that lies 50 to 130 m
 * (0x01116300, 0x01116140) from +0x71D50, inside 50 degrees of +0x71D40
 * (cosine 0x01116260 = 0.6428) and, inside 20 degrees (0x011166D0 =
 * 0.9397), at least 110 m (0x01116250) away. Those constants are set at
 * start-up (0x00A18DE0..0x00A18E60). That is: ahead of the camera, far.
 *
 * The camera: 0x00752BD0 copies a view record (0x00414230: four matrix rows
 * and more) from game+0x60A940 into traffic+0x71D20 (callers 0x00786C0A,
 * 0x007882CB). Row 2, +0x71D40, is the view direction and row 3, +0x71D50,
 * the camera position: 0x0074DAAA and 0x007583A9 skip cars with
 * dot(car - +0x71D50, +0x71D40) < 0 as behind. +0x71E60 bit 0x4000 makes the
 * traffic area centre on +0x71D50 instead of the player (0x007495EA).
 * Inferred from the code, not measured: the patch checks it every frame
 * (the player car must be ahead of the camera and close to it) and does
 * nothing when it does not hold.
 *
 * No visibility test (frustum or occlusion) guards the free-roam spawns:
 * they are safe only because the fill and the lane entries are far away.
 *
 * Timing: the traffic update runs on about one frame in six. 0x007421F0
 * counts frames in +0x70964 (to 5 or 6), sets +0x70965 on the update frame
 * and adds each frame's time to +0x70968, which it clears after an update
 * frame (so +0x70968 is the ~0.1 s since the last update) or, with
 * +0x70D67 clear, forces to 0.1.
 *
 * The patch, with PORT_TRAFFIC_CLOSE=1, on entry to 0x0074C090 (stdcall
 * (traffic), only caller 0x00748DAA, right after the frame's spawn pass and
 * before the per-car update; esi = world there, as pushed at 0x00748D8B and
 * 0x00748DAF), every 0.25 s of traffic time (+0x70968) while there is
 * traffic (+0x70D68 clear) and the area follows the player (+0x71E60 bit
 * 0x4000 clear):
 * for each lane of each active section whose spawn density is above 0, it
 * counts the live cars on the lane against the count the section fill gives
 * it (0x0074B04B..0x0074B081: length +0x28 / speed +0x24 x max(n * d, 1) /
 * 60, n = the lane's u16 at [section+0x28] + lane * 4 + 2, d = the spawn
 * density, the formula of 0x0074A7C0) and, when at least one car is
 * missing, picks a random point on the lane that
 *   - is 30 to 200 m from the camera (the game's own top-up: 50 to 130),
 *   - lies at least 8 m behind the camera's plane: never inside the view,
 *     whatever the field of view,
 *   - is not one 0x0074BA00 would refuse as within 100 m of the camera,
 *   - has 15 m of room to every live car on the lane and to the lane's ends,
 * and adds a car there with 0x0074BCC0 and 0x0074BA00, as the fill does.
 * At most 6 cars a pass, one a lane, and only while more than 40 of the 400
 * pool slots are free, so the game's own spawning keeps its cars. Nothing
 * is added while the camera is unknown or stale (the player not within 40 m
 * ahead of it, or the player moving while the camera record stays the same)
 * or for 1 s after the view turns more than 20 degrees in one frame (a cut,
 * such as looking back). Removals are the game's own. */

/* Reads PORT_TRAFFIC_CLOSE=1 (off by default). Call once at start-up. */
void port_traffic_close_configure(void);

/* 1 with PORT_TRAFFIC_CLOSE=1: 0x0074C090 is hooked. */
int port_traffic_close_enabled(void);

/* At 0x0074C090: traffic = [esp+4], world = esi. Calls guest code and leaves
 * every general register as it found it. */
void port_traffic_close_frame(uint32_t traffic, uint32_t world);

/* Log only (PORT_TRAFFIC_LOG=1): car `slot` is being removed (0x00749C50,
 * eax = traffic, [esp+4] = slot). Counts removals of cars in front of the
 * camera within 150 m (possibly seen vanishing) and of cars this patch added. */
void port_traffic_close_car_removed(uint32_t traffic, uint32_t slot);

#endif
