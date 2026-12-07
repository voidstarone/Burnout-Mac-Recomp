/* TLS proxy for online play. See mac_tunnel.h. Built with ARC. */
#import "mac_tunnel.h"

#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <Security/Security.h>

#include <stdio.h>
#include <stdlib.h>

/* Largest chunk read from either side at once. */
#define CHUNK (64u * 1024u)

static dispatch_queue_t g_queue;
static nw_listener_t g_listener;        /* kept for the life of the process */
static NSString *g_host;
static NSString *g_port;
static NSArray *g_anchors;              /* nil: the system trust store */

static int trace(void) {
    static int value = -1;
    if (value < 0) value = getenv("PORT_TRACE_NET") ? 1 : 0;
    return value;
}

/* The certificates of a PEM file, or nil. */
static NSArray *load_anchors(const char *path) {
    NSString *text = [NSString stringWithContentsOfFile:@(path) encoding:NSASCIIStringEncoding error:nil];
    if (!text) return nil;
    NSMutableArray *certificates = [NSMutableArray array];
    NSString *begin = @"-----BEGIN CERTIFICATE-----", *end = @"-----END CERTIFICATE-----";
    NSRange search = NSMakeRange(0, text.length);
    for (;;) {
        NSRange start = [text rangeOfString:begin options:0 range:search];
        if (start.location == NSNotFound) break;
        NSUInteger body = NSMaxRange(start);
        NSRange stop = [text rangeOfString:end options:0 range:NSMakeRange(body, text.length - body)];
        if (stop.location == NSNotFound) break;
        NSString *base64 = [text substringWithRange:NSMakeRange(body, stop.location - body)];
        NSData *der = [[NSData alloc] initWithBase64EncodedString:base64 options:NSDataBase64DecodingIgnoreUnknownCharacters];
        SecCertificateRef certificate = der ? SecCertificateCreateWithData(NULL, (__bridge CFDataRef)der) : NULL;
        if (certificate) [certificates addObject:(__bridge_transfer id)certificate];
        search = NSMakeRange(NSMaxRange(stop), text.length - NSMaxRange(stop));
    }
    return certificates.count ? certificates : nil;
}

/* Checks the server's certificate against g_anchors only, for g_host. */
static void verify_with_anchors(sec_protocol_metadata_t metadata, sec_trust_t trust_ref, sec_protocol_verify_complete_t complete) {
    (void)metadata;
    SecTrustRef trust = sec_trust_copy_ref(trust_ref);
    SecPolicyRef policy = SecPolicyCreateSSL(true, (__bridge CFStringRef)g_host);
    CFErrorRef error = NULL;
    bool trusted = SecTrustSetPolicies(trust, policy) == errSecSuccess &&
                   SecTrustSetAnchorCertificates(trust, (__bridge CFArrayRef)g_anchors) == errSecSuccess &&
                   SecTrustSetAnchorCertificatesOnly(trust, true) == errSecSuccess &&
                   SecTrustEvaluateWithError(trust, &error);
    if (!trusted) {
        NSString *reason = error ? [(__bridge NSError *)error localizedDescription] : @"not trusted";
        fprintf(stderr, "PORT_TUNNEL server certificate refused: %s\n", reason.UTF8String);
    }
    if (error) CFRelease(error);
    CFRelease(policy);
    CFRelease(trust);
    complete(trusted);
}

static nw_parameters_t server_parameters(void) {
    return nw_parameters_create_secure_tcp(^(nw_protocol_options_t tls_options) {
        sec_protocol_options_t options = nw_tls_copy_sec_protocol_options(tls_options);
        sec_protocol_options_set_min_tls_protocol_version(options, tls_protocol_version_TLSv13);
        if (g_anchors) sec_protocol_options_set_verify_block(options, ^(sec_protocol_metadata_t m, sec_trust_t t, sec_protocol_verify_complete_t c) {
            verify_with_anchors(m, t, c);
        }, g_queue);
    }, NW_PARAMETERS_DEFAULT_CONFIGURATION);
}

static void close_pair(nw_connection_t a, nw_connection_t b) {
    nw_connection_cancel(a);
    nw_connection_cancel(b);
}

/* Copies everything `from` receives to `to`, one chunk at a time: the next
 * read waits until the previous chunk is sent. When `from` ends, its last
 * bytes go out as the final message, which closes `to` cleanly (a TLS
 * close_notify toward the server); then both are closed. A failure on either
 * side closes both at once. */
static void pump(nw_connection_t from, nw_connection_t to) {
    nw_connection_receive(from, 1, CHUNK, ^(dispatch_data_t content, nw_content_context_t context, bool is_complete, nw_error_t error) {
        (void)context;
        if (error) {
            close_pair(from, to);
            return;
        }
        if (!content && !is_complete) {
            pump(from, to);
            return;
        }
        nw_content_context_t message = is_complete ? NW_CONNECTION_FINAL_MESSAGE_CONTEXT : NW_CONNECTION_DEFAULT_MESSAGE_CONTEXT;
        nw_connection_send(to, content, message, is_complete, ^(nw_error_t send_error) {
            if (send_error || is_complete) close_pair(from, to);
            else pump(from, to);
        });
    });
}

static void accept_connection(nw_connection_t game) {
    nw_endpoint_t endpoint = nw_endpoint_create_host(g_host.UTF8String, g_port.UTF8String);
    nw_connection_t server = nw_connection_create(endpoint, server_parameters());
    nw_connection_set_queue(game, g_queue);
    nw_connection_set_queue(server, g_queue);
    nw_connection_set_state_changed_handler(game, ^(nw_connection_state_t state, nw_error_t error) {
        (void)error;
        if (state == nw_connection_state_failed) close_pair(game, server);
    });
    nw_connection_set_state_changed_handler(server, ^(nw_connection_state_t state, nw_error_t error) {
        switch (state) {
        case nw_connection_state_ready:
            if (trace()) fprintf(stderr, "PORT_TUNNEL connected to %s:%s over TLS 1.3\n", g_host.UTF8String, g_port.UTF8String);
            /* The game's first bytes wait in its socket until the server side is up. */
            pump(game, server);
            pump(server, game);
            break;
        case nw_connection_state_waiting:   /* no route yet: fail now, the game retries itself */
        case nw_connection_state_failed:
            fprintf(stderr, "PORT_TUNNEL connection to %s:%s failed: error %d\n", g_host.UTF8String, g_port.UTF8String,
                    error ? nw_error_get_error_code(error) : 0);
            close_pair(game, server);
            break;
        default:
            break;
        }
    });
    nw_connection_start(game);
    nw_connection_start(server);
}

uint16_t mac_tunnel_start(const char *host, uint16_t port, const char *ca_file) {
    if (g_listener) return nw_listener_get_port(g_listener);
    g_queue = dispatch_queue_create("burnout.online-tunnel", DISPATCH_QUEUE_SERIAL);
    g_host = @(host);
    g_port = [NSString stringWithFormat:@"%u", port];
    if (ca_file) {
        g_anchors = load_anchors(ca_file);
        if (!g_anchors) {
            fprintf(stderr, "PORT_TUNNEL no certificate in '%s'; online play stays off\n", ca_file);
            return 0;
        }
        fprintf(stderr, "PORT_TUNNEL trusting only the certificate(s) in '%s'\n", ca_file);
    }
    nw_parameters_t parameters = nw_parameters_create_secure_tcp(NW_PARAMETERS_DISABLE_PROTOCOL, NW_PARAMETERS_DEFAULT_CONFIGURATION);
    nw_parameters_set_local_endpoint(parameters, nw_endpoint_create_host("127.0.0.1", "0"));
    nw_listener_t listener = nw_listener_create(parameters);
    if (!listener) return 0;
    dispatch_semaphore_t settled = dispatch_semaphore_create(0);
    __block bool ready = false;
    nw_listener_set_queue(listener, g_queue);
    nw_listener_set_new_connection_handler(listener, ^(nw_connection_t connection) { accept_connection(connection); });
    nw_listener_set_state_changed_handler(listener, ^(nw_listener_state_t state, nw_error_t error) {
        if (state == nw_listener_state_ready) {
            ready = true;
            dispatch_semaphore_signal(settled);
        } else if (state == nw_listener_state_failed) {
            fprintf(stderr, "PORT_TUNNEL loopback listener failed: error %d\n", error ? nw_error_get_error_code(error) : 0);
            dispatch_semaphore_signal(settled);
        }
    });
    nw_listener_start(listener);
    if (dispatch_semaphore_wait(settled, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) || !ready) {
        nw_listener_cancel(listener);
        return 0;
    }
    g_listener = listener;
    uint16_t local = nw_listener_get_port(listener);
    fprintf(stderr, "PORT_TUNNEL online server %s:%u over TLS 1.3, through 127.0.0.1:%u\n", host, port, local);
    return local;
}
