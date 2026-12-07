/* Implementations behind macos/port_macos_compat.h (macOS build only). */
#define _DARWIN_C_SOURCE
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/fcntl.h>
#include <unistd.h>
#include <pthread.h>
#include <time.h>
#include <stdint.h>
#include <stdio.h>
#include <errno.h>

#include "port_macos_compat.h"
#undef pthread_cond_init
#undef pthread_cond_destroy
#undef getrusage
#undef pthread_cond_timedwait

/* --- getrandom(buf, len, 0): fill with CSPRNG bytes -------------------- */
int getrandom(void *buf, size_t len, unsigned flags) {
    (void)flags;
    arc4random_buf(buf, len);
    return (int)len;
}

/* --- condition variables on CLOCK_MONOTONIC ----------------------------- */
/* Darwin condvars are wall-clock timed only. pthread_condattr_setclock
 * records which attribute objects asked for CLOCK_MONOTONIC, mac_cond_init
 * records every condition variable created from one of them, and
 * mac_cond_timedwait converts their deadlines, so timed waits keep their
 * Linux semantics. The game creates thousands of events, each with its own
 * condition variable, so the set grows and entries leave on destroy. */
static pthread_mutex_t g_cond_lock = PTHREAD_MUTEX_INITIALIZER;

#define MONO_ATTRS 16
static const pthread_condattr_t *g_mono_attrs[MONO_ATTRS];

/* Open-addressing pointer set (linear probing, tombstones). g_cond_lock held. */
#define SLOT_EMPTY ((const pthread_cond_t *)0)
#define SLOT_GONE  ((const pthread_cond_t *)1)
static const pthread_cond_t **g_mono_conds;
static size_t g_mono_capacity, g_mono_filled;      /* filled counts tombstones */

static size_t slot_of(const pthread_cond_t *cond, size_t capacity) {
    return (size_t)(((uintptr_t)cond >> 4) * 0x9E3779B97F4A7C15ull) & (capacity - 1);
}
static int set_contains(const pthread_cond_t *cond) {
    if (!g_mono_capacity) return 0;
    for (size_t i = slot_of(cond, g_mono_capacity);; i = (i + 1) & (g_mono_capacity - 1)) {
        if (g_mono_conds[i] == cond) return 1;
        if (g_mono_conds[i] == SLOT_EMPTY) return 0;
    }
}
static void set_place(const pthread_cond_t **table, size_t capacity, const pthread_cond_t *cond) {
    size_t i = slot_of(cond, capacity);
    while (table[i] != SLOT_EMPTY) i = (i + 1) & (capacity - 1);
    table[i] = cond;
}
static int set_insert(const pthread_cond_t *cond) {
    if (set_contains(cond)) return 0;
    if ((g_mono_filled + 1) * 2 > g_mono_capacity) {        /* rebuild: drops tombstones */
        size_t live = 0;
        for (size_t i = 0; i < g_mono_capacity; i++)
            if (g_mono_conds[i] != SLOT_EMPTY && g_mono_conds[i] != SLOT_GONE) live++;
        size_t capacity = 256;
        while (capacity < (live + 1) * 4) capacity *= 2;
        const pthread_cond_t **table = calloc(capacity, sizeof *table);
        if (!table) return ENOMEM;
        for (size_t i = 0; i < g_mono_capacity; i++)
            if (g_mono_conds[i] != SLOT_EMPTY && g_mono_conds[i] != SLOT_GONE)
                set_place(table, capacity, g_mono_conds[i]);
        free(g_mono_conds);
        g_mono_conds = table; g_mono_capacity = capacity; g_mono_filled = live;
    }
    set_place(g_mono_conds, g_mono_capacity, cond);
    g_mono_filled++;
    return 0;
}
static void set_remove(const pthread_cond_t *cond) {
    if (!g_mono_capacity) return;
    for (size_t i = slot_of(cond, g_mono_capacity);; i = (i + 1) & (g_mono_capacity - 1)) {
        if (g_mono_conds[i] == cond) { g_mono_conds[i] = SLOT_GONE; return; }
        if (g_mono_conds[i] == SLOT_EMPTY) return;
    }
}

int pthread_condattr_setclock(pthread_condattr_t *attr, clockid_t clock_id) {
    if (clock_id != CLOCK_MONOTONIC && clock_id != CLOCK_REALTIME) return EINVAL;
    int rc = clock_id == CLOCK_MONOTONIC ? ENOMEM : 0;
    pthread_mutex_lock(&g_cond_lock);
    for (size_t i = 0; i < MONO_ATTRS; i++)                 /* forget an earlier choice */
        if (g_mono_attrs[i] == attr) g_mono_attrs[i] = NULL;
    for (size_t i = 0; i < MONO_ATTRS && clock_id == CLOCK_MONOTONIC; i++)
        if (!g_mono_attrs[i]) { g_mono_attrs[i] = attr; rc = 0; break; }
    pthread_mutex_unlock(&g_cond_lock);
    return rc;
}

int mac_cond_init(pthread_cond_t *cond, const pthread_condattr_t *attr) {
    int rc = pthread_cond_init(cond, attr);
    if (rc) return rc;
    int mono = 0;
    pthread_mutex_lock(&g_cond_lock);
    for (size_t i = 0; attr && i < MONO_ATTRS; i++)
        if (g_mono_attrs[i] == attr) { mono = 1; break; }
    if (mono) rc = set_insert(cond);
    else set_remove(cond);                                  /* address reused by a wall-clock one */
    pthread_mutex_unlock(&g_cond_lock);
    if (rc) pthread_cond_destroy(cond);
    return rc;
}

int mac_cond_destroy(pthread_cond_t *cond) {
    pthread_mutex_lock(&g_cond_lock);
    set_remove(cond);
    pthread_mutex_unlock(&g_cond_lock);
    return pthread_cond_destroy(cond);
}

static int is_mono(pthread_cond_t *cond) {
    pthread_mutex_lock(&g_cond_lock);
    int mono = set_contains(cond);
    pthread_mutex_unlock(&g_cond_lock);
    return mono;
}

int mac_cond_timedwait(pthread_cond_t *cond, pthread_mutex_t *mutex,
                       const struct timespec *abs) {
    if (!abs || !is_mono(cond))
        return pthread_cond_timedwait(cond, mutex, abs);
    struct timespec now_m, now_w;
    clock_gettime(CLOCK_MONOTONIC, &now_m);
    clock_gettime(CLOCK_REALTIME, &now_w);
    int64_t delta = (int64_t)(abs->tv_sec - now_m.tv_sec) * 1000000000LL +
                    (int64_t)(abs->tv_nsec - now_m.tv_nsec);
    if (delta < 0) delta = 0;
    struct timespec wall;
    wall.tv_sec = now_w.tv_sec + (time_t)(delta / 1000000000LL);
    wall.tv_nsec = now_w.tv_nsec + (long)(delta % 1000000000LL);
    if (wall.tv_nsec >= 1000000000L) { wall.tv_sec++; wall.tv_nsec -= 1000000000L; }
    return pthread_cond_timedwait(cond, mutex, &wall);
}

/* --- socket: Linux type flags -------------------------------------------- */
int port_mac_socket(int domain, int type, int protocol) {
    int fd = (socket)(domain, type & ~SOCK_CLOEXEC, protocol);   /* parenthesised: the real function */
    if (fd >= 0 && (type & SOCK_CLOEXEC) && fcntl(fd, F_SETFD, FD_CLOEXEC) != 0) {
        int saved = errno;
        close(fd);
        errno = saved;
        return -1;
    }
    return fd;
}

/* --- accept4: accept + close-on-exec flag ------------------------------ */
int accept4(int sockfd, struct sockaddr *addr, socklen_t *addrlen, int flags) {
    int fd = accept(sockfd, addr, addrlen);
    if (fd >= 0 && (flags & SOCK_CLOEXEC))
        fcntl(fd, F_SETFD, FD_CLOEXEC);
    return fd;
}

/* --- clock_nanosleep: relative, or absolute against the given clock ------ */
/* Returns the error number (not -1/errno), as the Linux function does. */
int clock_nanosleep(clockid_t clock_id, int flags,
                    const struct timespec *req, struct timespec *rem) {
    struct timespec wait = *req;
    if (flags & TIMER_ABSTIME) {
        struct timespec now;
        if (clock_gettime(clock_id, &now)) return errno;
        int64_t delta = (int64_t)(req->tv_sec - now.tv_sec) * 1000000000LL +
                        (int64_t)(req->tv_nsec - now.tv_nsec);
        if (delta <= 0) return 0;
        wait.tv_sec = (time_t)(delta / 1000000000LL);
        wait.tv_nsec = (long)(delta % 1000000000LL);
        rem = NULL;                         /* absolute sleeps report no remainder */
    }
    return nanosleep(&wait, rem) ? errno : 0;
}

/* --- getrusage(RUSAGE_THREAD): CPU time of the calling thread ------------ */
#include <mach/mach.h>
int mac_getrusage(int who, struct rusage *usage) {
    if (who != RUSAGE_THREAD) return getrusage(who, usage);
    thread_basic_info_data_t info;
    mach_msg_type_number_t count = THREAD_BASIC_INFO_COUNT;
    mach_port_t self = mach_thread_self();
    kern_return_t kr = thread_info(self, THREAD_BASIC_INFO, (thread_info_t)&info, &count);
    mach_port_deallocate(mach_task_self(), self);
    if (kr != KERN_SUCCESS) { errno = EINVAL; return -1; }
    memset(usage, 0, sizeof *usage);
    usage->ru_utime.tv_sec = info.user_time.seconds;
    usage->ru_utime.tv_usec = info.user_time.microseconds;
    usage->ru_stime.tv_sec = info.system_time.seconds;
    usage->ru_stime.tv_usec = info.system_time.microseconds;
    return 0;
}
