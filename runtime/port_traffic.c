/* Traffic density as a percentage of the game's. See port_traffic.h for the
 * game addresses and why. */
#include <stdio.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

#include "recomp_types.h"
#include "port_traffic.h"

#define SOURCE_DENSITY 0x13AB4u     /* float, on the object in eax */
#define MODE_FLAG 0x70D67u          /* uint8_t, nonzero: no model cap */
#define NO_TRAFFIC 0x70D68u         /* uint8_t, 1: density 0, traffic is cleared */
#define MODEL_COUNT 0x3EA10u        /* uint32_t, distinct traffic models */
#define DENSITY 0x70D94u            /* float */
#define SPAWN_DENSITY 0x70DA4u      /* float, read by the spawner */
#define FREE_SLOTS 0x3E0DCu         /* uint32_t, free entries in the 400-car pool */
#define POOL_SLOTS 400u
/* Squared distances below which 0x0074F440 marks a car too close to the car
 * ahead for removal (flag 0x10 at record +0x40, set at 0x0074F557): [0] a
 * first test, [1] with the traffic mode flag, [2] without it (free roam).
 * Run-time data, not in the EXE file. */
#define GAP_THRESHOLDS 0x01116230u
#define GAP_COUNT 3u
/* Callers of the removal routine 0x00749C50, by return address, as the log
 * names them (meanings read from the callers; the last ones are guesses). */
static const struct { uint32_t return_va; const char *name; } kRemovers[] = {
    { 0x0074D210u, "flagged" },     /* per-car update: too close, jams, overlaps */
    { 0x00742E98u, "clear" },       /* density 0: every car */
    { 0x00749B5Eu, "list" },        /* cars matching a list (sections leaving?) */
    { 0x00749E59u, "sweep" },       /* bitset sweep over all ids */
    { 0x007507BCu, "model" },       /* model not in the loaded list (+0x3E980) */
    { 0x007509D1u, "model2" },      /* same function, other branch */
};
#define REMOVERS (sizeof kRemovers / sizeof *kRemovers)

#define DENSITY_EPSILON 1.1920929e-7f   /* .rdata 0x00A7B12C / 0x00AE2DEC */

static int g_percent = 100;
static int g_log;
static float g_gap;                 /* metres; 0 = the game's own (PORT_TRAFFIC_GAP, a test switch) */
static unsigned g_removed[REMOVERS + 1];   /* last: any other caller */

void port_traffic_configure(void) {
    const char *log = getenv("PORT_TRAFFIC_LOG");
    g_log = log && log[0] == '1';
    const char *gap = getenv("PORT_TRAFFIC_GAP");
    if (gap && *gap) {
        g_gap = strtof(gap, NULL);
        if (g_gap > 0.0f) fprintf(stderr, "PORT_NOTE traffic-gap: cars are removed only within %.1f m of the car ahead\n", g_gap);
        else g_gap = 0.0f;
    }
    const char *text = getenv("PORT_TRAFFIC_PERCENT");
    if (!text || !*text) return;
    char *end = NULL;
    long value = strtol(text, &end, 10);
    if (*end || value < 0 || value > PORT_TRAFFIC_MAX_PERCENT) {
        fprintf(stderr, "PORT_TRAFFIC_PERCENT=%s not understood (0..%d), using 100\n", text,
                PORT_TRAFFIC_MAX_PERCENT);
        return;
    }
    g_percent = (int)value;
    if (g_percent != 100) fprintf(stderr, "PORT_NOTE traffic-density: %d%% of the game's traffic\n", g_percent);
}

int port_traffic_replaces_density(void) {
    return g_percent != 100 || g_log || g_gap > 0.0f;
}

int port_traffic_logging(void) {
    return g_log;
}

/* The game's cap for N distinct traffic models (0x0074A733..0x0074A76A). */
static float model_cap(uint32_t models) {
    return 0.7f - ((float)models - 9.0f) * (1.0f / 63.0f) * 0.4f;
}

static float game_density(uint32_t traffic, float wanted) {
    int capped = !MEM8(traffic + MODE_FLAG) && (wanted > DENSITY_EPSILON || wanted < -DENSITY_EPSILON);
    if (!capped) return wanted;
    float cap = model_cap(MEM32(traffic + MODEL_COUNT));
    return cap < wanted ? cap : wanted;
}

void port_traffic_car_removed(uint32_t return_va) {
    unsigned i = 0;
    while (i < REMOVERS && kRemovers[i].return_va != return_va) i++;
    g_removed[i]++;
}

static float gap_metres(unsigned i) {
    float squared = MEMF(GAP_THRESHOLDS + 4u * i);
    return squared > 0.0f ? sqrtf(squared) : 0.0f;
}

/* PORT_TRAFFIC_GAP: lower the too-close thresholds to gap^2 (never raise them). */
static void apply_gap(void) {
    float squared = g_gap * g_gap;
    for (unsigned i = 0; i < GAP_COUNT; i++)
        if (MEMF(GAP_THRESHOLDS + 4u * i) > squared) MEMF(GAP_THRESHOLDS + 4u * i) = squared;
}

static void log_density(uint32_t traffic, float wanted, float density) {
    static unsigned frames;
    if (++frames % PORT_TRAFFIC_LOG_PERIOD) return;
    uint32_t free_slots = MEM32(traffic + FREE_SLOTS);
    char removed[160]; size_t used = 0;
    for (unsigned i = 0; i <= REMOVERS && used < sizeof removed; i++)
        used += (size_t)snprintf(removed + used, sizeof removed - used, " %s %u",
                                 i < REMOVERS ? kRemovers[i].name : "other", g_removed[i]);
    fprintf(stderr, "PORT_TRAFFIC game %.3f used %.3f (%d%%) models %u cars %u/%u removed:%s; "
            "too-close gaps %.1f/%.1f/%.1f m\n", wanted, density, g_percent, MEM32(traffic + MODEL_COUNT),
            free_slots <= POOL_SLOTS ? POOL_SLOTS - free_slots : 0u, POOL_SLOTS, removed,
            gap_metres(0), gap_metres(1), gap_metres(2));
    memset(g_removed, 0, sizeof g_removed);
}

void port_traffic_set_density(uint32_t traffic, uint32_t source) {
    float wanted = MEMF(source + SOURCE_DENSITY);
    float density = game_density(traffic, wanted) * ((float)g_percent / 100.0f);
    if (g_gap > 0.0f) apply_gap();
    if (g_log) log_density(traffic, wanted, density);
    MEM8(traffic + NO_TRAFFIC) = density == 0.0f;
    MEMF(traffic + DENSITY) = density;
    MEMF(traffic + SPAWN_DENSITY) = density;
}
