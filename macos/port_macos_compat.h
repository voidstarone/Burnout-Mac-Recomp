/* macOS compatibility shims for the port runtime (force-included into every C
 * translation unit of the macOS build; see macos/build-macos-lib.py).
 * Provides the Linux-only APIs the guest layer uses, without touching the
 * runtime sources. Implementations live in macos/mac_compat.c. */
#pragma once
#if defined(__APPLE__) && !defined(PORT_MACOS_COMPAT_H)
#define PORT_MACOS_COMPAT_H
/* ucontext_t (runtime/port_prof.c) is deprecated-but-present on Darwin and
 * only declared under _XOPEN_SOURCE; _DARWIN_C_SOURCE unlocks the BSD API
 * surface (SOCK_CLOEXEC-style constants) the runtime uses. */
#define _XOPEN_SOURCE 1
#define _DARWIN_C_SOURCE
#include <sys/types.h>
#include <sys/socket.h>
#include <sys/resource.h>
#include <pthread.h>
#include <stddef.h>

/* Linux-only APIs provided by macos/mac_compat.c. */
int getrandom(void *buf, size_t len, unsigned flags);
int pthread_condattr_setclock(pthread_condattr_t *attr, clockid_t clock_id);
int accept4(int sockfd, struct sockaddr *addr, socklen_t *addrlen, int flags);
/* Darwin has no clock_nanosleep at all. */
int clock_nanosleep(clockid_t clock_id, int flags,
                    const struct timespec *req, struct timespec *rem);

/* Darwin's pthread_setname_np takes only the name; Linux's takes (thread, name). */
#define pthread_setname_np(thread, name) pthread_setname_np(name)

/* Darwin has no _SC_AVPHYS_PAGES; _SC_PHYS_PAGES is the same value for the
 * guest's GlobalMemoryStatusEx projection. */
#define _SC_AVPHYS_PAGES _SC_PHYS_PAGES

/* SOCK_CLOEXEC exists on Linux only; the same bit value as Linux's. Darwin's
 * socket() rejects the unknown type bit (every socket failed, so Winsock
 * reported WSASYSNOTREADY), so socket() goes through port_mac_socket, which
 * strips the bit and sets FD_CLOEXEC with fcntl instead. */
#ifndef SOCK_CLOEXEC
#define SOCK_CLOEXEC 0x10000000
#endif
int port_mac_socket(int domain, int type, int protocol);
#define socket(domain, type, protocol) port_mac_socket(domain, type, protocol)

/* Darwin's getrusage has no RUSAGE_THREAD; mac_getrusage serves it from the
 * Mach per-thread accounting and forwards everything else. */
#ifndef RUSAGE_THREAD
#define RUSAGE_THREAD 0x7001
#endif
int mac_getrusage(int who, struct rusage *usage);
#define getrusage(who, usage) mac_getrusage(who, usage)

/* Linux CLOCK_BOOTTIME (monotonic, counts sleep): Darwin's CLOCK_MONOTONIC
 * has exactly that behaviour (mach_continuous_time). */
#include <time.h>
#ifndef CLOCK_BOOTTIME
#define CLOCK_BOOTTIME CLOCK_MONOTONIC
#endif

/* CPU affinity (runtime/static_threads.c): no-op on macOS. */
typedef struct { unsigned long bits; } cpu_set_t;
static inline void CPU_ZERO(cpu_set_t *s) { s->bits = 0; }
static inline void CPU_SET(int cpu, cpu_set_t *s) {
    if ((unsigned)cpu < 8 * sizeof s->bits) s->bits |= 1UL << cpu;
}
static inline int sched_setaffinity(int pid, size_t size, const cpu_set_t *set) {
    (void)pid; (void)size; (void)set; return 0;
}

#ifndef TIMER_ABSTIME
#define TIMER_ABSTIME 1
#endif

/* Condvars created through pthread_cond_init with a CLOCK_MONOTONIC attribute
 * get their timed waits converted from monotonic to wall-clock deadlines
 * (Darwin condvars are wall-clock timed only). See mac_compat.c. */
#define pthread_cond_init(cond, attr) mac_cond_init(cond, attr)
#define pthread_cond_destroy(cond) mac_cond_destroy(cond)
int mac_cond_destroy(pthread_cond_t *cond);
#define pthread_cond_timedwait(cond, mutex, abs) mac_cond_timedwait(cond, mutex, abs)
int mac_cond_init(pthread_cond_t *cond, const pthread_condattr_t *attr);
int mac_cond_timedwait(pthread_cond_t *cond, pthread_mutex_t *mutex,
                       const struct timespec *abs);

#endif /* PORT_MACOS_COMPAT_H */
