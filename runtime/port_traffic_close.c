/* Traffic added near the player, out of the camera's view. See
 * port_traffic_close.h for the game addresses and why. */
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "recomp_types.h"
#include "port_traffic.h"
#include "port_traffic_nearby.h"
#include "port_traffic_close.h"

int port_guest_stdcall(uint32_t va, const uint32_t *args, uint32_t count, uint32_t *result);

/* Game routines */
#define ADD_CAR_VA 0x0074BA00u      /* stdcall (traffic, type, section, lane, t) */
#define LANE_TYPE_VA 0x0074BCC0u    /* esi = traffic, edx = lane mix id; al = type */

/* Traffic system */
#define DT 0x70968u                 /* float, the frame's seconds */
#define MODE_FLAG 0x70D67u          /* uint8_t, set in free roam too (see the header) */
#define NEAR_RULE 0x70D61u          /* uint8_t: with MODE_FLAG, 0x0074BA00 refuses points near the camera */
#define NEAR_RULE_SQUARED 0x01116350u   /* float, 100^2 (run-time data, 0x00A184D6) */
#define NO_TRAFFIC 0x70D68u         /* uint8_t */
#define TRAFFIC_DATA 0x70DC8u       /* TrafficData pointer */
#define ACTIVE_SECTIONS 0x3E980u    /* u16 section ids */
#define ACTIVE_COUNT 0x3EA10u       /* uint32_t */
#define ACTIVE_MAX 72u
#define ACTIVE_SLOT 0x3EAA8u        /* u8 per section, 0xFF: not active */
#define NOT_ACTIVE 0xFFu
#define FOCUS_FLAGS 0x71E60u
#define FOCUS_OVERRIDE 0x4000u      /* traffic centred on the camera, not the player */
#define CAMERA_FORWARD 0x71D40u     /* vec4, view record row 2 */
#define CAMERA_POSITION 0x71D50u    /* vec4, view record row 3 */
#define CAR_POSITIONS 0x372B0u      /* vec4 per slot, stride 0x40 */
#define CAR_STRIDE 0x40u
#define RECORDS 0x28500u            /* per slot, stride 0x80 */
#define RECORD_STRIDE 0x80u
#define RECORD_SECTION 0x0u         /* u16 */
#define RECORD_LANE 0x2u            /* u8 */
#define RECORD_T 0x4u               /* float */
#define RECORD_FLAGS 0x40u          /* u8, bit 0: live */
#define FREE_LIST 0x3DDBCu
#define FREE_COUNT 0x3E0DCu
#define POOL_SLOTS 400u

/* TrafficData, sections, lanes */
#define DATA_SECTIONS 0xCu
#define SECTION_LANE_COUNT 0x0u     /* u8 */
#define SECTION_LANES 0x10u         /* 0x30 bytes each */
#define SECTION_CROSS 0x14u         /* 0x20 bytes each: two edge points */
#define SECTION_DISTANCES 0x18u     /* float metres along the lane per cross-section */
#define SECTION_LANE_INFO 0x28u     /* 4 bytes per lane: u16 mix id, u16 n */
#define LANE_STRIDE 0x30u
#define LANE_FIRST_CROSS 0x0u       /* uint32_t */
#define LANE_CROSS_COUNT 0x4u       /* u8 */
#define LANE_SPEED 0x24u            /* float m/s */
#define LANE_LENGTH 0x28u           /* float m */
#define CROSS_STRIDE 0x20u
#define CROSS_OTHER_EDGE 0x10u

/* World handed to the traffic update */
#define WORLD_PLAYER 0xECF0u
#define WORLD_PLAYER_POSITION 0xC490u
#define WORLD_PLAYER_STRIDE 0x530u
#define WORLD_MAX_PLAYERS 8u

/* The patch's rules (see the header) */
#define PASS_SECONDS 0.25f
#define MAX_SPAWNS_PER_PASS 6u
#define POOL_RESERVE 40u
#define MIN_METRES 30.0f            /* the game's own top-up: 50 (0x01116300) */
#define MAX_METRES 200.0f           /* the game's own top-up: 130 (0x01116140) */
#define BEHIND_METRES 8.0f          /* behind the camera plane */
#define ROOM_METRES 15.0f           /* .rdata 0x00A7A86C, 0x00751320 */
#define TRIES_PER_LANE 3u
#define CAMERA_PLAYER_METRES 40.0f
#define CAMERA_PLAYER_COS 0.5f      /* player within 60 degrees of the view */
#define CUT_COS 0.9397f             /* 20 degrees in one frame */
#define SETTLE_SECONDS 1.0f
#define PLAYER_MOVED_METRES 0.05f /* in one frame (3 m/s at 60 Hz) */
#define SECONDS_PER_MINUTE 60.0f

/* Log: removals of cars in front of the camera within this distance. */
#define REMOVED_SEEN_METRES 150.0f
#define LOG_SECONDS 5.0f

typedef struct { float x, y, z; } vec3;

static int g_enabled;

/* The camera, checked every frame. */
static struct {
    int have_forward, live;
    vec3 forward, position, player;
    float settle;                   /* seconds left after a cut */
    float pass_timer;
} g_view;

/* Since the last log line. */
static struct {
    unsigned passes, camera_unknown, camera_stale, turning;
    unsigned no_dt, no_traffic, focus;   /* why a due pass was skipped */
    unsigned mode;                  /* passes with +0x70D67 set (not a skip) */
    unsigned game_near;             /* spots 0x0074BA00 would refuse as too near the camera */
    float last_dt;
    unsigned spawned, add_failed, in_view, no_room, pool_low;
    unsigned removed, removed_in_front, removed_close;
    float player_metres, player_cos;
} g_log;

static uint8_t g_added[POOL_SLOTS];   /* slots this patch filled (log only) */
static uint32_t g_random = 0x2545F491u;

void port_traffic_close_configure(void) {
    const char *text = getenv("PORT_TRAFFIC_CLOSE");
    g_enabled = text && text[0] == '1';
    if (g_enabled)
        fprintf(stderr, "PORT_NOTE traffic-close: lanes %.0f-%.0f m behind the camera are topped up to the fill density\n",
                MIN_METRES, MAX_METRES);
}

int port_traffic_close_enabled(void) {
    return g_enabled;
}

static float random_unit(void) {
    g_random ^= g_random << 13;
    g_random ^= g_random >> 17;
    g_random ^= g_random << 5;
    return (float)(g_random >> 8) * (1.0f / 16777216.0f);
}

static int read_vec3(uint32_t va, vec3 *out) {
    vec3 v = { MEMF(va), MEMF(va + 4u), MEMF(va + 8u) };
    if (!isfinite(v.x) || !isfinite(v.y) || !isfinite(v.z)) return 0;
    *out = v;
    return 1;
}

static vec3 sub(vec3 a, vec3 b) { vec3 r = { a.x - b.x, a.y - b.y, a.z - b.z }; return r; }
static float dot(vec3 a, vec3 b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
static float length(vec3 a) { return sqrtf(dot(a, a)); }

static int player_position(uint32_t world, vec3 *out) {
    if (!world) return 0;
    uint32_t player = MEM32(world + WORLD_PLAYER);
    if (player >= WORLD_MAX_PLAYERS) return 0;
    return read_vec3(world + WORLD_PLAYER_POSITION + player * WORLD_PLAYER_STRIDE, out);
}

/* Every frame: is the camera record trustworthy and steady? */
static int watch_camera(uint32_t traffic, uint32_t world, float dt) {
    vec3 forward, position, player;
    if (!read_vec3(traffic + CAMERA_FORWARD, &forward) || !read_vec3(traffic + CAMERA_POSITION, &position) ||
        !player_position(world, &player)) {
        g_view.have_forward = 0;
        return 0;
    }
    float forward_length = length(forward);
    if (!(forward_length > 0.5f && forward_length < 2.0f)) { g_view.have_forward = 0; return 0; }
    forward.x /= forward_length; forward.y /= forward_length; forward.z /= forward_length;

    if (g_view.settle > 0.0f) g_view.settle -= dt;
    if (g_view.have_forward && dot(forward, g_view.forward) < CUT_COS) g_view.settle = SETTLE_SECONDS;
    int camera_moved = memcmp(&position, &g_view.position, sizeof position) != 0 ||
                       memcmp(&forward, &g_view.forward, sizeof forward) != 0;
    if (camera_moved) g_view.live = 1;
    else if (g_view.have_forward && length(sub(player, g_view.player)) > PLAYER_MOVED_METRES)
        g_view.live = 0;            /* the player moves, the record does not: stale */
    g_view.forward = forward;
    g_view.position = position;
    g_view.player = player;
    g_view.have_forward = 1;
    return 1;
}

/* The camera may be used for this pass (counts why not). */
static int camera_usable(void) {
    vec3 to_player = sub(g_view.player, g_view.position);
    float metres = length(to_player);
    float cosine = metres > 0.0f ? dot(to_player, g_view.forward) / metres : 0.0f;
    g_log.player_metres = metres;
    g_log.player_cos = cosine;
    if (metres > CAMERA_PLAYER_METRES || cosine < CAMERA_PLAYER_COS) { g_log.camera_unknown++; return 0; }
    if (!g_view.live) { g_log.camera_stale++; return 0; }
    if (g_view.settle > 0.0f) { g_log.turning++; return 0; }
    return 1;
}

/* Live cars: where they are along their lanes. */
typedef struct { uint16_t section; uint8_t lane; float metres; } lane_car;
static lane_car g_cars[POOL_SLOTS];
static unsigned g_car_count;

static uint32_t section_address(uint32_t traffic, uint32_t section) {
    uint32_t data = MEM32(traffic + TRAFFIC_DATA);
    return data ? MEM32(MEM32(data + DATA_SECTIONS) + section * 4u) : 0u;
}

/* Metres along the lane at parameter t (as 0x00751320 measures cars). */
static float lane_metres(uint32_t section, uint32_t lane, float t) {
    uint32_t distances = MEM32(section + SECTION_DISTANCES) + MEM32(lane + LANE_FIRST_CROSS) * 4u;
    uint32_t i = (uint32_t)t;
    float a = MEMF(distances + i * 4u), b = MEMF(distances + i * 4u + 4u);
    return a + (b - a) * (t - (float)i);
}

/* The lane's middle at parameter t (0x00414740). */
static int lane_point(uint32_t section, uint32_t lane, float t, vec3 *out) {
    uint32_t i = (uint32_t)t;
    uint32_t cross = MEM32(section + SECTION_CROSS) + (MEM32(lane + LANE_FIRST_CROSS) + i) * CROSS_STRIDE;
    vec3 e[4];
    if (!read_vec3(cross, &e[0]) || !read_vec3(cross + CROSS_OTHER_EDGE, &e[1]) ||
        !read_vec3(cross + CROSS_STRIDE, &e[2]) || !read_vec3(cross + CROSS_STRIDE + CROSS_OTHER_EDGE, &e[3]))
        return 0;
    float f = t - (float)i;
    vec3 a = { (e[0].x + e[1].x) * 0.5f, (e[0].y + e[1].y) * 0.5f, (e[0].z + e[1].z) * 0.5f };
    vec3 b = { (e[2].x + e[3].x) * 0.5f, (e[2].y + e[3].y) * 0.5f, (e[2].z + e[3].z) * 0.5f };
    out->x = a.x + (b.x - a.x) * f;
    out->y = a.y + (b.y - a.y) * f;
    out->z = a.z + (b.z - a.z) * f;
    return 1;
}

static void gather_cars(uint32_t traffic) {
    uint8_t free_slot[POOL_SLOTS] = { 0 };
    uint32_t free_count = MEM32(traffic + FREE_COUNT);
    if (free_count > POOL_SLOTS) free_count = POOL_SLOTS;
    for (uint32_t i = 0; i < free_count; i++) {
        uint32_t slot = MEM16(traffic + FREE_LIST + i * 2u);
        if (slot < POOL_SLOTS) free_slot[slot] = 1;
    }
    g_car_count = 0;
    for (uint32_t slot = 0; slot < POOL_SLOTS; slot++) {
        uint32_t record = traffic + RECORDS + slot * RECORD_STRIDE;
        if (free_slot[slot] || !(MEM8(record + RECORD_FLAGS) & 1u)) continue;
        uint32_t section_id = MEM16(record + RECORD_SECTION), lane_index = MEM8(record + RECORD_LANE);
        uint32_t section = section_address(traffic, section_id);
        float t = MEMF(record + RECORD_T);
        if (!section || lane_index >= MEM8(section + SECTION_LANE_COUNT) || !(t >= 0.0f)) continue;
        uint32_t lane = MEM32(section + SECTION_LANES) + lane_index * LANE_STRIDE;
        if (t >= (float)MEM8(lane + LANE_CROSS_COUNT)) continue;
        lane_car car = { (uint16_t)section_id, (uint8_t)lane_index, lane_metres(section, lane, t) };
        g_cars[g_car_count++] = car;
    }
}

static unsigned cars_on_lane(uint32_t section_id, uint32_t lane_index) {
    unsigned n = 0;
    for (unsigned i = 0; i < g_car_count; i++)
        n += g_cars[i].section == section_id && g_cars[i].lane == lane_index;
    return n;
}

static int has_room(uint32_t section_id, uint32_t lane_index, float metres, float lane_length) {
    if (metres < ROOM_METRES || metres > lane_length - ROOM_METRES) return 0;
    for (unsigned i = 0; i < g_car_count; i++)
        if (g_cars[i].section == section_id && g_cars[i].lane == lane_index &&
            fabsf(g_cars[i].metres - metres) < ROOM_METRES)
            return 0;
    return 1;
}

/* The cars the section fill puts on a lane (0x0074B04B..0x0074B081). */
static float lane_target(uint32_t lane, uint32_t n, float density) {
    float speed = MEMF(lane + LANE_SPEED), length_m = MEMF(lane + LANE_LENGTH);
    if (!(speed > 0.1f) || !(length_m > 0.0f) || !n) return 0.0f;
    float per_minute = (float)n * density;
    if (per_minute < 1.0f) per_minute = 1.0f;          /* 0x0074A7C0 */
    return length_m / speed * per_minute / SECONDS_PER_MINUTE;
}

/* Out of view and at the right distance from the camera. */
static int hidden_spot(uint32_t traffic, vec3 point) {
    vec3 to_point = sub(point, g_view.position);
    float metres = length(to_point);
    if (metres < MIN_METRES || metres > MAX_METRES) return 0;
    if (dot(to_point, g_view.forward) > -BEHIND_METRES) { g_log.in_view++; return 0; }
    if (MEM8(traffic + NEAR_RULE) && MEM8(traffic + MODE_FLAG)) {   /* 0x0074BA28..0x0074BAE5 */
        vec3 focus;
        if (!read_vec3(traffic + CAMERA_POSITION, &focus) || dot(sub(point, focus), sub(point, focus)) < MEMF(NEAR_RULE_SQUARED)) {
            g_log.game_near++;
            return 0;
        }
    }
    return 1;
}

/* Calls guest code; the caller saves the registers. 1 = a car was added. */
static int add_car(uint32_t traffic, uint32_t section_id, uint32_t section, uint32_t lane_index, float t, int *abandoned) {
    uint32_t free_before = MEM32(traffic + FREE_COUNT), type = 0;
    g_esi = traffic;
    g_edx = MEM16(MEM32(section + SECTION_LANE_INFO) + lane_index * 4u);
    if (port_guest_stdcall(LANE_TYPE_VA, NULL, 0, &type)) { *abandoned = 1; return 0; }
    uint32_t t_bits;
    memcpy(&t_bits, &t, sizeof t_bits);
    uint32_t args[5] = { traffic, type & 0xFFu, section_id, lane_index, t_bits };
    if (port_guest_stdcall(ADD_CAR_VA, args, 5, NULL)) { *abandoned = 1; return 0; }
    if (MEM32(traffic + FREE_COUNT) + 1u != free_before) return 0;
    uint32_t slot = MEM16(traffic + FREE_LIST + MEM32(traffic + FREE_COUNT) * 2u);   /* taken at 0x0074BAFE */
    if (slot < POOL_SLOTS) g_added[slot] = 1;
    return 1;
}

/* One lane: a car where one is missing and a hidden spot has room. */
static int top_up_lane(uint32_t traffic, uint32_t section_id, uint32_t section, uint32_t lane_index, float density,
                       int *abandoned) {
    uint32_t lane = MEM32(section + SECTION_LANES) + lane_index * LANE_STRIDE;
    uint32_t crosses = MEM8(lane + LANE_CROSS_COUNT);
    uint32_t n = MEM16(MEM32(section + SECTION_LANE_INFO) + lane_index * 4u + 2u);
    float lane_length = MEMF(lane + LANE_LENGTH);
    if (crosses < 2u || !n || !(lane_length > 2.0f * ROOM_METRES)) return 0;
    for (unsigned try = 0; try < TRIES_PER_LANE; try++) {
        float t = random_unit() * (float)(crosses - 1u);
        vec3 point;
        if (!lane_point(section, lane, t, &point) || !hidden_spot(traffic, point)) continue;
        if ((float)cars_on_lane(section_id, lane_index) + 0.5f > lane_target(lane, n, density)) return 0;
        float metres = lane_metres(section, lane, t);
        if (!has_room(section_id, lane_index, metres, lane_length)) { g_log.no_room++; continue; }
        if (MEM32(traffic + FREE_COUNT) <= POOL_RESERVE) { g_log.pool_low++; return 0; }
        if (!add_car(traffic, section_id, section, lane_index, t, abandoned)) { g_log.add_failed++; return 0; }
        lane_car car = { (uint16_t)section_id, (uint8_t)lane_index, metres };
        if (g_car_count < POOL_SLOTS) g_cars[g_car_count++] = car;
        g_log.spawned++;
        return 1;
    }
    return 0;
}

static void top_up(uint32_t traffic) {
    float density = port_traffic_spawn_density(traffic);
    if (!(density > 0.0f) || MEM32(traffic + FREE_COUNT) <= POOL_RESERVE) return;
    uint32_t active = MEM32(traffic + ACTIVE_COUNT);
    if (active > ACTIVE_MAX) return;
    gather_cars(traffic);
    uint32_t saved[8] = { g_eax, g_ecx, g_edx, g_ebx, g_esp, g_esi, g_edi, g_ebp };
    unsigned spawned = 0;
    int abandoned = 0;
    uint32_t first = active ? (uint32_t)(random_unit() * (float)active) % active : 0u;
    for (uint32_t k = 0; k < active && spawned < MAX_SPAWNS_PER_PASS && !abandoned; k++) {
        uint32_t section_id = MEM16(traffic + ACTIVE_SECTIONS + ((first + k) % active) * 2u);
        if (MEM8(traffic + ACTIVE_SLOT + section_id) == NOT_ACTIVE) continue;
        uint32_t section = section_address(traffic, section_id);
        if (!section) continue;
        uint32_t lanes = MEM8(section + SECTION_LANE_COUNT);
        uint32_t lane_first = lanes ? (uint32_t)(random_unit() * (float)lanes) % lanes : 0u;
        for (uint32_t j = 0; j < lanes && spawned < MAX_SPAWNS_PER_PASS && !abandoned; j++)
            spawned += (unsigned)top_up_lane(traffic, section_id, section, (lane_first + j) % lanes, density, &abandoned);
    }
    g_eax = saved[0]; g_ecx = saved[1]; g_edx = saved[2]; g_ebx = saved[3];
    g_esp = saved[4]; g_esi = saved[5]; g_edi = saved[6]; g_ebp = saved[7];
}

/* Every LOG_SECONDS of traffic time: the traffic update, and so this hook,
 * runs on about one frame in six (0x007421F0: +0x70964 counts to 5 or 6). */
static void log_close(float dt) {
    static float seconds;
    seconds += dt;
    if (seconds < LOG_SECONDS) return;
    seconds = 0.0f;
    fprintf(stderr,
            "PORT_TRAFFIC close: added %u (game refused %u) in %u passes; spots in view %u, no room %u, pool low %u; "
            "camera: player %.1f m away at cos %.2f, unknown %u stale %u turning %u passes; removed %u cars, "
            "%u of them in front of the camera within %.0f m, %u added here; spots the game refuses as within "
            "%.0f m of the camera %u; mode flag set in %u passes; skipped: frame time %u (last %.4f s), "
            "no traffic %u, focus %u\n",
            g_log.spawned, g_log.add_failed, g_log.passes, g_log.in_view, g_log.no_room, g_log.pool_low,
            g_log.player_metres, g_log.player_cos, g_log.camera_unknown, g_log.camera_stale, g_log.turning,
            g_log.removed, g_log.removed_in_front, REMOVED_SEEN_METRES, g_log.removed_close,
            sqrtf(fmaxf(MEMF(NEAR_RULE_SQUARED), 0.0f)), g_log.game_near, g_log.mode,
            g_log.no_dt, g_log.last_dt, g_log.no_traffic, g_log.focus);
    memset(&g_log, 0, sizeof g_log);
}

void port_traffic_close_frame(uint32_t traffic, uint32_t world) {
    if (!g_enabled || !traffic) return;
    float dt = MEMF(traffic + DT);
    g_log.last_dt = dt;
    if (!(dt > 0.0f && dt < 1.0f)) { dt = 0.0f; g_log.no_dt++; }
    if (port_traffic_logging()) log_close(dt);
    int have_camera = watch_camera(traffic, world, dt);
    g_view.pass_timer += dt;
    if (g_view.pass_timer < PASS_SECONDS) return;
    g_view.pass_timer = 0.0f;
    if (MEM8(traffic + NO_TRAFFIC)) { g_log.no_traffic++; return; }
    if (MEM32(traffic + FOCUS_FLAGS) & FOCUS_OVERRIDE) { g_log.focus++; return; }
    g_log.passes++;
    g_log.mode += MEM8(traffic + MODE_FLAG) != 0;
    if (!have_camera) { g_log.camera_unknown++; return; }
    if (!camera_usable()) return;
    top_up(traffic);
}

void port_traffic_close_car_removed(uint32_t traffic, uint32_t slot) {
    if (slot >= POOL_SLOTS) return;
    g_log.removed++;
    if (g_added[slot]) { g_log.removed_close++; g_added[slot] = 0; }
    vec3 car;
    if (!g_view.have_forward || !read_vec3(traffic + CAR_POSITIONS + slot * CAR_STRIDE, &car)) return;
    vec3 to_car = sub(car, g_view.position);
    g_log.removed_in_front += dot(to_car, g_view.forward) > 0.0f && length(to_car) <= REMOVED_SEEN_METRES;
}
