#ifndef BURNOUT_PORT_ONLINE_H
#define BURNOUT_PORT_ONLINE_H
/* Online-play configuration of the port.
 *
 * PORT_ONLINE_SERVER=<host>[:<port>] names the project's own online server
 * (server/). When it is set:
 *   - every name under ea.com resolves to <host> instead (the game only knows
 *     EA's host names, and EA's servers for this title are gone);
 *   - the EA login prompt is shown at start-up;
 *   - the game's TCP connections to the server get a transport, one of:
 *       - development: <host> is a loopback or private-network IPv4 literal;
 *         plain TCP to the server's own ports (docs/ONLINE-SECURITY.md, rule 2);
 *       - TLS tunnel: any other host. The front end runs a TLS 1.3 proxy to
 *         <host>:<port> (default 21841) and names its loopback port in
 *         PORT_ONLINE_TUNNEL; each connection to the server is connected to
 *         that proxy instead, preceded by a header naming the server port the
 *         game asked for (server/src/tunnel/mod.rs). Without the proxy there
 *         is no transport and the game stays offline. PORT_ONLINE_TLS=1 uses
 *         the tunnel for a local server too (testing a TLS server on a LAN).
 * Unset, the port stays offline-only exactly as before. */
#include <netinet/in.h>
#include <stdint.h>

/* Port of the server's TLS tunnel when PORT_ONLINE_SERVER names none. */
#define PORT_ONLINE_DEFAULT_TLS_PORT 21841

/* The configured server host (without the port), or NULL when online play
 * is off. */
const char *port_online_server(void);

/* The server's TLS tunnel port: the one in PORT_ONLINE_SERVER, else
 * PORT_ONLINE_DEFAULT_TLS_PORT. */
uint16_t port_online_server_port(void);

/* The name to resolve for `name`: the configured server for EA host names,
 * otherwise `name` itself. */
const char *port_online_redirect(const char *name);

/* Whether the unencrypted development transport may be used: only when the
 * server is a loopback or private-network IPv4 literal (127/8, 10/8,
 * 172.16/12, 192.168/16), and PORT_ONLINE_TLS is not 1. See
 * docs/ONLINE-SECURITY.md, rule 2. */
int port_online_plaintext_allowed(void);

/* Loopback port of the front end's TLS proxy (PORT_ONLINE_TUNNEL), or 0 when
 * there is none or the development transport is in use. */
uint16_t port_online_tunnel_port(void);

/* Whether the game's connections to the server have a transport: the
 * development transport or the TLS tunnel. */
int port_online_transport_available(void);

/* The server's IPv4 address (network byte order), resolved once. Returns 1
 * and fills `out`, or 0 when online play is off or the name does not
 * resolve. */
int port_online_server_address(struct in_addr *out);

/* Whether `to` is the server: the address the game's connections for the
 * server go to (EA host names resolve to it, `@dir` hands it out). */
int port_online_is_server(const struct sockaddr_in *to);

/* ProtoSSL (the game's own SSL 3.0/RC4 client, ProtoSSLConnect at 0x00868A40)
 * is asked for a secure connection to `address` ("host" or "host:port").
 * Returns 1 when the port carries that connection itself, so the game must
 * connect without its own SSL (iSecure = 0): the host is redirected to our
 * server and the runtime provides the transport (development or TLS tunnel).
 * See docs/ONLINE-SECURITY.md, rule 3. */
int port_online_takes_over_ssl(const char *address);

#endif
