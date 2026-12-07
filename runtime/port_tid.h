/* Kernel identity of the calling thread, for ownership checks and diagnostics.
 * Linux/Android: gettid(). macOS: the system-wide thread id (Darwin's
 * SYS_gettid is an unrelated per-thread credential call). Always > 0. */
#pragma once
#include <sys/types.h>
#include <stdint.h>
#ifdef __APPLE__
#include <pthread.h>
static inline pid_t port_gettid(void) {
    uint64_t id = 0;
    pthread_threadid_np(NULL, &id);
    return (pid_t)(id & 0x7fffffff);
}
#else
#include <sys/syscall.h>
#include <unistd.h>
static inline pid_t port_gettid(void) { return (pid_t)syscall(SYS_gettid); }
#endif
