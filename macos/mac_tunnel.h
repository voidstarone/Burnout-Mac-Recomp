#ifndef BURNOUT_MAC_TUNNEL_H
#define BURNOUT_MAC_TUNNEL_H
/* The macOS front end's TLS proxy for online play (runtime/port_online.h,
 * docs/ONLINE-SECURITY.md rules 1 and 3).
 *
 * Listens on a loopback port. Every connection accepted there gets its own
 * TLS 1.3 connection to the online server, verified the standard way (system
 * trust store, certificate for `host`), and bytes are copied both ways
 * unchanged. The runtime connects the game's sockets for the server here and
 * writes the tunnel header itself, so the proxy knows nothing of the game.
 *
 * Built on Network.framework. */
#include <stdint.h>

/* Starts the proxy for `host`:`port`. `ca_file`, normally NULL, names a PEM
 * certificate to trust as the only root instead of the system's (a test
 * server with its own CA); the host name is still checked. Returns the
 * loopback port, or 0 when the listener could not start. */
uint16_t mac_tunnel_start(const char *host, uint16_t port, const char *ca_file);

#endif
