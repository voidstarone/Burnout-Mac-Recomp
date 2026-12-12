/* Traffic density as a percentage of the game's. See port_traffic.h for the
 * game addresses and why. */
#include <stdio.h>
#include <stdlib.h>

#include "recomp_types.h"
#include "port_traffic.h"

#define SOURCE_DENSITY 0x13AB4u     /* float, on the object in eax */
#define MODE_FLAG 0x70D67u          /* uint8_t, nonzero: no model cap */
#define TRAFFIC_ON 0x70D68u         /* uint8_t */
#define MODEL_COUNT 0x3EA10u        /* uint32_t, distinct traffic models */
#define DENSITY 0x70D94u            /* float */
#define SPAWN_DENSITY 0x70DA4u      /* float, read by the spawner */

#define DENSITY_EPSILON 1.1920929e-7f   /* .rdata 0x00A7B12C / 0x00AE2DEC */

static int g_percent = 100;

void port_traffic_configure(void) {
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
    return g_percent != 100;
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

void port_traffic_set_density(uint32_t traffic, uint32_t source) {
    float density = game_density(traffic, MEMF(source + SOURCE_DENSITY)) * ((float)g_percent / 100.0f);
    MEM8(traffic + TRAFFIC_ON) = density != 0.0f;
    MEMF(traffic + DENSITY) = density;
    MEMF(traffic + SPAWN_DENSITY) = density;
}
