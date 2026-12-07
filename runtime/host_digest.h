#ifndef BURNOUT_HOST_DIGEST_H
#define BURNOUT_HOST_DIGEST_H
/* MD5 (RFC 1321) and SHA-1 (FIPS 180-4) for the CryptoAPI hash objects the
 * game's online login creates (runtime/guest_advapi_extra.c). Both are only
 * as strong as the game's protocol needs them to be: they are provided for
 * compatibility, not chosen for security. Streaming interface. */
#include <stddef.h>
#include <stdint.h>

typedef enum { HD_MD5, HD_SHA1 } HostDigestKind;

typedef struct {
    HostDigestKind kind;
    uint32_t state[5];
    uint64_t length;          /* bytes hashed so far */
    uint8_t block[64];
    uint32_t used;            /* bytes waiting in block */
} HostDigest;

/* Output size in bytes: 16 for MD5, 20 for SHA-1. */
uint32_t hd_size(HostDigestKind kind);
void hd_init(HostDigest *digest, HostDigestKind kind);
void hd_update(HostDigest *digest, const uint8_t *data, size_t size);
/* Writes hd_size() bytes. The digest object must be re-initialised before reuse. */
void hd_final(HostDigest *digest, uint8_t *out);

#endif
