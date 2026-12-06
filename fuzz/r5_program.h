#ifndef R5_PROGRAM_H
#define R5_PROGRAM_H

/*
 * Shared R5 stateful bytecode interpreter.
 *
 * This header is included verbatim by fuzz/r5_stateful_oracle.c (which links
 * against the upstream C libtiff) and by fuzz/r5_stateful_fuzzer.cc (which
 * links against the Rust libtiff). Every TIFF* call below therefore resolves
 * to the backend of the translation unit including this header, giving both
 * sides 100% identical call sequences with zero duplication.
 *
 * Only public tiffio.h entry points are used. All helpers have internal
 * linkage (static) and the caller owns the bytes in R5MemBuf.
 */

#include "r5_stateful.h"

#include "tiffio.h"

#include <stdarg.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#define R5_MAX_STEPS 64
#define R5_PATTERN_BYTES 4096
#define R5_MAX_RGBA_PIXELS 4096ULL
#define R5_MAX_STRIP_READ 65536ULL

typedef struct R5Tracker {
    int has_dims;
    int is_tiled;
    int in_custom;
    uint16_t comp;
    uint16_t bps;
    uint16_t spp;
    uint16_t photometric;
    uint32_t w;
    uint32_t h;
    uint64_t exif_off;
} R5Tracker;

/* Record errors seen by the current execute_program invocation. */
static int r5_error_flag = 0;

static void r5_silent_error(const char *module, const char *fmt, va_list ap) {
    (void)module;
    (void)fmt;
    (void)ap;
    r5_error_flag = 1;
}

static void r5_silent_warning(const char *module, const char *fmt,
                              va_list ap) {
    (void)module;
    (void)fmt;
    (void)ap;
}

static tmsize_t r5_mem_read(thandle_t handle, void *buf, tmsize_t size) {
    R5MemBuf *mem = (R5MemBuf *)handle;
    size_t avail;
    size_t count;
    if (mem == NULL || buf == NULL || size <= 0 || mem->pos >= mem->size) {
        return 0;
    }
    avail = mem->size - mem->pos;
    count = (size_t)size < avail ? (size_t)size : avail;
    memcpy(buf, mem->data + mem->pos, count);
    mem->pos += count;
    return (tmsize_t)count;
}

static tmsize_t r5_mem_write(thandle_t handle, void *buf, tmsize_t size) {
    R5MemBuf *mem = (R5MemBuf *)handle;
    size_t count;
    size_t want;
    size_t newcap;
    uint8_t *grown;

    if (mem == NULL || size < 0 || (buf == NULL && size != 0)) {
        return 0;
    }
    if (mem->pos > (size_t)R5_MAX_BYTES) {
        return 0;
    }
    count = (size_t)size;
    if ((uint64_t)count > R5_MAX_BYTES - (uint64_t)mem->pos) {
        count = (size_t)(R5_MAX_BYTES - (uint64_t)mem->pos);
    }
    if (count == 0) {
        return 0;
    }
    want = mem->pos + count;
    if (want > mem->cap) {
        newcap = mem->cap > 0 ? mem->cap : 256u;
        while (newcap < want) {
            if ((uint64_t)newcap > R5_MAX_BYTES / 2ULL) {
                newcap = (size_t)R5_MAX_BYTES;
                break;
            }
            newcap *= 2u;
        }
        if ((uint64_t)newcap > R5_MAX_BYTES) {
            newcap = (size_t)R5_MAX_BYTES;
        }
        grown = (uint8_t *)realloc(mem->data, newcap);
        if (grown == NULL) {
            return 0;
        }
        mem->data = grown;
        mem->cap = newcap;
    }
    memcpy(mem->data + mem->pos, buf, count);
    mem->pos += count;
    if (mem->pos > mem->size) {
        mem->size = mem->pos;
    }
    return (tmsize_t)count;
}

static toff_t r5_mem_seek(thandle_t handle, toff_t off, int whence) {
    R5MemBuf *mem = (R5MemBuf *)handle;
    int64_t base;
    int64_t delta;
    int64_t next;

    if (mem == NULL || off > (toff_t)INT64_MAX) {
        return (toff_t)-1;
    }
    if (whence == SEEK_SET) {
        base = 0;
    } else if (whence == SEEK_CUR) {
        if ((uint64_t)mem->pos > (uint64_t)INT64_MAX) {
            return (toff_t)-1;
        }
        base = (int64_t)mem->pos;
    } else if (whence == SEEK_END) {
        if ((uint64_t)mem->size > (uint64_t)INT64_MAX) {
            return (toff_t)-1;
        }
        base = (int64_t)mem->size;
    } else {
        return (toff_t)-1;
    }
    delta = (int64_t)off;
    if (delta > 0 && base > INT64_MAX - delta) {
        return (toff_t)-1;
    }
    if (delta < 0 && base < INT64_MIN - delta) {
        return (toff_t)-1;
    }
    next = base + delta;
    if (next < 0 || (uint64_t)next > R5_MAX_BYTES) {
        return (toff_t)-1;
    }
    mem->pos = (size_t)next;
    return (toff_t)next;
}

static int r5_mem_close(thandle_t handle) {
    (void)handle;
    return 1;
}

static toff_t r5_mem_size(thandle_t handle) {
    R5MemBuf *mem = (R5MemBuf *)handle;
    if (mem == NULL) {
        return 0;
    }
    return (toff_t)mem->size;
}

static void r5_tracker_init(R5Tracker *t) {
    memset(t, 0, sizeof(*t));
    t->comp = 1;
    t->bps = 8;
    t->spp = 1;
    t->photometric = PHOTOMETRIC_MINISBLACK;
    t->w = 1;
    t->h = 1;
}

static void r5_fill_ascii(char *dst, size_t cap, uint32_t len) {
    size_t n = (size_t)len;
    size_t i;
    if (cap == 0) {
        return;
    }
    if (n >= cap) {
        n = cap - 1;
    }
    for (i = 0; i < n; ++i) {
        dst[i] = (char)('a' + (int)(i % 26u));
    }
    dst[n] = '\0';
}

static void r5_fill_bytes(uint8_t *dst, size_t cap, uint32_t len,
                          const uint8_t *pattern) {
    size_t n = (size_t)len;
    size_t i;
    if (n > cap) {
        n = cap;
    }
    for (i = 0; i < n; ++i) {
        dst[i] = pattern[i];
    }
}

static int r5_set_common(TIFF *tif, const R5Tracker *t) {
    if (TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, t->w) == 0) {
        return 0;
    }
    if (TIFFSetField(tif, TIFFTAG_IMAGELENGTH, t->h) == 0) {
        return 0;
    }
    if (TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, t->bps) == 0) {
        return 0;
    }
    if (TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, t->spp) == 0) {
        return 0;
    }
    if (TIFFSetField(tif, TIFFTAG_COMPRESSION, t->comp) == 0) {
        return 0;
    }
    if (TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, t->photometric) == 0) {
        return 0;
    }
    if (TIFFSetField(tif, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG) == 0) {
        return 0;
    }
    return 1;
}

/* Opcode 0: stripped gray / RGB / 1-bit fax / 16-bit setups. */
static void r5_setup_stripped(TIFF *tif, R5Tracker *t, uint8_t b1,
                              uint8_t b2) {
    static const uint16_t comps[10] = {1,    2,    3,     4,     5,
                                       7,    8,    32773, 50000, 50001};
    int weird = (b1 & 1u) == 0;

    t->w = 1u + (uint32_t)(b1 % 24u);
    t->h = 1u + (uint32_t)(b2 % 16u);
    t->comp = comps[b2 % 10u];
    t->bps = (uint16_t)((b1 % 2u) != 0 ? 16u : 8u);
    t->spp = 1;
    t->photometric = PHOTOMETRIC_MINISBLACK;
    if ((b1 & 2u) != 0) {
        t->spp = 3;
        t->photometric = PHOTOMETRIC_RGB;
    }
    if (weird) {
        if (t->comp == COMPRESSION_CCITTRLE ||
            t->comp == COMPRESSION_CCITTFAX3 ||
            t->comp == COMPRESSION_CCITTFAX4) {
            t->bps = 1;
            t->spp = 1;
            t->photometric = PHOTOMETRIC_MINISBLACK;
        } else if (t->comp == COMPRESSION_JPEG) {
            t->bps = 8;
            t->spp = 3;
            t->photometric = PHOTOMETRIC_YCBCR;
        } else if (t->comp == COMPRESSION_WEBP) {
            t->bps = 8;
            t->spp = 3;
            t->photometric = PHOTOMETRIC_RGB;
        }
    }
    t->is_tiled = 0;
    t->has_dims = 1;
    (void)r5_set_common(tif, t);
    (void)TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, t->h);
}

/* Opcode 1: tiled setups with a fixed 16x16 tile. */
static void r5_setup_tiled(TIFF *tif, R5Tracker *t, uint8_t b1, uint8_t b2) {
    static const uint16_t comps[5] = {1, 5, 7, 8, 32773};

    t->w = 1u + (uint32_t)(b1 % 32u);
    t->h = 1u + (uint32_t)(b2 % 32u);
    t->comp = comps[b1 % 5u];
    t->bps = 8;
    t->spp = (b2 & 1u) != 0 ? 3 : 1;
    t->photometric =
        t->spp == 3 ? PHOTOMETRIC_RGB : PHOTOMETRIC_MINISBLACK;
    if (t->comp == COMPRESSION_JPEG) {
        t->spp = 3;
        t->photometric = PHOTOMETRIC_YCBCR;
    }
    t->is_tiled = 1;
    t->has_dims = 1;
    (void)r5_set_common(tif, t);
    (void)TIFFSetField(tif, TIFFTAG_TILEWIDTH, (uint32_t)16);
    (void)TIFFSetField(tif, TIFFTAG_TILELENGTH, (uint32_t)16);
}

/* Opcode 2: variable-length tags that shrink/grow the IFD. */
static void r5_set_variable_tags(TIFF *tif, uint8_t b1, uint8_t b2,
                                 const uint8_t *pattern) {
    char pagename[64];
    char description[64];
    uint8_t xml[64];
    uint32_t pagename_len = (uint32_t)(b1 % 48u);
    uint32_t description_len = (uint32_t)(b2 % 48u);
    uint32_t xml_len = (uint32_t)((b1 ^ b2) % 48u);

    r5_fill_ascii(pagename, sizeof(pagename), pagename_len);
    r5_fill_ascii(description, sizeof(description), description_len);
    r5_fill_bytes(xml, sizeof(xml), xml_len, pattern);
    (void)TIFFSetField(tif, TIFFTAG_PAGENAME, pagename);
    (void)TIFFSetField(tif, TIFFTAG_IMAGEDESCRIPTION, description);
    (void)TIFFSetField(tif, TIFFTAG_XMLPACKET, xml_len, xml);
}

/* Opcode 5: encoded strip write with the exact strip size or a slice. */
static void r5_write_strip(TIFF *tif, const R5Tracker *t, uint8_t b1,
                           const uint8_t *pattern) {
    tmsize_t strip_size;
    tmsize_t cc;
    if (t->has_dims == 0 || TIFFIsTiled(tif) != 0) {
        return;
    }
    strip_size = TIFFStripSize(tif);
    if (strip_size <= 0) {
        return;
    }
    cc = strip_size;
    if (cc > (tmsize_t)R5_PATTERN_BYTES) {
        cc = (tmsize_t)R5_PATTERN_BYTES;
    }
    (void)TIFFWriteEncodedStrip(tif, (uint32_t)(b1 % 4u), (void *)pattern,
                                cc);
}

/* Opcode 6: sequential scanline writes for 1..4 rows. */
static void r5_write_scanlines(TIFF *tif, const R5Tracker *t, uint8_t b1,
                               uint8_t b2, const uint8_t *pattern) {
    tmsize_t row_size;
    unsigned rows;
    unsigned k;
    if (t->has_dims == 0 || TIFFIsTiled(tif) != 0) {
        return;
    }
    row_size = TIFFScanlineSize(tif);
    if (row_size <= 0 || row_size > (tmsize_t)R5_PATTERN_BYTES) {
        return;
    }
    rows = 1u + (unsigned)(b2 % 4u);
    for (k = 0; k < rows; ++k) {
        uint32_t row = (uint32_t)(((unsigned)b1 + k) % 16u);
        (void)TIFFWriteScanline(tif, (void *)pattern, row, 0);
    }
}

/* Opcode 7: encoded tile write with the exact tile size or a slice. */
static void r5_write_tile(TIFF *tif, const R5Tracker *t, uint8_t b1,
                          const uint8_t *pattern) {
    tmsize_t tile_size;
    tmsize_t cc;
    if (t->has_dims == 0 || TIFFIsTiled(tif) == 0) {
        return;
    }
    tile_size = TIFFTileSize(tif);
    if (tile_size <= 0) {
        return;
    }
    cc = tile_size;
    if (cc > (tmsize_t)R5_PATTERN_BYTES) {
        cc = (tmsize_t)R5_PATTERN_BYTES;
    }
    (void)TIFFWriteEncodedTile(tif, (uint32_t)(b1 % 4u), (void *)pattern, cc);
}

/* Opcode 11: switch directory and refresh the local tracker. */
static void r5_set_directory(TIFF *tif, R5Tracker *t, uint8_t b1) {
    uint32_t w = 0;
    uint32_t h = 0;
    uint16_t comp = 0;
    if (TIFFSetDirectory(tif, (tdir_t)(b1 % 4u)) == 0) {
        return;
    }
    if (TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &w) != 0 &&
        TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &h) != 0 && w != 0 && h != 0) {
        t->w = w;
        t->h = h;
        t->has_dims = 1;
        t->is_tiled = TIFFIsTiled(tif) != 0 ? 1 : 0;
    }
    if (TIFFGetFieldDefaulted(tif, TIFFTAG_COMPRESSION, &comp) != 0) {
        t->comp = comp;
    }
}

/* Opcode 13: EXIF custom directory create/write/read cycle. */
static void r5_exif_cycle(TIFF *tif, R5Tracker *t, uint8_t b1) {
    if (t->in_custom == 0) {
        char version[5];
        char subsec[32];
        uint64_t offset = 0;

        if (TIFFCreateEXIFDirectory(tif) != 0) {
            return;
        }
        version[0] = '0';
        version[1] = '2';
        version[2] = '3';
        version[3] = '1';
        version[4] = '\0';
        (void)TIFFSetField(tif, EXIFTAG_EXIFVERSION, version);
        r5_fill_ascii(subsec, sizeof(subsec), (uint32_t)(b1 % 24u));
        (void)TIFFSetField(tif, EXIFTAG_SUBSECTIMEORIGINAL, subsec);
        if (TIFFWriteCustomDirectory(tif, &offset) == 0) {
            return;
        }
        t->exif_off = offset;
        t->in_custom = 1;
        if (t->has_dims != 0 && TIFFSetDirectory(tif, 0) != 0) {
            (void)TIFFSetField(tif, TIFFTAG_EXIFIFD, (uint64_t)offset);
        }
    } else {
        (void)TIFFReadEXIFDirectory(tif, (toff_t)t->exif_off);
        t->in_custom = 0;
    }
}

/* FNV-1a of the RGBA raster when small, else of encoded strip 0. */
static uint64_t r5_dir_hash(TIFF *tif, uint32_t w, uint32_t h) {
    uint64_t pixels = (uint64_t)w * (uint64_t)h;
    uint64_t hash = 0;

    if (w != 0 && h != 0 && pixels <= R5_MAX_RGBA_PIXELS) {
        size_t bytes = (size_t)pixels * 4u;
        uint32_t *raster = (uint32_t *)malloc(bytes);
        if (raster != NULL) {
            if (TIFFReadRGBAImageOriented(tif, w, h, raster,
                                          ORIENTATION_TOPLEFT, 0) != 0) {
                hash = r5_fnv1a64((const uint8_t *)raster, bytes);
            }
            free(raster);
        }
    }
    if (hash == 0) {
        tmsize_t strip_size = TIFFStripSize(tif);
        if (strip_size > 0) {
            size_t want = (size_t)strip_size;
            uint8_t *buf;
            if ((uint64_t)want > R5_MAX_STRIP_READ) {
                want = (size_t)R5_MAX_STRIP_READ;
            }
            buf = (uint8_t *)malloc(want);
            if (buf != NULL) {
                tmsize_t got =
                    TIFFReadEncodedStrip(tif, 0, buf, (tmsize_t)want);
                if (got > 0) {
                    hash = r5_fnv1a64(buf, (size_t)got);
                }
                free(buf);
            }
        }
    }
    return hash;
}

/* Reopen the written bytes read-only and record the per-directory summary. */
static void r5_collect(R5MemBuf *mem, R5Outcome *out) {
    TIFF *rtif;
    uint32_t limit;
    uint32_t d;

    out->final_len = (uint64_t)mem->size;
    mem->pos = 0;
    rtif = TIFFClientOpen("r5-memory", "r", (thandle_t)mem, r5_mem_read,
                          r5_mem_write, r5_mem_seek, r5_mem_close,
                          r5_mem_size, NULL, NULL);
    if (rtif == NULL) {
        out->reopen_ok = 0;
        return;
    }
    out->reopen_ok = 1;
    out->ndirs = (uint32_t)TIFFNumberOfDirectories(rtif);
    limit = out->ndirs;
    if (limit > (uint32_t)R5_MAX_DIRS) {
        limit = (uint32_t)R5_MAX_DIRS;
    }
    for (d = 0; d < limit; ++d) {
        uint32_t w = 0;
        uint32_t h = 0;
        uint16_t comp = 0;
        if (TIFFSetDirectory(rtif, (tdir_t)d) == 0) {
            out->widths[d] = 0;
            out->heights[d] = 0;
            out->comps[d] = 0;
            out->pixel_hashes[d] = 0;
            continue;
        }
        (void)TIFFGetField(rtif, TIFFTAG_IMAGEWIDTH, &w);
        (void)TIFFGetField(rtif, TIFFTAG_IMAGELENGTH, &h);
        (void)TIFFGetFieldDefaulted(rtif, TIFFTAG_COMPRESSION, &comp);
        out->widths[d] = w;
        out->heights[d] = h;
        out->comps[d] = comp;
        out->pixel_hashes[d] = r5_dir_hash(rtif, w, h);
    }
    TIFFClose(rtif);
}

/*
 * Bytecode layout: byte 0 selects the initial open mode; the remaining
 * bytes are consumed three at a time (opcode, operand, operand), up to
 * R5_MAX_STEPS steps. The caller must pass a zero-initialized out.
 */
static int32_t execute_program(const uint8_t *ops, size_t len,
                               R5Outcome *out) {
    static const char *const modes[5] = {"w", "w8", "wb", "wB", "wD"};
    R5MemBuf mem;
    R5Tracker tracker;
    TIFF *tif = NULL;
    uint8_t pattern[R5_PATTERN_BYTES];
    size_t steps;
    size_t i;

    if (out == NULL) {
        return -1;
    }
    if (ops == NULL || len < 2) {
        return 0;
    }

    memset(&mem, 0, sizeof(mem));
    r5_tracker_init(&tracker);
    r5_error_flag = 0;
    (void)TIFFSetErrorHandler(r5_silent_error);
    (void)TIFFSetWarningHandler(r5_silent_warning);
    for (i = 0; i < sizeof(pattern); ++i) {
        pattern[i] = (uint8_t)((i * 31u + 7u) & 0xffu);
    }

    tif = TIFFClientOpen("r5-memory", modes[ops[0] % 5u], (thandle_t)&mem,
                         r5_mem_read, r5_mem_write, r5_mem_seek,
                         r5_mem_close, r5_mem_size, NULL, NULL);
    out->open_ok = tif != NULL ? 1 : 0;

    steps = (len - 1u) / 3u;
    if (steps > (size_t)R5_MAX_STEPS) {
        steps = (size_t)R5_MAX_STEPS;
    }
    for (i = 0; i < steps; ++i) {
        uint8_t b0 = ops[1u + i * 3u];
        uint8_t b1 = ops[2u + i * 3u];
        uint8_t b2 = ops[3u + i * 3u];
        unsigned op = (unsigned)(b0 & 0x0fu);

        if (op == 15u) {
            if (tif != NULL) {
                TIFFClose(tif);
                tif = NULL;
            }
            if ((b1 & 1u) != 0) {
                mem.pos = mem.size;
                tif = TIFFClientOpen("r5-memory", "a", (thandle_t)&mem,
                                     r5_mem_read, r5_mem_write, r5_mem_seek,
                                     r5_mem_close, r5_mem_size, NULL, NULL);
            } else {
                mem.pos = 0;
                tif = TIFFClientOpen("r5-memory", "r+", (thandle_t)&mem,
                                     r5_mem_read, r5_mem_write, r5_mem_seek,
                                     r5_mem_close, r5_mem_size, NULL, NULL);
            }
            if (tif == NULL) {
                break;
            }
            continue;
        }
        if (tif == NULL) {
            continue;
        }
        switch (op) {
        case 0:
            r5_setup_stripped(tif, &tracker, b1, b2);
            break;
        case 1:
            r5_setup_tiled(tif, &tracker, b1, b2);
            break;
        case 2:
            r5_set_variable_tags(tif, b1, b2, pattern);
            break;
        case 3:
            (void)TIFFSetField(tif, TIFFTAG_PREDICTOR,
                               (uint16_t)((b1 % 3u) + 1u));
            (void)TIFFSetField(tif, TIFFTAG_FILLORDER,
                               (uint16_t)((b2 % 2u) + 1u));
            (void)TIFFSetField(tif, TIFFTAG_ORIENTATION,
                               (uint16_t)((b1 % 8u) + 1u));
            break;
        case 4:
            (void)TIFFSetField(tif, TIFFTAG_JPEGQUALITY,
                               (int)(1u + (b1 % 100u)));
            (void)TIFFSetField(tif, TIFFTAG_JPEGCOLORMODE,
                               (int)(b2 & 1u));
            break;
        case 5:
            r5_write_strip(tif, &tracker, b1, pattern);
            break;
        case 6:
            r5_write_scanlines(tif, &tracker, b1, b2, pattern);
            break;
        case 7:
            r5_write_tile(tif, &tracker, b1, pattern);
            break;
        case 8:
            if (TIFFWriteDirectory(tif) != 0) {
                tracker.has_dims = 0;
                tracker.in_custom = 0;
            }
            break;
        case 9:
            (void)TIFFCheckpointDirectory(tif);
            break;
        case 10:
            (void)TIFFRewriteDirectory(tif);
            break;
        case 11:
            r5_set_directory(tif, &tracker, b1);
            break;
        case 12:
            (void)TIFFUnlinkDirectory(tif, (tdir_t)(1u + (b1 % 3u)));
            break;
        case 13:
            r5_exif_cycle(tif, &tracker, b1);
            break;
        case 14:
            if (tracker.has_dims != 0) {
                if ((b1 & 1u) != 0) {
                    (void)TIFFDeferStrileArrayWriting(tif);
                } else {
                    (void)TIFFForceStrileArrayWriting(tif);
                }
            }
            break;
        default:
            break;
        }
    }
    if (tif != NULL) {
        TIFFClose(tif);
    }
    r5_collect(&mem, out);
    out->had_error = r5_error_flag != 0 ? 1 : 0;
    free(mem.data);
    return 0;
}

#endif /* R5_PROGRAM_H */
