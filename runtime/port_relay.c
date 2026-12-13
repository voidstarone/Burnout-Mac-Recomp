/* Game-traffic relay, client side. See port_relay.h and server/src/relay.rs. */
#include "port_relay.h"
#include "port_autologin.h"
#include "port_online.h"

#include <arpa/inet.h>
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define RELAY_PORT 17560u
#define TICKET_LEN 16
#define CLIENT_HEADER (4 + TICKET_LEN + 2 + 4 + 2)
#define RELAY_HEADER (4 + 4 + 2)
#define MAX_DATAGRAM 2048
static const uint8_t k_magic[4] = { 'P', 'R', 'Y', '1' };

static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;
static uint8_t g_ticket[TICKET_LEN];
static int g_have_ticket;
/* The end of the previous stream chunk, so a key split across reads is found. */
static char g_tail[64];
static size_t g_tail_length;
static int g_tail_fd = -1;

static int enabled(void) {
    static int value = -1;
    if (value < 0) value = port_online_transport_available();
    return value;
}

static int relay_endpoint(struct sockaddr_in *out) {
    memset(out, 0, sizeof *out);
    out->sin_family = AF_INET;
    out->sin_port = htons((uint16_t)RELAY_PORT);
    return port_online_server_address(&out->sin_addr);
}

static int hex_value(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

/* Finds "RELAY=" followed by 32 hex digits in `text`. */
static void scan(const char *text, size_t length) {
    static const char key[] = "RELAY=";
    const size_t key_length = sizeof key - 1, digits = 2 * TICKET_LEN;
    for (size_t i = 0; i + key_length + digits <= length; i++) {
        if (memcmp(text + i, key, key_length)) continue;
        if (i && text[i - 1] != '\n' && text[i - 1] != ' ' && text[i - 1] != '\t') continue;
        uint8_t ticket[TICKET_LEN];
        int ok = 1;
        for (size_t k = 0; k < TICKET_LEN && ok; k++) {
            int high = hex_value(text[i + key_length + 2 * k]), low = hex_value(text[i + key_length + 2 * k + 1]);
            ok = high >= 0 && low >= 0;
            ticket[k] = (uint8_t)(high << 4 | low);
        }
        if (!ok) continue;
        memcpy(g_ticket, ticket, sizeof ticket);
        if (!g_have_ticket) fprintf(stderr, "PORT_RELAY ticket received; game traffic goes through the relay\n");
        g_have_ticket = 1;
    }
}

void port_relay_observe_stream(int fd, const void *data, size_t length) {
    if (!enabled() || !length) return;
    char buffer[sizeof g_tail + 4096];
    pthread_mutex_lock(&g_lock);
    while (length) {
        size_t chunk = length < 4096 ? length : 4096, used = 0;
        if (g_tail_fd == fd) { memcpy(buffer, g_tail, g_tail_length); used = g_tail_length; }
        memcpy(buffer + used, data, chunk);
        used += chunk;
        scan(buffer, used);
        g_tail_length = used < sizeof g_tail ? used : sizeof g_tail;
        memcpy(g_tail, buffer + used - g_tail_length, g_tail_length);
        g_tail_fd = fd;
        data = (const uint8_t *)data + chunk;
        length -= chunk;
    }
    pthread_mutex_unlock(&g_lock);
}

int port_relay_enabled(void) { return enabled(); }

/* PORT_RELAY_STATS=1 (diagnostics): once a second, one line with the game
 * datagrams sent to and received from each player through the relay with
 * their average size in bytes (a sender with a backlog fills every datagram),
 * failed sends, and the longest time without a receive on a game socket. Comparing
 * one copy's "sent to B" with B's "received from A" shows where datagrams
 * are lost: not sent by the game, or lost between the sockets. */
#define STATS_PEERS 16
typedef struct { uint32_t address, sent, failed, received; uint64_t sent_bytes, received_bytes; } PeerStats;
static PeerStats g_stats[STATS_PEERS];
static long long g_stats_start, g_last_receive, g_longest_gap;

static int stats_enabled(void) {
    static int value = -1;
    if (value < 0) { const char *e = getenv("PORT_RELAY_STATS"); value = e && *e && *e != '0'; }
    return value;
}
static long long now_us(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (long long)t.tv_sec * 1000000ll + t.tv_nsec / 1000;
}
static PeerStats *stats_peer(uint32_t address) {
    for (int i = 0; i < STATS_PEERS; i++) {
        if (g_stats[i].address == address) return &g_stats[i];
        if (!g_stats[i].address) { g_stats[i].address = address; return &g_stats[i]; }
    }
    return NULL;
}
/* Prints and clears the counters once a second; called with g_lock held. */
static void stats_flush(long long now) {
    if (!g_stats_start) { g_stats_start = now; return; }
    if (now - g_stats_start < 1000000ll) return;
    char line[1024];
    int used = snprintf(line, sizeof line, "PORT_RELAY_STATS wall=%lld", (long long)time(NULL));
    for (int i = 0; i < STATS_PEERS && g_stats[i].address && used < (int)sizeof line - 64; i++) {
        PeerStats *p = &g_stats[i];
        struct in_addr a = { htonl(p->address) };
        used += snprintf(line + used, sizeof line - used, " %s:sent=%u/%lluB,fail=%u,recv=%u/%lluB", inet_ntoa(a),
                         p->sent, (unsigned long long)(p->sent ? p->sent_bytes / p->sent : 0), p->failed,
                         p->received, (unsigned long long)(p->received ? p->received_bytes / p->received : 0));
        p->sent = p->failed = p->received = 0;
        p->sent_bytes = p->received_bytes = 0;
    }
    snprintf(line + used, sizeof line - used, " longest_receive_gap_ms=%lld\n", g_longest_gap / 1000);
    fputs(line, stderr);
    g_longest_gap = 0;
    g_stats_start = now;
}
static void stats_sent(uint32_t address, int failed, size_t bytes) {
    if (!stats_enabled()) return;
    pthread_mutex_lock(&g_lock);
    PeerStats *p = stats_peer(address);
    if (p) { if (failed) p->failed++; else { p->sent++; p->sent_bytes += bytes; } }
    stats_flush(now_us());
    pthread_mutex_unlock(&g_lock);
}
static void stats_received(uint32_t address, size_t bytes) {
    if (!stats_enabled()) return;
    long long now = now_us();
    pthread_mutex_lock(&g_lock);
    PeerStats *p = stats_peer(address);
    if (p) { p->received++; p->received_bytes += bytes; }
    if (g_last_receive && now - g_last_receive > g_longest_gap) g_longest_gap = now - g_last_receive;
    g_last_receive = now;
    stats_flush(now);
    pthread_mutex_unlock(&g_lock);
}

/* Requested bind port per host fd (network byte order); 0: none recorded. */
#define MAX_TRACKED_FDS 4096
static uint16_t g_requested_port[MAX_TRACKED_FDS];

void port_relay_note_bind(int fd, uint16_t requested_port) {
    if (fd < 0 || fd >= MAX_TRACKED_FDS) return;
    pthread_mutex_lock(&g_lock);
    g_requested_port[fd] = requested_port;
    pthread_mutex_unlock(&g_lock);
}

void port_relay_local_name(int fd, struct sockaddr_in *name) {
    if (fd < 0 || fd >= MAX_TRACKED_FDS) return;
    pthread_mutex_lock(&g_lock);
    if (g_requested_port[fd]) name->sin_port = g_requested_port[fd];
    pthread_mutex_unlock(&g_lock);
}

int port_relay_is_virtual(const struct sockaddr_in *to) {
    return enabled() && (ntohl(to->sin_addr.s_addr) & 0xFFC00000u) == 0x64400000u;
}

ssize_t port_relay_sendto(int fd, const void *data, size_t length, int flags, const struct sockaddr_in *to) {
    struct sockaddr_in relay, self;
    socklen_t self_length = sizeof self;
    uint8_t datagram[CLIENT_HEADER + MAX_DATAGRAM];
    if (length > MAX_DATAGRAM) { errno = EMSGSIZE; return -1; }
    if (!relay_endpoint(&relay)) { errno = ENETUNREACH; return -1; }
    memset(&self, 0, sizeof self);
    if (getsockname(fd, (struct sockaddr *)&self, &self_length)) return -1;
    port_relay_local_name(fd, &self);
    pthread_mutex_lock(&g_lock);
    int have = g_have_ticket;
    memcpy(datagram + 4, g_ticket, TICKET_LEN);
    pthread_mutex_unlock(&g_lock);
    if (!have) { errno = ENETUNREACH; return -1; }
    memcpy(datagram, k_magic, 4);
    memcpy(datagram + 4 + TICKET_LEN, &self.sin_port, 2);           /* already big-endian; the game's port */
    memcpy(datagram + 4 + TICKET_LEN + 2, &to->sin_addr, 4);
    memcpy(datagram + 4 + TICKET_LEN + 6, &to->sin_port, 2);
    memcpy(datagram + CLIENT_HEADER, data, length);
    ssize_t sent = sendto(fd, datagram, CLIENT_HEADER + length, flags, (struct sockaddr *)&relay, sizeof relay);
    int saved = errno;
    stats_sent(ntohl(to->sin_addr.s_addr), sent < 0, length);
    errno = saved;
    return sent < 0 ? -1 : (ssize_t)length;
}

static size_t iov_capacity(const struct msghdr *msg) {
    size_t total = 0;
    for (size_t i = 0; i < (size_t)msg->msg_iovlen; i++) total += msg->msg_iov[i].iov_len;
    return total;
}

static void scatter(const struct msghdr *msg, const uint8_t *data, size_t length) {
    for (size_t i = 0; i < (size_t)msg->msg_iovlen && length; i++) {
        size_t part = msg->msg_iov[i].iov_len < length ? msg->msg_iov[i].iov_len : length;
        memcpy(msg->msg_iov[i].iov_base, data, part);
        data += part;
        length -= part;
    }
}

static int socket_type(int fd) {
    int type = 0;
    socklen_t length = sizeof type;
    return getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &length) ? -1 : type;
}

ssize_t port_relay_recvmsg(int fd, struct msghdr *msg, int flags) {
    if (!enabled()) return recvmsg(fd, msg, flags);
    int type = socket_type(fd);
    if (type == SOCK_STREAM) {
        ssize_t n = recvmsg(fd, msg, flags);
        if (n > 0 && !(flags & MSG_PEEK)) {
            size_t left = (size_t)n;
            for (size_t i = 0; i < (size_t)msg->msg_iovlen && left; i++) {
                size_t part = msg->msg_iov[i].iov_len < left ? msg->msg_iov[i].iov_len : left;
                port_relay_observe_stream(fd, msg->msg_iov[i].iov_base, part);
                port_autologin_observe_received(fd, msg->msg_iov[i].iov_base, part);
                left -= part;
            }
        }
        return n;
    }
    if (type != SOCK_DGRAM) return recvmsg(fd, msg, flags);
    /* Receive into a buffer with room for the relay header, then hand the
     * game what it would have received. */
    uint8_t buffer[RELAY_HEADER + MAX_DATAGRAM];
    size_t capacity = iov_capacity(msg);
    struct sockaddr_in from;
    memset(&from, 0, sizeof from);
    struct iovec whole = { buffer, sizeof buffer };
    struct msghdr inner;
    memset(&inner, 0, sizeof inner);
    inner.msg_iov = &whole; inner.msg_iovlen = 1;
    inner.msg_name = &from; inner.msg_namelen = sizeof from;
    ssize_t n = recvmsg(fd, &inner, flags);
    if (n < 0) return n;
    const uint8_t *payload = buffer;
    size_t length = (size_t)n;
    struct sockaddr_in relay;
    if (relay_endpoint(&relay) && from.sin_addr.s_addr == relay.sin_addr.s_addr && from.sin_port == relay.sin_port &&
        length >= RELAY_HEADER && !memcmp(buffer, k_magic, 4)) {
        memcpy(&from.sin_addr, buffer + 4, 4);
        memcpy(&from.sin_port, buffer + 8, 2);
        payload = buffer + RELAY_HEADER;
        length -= RELAY_HEADER;
        stats_received(ntohl(from.sin_addr.s_addr), length);
    }
    msg->msg_flags = inner.msg_flags;
    if (inner.msg_flags & MSG_TRUNC) {
        static int reported;
        if (reported < 20) { reported++; fprintf(stderr, "PORT_RELAY datagram longer than %zu bytes cut short on receipt\n", sizeof buffer); }
    }
    if (length > capacity) {
        static int reported;
        if (reported < 20) { reported++; fprintf(stderr, "PORT_RELAY %zu-byte datagram from %s:%u cut to the game's %zu-byte buffer\n",
                                                 length, inet_ntoa(from.sin_addr), ntohs(from.sin_port), capacity); }
        msg->msg_flags |= MSG_TRUNC; length = capacity;
    }
    scatter(msg, payload, length);
    if (msg->msg_name && msg->msg_namelen >= sizeof from) {
        memcpy(msg->msg_name, &from, sizeof from);
        msg->msg_namelen = sizeof from;
    }
    return (ssize_t)length;
}
