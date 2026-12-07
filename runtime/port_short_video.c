/* See port_short_video.h. Container layout (little endian): a sequence of
 * chunks, each a four-character tag, a 32-bit size that includes the 8-byte
 * chunk header, and the payload.
 *   MVhd        video stream header; frame count at offset 16
 *   MV0K, MV0F  key frame, delta frame
 *   SHxx        audio stream header (xx = language)
 *   SCxx        audio chunk count
 *   SDxx        audio data (left out: the cut is silent)
 *   SExx        audio end */
#include "port_short_video.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define PSV_SCAN_LIMIT (4u << 20)       /* everything needed is at the very start */
#define PSV_MAX_STREAMS 8

static uint32_t rd32(const uint8_t *p) {
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static int is_tag(const uint8_t *chunk, const char *tag) { return memcmp(chunk, tag, strlen(tag)) == 0; }

/* Audio streams are told apart by the language half of the tag. */
typedef struct { uint8_t language[2]; } AudioStream;

static AudioStream *audio_stream(AudioStream *streams, uint32_t *count, const uint8_t *chunk, int add) {
    for (uint32_t i = 0; i < *count; i++)
        if (!memcmp(streams[i].language, chunk + 2, 2)) return &streams[i];
    if (!add || *count >= PSV_MAX_STREAMS) return NULL;
    memcpy(streams[*count].language, chunk + 2, 2);
    return &streams[(*count)++];
}

/* Builds the cut in `out` (capacity >= size). Returns its length, 0 if `in` is not a video. */
static size_t cut(const uint8_t *in, size_t size, uint8_t *out) {
    AudioStream audio[PSV_MAX_STREAMS];
    uint32_t video_streams = 0, key_frames = 0, audio_streams = 0;
    size_t used = 0;
    for (size_t at = 0; at + 8 <= size;) {
        const uint8_t *chunk = in + at;
        uint32_t length = rd32(chunk + 4);
        if (length < 8 || length > size - at) break;
        int keep = 0;
        if (is_tag(chunk, "MVhd") && length >= 20) { keep = 1; video_streams++; }
        else if (is_tag(chunk, "MV0K")) keep = key_frames++ < video_streams;
        else if (is_tag(chunk, "SH")) keep = audio_stream(audio, &audio_streams, chunk, 1) != NULL;
        else if (is_tag(chunk, "SC")) keep = audio_stream(audio, &audio_streams, chunk, 0) != NULL;
        if (keep) {
            memcpy(out + used, chunk, length);
            if (is_tag(chunk, "MVhd")) { out[used + 16] = 1; out[used + 17] = out[used + 18] = out[used + 19] = 0; }
            used += length;
        }
        at += length;
        /* Past the first audio data chunk every header has been seen. */
        if (is_tag(chunk, "SD") && key_frames >= video_streams && video_streams) break;
        if (is_tag(chunk, "MV0F") && !audio_streams && key_frames >= video_streams && video_streams) break;
    }
    if (!video_streams || key_frames < video_streams) return 0;
    for (uint32_t i = 0; i < audio_streams; i++) {          /* end marker per audio stream */
        static const uint8_t eight[4] = { 8, 0, 0, 0 };
        out[used] = 'S'; out[used + 1] = 'E';
        memcpy(out + used + 2, audio[i].language, 2);
        memcpy(out + used + 4, eight, 4);
        used += 8;
    }
    return used;
}

int psv_write_first_frame(const char *source, const char *destination) {
    FILE *in = fopen(source, "rb");
    if (!in) return -1;
    uint8_t *data = malloc(PSV_SCAN_LIMIT), *out = malloc(PSV_SCAN_LIMIT + 8 * PSV_MAX_STREAMS);
    size_t size = data ? fread(data, 1, PSV_SCAN_LIMIT, in) : 0;
    fclose(in);
    size_t length = (data && out) ? cut(data, size, out) : 0;
    int rc = -1;
    if (length) {
        FILE *file = fopen(destination, "wb");
        if (file) {
            rc = fwrite(out, 1, length, file) == length ? 0 : -1;
            if (fclose(file)) rc = -1;
            if (rc) remove(destination);
        }
    }
    free(data); free(out);
    return rc;
}
