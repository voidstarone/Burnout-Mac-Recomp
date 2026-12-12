/* Traffic kept near the player. See port_traffic_nearby.h for the game
 * addresses and why. */
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "recomp_types.h"
#include "port_traffic.h"
#include "port_traffic_nearby.h"

/* Traffic system */
#define SPAWN_DENSITY 0x70DA4u      /* float, read by the spawner (0x0074A7C0) */
#define TRAFFIC_DATA 0x70DC8u       /* TrafficData pointer */
#define FOCUS_FLAGS 0x71E60u        /* uint32_t; FOCUS_OVERRIDE: centre on FOCUS_POINT */
#define FOCUS_OVERRIDE 0x4000u
#define FOCUS_POINT 0x71D50u        /* vec4 */
#define CAR_POSITIONS 0x372B0u      /* vec4 per pool slot, stride 0x40 */
#define CAR_STRIDE 0x40u
#define FREE_LIST 0x3DDBCu          /* u16 slot ids */
#define FREE_COUNT 0x3E0DCu         /* uint32_t */
#define POOL_SLOTS 400u

/* TrafficData and its road sections */
#define DATA_SECTIONS 0xCu          /* section pointer array */
#define SECTION_LANE_COUNT 0x0u     /* uint8_t */
#define SECTION_LANES 0x10u         /* lane records, 0x30 bytes each */
#define SECTION_CROSS 0x14u         /* cross-sections, 0x20 bytes: two edge points */
#define LANE_FIRST_CROSS 0x0u       /* uint32_t */
#define LANE_CROSS_COUNT 0x4u       /* uint8_t */
#define CROSS_STRIDE 0x20u
#define CROSS_OTHER_EDGE 0x10u

/* World object handed to the spawn pass */
#define WORLD_PLAYER 0xECF0u        /* int32_t player index, -1: none */
#define WORLD_PLAYER_POSITION 0xC490u
#define WORLD_PLAYER_STRIDE 0x530u
#define WORLD_MAX_PLAYERS 8u        /* sanity bound for the index */

/* Vec4 components across the ground */
#define VEC_X 0x0u
#define VEC_Z 0x8u

/* Density factor by distance: NEAR_FACTOR up to NEAR_METRES, FAR_FACTOR from
 * FAR_METRES, linear in between. */
#define NEAR_METRES 100.0f
#define FAR_METRES 250.0f
#define NEAR_FACTOR 2.0f
#define FAR_FACTOR 0.25f

/* Log: cars within these distances of the player. */
#define LOG_NEAR_METRES 75.0f
#define LOG_MID_METRES 150.0f

typedef struct { float x, z; } ground_point;

static int g_enabled;

/* The player position for the current frame's spawning. */
static uint32_t g_traffic;
static int g_have_focus;
static ground_point g_focus;

/* The spawn density as the game last stored it, and the bits of the value
 * this patch wrote over it: a different value in memory is a new one from
 * the game (0x0074A6E0, 0x00741B3D, 0x0074C532). */
static float g_game_density;
static uint32_t g_written_bits;
static int g_have_written;

/* Return addresses that tell the spawn paths apart (see the header). */
#define LANE_TIMER_FROM_ENTRY_LOOP 0x0074AA71u   /* 0x00749A00 called at 0x0074AA6C */
#define ADD_CAR_FROM_ENTRY_LOOP 0x0074AA65u      /* 0x0074BA00 called at 0x0074AA60 */
#define ADD_CAR_FROM_FILL 0x0074B214u            /* 0x0074BA00 called at 0x0074B20F */

/* Spawning since the last log line: lane entries whose timer ran out, how
 * many of those got past the 2 s gap to try a car, and cars tried by fills. */
static struct {
    unsigned entries_due, entries_tried, fill_tried;
} g_spawns;

/* Sections spawned on since the last log line, by distance band. */
static struct {
    unsigned near, between, far, unplaced;
    float farthest;
} g_sections;

void port_traffic_nearby_configure(void) {
    const char *text = getenv("PORT_TRAFFIC_NEARBY");
    g_enabled = text && text[0] == '1';
    if (g_enabled)
        fprintf(stderr, "PORT_NOTE traffic-nearby: x%.2f density within %.0f m, x%.2f from %.0f m\n", NEAR_FACTOR,
                NEAR_METRES, FAR_FACTOR, FAR_METRES);
}

int port_traffic_nearby_enabled(void) {
    return g_enabled;
}

void port_traffic_nearby_lane_timer(uint32_t return_va) {
    if (return_va == LANE_TIMER_FROM_ENTRY_LOOP) g_spawns.entries_due++;
}

void port_traffic_nearby_add_car(uint32_t return_va) {
    if (return_va == ADD_CAR_FROM_ENTRY_LOOP) g_spawns.entries_tried++;
    else if (return_va == ADD_CAR_FROM_FILL) g_spawns.fill_tried++;
}

int port_traffic_nearby_watches(void) {
    return g_enabled || port_traffic_logging();
}

static float ground_distance(ground_point a, ground_point b) {
    float dx = a.x - b.x, dz = a.z - b.z;
    return sqrtf(dx * dx + dz * dz);
}

static int read_ground_point(uint32_t vec, ground_point *out) {
    ground_point p = { MEMF(vec + VEC_X), MEMF(vec + VEC_Z) };
    if (!isfinite(p.x) || !isfinite(p.z)) return 0;
    *out = p;
    return 1;
}

/* The point the game centres the traffic area on (0x007495EA..0x00749608). */
static int player_position(uint32_t traffic, uint32_t world, ground_point *out) {
    if (MEM32(traffic + FOCUS_FLAGS) & FOCUS_OVERRIDE) return read_ground_point(traffic + FOCUS_POINT, out);
    if (!world) return 0;
    uint32_t player = MEM32(world + WORLD_PLAYER);
    if (player >= WORLD_MAX_PLAYERS) return 0;   /* also -1: no player */
    return read_ground_point(world + WORLD_PLAYER_POSITION + player * WORLD_PLAYER_STRIDE, out);
}

/* The middle of lane 0 of a section: the mean of its first and last lane
 * points, each the middle of a cross-section's two edges (0x00414740). */
static int section_position(uint32_t traffic, uint32_t index, ground_point *out) {
    uint32_t data = MEM32(traffic + TRAFFIC_DATA);
    if (!data) return 0;
    uint32_t section = MEM32(MEM32(data + DATA_SECTIONS) + index * 4u);
    if (!section || !MEM8(section + SECTION_LANE_COUNT)) return 0;
    uint32_t lane = MEM32(section + SECTION_LANES);
    uint32_t count = MEM8(lane + LANE_CROSS_COUNT);
    if (!count) return 0;
    uint32_t cross = MEM32(section + SECTION_CROSS);
    uint32_t first = cross + MEM32(lane + LANE_FIRST_CROSS) * CROSS_STRIDE;
    uint32_t last = first + (count - 1u) * CROSS_STRIDE;
    ground_point p[4];
    if (!read_ground_point(first, &p[0]) || !read_ground_point(first + CROSS_OTHER_EDGE, &p[1]) ||
        !read_ground_point(last, &p[2]) || !read_ground_point(last + CROSS_OTHER_EDGE, &p[3]))
        return 0;
    out->x = (p[0].x + p[1].x + p[2].x + p[3].x) * 0.25f;
    out->z = (p[0].z + p[1].z + p[2].z + p[3].z) * 0.25f;
    return 1;
}

static float distance_factor(float metres) {
    if (metres <= NEAR_METRES) return NEAR_FACTOR;
    if (metres >= FAR_METRES) return FAR_FACTOR;
    float t = (metres - NEAR_METRES) / (FAR_METRES - NEAR_METRES);
    return NEAR_FACTOR + (FAR_FACTOR - NEAR_FACTOR) * t;
}

static void count_section(float metres) {
    if (metres <= NEAR_METRES) g_sections.near++;
    else if (metres >= FAR_METRES) g_sections.far++;
    else g_sections.between++;
    if (metres > g_sections.farthest) g_sections.farthest = metres;
}

static uint32_t float_bits(float value) {
    uint32_t bits;
    memcpy(&bits, &value, sizeof bits);
    return bits;
}

/* The game's spawn density, telling it apart from the value written here. */
static float game_spawn_density(uint32_t traffic) {
    float now = MEMF(traffic + SPAWN_DENSITY);
    if (!g_have_written || float_bits(now) != g_written_bits) g_game_density = now;
    return g_game_density;
}

float port_traffic_spawn_density(uint32_t traffic) {
    return game_spawn_density(traffic);
}

static void write_spawn_density(uint32_t traffic, float density) {
    MEMF(traffic + SPAWN_DENSITY) = density;
    g_written_bits = float_bits(density);
    g_have_written = 1;
}

/* Every PORT_TRAFFIC_LOG_PERIOD passes: how many pool cars are near the
 * player, and the distances of the sections spawned on since the last line. */
static void log_nearby(uint32_t traffic) {
    static unsigned passes;
    if (++passes % PORT_TRAFFIC_LOG_PERIOD) return;
    if (!g_have_focus) {
        fprintf(stderr, "PORT_TRAFFIC near: no player position\n");
        return;
    }
    uint8_t free_slot[POOL_SLOTS] = { 0 };
    uint32_t free_count = MEM32(traffic + FREE_COUNT);
    if (free_count > POOL_SLOTS) free_count = POOL_SLOTS;
    for (uint32_t i = 0; i < free_count; i++) {
        uint32_t slot = MEM16(traffic + FREE_LIST + i * 2u);
        if (slot < POOL_SLOTS) free_slot[slot] = 1;
    }
    unsigned cars = 0, within_near = 0, within_mid = 0;
    for (uint32_t slot = 0; slot < POOL_SLOTS; slot++) {
        if (free_slot[slot]) continue;
        cars++;
        ground_point car;
        if (!read_ground_point(traffic + CAR_POSITIONS + slot * CAR_STRIDE, &car)) continue;
        float metres = ground_distance(car, g_focus);
        within_near += metres <= LOG_NEAR_METRES;
        within_mid += metres <= LOG_MID_METRES;
    }
    fprintf(stderr,
            "PORT_TRAFFIC near (%s): cars %u within %.0f m, %u within %.0f m, of %u; sections spawned "
            "%u near / %u between / %u far (%u unplaced), farthest %.0f m; lane entries due %u, past the 2 s gap %u "
            "(%u held back); fill cars tried %u\n",
            g_enabled ? "nearby on" : "nearby off", within_near, LOG_NEAR_METRES, within_mid, LOG_MID_METRES, cars,
            g_sections.near, g_sections.between, g_sections.far, g_sections.unplaced, g_sections.farthest,
            g_spawns.entries_due, g_spawns.entries_tried,
            g_spawns.entries_due > g_spawns.entries_tried ? g_spawns.entries_due - g_spawns.entries_tried : 0u,
            g_spawns.fill_tried);
    memset(&g_sections, 0, sizeof g_sections);
    memset(&g_spawns, 0, sizeof g_spawns);
}

void port_traffic_nearby_frame(uint32_t traffic, uint32_t world) {
    g_traffic = traffic;
    g_have_focus = player_position(traffic, world, &g_focus);
    if (port_traffic_logging()) log_nearby(traffic);
}

void port_traffic_nearby_section(uint32_t traffic, uint32_t section_index) {
    float game = game_spawn_density(traffic);
    if (!(game > 0.0f)) return;   /* no traffic stays no traffic; the original sees the game's value */
    ground_point section;
    float factor = 1.0f;
    if (traffic == g_traffic && g_have_focus && section_position(traffic, section_index, &section)) {
        float metres = ground_distance(section, g_focus);
        factor = distance_factor(metres);
        count_section(metres);
    } else {
        g_sections.unplaced++;
    }
    write_spawn_density(traffic, game * factor);
}
