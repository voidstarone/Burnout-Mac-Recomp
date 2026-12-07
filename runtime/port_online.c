/* Online-play configuration of the port. See port_online.h. */
#include "port_online.h"

#include <arpa/inet.h>
#include <netdb.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>

static char g_host[256];
static uint16_t g_port;

/* Splits PORT_ONLINE_SERVER into host and port. */
static void parse_server(void) {
    const char *value = getenv("PORT_ONLINE_SERVER");
    g_port = PORT_ONLINE_DEFAULT_TLS_PORT;
    if (!value || !*value) return;
    const char *colon = strrchr(value, ':');
    size_t length = colon ? (size_t)(colon - value) : strlen(value);
    if (colon) {
        char *end = NULL;
        unsigned long port = strtoul(colon + 1, &end, 10);
        if (!colon[1] || *end || port == 0 || port > 65535 || length == 0) {
            fprintf(stderr, "PORT_NOTE PORT_ONLINE_SERVER '%s' is not <host> or <host>:<port>; online play is off\n", value);
            return;
        }
        g_port = (uint16_t)port;
    }
    if (length >= sizeof g_host) {
        fprintf(stderr, "PORT_NOTE PORT_ONLINE_SERVER host name too long; online play is off\n");
        return;
    }
    memcpy(g_host, value, length);
    g_host[length] = 0;
}

static void read_server(void) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, parse_server);
}

const char *port_online_server(void) {
    read_server();
    return g_host[0] ? g_host : NULL;
}

uint16_t port_online_server_port(void) {
    read_server();
    return g_port;
}

static int is_ea_host(const char *name) {
    static const char suffix[] = ".ea.com";
    size_t length = strlen(name), suffix_length = sizeof suffix - 1;
    if (!strcasecmp(name, "ea.com")) return 1;
    return length > suffix_length && !strcasecmp(name + length - suffix_length, suffix);
}

const char *port_online_redirect(const char *name) {
    const char *server = port_online_server();
    if (!server || !name || !is_ea_host(name)) return name;
    return server;
}

static int is_local_ipv4(uint32_t address) {
    return (address >> 24) == 127 || (address >> 24) == 10 ||
           (address >> 20) == ((172u << 4) | 1u) ||           /* 172.16.0.0/12 */
           (address >> 16) == ((192u << 8) | 168u);
}

int port_online_plaintext_allowed(void) {
    const char *server = port_online_server();
    const char *force_tls = getenv("PORT_ONLINE_TLS");
    struct in_addr address;
    if (force_tls && force_tls[0] == '1') return 0;
    if (!server || inet_pton(AF_INET, server, &address) != 1) return 0;
    return is_local_ipv4(ntohl(address.s_addr));
}

uint16_t port_online_tunnel_port(void) {
    static int read;
    static uint16_t port;
    if (!read) {
        const char *value = getenv("PORT_ONLINE_TUNNEL");
        unsigned long parsed = value ? strtoul(value, NULL, 10) : 0;
        if (port_online_server() && !port_online_plaintext_allowed() && parsed > 0 && parsed <= 65535) port = (uint16_t)parsed;
        read = 1;
    }
    return port;
}

int port_online_transport_available(void) {
    return port_online_plaintext_allowed() || port_online_tunnel_port() != 0;
}

static struct in_addr g_address;
static int g_resolved;

static void resolve_server(void) {
    struct addrinfo hints, *list = NULL;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;
    int rc = getaddrinfo(port_online_server(), NULL, &hints, &list);
    if (rc || !list) {
        fprintf(stderr, "PORT_NOTE online server '%s' does not resolve: %s\n", port_online_server(), rc ? gai_strerror(rc) : "no address");
        return;
    }
    g_address = ((struct sockaddr_in *)list->ai_addr)->sin_addr;
    g_resolved = 1;
    freeaddrinfo(list);
}

int port_online_server_address(struct in_addr *out) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    if (!port_online_server()) return 0;
    pthread_once(&once, resolve_server);
    if (g_resolved) *out = g_address;
    return g_resolved;
}

int port_online_is_server(const struct sockaddr_in *to) {
    struct in_addr server;
    return to->sin_family == AF_INET && port_online_server_address(&server) && to->sin_addr.s_addr == server.s_addr;
}

int port_online_takes_over_ssl(const char *address) {
    char host[256];
    size_t length = 0;
    if (!address) return 0;
    while (address[length] && address[length] != ':' && length < sizeof host - 1) {
        host[length] = address[length];
        length++;
    }
    host[length] = 0;
    if (port_online_redirect(host) == host) return 0;     /* not one of ours */
    return port_online_transport_available();
}
