/* Clears a saved login the online server refused. See port_autologin.h. */
#include "port_autologin.h"

#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

/* Lobby packet: command (4 bytes), code (4), length (u32 big-endian, header
 * included), then `key=value` lines (server/src/lobby/packet.rs). */
#define HEADER_LEN 12u
/* Larger lengths mean this stream is not the lobby (QoS HTTP, ...). */
#define MAX_PACKET_LEN (64u * 1024u)
/* The part of an `auth` request kept to look for TOKEN. */
#define MAX_BODY_KEPT 1024u
#define MAX_STREAMS 16
#define SAVE_FILE "/AppData/Local/Criterion Games/Burnout Paradise/Save/AutoLogin.BurnoutParadiseSave"

typedef struct {
    uint8_t header[HEADER_LEN];
    uint32_t have_header, body_left, kept;
    char body[MAX_BODY_KEPT];
    int keep; /* this packet is an `auth`: its body is kept */
    int not_lobby;
} Framer;

typedef struct {
    int fd, used;
    Framer sent, received;
    int token_auth_pending; /* an `auth` with TOKEN awaits its reply */
} Stream;

static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;
static Stream g_streams[MAX_STREAMS];
static char g_save_path[1024];

void port_autologin_configure(const char *user_root) {
    pthread_mutex_lock(&g_lock);
    if (user_root && snprintf(g_save_path, sizeof g_save_path, "%s" SAVE_FILE, user_root) >= (int)sizeof g_save_path)
        g_save_path[0] = 0;
    pthread_mutex_unlock(&g_lock);
}

static Stream *stream_of(int fd, int create) {
    Stream *free_slot = NULL;
    for (int i = 0; i < MAX_STREAMS; i++) {
        if (g_streams[i].used && g_streams[i].fd == fd) return &g_streams[i];
        if (!g_streams[i].used && !free_slot) free_slot = &g_streams[i];
    }
    if (!create || !free_slot) return NULL;
    memset(free_slot, 0, sizeof *free_slot);
    free_slot->fd = fd;
    free_slot->used = 1;
    return free_slot;
}

void port_autologin_forget(int fd) {
    pthread_mutex_lock(&g_lock);
    Stream *s = stream_of(fd, 0);
    if (s) s->used = 0;
    pthread_mutex_unlock(&g_lock);
}

/* Whether an `auth` body carries a non-empty TOKEN line. */
static int has_token(const char *body, uint32_t length) {
    static const char key[] = "TOKEN=";
    const uint32_t key_length = sizeof key - 1;
    for (uint32_t i = 0; i + key_length < length; i++) {
        if (i && body[i - 1] != '\n') continue;
        if (!memcmp(body + i, key, key_length) && body[i + key_length] != '\n' && body[i + key_length] != 0) return 1;
    }
    return 0;
}

/* Overwrites the saved login with zeros, keeping its size, as the game does
 * when "remember me" is off. Called with g_lock held. */
static void clear_saved_login(void) {
    if (!g_save_path[0]) return;
    int fd = open(g_save_path, O_WRONLY | O_CLOEXEC);
    if (fd < 0) return; /* nothing saved */
    off_t size = lseek(fd, 0, SEEK_END);
    int ok = size >= 0 && lseek(fd, 0, SEEK_SET) == 0;
    static const uint8_t zeros[1024];
    for (off_t done = 0; ok && done < size;) {
        size_t part = (size_t)(size - done) < sizeof zeros ? (size_t)(size - done) : sizeof zeros;
        ssize_t n = write(fd, zeros, part);
        ok = n > 0;
        if (ok) done += n;
    }
    if (ok) ok = fsync(fd) == 0;
    close(fd);
    fprintf(stderr, ok ? "PORT_AUTOLOGIN the server refused the saved login; cleared it, sign in with name and password\n"
                       : "PORT_AUTOLOGIN the server refused the saved login; clearing it failed\n");
}

/* A whole packet went by. Called with g_lock held. */
static void packet_done(Stream *s, int sent, const Framer *f) {
    if (memcmp(f->header, "auth", 4)) return;
    if (sent) {
        s->token_auth_pending = has_token(f->body, f->kept);
        return;
    }
    if (s->token_auth_pending && !memcmp(f->header + 4, "pass", 4)) clear_saved_login();
    s->token_auth_pending = 0;
}

static void frame(Stream *s, int sent, const uint8_t *data, size_t length) {
    Framer *f = sent ? &s->sent : &s->received;
    while (length && !f->not_lobby) {
        if (f->have_header < HEADER_LEN) {
            size_t part = HEADER_LEN - f->have_header < length ? HEADER_LEN - f->have_header : length;
            memcpy(f->header + f->have_header, data, part);
            f->have_header += (uint32_t)part;
            data += part;
            length -= part;
            if (f->have_header < HEADER_LEN) return;
            uint32_t total = (uint32_t)f->header[8] << 24 | (uint32_t)f->header[9] << 16 |
                             (uint32_t)f->header[10] << 8 | f->header[11];
            if (total < HEADER_LEN || total > MAX_PACKET_LEN) { f->not_lobby = 1; return; }
            f->body_left = total - HEADER_LEN;
            f->kept = 0;
            f->keep = !memcmp(f->header, "auth", 4);
        }
        size_t part = f->body_left < length ? f->body_left : length;
        if (f->keep && f->kept < MAX_BODY_KEPT) {
            size_t room = MAX_BODY_KEPT - f->kept, copy = part < room ? part : room;
            memcpy(f->body + f->kept, data, copy);
            f->kept += (uint32_t)copy;
        }
        f->body_left -= (uint32_t)part;
        data += part;
        length -= part;
        if (!f->body_left) {
            packet_done(s, sent, f);
            f->have_header = 0;
        }
    }
}

static void observe(int fd, int sent, const void *data, size_t length) {
    if (!length) return;
    pthread_mutex_lock(&g_lock);
    Stream *s = stream_of(fd, 1);
    if (s) frame(s, sent, data, length);
    pthread_mutex_unlock(&g_lock);
}

void port_autologin_observe_sent(int fd, const void *data, size_t length) { observe(fd, 1, data, length); }

void port_autologin_observe_received(int fd, const void *data, size_t length) { observe(fd, 0, data, length); }
