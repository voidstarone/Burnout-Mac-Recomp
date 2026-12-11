#ifndef BURNOUT_PORT_RELAY_H
#define BURNOUT_PORT_RELAY_H
/* Game traffic between players goes through the online server's relay
 * (docs/ONLINE-SECURITY.md, rule 5; server side: server/src/relay.rs).
 *
 * The server lists every player to the others under a virtual address in
 * 100.64.0.0/10. A UDP datagram the game sends to such an address is wrapped
 * with this connection's relay ticket and sent to the relay instead; a
 * datagram from the relay is unwrapped and handed to the game as if it came
 * from the sending player's virtual address. The ticket arrives in the lobby
 * server's `pers` reply (`RELAY=<32 hex digits>`), which the runtime sees in
 * the lobby stream it carries.
 *
 * Active only while the game's connections to the server have a transport
 * (port_online_transport_available: development or TLS tunnel); otherwise
 * every call here is a no-op and the plain host socket call is made. The
 * relay itself is plain UDP to the server's address in both cases: the
 * ticket comes over the protected lobby connection. */
#include <stddef.h>
#include <stdint.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <netinet/in.h>
#include <sys/uio.h>

/* Whether this run sends game traffic through the relay (online with a
 * transport). True from start-up, before any ticket arrives. */
int port_relay_enabled(void);

/* Looks for the relay ticket in data received on stream socket `fd`. */
void port_relay_observe_stream(int fd, const void *data, size_t length);

/* Whether `to` is a player's virtual address (100.64.0.0/10). */
int port_relay_is_virtual(const struct sockaddr_in *to);

/* Records the port the game asked to bind datagram socket `fd` to
 * (network byte order; 0 for "any"). When that port was taken and the socket
 * got another one (a second copy of the game on this machine), datagrams
 * still name the requested port as their source: the game finds its peers by
 * address and port, and expects every player on the game's own port. */
void port_relay_note_bind(int fd, uint16_t requested_port);

/* Puts the port the game asked for into `name`, the host's local name of
 * datagram socket `fd`, when the socket got another one (see
 * port_relay_note_bind); otherwise leaves `name` as it is. The game must see
 * the port it bound: DirtySock's CommUDPListen (0x008654E0) asks every open
 * link's socket for its bound port (SocketInfo 'bind', 0x0086F3E0) and shares
 * the socket whose port equals the one it wants. Shown the host's substitute
 * port it found no match and opened one socket per link; the relay answers
 * a player on the socket that sent last, so most datagrams arrived on
 * another link's socket, and CommUDP drops a packet whose socket is not its
 * link's (0x008649ED). */
void port_relay_local_name(int fd, struct sockaddr_in *name);

/* Sends `length` bytes to virtual address `to` through the relay, from
 * datagram socket `fd`. Returns `length` or -1 with errno set (ENETUNREACH
 * while no ticket is known). */
ssize_t port_relay_sendto(int fd, const void *data, size_t length, int flags, const struct sockaddr_in *to);

/* recvmsg() for the game's sockets: on a datagram socket a datagram from the
 * relay is unwrapped (payload into msg_iov, its sender into msg_name); on a
 * stream socket the data is passed to port_relay_observe_stream. Same result
 * convention as recvmsg. */
ssize_t port_relay_recvmsg(int fd, struct msghdr *msg, int flags);

#endif
