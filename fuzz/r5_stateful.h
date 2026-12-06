#ifndef R5_STATEFUL_H
#define R5_STATEFUL_H

/*
 * Shared ABI for Milestone R5 stateful write-path differential fuzzing.
 *
 * Both the C oracle (fuzz/r5_stateful_oracle.c, linked against the upstream
 * C libtiff) and the Rust-side probe (fuzz/r5_stateful_fuzzer.cc, linked
 * against the Rust libtiff) run the exact same bytecode interpreter from
 * fuzz/r5_program.h and fill this same R5Outcome. The fuzzer can therefore
 * compare the two backends field by field.
 *
 * R5MemBuf is a growable in-memory TIFF stream. The caller owns ->data and
 * must free() it; the TIFFClientOpen close callback never releases it so the
 * same buffer can be reopened to inspect what was written.
 */

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define R5_MAX_DIRS 8
#define R5_MAX_BYTES (4ULL * 1024ULL * 1024ULL)

typedef struct R5MemBuf {
    uint8_t *data;
    size_t size;
    size_t cap;
    size_t pos;
} R5MemBuf;

typedef struct R5Outcome {
    int32_t open_ok;
    int32_t reopen_ok;
    uint32_t ndirs;
    uint32_t widths[R5_MAX_DIRS];
    uint32_t heights[R5_MAX_DIRS];
    uint16_t comps[R5_MAX_DIRS];
    uint64_t pixel_hashes[R5_MAX_DIRS];
    uint64_t final_len;
    int32_t had_error;
} R5Outcome;

/* FNV-1a 64-bit over len bytes; shared so both probes hash identically. */
static inline uint64_t r5_fnv1a64(const uint8_t *data, size_t len) {
    uint64_t hash = 14695981039346656037ULL;
    size_t i;
    if (data == NULL) {
        return hash;
    }
    for (i = 0; i < len; ++i) {
        hash ^= (uint64_t)data[i];
        hash *= 1099511628211ULL;
    }
    return hash;
}

/* Run the shared bytecode program against the C libtiff. */
int32_t r5_c_exec(const uint8_t *ops, size_t len, R5Outcome *out);

#ifdef __cplusplus
}
#endif

#endif /* R5_STATEFUL_H */
