/* Port patch realtime-ticks (tools/port_patches.py): the game's world runs
 * at wall-clock speed when frames are slow.
 *
 * The game runs a fixed number of simulation ticks per rendered frame: the
 * frame's tick loop 0x0051B180 repeats [main + 0x9F6E68] times, a count set
 * to 1 at start (0x0051A074) and never changed. One tick is one frame period
 * (1/60 s, or 1/120 with PORT_SIM_HZ=120), so below the target frame rate
 * the whole world slows down. Alone that is slow motion; online every copy
 * runs at its own speed, their clocks drift apart and other players' cars
 * are shown seconds late (several copies on one Mac run at 20-40 fps).
 *
 * With the patch the count is the number of periods of wall-clock time that
 * passed since the last frame: at least 1 (a fast frame never stops the
 * world), at most PORT_REALTIME_MAX_TICKS (default 4) so a long stall (a
 * loading screen, a window drag) is dropped instead of replayed.
 *
 * PORT_REALTIME_TICKS=1 turns it on. */
#include <stdint.h>
#include <stdlib.h>
#include <time.h>

int port_realtime_ticks_enabled = 0;

static long long now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (long long)t.tv_sec * 1000000000ll + t.tv_nsec;
}

static int max_ticks(void) {
    static int value = 0;
    if (!value) {
        const char *text = getenv("PORT_REALTIME_MAX_TICKS");
        value = text && atoi(text) > 0 ? atoi(text) : 4;
    }
    return value;
}

/* Ticks the frame that starts now should run, for a tick rate of `hz`.
 * Called once per frame, from the main thread only. */
uint32_t port_realtime_ticks(int hz) {
    static long long last, owed;                 /* owed: wall time not yet simulated */
    long long period = 1000000000ll / (hz > 0 ? hz : 60);
    long long now = now_ns();
    if (!last) { last = now; return 1; }
    owed += now - last;
    last = now;
    long long ticks = owed / period;
    if (ticks < 1) ticks = 1;
    if (ticks > max_ticks()) {
        ticks = max_ticks();
        owed = ticks * period;                   /* drop the rest of a stall */
    }
    owed -= ticks * period;
    if (owed < -period) owed = -period;          /* a burst of fast frames earns no credit */
    return (uint32_t)ticks;
}
