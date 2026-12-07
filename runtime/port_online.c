/* Online-play configuration of the port. See port_online.h. */
#include "port_online.h"

#include <arpa/inet.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

const char *port_online_server(void) {
    static int read;
    static const char *server;
    if (!read) {
        const char *value = getenv("PORT_ONLINE_SERVER");
        server = value && *value ? value : NULL;
        read = 1;
    }
    return server;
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
    struct in_addr address;
    if (!server || inet_pton(AF_INET, server, &address) != 1) return 0;
    return is_local_ipv4(ntohl(address.s_addr));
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
    return port_online_plaintext_allowed();
}
