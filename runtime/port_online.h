#ifndef BURNOUT_PORT_ONLINE_H
#define BURNOUT_PORT_ONLINE_H
/* Online-play configuration of the port.
 *
 * PORT_ONLINE_SERVER=<host> names the project's own online server (server/).
 * When it is set:
 *   - every name under ea.com resolves to <host> instead (the game only knows
 *     EA's host names, and EA's servers for this title are gone);
 *   - secur32 offers a development transport to that server (runtime/orig_sspi.c);
 *   - the EA login prompt is shown at start-up.
 * Unset, the port stays offline-only exactly as before. */

/* The configured server host, or NULL when online play is off. */
const char *port_online_server(void);

/* The name to resolve for `name`: the configured server for EA host names,
 * otherwise `name` itself. */
const char *port_online_redirect(const char *name);

/* Whether the unencrypted development transport may be used: only when the
 * server is a loopback or private-network IPv4 literal (127/8, 10/8,
 * 172.16/12, 192.168/16). See docs/ONLINE-SECURITY.md, rule 2. */
int port_online_plaintext_allowed(void);

/* ProtoSSL (the game's own SSL 3.0/RC4 client, ProtoSSLConnect at 0x00868A40)
 * is asked for a secure connection to `address` ("host" or "host:port").
 * Returns 1 when the port carries that connection itself, so the game must
 * connect without its own SSL (iSecure = 0): the host is redirected to our
 * server and the runtime provides the transport. Today that is only the
 * local development transport; with a public server the game's request is
 * left alone until the runtime's TLS 1.3 tunnel exists.
 * See docs/ONLINE-SECURITY.md, rule 3. */
int port_online_takes_over_ssl(const char *address);

#endif
