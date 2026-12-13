/* RecompLauncher's environment (macos/mac_recomplauncher.h). */
#include "mac_recomplauncher.h"

#include <stdlib.h>
#include <string.h>

static int env_is(const char *name, const char *value) {
    const char *text = getenv(name);
    return text && !strcmp(text, value);
}

int mac_recomplauncher_active(void) {
    return env_is("RECOMPLAUNCHER", "1");
}

const char *mac_recomplauncher_data(void) {
    const char *data = getenv("RECOMPLAUNCHER_DATA");
    return data && *data ? data : NULL;
}

int mac_recomplauncher_big_picture(void) {
    return env_is("RECOMPLAUNCHER_MODE", "bigpicture");
}
