#ifndef R3_PROBE_H
#define R3_PROBE_H

#include <stddef.h>
#include <stdint.h>

/*
 * Shared C ABI between the C oracle (fuzz/r3_c_oracle.c, compiled against
 * the upstream C libtiff and exported with every libtiff symbol hidden)
 * and the Rust-side probe in fuzz/r3_diff_fuzzer.cc (compiled against
 * include/tiffio.h and linked to target/release/libtiff.so). Both sides
 * run the exact same probe sequence and fill this same struct, so the
 * fuzzer can compare the results field by field.
 *
 * status: R3_STATUS_OK once the file opened and the key tags were read.
 * A later pixel-probe failure (chunk/scan/rgba/jcm) does not change the
 * status; it only clears that probe's *_ok flag. Buffers are heap
 * allocated (calloc) by the probe and owned by the caller; for the C
 * oracle they are released with r3_c_probe_free().
 */

enum {
    R3_STATUS_OK = 0,
    R3_STATUS_OPEN_ERROR = 1,
    R3_STATUS_TAG_ERROR = 2,
    R3_STATUS_INTERNAL_ERROR = 3
};

#define R3_ERROR_CAP 256

typedef struct R3ProbeResult {
    int32_t status;
    char error[R3_ERROR_CAP];

    uint32_t ndirs;
    uint32_t image_width;
    uint32_t image_length;
    uint32_t bits_per_sample;
    uint32_t samples_per_pixel;
    uint32_t compression;
    uint32_t photometric;
    uint32_t planar_config;
    uint32_t sample_format;
    uint32_t predictor;
    uint32_t is_tiled;

    uint64_t scanline_size;
    uint64_t strip_size;
    uint64_t tile_size;

    /* chunk0: TIFFReadEncodedTile (tiled) or TIFFReadEncodedStrip. */
    int32_t chunk_ok;
    uint64_t chunk_len;
    uint64_t chunk_hash;
    unsigned char *chunk_data;

    /* scanline0: TIFFReadScanline row 0, only when not tiled. */
    int32_t scan_ok;
    uint64_t scan_len;
    uint64_t scan_hash;
    unsigned char *scan_data;

    /* rgba: TIFFReadRGBAImageOriented(..., ORIENTATION_TOPLEFT, 0).
       rgba_len is w*h*4 (the ABGR uint32 raster in bytes). */
    int32_t rgba_ok;
    uint64_t rgba_len;
    uint64_t rgba_hash;
    unsigned char *rgba_data;

    /* jcm: TIFFTAG_JPEGCOLORMODE=JPEGCOLORMODE_RGB then tile 0, only
       for compression==7 (JPEG), photometric==6 (YCbCr) and tiled. */
    int32_t jcm_ok;
    uint64_t jcm_len;
    uint64_t jcm_hash;
    unsigned char *jcm_data;
} R3ProbeResult;

/* FNV-1a 64-bit over len bytes; shared so both probes hash identically. */
static inline uint64_t r3_fnv1a64(const unsigned char *data, uint64_t len) {
    uint64_t hash = 14695981039346656037ULL;
    if (data == NULL) {
        return hash;
    }
    for (uint64_t i = 0; i < len; ++i) {
        hash ^= (uint64_t)data[i];
        hash *= 1099511628211ULL;
    }
    return hash;
}

#ifdef __cplusplus
extern "C" {
#endif

int32_t r3_c_probe(const unsigned char *data, size_t len,
                   R3ProbeResult *out);
void r3_c_probe_free(R3ProbeResult *out);

#ifdef __cplusplus
}
#endif

#endif /* R3_PROBE_H */
