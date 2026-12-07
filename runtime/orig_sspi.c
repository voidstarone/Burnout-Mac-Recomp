/* secur32.dll (SSPI, the Schannel package) and the crypt32 certificate checks
 * the game's TLS layer makes on the server certificate.
 *
 * Without PORT_ONLINE_SERVER there is no security package on this platform:
 * AcquireCredentialsHandle reports SEC_E_SECPKG_NOT_FOUND, the status Windows
 * gives for a package that is not installed, and the game's online features
 * stay unavailable.
 *
 * With PORT_ONLINE_SERVER set to a loopback or private-network IPv4 address,
 * the package is a development transport for the project's own server
 * (server/), which every EA host name resolves to (runtime/port_online.c).
 * Any other server address is refused (docs/ONLINE-SECURITY.md, rule 2)
 * unless the front end's TLS tunnel is running (PORT_ONLINE_TUNNEL), which
 * carries every connection to the server inside TLS 1.3 (port_online.h).
 * Observed so far the game only acquires credentials here and never builds a
 * context: its connections use ProtoSSL, which the port takes over.
 * It is deliberately not TLS:
 *   - the handshake completes at once, without any message on the wire;
 *   - records carry the plaintext unchanged (stream header and trailer are
 *     0 bytes), so the server sees exactly the bytes the game writes;
 *   - the server certificate is a marker the crypt32 functions below
 *     recognise; any other certificate is a named stop, never "trusted".
 * This makes the game's protocol readable while the server is written. A real
 * TLS provider replaces it before play goes over the internet.
 *
 * PORT_TRACE_NET logs every call and the start of every record. */
#include "recomp_types.h"
#include "static_bridges.h"
#include "orig_bridges.h"
#include "port_online.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

uint8_t *port_flat_base(void);
uint32_t d3d9t_guest_alloc(uint32_t size);

#define GA(i) (a[(i)])
#define G(va) (port_flat_base() + (va))

enum {
    SEC_E_OK_ = 0,
    SEC_E_INVALID_HANDLE_ = 0x80090301u,
    SEC_E_UNSUPPORTED_FUNCTION_ = 0x80090302u,
    SEC_E_SECPKG_NOT_FOUND_ = 0x80090305u,
    SEC_E_INCOMPLETE_MESSAGE_ = 0x80090318u,
};
enum { SECBUFFER_EMPTY_ = 0, SECBUFFER_DATA_ = 1, SECBUFFER_TOKEN_ = 2, SECBUFFER_STREAM_TRAILER_ = 6, SECBUFFER_STREAM_HEADER_ = 7 };
enum { SECPKG_ATTR_STREAM_SIZES_ = 4, SECPKG_ATTR_REMOTE_CERT_CONTEXT_ = 0x53 };

/* Handle values of the transport: SecHandle { dwLower, dwUpper }. */
#define CREDENTIAL_LOWER 0x50435244u                    /* "DRCP" */
#define CONTEXT_LOWER 0x50435458u                       /* "XTCP" */
#define HANDLE_UPPER 0x504F5254u                        /* "TROP" */
#define MAX_RECORD 16384u

static int trace(void) {
    static int value = -1;
    if (value < 0) value = getenv("PORT_TRACE_NET") ? 1 : 0;
    return value;
}
static uint32_t rd32(uint32_t va) { uint32_t v; memcpy(&v, G(va), 4); return v; }
static void wr32(uint32_t va, uint32_t v) { memcpy(G(va), &v, 4); }
static void write_handle(uint32_t va, uint32_t lower) { if (va) { wr32(va, lower); wr32(va + 4, HANDLE_UPPER); } }
static int is_handle(uint32_t va, uint32_t lower) { return va && rd32(va) == lower && rd32(va + 4) == HANDLE_UPPER; }
static void write_expiry(uint32_t va) { if (va) { wr32(va, 0xFFFFFFFFu); wr32(va + 4, 0x7FFFFFFFu); } }

/* The first bytes of a record, as hex and printable text, for PORT_TRACE_NET. */
static void trace_record(const char *direction, const uint8_t *data, uint32_t size) {
    if (!trace()) return;
    char hex[3 * 64 + 1], text[64 + 1];
    uint32_t shown = size < 64 ? size : 64;
    for (uint32_t i = 0; i < shown; i++) {
        snprintf(hex + 3 * i, 4, "%02X ", data[i]);
        text[i] = data[i] >= 0x20 && data[i] < 0x7F ? (char)data[i] : '.';
    }
    hex[3 * shown] = 0; text[shown] = 0;
    fprintf(stderr, "PORT_NET tls %s %u bytes: %s| %s\n", direction, size, hex, text);
}

/* SecBufferDesc { ulVersion, cBuffers, pBuffers }; SecBuffer { cbBuffer, BufferType, pvBuffer }. */
typedef struct { uint32_t count, buffers; } BufferDesc;
static BufferDesc buffer_desc(uint32_t va) { BufferDesc d = { va ? rd32(va + 4) : 0, va ? rd32(va + 8) : 0 }; return d; }
static uint32_t buffer_at(BufferDesc d, uint32_t i) { return d.buffers + i * 12u; }
static void set_buffer(uint32_t va, uint32_t size, uint32_t type, uint32_t data) { wr32(va, size); wr32(va + 4, type); wr32(va + 8, data); }

/* ---- secur32 ---- */

/* (pszPrincipal, pszPackage, fCredentialUse, pvLogonId, pAuthData, pGetKeyFn, pvGetKeyArgument, phCredential, ptsExpiry) */
static int sspi_acquire_credentials_handle_a(const uint32_t *a, uint32_t *r) {
    const char *package = GA(1) ? (const char *)G(GA(1)) : "";
    if (!port_online_transport_available()) {
        static int noted;
        if (!noted++) {
            if (port_online_server())
                fprintf(stderr, "PORT_NOTE Secur32!AcquireCredentialsHandleA: PORT_ONLINE_SERVER '%s' is not a loopback or private IPv4 address and there is no TLS tunnel (PORT_ONLINE_TUNNEL); the unencrypted development transport is refused (docs/ONLINE-SECURITY.md) -> SEC_E_SECPKG_NOT_FOUND\n", port_online_server());
            else
                fprintf(stderr, "PORT_NOTE Secur32!AcquireCredentialsHandleA(package='%s'): no SSP on this platform -> SEC_E_SECPKG_NOT_FOUND\n", package);
        }
        *r = SEC_E_SECPKG_NOT_FOUND_;
        return GM_OK;
    }
    if (trace()) {
        uint32_t cred = GA(4);                          /* SCHANNEL_CRED: dwVersion, cCreds, paCred, hRootStore, cMappers, aphMappers, cSupportedAlgs, palgSupportedAlgs, grbitEnabledProtocols, ... dwFlags at +0x24 */
        fprintf(stderr, "PORT_NET sspi AcquireCredentialsHandleA(package='%s', use=0x%X, protocols=0x%X, flags=0x%X)\n",
                package, GA(2), cred ? rd32(cred + 0x20) : 0, cred ? rd32(cred + 0x24) : 0);
    }
    if (!GA(7)) { *r = SEC_E_INVALID_HANDLE_; return GM_OK; }
    write_handle(GA(7), CREDENTIAL_LOWER);
    write_expiry(GA(8));
    *r = SEC_E_OK_;
    return GM_OK;
}

/* (phCredential, phContext, pszTargetName, fContextReq, Reserved1, TargetDataRep, pInput,
 *  Reserved2, phNewContext, pOutput, pfContextAttr, ptsExpiry). The handshake has no
 * messages: every call ends it with an empty output token. A call on an established
 * context (the shutdown after ApplyControlToken) likewise produces nothing to send. */
static int sspi_initialize_security_context_a(const uint32_t *a, uint32_t *r) {
    if (!is_handle(GA(0), CREDENTIAL_LOWER) && !is_handle(GA(1), CONTEXT_LOWER)) { *r = SEC_E_INVALID_HANDLE_; return GM_OK; }
    if (trace()) fprintf(stderr, "PORT_NET sspi InitializeSecurityContextA(target='%s', req=0x%X, context=%s, input=%u buffers)\n",
                         GA(2) ? (const char *)G(GA(2)) : "", GA(3), GA(1) ? "existing" : "new", buffer_desc(GA(6)).count);
    BufferDesc out = buffer_desc(GA(9));
    for (uint32_t i = 0; i < out.count; i++) {
        uint32_t b = buffer_at(out, i);
        if (rd32(b + 4) == SECBUFFER_TOKEN_) {
            wr32(b, 0);
            if (GA(3) & 0x100u) wr32(b + 8, 0);         /* ISC_REQ_ALLOCATE_MEMORY: nothing allocated */
        }
    }
    if (GA(8)) write_handle(GA(8), CONTEXT_LOWER);
    if (GA(10)) wr32(GA(10), GA(3));                    /* every requested attribute is granted */
    write_expiry(GA(11));
    *r = SEC_E_OK_;
    return GM_OK;
}

/* (phContext, ulAttribute, pBuffer) */
static uint32_t g_marker_certificate;
static int sspi_query_context_attributes_a(const uint32_t *a, uint32_t *r) {
    if (!is_handle(GA(0), CONTEXT_LOWER)) { *r = SEC_E_INVALID_HANDLE_; return GM_OK; }
    if (trace()) fprintf(stderr, "PORT_NET sspi QueryContextAttributesA(attribute=0x%X)\n", GA(1));
    if (!GA(2)) { *r = SEC_E_INVALID_HANDLE_; return GM_OK; }
    switch (GA(1)) {
    case SECPKG_ATTR_STREAM_SIZES_: {                   /* cbHeader, cbTrailer, cbMaximumMessage, cBuffers, cbBlockSize */
        uint32_t sizes[5] = { 0, 0, MAX_RECORD, 4, 1 };
        memcpy(G(GA(2)), sizes, sizeof sizes);
        *r = SEC_E_OK_;
        return GM_OK;
    }
    case SECPKG_ATTR_REMOTE_CERT_CONTEXT_: {
        /* CERT_CONTEXT { dwCertEncodingType, pbCertEncoded, cbCertEncoded, pCertInfo, hCertStore }
         * with an empty CERT_INFO (0x70 bytes) right behind it. */
        if (!g_marker_certificate) {
            g_marker_certificate = d3d9t_guest_alloc(0x14 + 0x70);
            if (!g_marker_certificate) return GM_ALLOCATION;
            memset(G(g_marker_certificate), 0, 0x14 + 0x70);
            wr32(g_marker_certificate, 1);              /* X509_ASN_ENCODING */
            wr32(g_marker_certificate + 12, g_marker_certificate + 0x14);
        }
        wr32(GA(2), g_marker_certificate);
        *r = SEC_E_OK_;
        return GM_OK;
    }
    default:
        fprintf(stderr, "PORT_NET sspi QueryContextAttributesA attribute 0x%X is not modelled\n", GA(1));
        return GM_UNSUPPORTED;
    }
}

/* (phContext, fQOP, pMessage, MessageSeqNo): header and trailer are empty, the data stays as it is. */
static int sspi_encrypt_message(const uint32_t *a, uint32_t *r) {
    if (!is_handle(GA(0), CONTEXT_LOWER)) { *r = SEC_E_INVALID_HANDLE_; return GM_OK; }
    BufferDesc d = buffer_desc(GA(2));
    for (uint32_t i = 0; i < d.count; i++) {
        uint32_t b = buffer_at(d, i), type = rd32(b + 4);
        if (type == SECBUFFER_STREAM_HEADER_ || type == SECBUFFER_STREAM_TRAILER_) wr32(b, 0);
        else if (type == SECBUFFER_DATA_) trace_record("send", G(rd32(b + 8)), rd32(b));
    }
    *r = SEC_E_OK_;
    return GM_OK;
}

/* (phContext, pMessage, MessageSeqNo, pfQOP): the received bytes are the record. Schannel's
 * output layout is kept: header, data, trailer, then an empty buffer (no extra bytes). */
static int sspi_decrypt_message(const uint32_t *a, uint32_t *r) {
    if (!is_handle(GA(0), CONTEXT_LOWER)) { *r = SEC_E_INVALID_HANDLE_; return GM_OK; }
    BufferDesc d = buffer_desc(GA(1));
    uint32_t data = 0, size = 0, found = 0;
    for (uint32_t i = 0; i < d.count && !found; i++) {
        uint32_t b = buffer_at(d, i);
        if (rd32(b + 4) == SECBUFFER_DATA_) { size = rd32(b); data = rd32(b + 8); found = 1; }
    }
    if (!found) { *r = SEC_E_INVALID_HANDLE_; return GM_OK; }
    if (!size) { *r = SEC_E_INCOMPLETE_MESSAGE_; return GM_OK; }
    trace_record("recv", G(data), size);
    if (d.count >= 4) {
        set_buffer(buffer_at(d, 0), 0, SECBUFFER_STREAM_HEADER_, data);
        set_buffer(buffer_at(d, 1), size, SECBUFFER_DATA_, data);
        set_buffer(buffer_at(d, 2), 0, SECBUFFER_STREAM_TRAILER_, data + size);
        for (uint32_t i = 3; i < d.count; i++) set_buffer(buffer_at(d, i), 0, SECBUFFER_EMPTY_, 0);
    }
    if (GA(3)) wr32(GA(3), 0);
    *r = SEC_E_OK_;
    return GM_OK;
}

/* (phContext, pInput): the shutdown token; there is no close message on this transport. */
static int sspi_apply_control_token(const uint32_t *a, uint32_t *r) {
    if (!is_handle(GA(0), CONTEXT_LOWER)) { *r = SEC_E_INVALID_HANDLE_; return GM_OK; }
    if (trace()) fprintf(stderr, "PORT_NET sspi ApplyControlToken\n");
    *r = SEC_E_OK_;
    return GM_OK;
}
static int sspi_free_context_buffer(const uint32_t *a, uint32_t *r) { (void)a; *r = SEC_E_OK_; return GM_OK; }
static int sspi_delete_security_context(const uint32_t *a, uint32_t *r) {
    *r = is_handle(GA(0), CONTEXT_LOWER) ? SEC_E_OK_ : SEC_E_INVALID_HANDLE_;
    if (*r == SEC_E_OK_) wr32(GA(0), 0);
    return GM_OK;
}
static int sspi_free_credentials_handle(const uint32_t *a, uint32_t *r) {
    *r = is_handle(GA(0), CREDENTIAL_LOWER) ? SEC_E_OK_ : SEC_E_INVALID_HANDLE_;
    if (*r == SEC_E_OK_) wr32(GA(0), 0);
    return GM_OK;
}

/* ---- crypt32: only the transport's marker certificate is known here ---- */

static int is_marker(uint32_t certificate) { return certificate && certificate == g_marker_certificate; }

/* (hChainEngine, pCertContext, pTime, hAdditionalStore, pChainPara, dwFlags, pvReserved, ppChainContext)
 * CERT_CHAIN_CONTEXT { cbSize, TrustStatus { dwErrorStatus, dwInfoStatus }, cChain, rgpChain, ... } */
static uint32_t g_marker_chain;
static int crypt_get_certificate_chain(const uint32_t *a, uint32_t *r) {
    if (!is_marker(GA(1))) {
        fprintf(stderr, "PORT_NET CertGetCertificateChain on a certificate that is not the development transport's\n");
        return GM_UNSUPPORTED;
    }
    if (!GA(7)) { *r = 0; return GM_OK; }
    if (!g_marker_chain) {
        g_marker_chain = d3d9t_guest_alloc(0x40);
        if (!g_marker_chain) return GM_ALLOCATION;
        memset(G(g_marker_chain), 0, 0x40);
        wr32(g_marker_chain, 0x38);
    }
    if (trace()) fprintf(stderr, "PORT_NET crypt CertGetCertificateChain(flags=0x%X)\n", GA(5));
    wr32(GA(7), g_marker_chain);
    *r = 1;
    return GM_OK;
}
/* (pszPolicyOID, pChainContext, pPolicyPara, pPolicyStatus)
 * CERT_CHAIN_POLICY_STATUS { cbSize, dwError, lChainIndex, lElementIndex, pvExtraPolicyStatus } */
static int crypt_verify_certificate_chain_policy(const uint32_t *a, uint32_t *r) {
    if (!GA(1) || GA(1) != g_marker_chain) {
        fprintf(stderr, "PORT_NET CertVerifyCertificateChainPolicy on a chain that is not the development transport's\n");
        return GM_UNSUPPORTED;
    }
    if (trace()) fprintf(stderr, "PORT_NET crypt CertVerifyCertificateChainPolicy(policy=0x%X)\n", GA(0));
    if (GA(3)) { wr32(GA(3) + 4, 0); wr32(GA(3) + 8, 0xFFFFFFFFu); wr32(GA(3) + 12, 0xFFFFFFFFu); }
    *r = 1;
    return GM_OK;
}
static int crypt_free_certificate_chain(const uint32_t *a, uint32_t *r) { (void)a; (void)r; return GM_OK; }
static int crypt_free_certificate_context(const uint32_t *a, uint32_t *r) { (void)a; *r = 1; return GM_OK; }

const OrigBridge orig_sspi_bridges[] = {
    { "secur32.dll", "AcquireCredentialsHandleA", 36, sspi_acquire_credentials_handle_a },
    { "secur32.dll", "InitializeSecurityContextA", 48, sspi_initialize_security_context_a },
    { "secur32.dll", "QueryContextAttributesA", 12, sspi_query_context_attributes_a },
    { "secur32.dll", "EncryptMessage", 16, sspi_encrypt_message },
    { "secur32.dll", "DecryptMessage", 16, sspi_decrypt_message },
    { "secur32.dll", "ApplyControlToken", 8, sspi_apply_control_token },
    { "secur32.dll", "FreeContextBuffer", 4, sspi_free_context_buffer },
    { "secur32.dll", "DeleteSecurityContext", 4, sspi_delete_security_context },
    { "secur32.dll", "FreeCredentialsHandle", 4, sspi_free_credentials_handle },
    { "crypt32.dll", "CertGetCertificateChain", 32, crypt_get_certificate_chain },
    { "crypt32.dll", "CertVerifyCertificateChainPolicy", 16, crypt_verify_certificate_chain_policy },
    { "crypt32.dll", "CertFreeCertificateChain", 4, crypt_free_certificate_chain },
    { "crypt32.dll", "CertFreeCertificateContext", 4, crypt_free_certificate_context },
};
const uint32_t orig_sspi_bridge_count = sizeof orig_sspi_bridges / sizeof orig_sspi_bridges[0];
