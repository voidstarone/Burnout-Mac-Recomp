/* Downloadable vehicle packs owned once the game is completed (or always, or
 * never). See port_dlc.h for the game addresses and why. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "recomp_types.h"
#include "port_dlc.h"

#define PACK_OWNED 0x0100EFB4u          /* uint8_t owned[38] */
#define ENTITLEMENT_COUNTER 0x0100F010u /* uint32_t, bumped when ownership changes */
#define FIRST_CAR_PACK 23u
#define LAST_CAR_PACK 37u
#define GAME_LICENCE_RANK 0x210u        /* int8_t, saved with the profile */
#define RANK_BURNOUT_LICENCE 5

typedef enum {
    DLC_CARS_NEVER,
    DLC_CARS_ALWAYS,
    DLC_CARS_AFTER_BURNOUT_LICENCE,
} dlc_cars_mode;

static dlc_cars_mode g_mode = DLC_CARS_AFTER_BURNOUT_LICENCE;

static dlc_cars_mode parse_mode(const char *value) {
    if (!value || !value[0]) return DLC_CARS_AFTER_BURNOUT_LICENCE;
    if (!strcmp(value, "0")) return DLC_CARS_NEVER;
    if (!strcmp(value, "1") || !strcmp(value, "always")) return DLC_CARS_ALWAYS;
    if (strcmp(value, "licence") && strcmp(value, "license"))
        fprintf(stderr, "PORT_DLC_CARS=%s not understood, using licence\n", value);
    return DLC_CARS_AFTER_BURNOUT_LICENCE;
}

void port_dlc_configure(void) {
    static const char *const names[] = {
        [DLC_CARS_NEVER] = "as the game reports",
        [DLC_CARS_ALWAYS] = "owned from the start",
        [DLC_CARS_AFTER_BURNOUT_LICENCE] = "owned once the profile holds the Burnout License",
    };
    g_mode = parse_mode(getenv("PORT_DLC_CARS"));
    fprintf(stderr, "PORT_DLC car packs %s\n", names[g_mode]);
}

static int holds_burnout_licence(uint32_t game) {
    return game && (int8_t)MEM8(game + GAME_LICENCE_RANK) >= RANK_BURNOUT_LICENCE;
}

static int packs_allowed(uint32_t game) {
    switch (g_mode) {
    case DLC_CARS_ALWAYS: return 1;
    case DLC_CARS_AFTER_BURNOUT_LICENCE: return holds_burnout_licence(game);
    case DLC_CARS_NEVER: break;
    }
    return 0;
}

static int all_packs_owned(void) {
    for (uint32_t pack = FIRST_CAR_PACK; pack <= LAST_CAR_PACK; pack++)
        if (!MEM8(PACK_OWNED + pack)) return 0;
    return 1;
}

void port_dlc_own_car_packs(uint32_t game) {
    static int logged_rank = -128;
    int rank = game ? (int8_t)MEM8(game + GAME_LICENCE_RANK) : -128;
    if (rank != logged_rank) {
        fprintf(stderr, "PORT_DLC profile licence rank %d (Burnout License is %d)\n", rank, RANK_BURNOUT_LICENCE);
        logged_rank = rank;
    }
    if (!packs_allowed(game)) return;
    int marked = 0;
    for (uint32_t pack = FIRST_CAR_PACK; pack <= LAST_CAR_PACK; pack++) {
        if (!MEM8(PACK_OWNED + pack)) marked++;
        MEM8(PACK_OWNED + pack) = 1;
    }
    if (marked) fprintf(stderr, "PORT_DLC %d car packs marked owned\n", marked);
}

void port_dlc_licence_changed(uint32_t game) {
    if (g_mode != DLC_CARS_AFTER_BURNOUT_LICENCE || !holds_burnout_licence(game)) return;
    if (all_packs_owned()) return;
    MEM32(ENTITLEMENT_COUNTER) += 1u;   /* as 0x006F8D74 does when the store reports new packs */
    fprintf(stderr, "PORT_DLC Burnout License earned: DLC cars unlocked\n");
}
