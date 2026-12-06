/*
 * R3 C oracle probe: runs the standard libtiff C API against the upstream
 * C libtiff (statically linked, symbols hidden by r3_c_oracle.map) and
 * reports tags, sizes and hashes of the first chunk / scanline / RGBA
 * raster into R3ProbeResult. Mirrored step for step by the Rust-side
 * probe in fuzz/r3_diff_fuzzer.cc; keep the two sequences in sync.
 */

#include "r3_probe.h"

#include "tiffio.h"

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define R3_MAX_CUMULATED_MEM_ALLOC (64ULL * 1024ULL * 1024ULL)
#define R3_MAX_CHUNK_BYTES (64ULL * 1024ULL * 1024ULL)
#define R3_MAX_RGBA_PIXELS (16ULL * 1024ULL * 1024ULL)

typedef struct R3MemorySource {
    const unsigned char *data;
    size_t size;
    size_t pos;
} R3MemorySource;

typedef struct R3ErrorCapture {
    char error[R3_ERROR_CAP];
    char warning[R3_ERROR_CAP];
} R3ErrorCapture;

static void r3_capture_into(char *slot, size_t cap, const char *module,
                            const char *fmt, va_list ap) {
    char buffer[1024] = {0};
    if (slot == NULL || slot[0] != '\0' || fmt == NULL) {
        return;
    }
    (void)vsnprintf(buffer, sizeof(buffer), fmt, ap);
    (void)snprintf(slot, cap, "%s: %s", module == NULL ? "" : module, buffer);
}

static int r3_error_handler_extr(TIFF *tif, void *user_data,
                                 const char *module, const char *fmt,
                                 va_list ap) {
    R3ErrorCapture *capture = (R3ErrorCapture *)user_data;
    (void)tif;
    if (capture != NULL) {
        r3_capture_into(capture->error, sizeof(capture->error), module, fmt,
                        ap);
    }
    return 1;
}

static int r3_warning_handler_extr(TIFF *tif, void *user_data,
                                   const char *module, const char *fmt,
                                   va_list ap) {
    R3ErrorCapture *capture = (R3ErrorCapture *)user_data;
    (void)tif;
    if (capture != NULL) {
        r3_capture_into(capture->warning, sizeof(capture->warning), module,
                        fmt, ap);
    }
    return 1;
}

static tmsize_t r3_mem_read(thandle_t handle, void *buf, tmsize_t size) {
    R3MemorySource *src = (R3MemorySource *)handle;
    size_t avail = 0;
    size_t count = 0;
    if (src == NULL || buf == NULL || size <= 0 || src->pos >= src->size) {
        return 0;
    }
    avail = src->size - src->pos;
    count = (size_t)size < avail ? (size_t)size : avail;
    memcpy(buf, src->data + src->pos, count);
    src->pos += count;
    return (tmsize_t)count;
}

static tmsize_t r3_mem_write(thandle_t handle, void *buf, tmsize_t size) {
    (void)handle;
    (void)buf;
    (void)size;
    return 0;
}

static toff_t r3_mem_seek(thandle_t handle, toff_t off, int whence) {
    R3MemorySource *src = (R3MemorySource *)handle;
    int64_t base = 0;
    __int128 next = 0;
    if (src == NULL) {
        return (toff_t)-1;
    }
    if (whence == SEEK_CUR) {
        base = (int64_t)src->pos;
    } else if (whence == SEEK_END) {
        base = (int64_t)src->size;
    } else if (whence != SEEK_SET) {
        return (toff_t)-1;
    }
    next = (__int128)base + (__int128)(int64_t)off;
    if (next < 0 || next > (__int128)SIZE_MAX) {
        return (toff_t)-1;
    }
    src->pos = (size_t)next;
    return (toff_t)next;
}

static int r3_mem_close(thandle_t handle) {
    (void)handle;
    return 1;
}

static toff_t r3_mem_size(thandle_t handle) {
    R3MemorySource *src = (R3MemorySource *)handle;
    return src == NULL ? 0 : (toff_t)src->size;
}

static void r3_set_error(R3ProbeResult *out, const R3ErrorCapture *capture,
                         const char *fallback) {
    const char *text = fallback;
    if (capture != NULL && capture->error[0] != '\0') {
        text = capture->error;
    }
    if (out == NULL || text == NULL) {
        return;
    }
    (void)snprintf(out->error, sizeof(out->error), "%s", text);
}

static uint32_t r3_defaulted_u16(TIFF *tif, uint32_t tag, uint32_t fallback) {
    uint16_t value = (uint16_t)fallback;
    if (TIFFGetFieldDefaulted(tif, tag, &value) != 0) {
        return (uint32_t)value;
    }
    return fallback;
}

static unsigned char *r3_alloc_zero(uint64_t count) {
    if (count == 0) {
        count = 1;
    }
    if (count > (uint64_t)SIZE_MAX) {
        return NULL;
    }
    return (unsigned char *)calloc(1, (size_t)count);
}

/* chunk0 helper: encoded tile 0 when tiled, encoded strip 0 otherwise.
   The returned buffer holds want bytes; *len_out is the byte count the
   read reported, which is what gets hashed. */
static int32_t r3_read_chunk0(TIFF *tif, const R3ProbeResult *out,
                              unsigned char **buf_out, uint64_t *len_out) {
    uint64_t want = out->is_tiled != 0 ? out->tile_size : out->strip_size;
    unsigned char *buf = NULL;
    tmsize_t got = -1;
    if (want == 0 || want > R3_MAX_CHUNK_BYTES) {
        return 0;
    }
    buf = r3_alloc_zero(want);
    if (buf == NULL) {
        return 0;
    }
    if (out->is_tiled != 0) {
        got = TIFFReadEncodedTile(tif, 0, buf, (tmsize_t)want);
    } else {
        got = TIFFReadEncodedStrip(tif, 0, buf, (tmsize_t)want);
    }
    if (got < 0) {
        free(buf);
        return 0;
    }
    *buf_out = buf;
    *len_out = (uint64_t)got;
    return 1;
}

static void r3_probe_scanline0(TIFF *tif, R3ProbeResult *out) {
    unsigned char *buf = NULL;
    if (out->is_tiled != 0 || out->scanline_size == 0 ||
        out->scanline_size > R3_MAX_CHUNK_BYTES) {
        return;
    }
    buf = r3_alloc_zero(out->scanline_size);
    if (buf == NULL) {
        return;
    }
    if (TIFFReadScanline(tif, buf, 0, 0) < 0) {
        free(buf);
        return;
    }
    out->scan_data = buf;
    out->scan_ok = 1;
    out->scan_len = out->scanline_size;
    out->scan_hash = r3_fnv1a64(buf, out->scan_len);
}

static void r3_probe_rgba(TIFF *tif, R3ProbeResult *out) {
    __int128 pixels = 0;
    uint64_t bytes = 0;
    unsigned char *buf = NULL;
    if (out->image_width == 0 || out->image_length == 0) {
        return;
    }
    pixels = (__int128)out->image_width * (__int128)out->image_length;
    if (pixels > (__int128)R3_MAX_RGBA_PIXELS) {
        return;
    }
    bytes = (uint64_t)pixels * 4ULL;
    buf = r3_alloc_zero(bytes);
    if (buf == NULL) {
        return;
    }
    if (TIFFReadRGBAImageOriented(tif, out->image_width, out->image_length,
                                  (uint32_t *)buf, ORIENTATION_TOPLEFT,
                                  0) == 0) {
        free(buf);
        return;
    }
    out->rgba_data = buf;
    out->rgba_ok = 1;
    out->rgba_len = bytes;
    out->rgba_hash = r3_fnv1a64(buf, bytes);
}

static void r3_probe_jpeg_color_mode(TIFF *tif, R3ProbeResult *out) {
    /* COMPRESSION_JPEG=7, PHOTOMETRIC_YCBCR=6, tiled only. */
    if (out->compression != 7 || out->photometric != 6 ||
        out->is_tiled == 0) {
        return;
    }
    if (TIFFSetField(tif, TIFFTAG_JPEGCOLORMODE, JPEGCOLORMODE_RGB) == 0) {
        return;
    }
    uint64_t want = TIFFTileSize64(tif);
    if (want == 0 || want > R3_MAX_CHUNK_BYTES) {
        return;
    }
    unsigned char *buf = r3_alloc_zero(want);
    if (buf == NULL) {
        return;
    }
    tmsize_t got = TIFFReadEncodedTile(tif, 0, buf, (tmsize_t)want);
    if (got < 0) {
        free(buf);
        return;
    }
    out->jcm_data = buf;
    out->jcm_len = (uint64_t)got;
    out->jcm_ok = 1;
    out->jcm_hash = r3_fnv1a64(out->jcm_data, out->jcm_len);
}

int32_t r3_c_probe(const unsigned char *data, size_t len,
                   R3ProbeResult *out) {
    R3MemorySource source;
    R3ErrorCapture capture;
    TIFFOpenOptions *opts = NULL;
    TIFF *tif = NULL;
    uint32_t width = 0;
    uint32_t height = 0;

    if (out == NULL) {
        return R3_STATUS_INTERNAL_ERROR;
    }
    memset(out, 0, sizeof(*out));
    out->status = R3_STATUS_INTERNAL_ERROR;
    if (data == NULL && len > 0) {
        out->status = R3_STATUS_OPEN_ERROR;
        (void)snprintf(out->error, sizeof(out->error), "%s", "null data");
        return out->status;
    }

    memset(&capture, 0, sizeof(capture));
    source.data = data;
    source.size = len;
    source.pos = 0;

    opts = TIFFOpenOptionsAlloc();
    if (opts == NULL) {
        (void)snprintf(out->error, sizeof(out->error), "%s",
                       "TIFFOpenOptionsAlloc failed");
        return out->status;
    }
    TIFFOpenOptionsSetMaxCumulatedMemAlloc(
        opts, (tmsize_t)R3_MAX_CUMULATED_MEM_ALLOC);
    TIFFOpenOptionsSetErrorHandlerExtR(opts, r3_error_handler_extr, &capture);
    TIFFOpenOptionsSetWarningHandlerExtR(opts, r3_warning_handler_extr,
                                         &capture);
    tif = TIFFClientOpenExt("r3-memory", "r", &source, r3_mem_read,
                            r3_mem_write, r3_mem_seek, r3_mem_close,
                            r3_mem_size, NULL, NULL, opts);
    TIFFOpenOptionsFree(opts);
    if (tif == NULL) {
        out->status = R3_STATUS_OPEN_ERROR;
        r3_set_error(out, &capture, "TIFFClientOpenExt failed");
        return out->status;
    }

    out->ndirs = TIFFNumberOfDirectories(tif);
    if (TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &width) == 0 ||
        TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &height) == 0 || width == 0 ||
        height == 0) {
        out->status = R3_STATUS_TAG_ERROR;
        r3_set_error(out, &capture, "missing dimensions");
        TIFFClose(tif);
        return out->status;
    }
    out->image_width = width;
    out->image_length = height;
    out->bits_per_sample =
        r3_defaulted_u16(tif, TIFFTAG_BITSPERSAMPLE, 1);
    out->samples_per_pixel =
        r3_defaulted_u16(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
    out->compression = r3_defaulted_u16(tif, TIFFTAG_COMPRESSION, 1);
    out->photometric = r3_defaulted_u16(tif, TIFFTAG_PHOTOMETRIC, 1);
    out->planar_config = r3_defaulted_u16(tif, TIFFTAG_PLANARCONFIG, 1);
    out->sample_format = r3_defaulted_u16(tif, TIFFTAG_SAMPLEFORMAT, 1);
    out->predictor = r3_defaulted_u16(tif, TIFFTAG_PREDICTOR, 1);
    out->is_tiled = TIFFIsTiled(tif) != 0 ? 1 : 0;
    out->scanline_size = TIFFScanlineSize64(tif);
    out->strip_size = TIFFStripSize64(tif);
    out->tile_size = TIFFTileSize64(tif);
    out->status = R3_STATUS_OK;

    r3_probe_scanline0(tif, out);
    (void)TIFFSetDirectory(tif, 0);
    if (r3_read_chunk0(tif, out, &out->chunk_data, &out->chunk_len) != 0) {
        out->chunk_ok = 1;
        out->chunk_hash = r3_fnv1a64(out->chunk_data, out->chunk_len);
    }
    r3_probe_rgba(tif, out);
    r3_probe_jpeg_color_mode(tif, out);

    TIFFClose(tif);
    return out->status;
}

void r3_c_probe_free(R3ProbeResult *out) {
    if (out == NULL) {
        return;
    }
    free(out->chunk_data);
    free(out->scan_data);
    free(out->rgba_data);
    free(out->jcm_data);
    out->chunk_data = NULL;
    out->scan_data = NULL;
    out->rgba_data = NULL;
    out->jcm_data = NULL;
    out->chunk_ok = 0;
    out->scan_ok = 0;
    out->rgba_ok = 0;
    out->jcm_ok = 0;
    out->chunk_len = 0;
    out->scan_len = 0;
    out->rgba_len = 0;
    out->jcm_len = 0;
    out->chunk_hash = 0;
    out->scan_hash = 0;
    out->rgba_hash = 0;
    out->jcm_hash = 0;
}
