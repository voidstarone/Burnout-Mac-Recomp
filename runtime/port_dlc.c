/* Downloadable vehicle packs owned from the start. See port_dlc.h for the
 * game addresses and why. */
#include <stdio.h>
#include <stdlib.h>

#include "recomp_types.h"
#include "port_dlc.h"

#define PACK_OWNED 0x0100EFB4u   /* uint8_t owned[38] */
#define FIRST_CAR_PACK 23u
#define LAST_CAR_PACK 37u

static int g_enabled = 1;

void port_dlc_configure(void) {
    const char *value = getenv("PORT_DLC_CARS");
    g_enabled = !(value && value[0] == '0');
    fprintf(stderr, "PORT_DLC car packs %s\n", g_enabled ? "owned" : "as the game reports");
}

void port_dlc_own_car_packs(void) {
    if (!g_enabled) return;
    int marked = 0;
    for (uint32_t pack = FIRST_CAR_PACK; pack <= LAST_CAR_PACK; pack++) {
        if (!MEM8(PACK_OWNED + pack)) marked++;
        MEM8(PACK_OWNED + pack) = 1;
    }
    if (marked) fprintf(stderr, "PORT_DLC %d car packs marked owned\n", marked);
}
