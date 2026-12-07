#define _GNU_SOURCE
#include <assert.h>
#include <math.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "tiffio.h"

#define TAG_CUSTOM_STR 65111
#define TAG_CUSTOM_DBL 65112
#define TAG_CUSTOM_U16V 65113

static TIFFExtendProc g_prev_ext = NULL;
static pthread_mutex_t g_ext_mu = PTHREAD_MUTEX_INITIALIZER;
static int g_ext_installed = 0;

static const TIFFFieldInfo g_custom_fields[] = {
    {TAG_CUSTOM_STR, -1, -1, TIFF_ASCII, FIELD_CUSTOM, 1, 0, "R6dStr"},
    {TAG_CUSTOM_DBL, 1, 1, TIFF_DOUBLE, FIELD_CUSTOM, 1, 0, "R6dDbl"},
    {TAG_CUSTOM_U16V, -1, -1, TIFF_SHORT, FIELD_CUSTOM, 1, 1, "R6dU16V"},
};

static void r6d_extender(TIFF *tif) {
    TIFFMergeFieldInfo(tif, g_custom_fields,
                       (uint32_t)(sizeof(g_custom_fields) / sizeof(g_custom_fields[0])));
    if (g_prev_ext) {
        g_prev_ext(tif);
    }
}

static void install_extender(void) {
    pthread_mutex_lock(&g_ext_mu);
    if (!g_ext_installed) {
        g_prev_ext = TIFFSetTagExtender(r6d_extender);
        g_ext_installed = 1;
    }
    pthread_mutex_unlock(&g_ext_mu);
}

typedef struct {
    int tid;
    const char *dir;
    uint32_t hash;
    int err_count;
} WorkerArg;

static int silent_err_ext(TIFF *tif, void *user, const char *mod, const char *fmt, va_list ap) {
    (void)tif;
    (void)mod;
    (void)fmt;
    (void)ap;
    if (user) {
        (*(int *)user)++;
    }
    return 1;
}

static uint32_t fnv_step(uint32_t h, const void *buf, size_t n) {
    const uint8_t *p = (const uint8_t *)buf;
    for (size_t i = 0; i < n; i++) {
        h ^= p[i];
        h *= 16777619u;
    }
    return h;
}

static void *worker_fn(void *argp) {
    WorkerArg *wa = (WorkerArg *)argp;
    char path[512];
    snprintf(path, sizeof(path), "%s/t_%d.tif", wa->dir, wa->tid);

    TIFFOpenOptions *opts = TIFFOpenOptionsAlloc();
    assert(opts != NULL);
    TIFFOpenOptionsSetMaxSingleMemAlloc(opts, 16 * 1024 * 1024);
    TIFFOpenOptionsSetErrorHandlerExtR(opts, silent_err_ext, &wa->err_count);

    TIFF *tif = TIFFOpenExt(path, (wa->tid % 2 == 0) ? "w" : "w8", opts);
    assert(tif != NULL);

    uint16_t comps[3] = {COMPRESSION_LZW, COMPRESSION_ADOBE_DEFLATE, COMPRESSION_PACKBITS};
    uint16_t comp = comps[wa->tid % 3];
    uint16_t u16v[4] = {(uint16_t)(10 + wa->tid), 22, 33, 44};
    char custom_str[64];
    snprintf(custom_str, sizeof(custom_str), "worker-%d-ext", wa->tid);
    double dbl = 12.25 + wa->tid * 0.5;

    assert(TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 37) == 1);
    assert(TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 19) == 1);
    assert(TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8) == 1);
    assert(TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 3) == 1);
    assert(TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB) == 1);
    assert(TIFFSetField(tif, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG) == 1);
    assert(TIFFSetField(tif, TIFFTAG_COMPRESSION, comp) == 1);
    assert(TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, 7) == 1);
    assert(TIFFSetField(tif, TAG_CUSTOM_STR, custom_str) == 1);
    assert(TIFFSetField(tif, TAG_CUSTOM_DBL, dbl) == 1);
    assert(TIFFSetField(tif, TAG_CUSTOM_U16V, (uint16_t)4, u16v) == 1);

    uint8_t row[37 * 3];
    uint32_t y = 0;
    for (; y < 10; y++) {
        for (uint32_t x = 0; x < 37; x++) {
            row[x * 3 + 0] = (uint8_t)((x * 5 + wa->tid) & 0xff);
            row[x * 3 + 1] = (uint8_t)((y * 11 + wa->tid) & 0xff);
            row[x * 3 + 2] = (uint8_t)(((x ^ y) + wa->tid) & 0xff);
        }
        assert(TIFFWriteScanline(tif, row, y, 0) == 1);
    }
    assert(TIFFCheckpointDirectory(tif) == 1);
    for (; y < 19; y++) {
        for (uint32_t x = 0; x < 37; x++) {
            row[x * 3 + 0] = (uint8_t)((x * 5 + wa->tid) & 0xff);
            row[x * 3 + 1] = (uint8_t)((y * 11 + wa->tid) & 0xff);
            row[x * 3 + 2] = (uint8_t)(((x ^ y) + wa->tid) & 0xff);
        }
        assert(TIFFWriteScanline(tif, row, y, 0) == 1);
    }
    assert(TIFFWriteDirectory(tif) == 1);

    /* Second IFD: 4-bpp Palette */
    assert(TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 21) == 1);
    assert(TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 11) == 1);
    assert(TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 4) == 1);
    assert(TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1) == 1);
    assert(TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_PALETTE) == 1);
    assert(TIFFSetField(tif, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG) == 1);
    assert(TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_NONE) == 1);
    uint16_t cmap[3][16];
    for (int i = 0; i < 16; i++) {
        cmap[0][i] = (uint16_t)(i * 4095);
        cmap[1][i] = (uint16_t)((15 - i) * 4095);
        cmap[2][i] = (uint16_t)(((i * 7) & 15) * 4095);
    }
    assert(TIFFSetField(tif, TIFFTAG_COLORMAP, cmap[0], cmap[1], cmap[2]) == 1);
    uint8_t prow[11];
    for (uint32_t py = 0; py < 11; py++) {
        for (uint32_t bx = 0; bx < 11; bx++) {
            prow[bx] = (uint8_t)((((py + bx + wa->tid) & 0xf) << 4) | ((bx * 3 + wa->tid) & 0xf));
        }
        assert(TIFFWriteScanline(tif, prow, py, 0) == 1);
    }
    assert(TIFFWriteDirectory(tif) == 1);
    TIFFClose(tif);

    TIFF *rt = TIFFOpenExt(path, "r", opts);
    assert(rt != NULL);
    assert(TIFFNumberOfDirectories(rt) == 2);

    const char *got_str = NULL;
    double got_dbl = 0.0;
    uint16_t got_cnt = 0;
    uint16_t *got_u16v = NULL;
    assert(TIFFGetField(rt, TAG_CUSTOM_STR, &got_str) == 1 && strcmp(got_str, custom_str) == 0);
    assert(TIFFGetField(rt, TAG_CUSTOM_DBL, &got_dbl) == 1 && fabs(got_dbl - dbl) < 1e-9);
    assert(TIFFGetField(rt, TAG_CUSTOM_U16V, &got_cnt, &got_u16v) == 1 && got_cnt == 4);
    assert(memcmp(got_u16v, u16v, sizeof(u16v)) == 0);

    uint32_t h = 2166136261u;
    uint32_t *rgba0 = (uint32_t *)_TIFFmalloc(37 * 19 * 4);
    assert(rgba0 != NULL);
    assert(TIFFReadRGBAImage(rt, 37, 19, rgba0, 1) == 1);
    h = fnv_step(h, rgba0, 37 * 19 * 4);
    _TIFFfree(rgba0);

    assert(TIFFSetDirectory(rt, 1) == 1);
    uint32_t *rgba1 = (uint32_t *)_TIFFmalloc(21 * 11 * 4);
    assert(rgba1 != NULL);
    assert(TIFFReadRGBAImage(rt, 21, 11, rgba1, 1) == 1);
    h = fnv_step(h, rgba1, 21 * 11 * 4);
    _TIFFfree(rgba1);

    /* Confirm per-handle error handler runs on out-of-bounds IFD offset */
    int rc = TIFFSetSubDirectory(rt, 999999);
    assert(rc == 0 && wa->err_count >= 1);

    TIFFClose(rt);
    TIFFOpenOptionsFree(opts);
    wa->hash = h;
    return NULL;
}

static void check_defaults_and_edge_tags(const char *dir) {
    char path[512];
    snprintf(path, sizeof(path), "%s/defaults.tif", dir);
    TIFF *w = TIFFOpen(path, "w");
    assert(w != NULL);
    assert(TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 8) == 1);
    assert(TIFFSetField(w, TIFFTAG_IMAGELENGTH, 4) == 1);
    assert(TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 8) == 1);
    assert(TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 4) == 1);
    assert(TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB) == 1);
    assert(TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_SEPARATE) == 1);
    uint16_t extra = EXTRASAMPLE_UNASSALPHA;
    assert(TIFFSetField(w, TIFFTAG_EXTRASAMPLES, (uint16_t)1, &extra) == 1);
    assert(TIFFSetField(w, TIFFTAG_COMPRESSION, COMPRESSION_NONE) == 1);
    uint8_t pbuf[8];
    for (uint16_t s = 0; s < 4; s++) {
        for (uint32_t y = 0; y < 4; y++) {
            for (uint32_t x = 0; x < 8; x++) {
                pbuf[x] = (uint8_t)(s * 40 + y * 5 + x);
            }
            assert(TIFFWriteScanline(w, pbuf, y, s) == 1);
        }
    }
    TIFFClose(w);

    TIFF *r = TIFFOpen(path, "r");
    assert(r != NULL);
    uint16_t res_unit = 0, orient = 0, fill = 0, sfmt = 0, min_sv = 999, max_sv = 0;
    uint32_t rps = 0;
    assert(TIFFGetFieldDefaulted(r, TIFFTAG_RESOLUTIONUNIT, &res_unit) == 1 && res_unit == RESUNIT_INCH);
    assert(TIFFGetFieldDefaulted(r, TIFFTAG_ORIENTATION, &orient) == 1 && orient == ORIENTATION_TOPLEFT);
    assert(TIFFGetFieldDefaulted(r, TIFFTAG_FILLORDER, &fill) == 1 && fill == FILLORDER_MSB2LSB);
    assert(TIFFGetFieldDefaulted(r, TIFFTAG_SAMPLEFORMAT, &sfmt) == 1 && sfmt == SAMPLEFORMAT_UINT);
    assert(TIFFGetFieldDefaulted(r, TIFFTAG_MINSAMPLEVALUE, &min_sv) == 1 && min_sv == 0);
    assert(TIFFGetFieldDefaulted(r, TIFFTAG_MAXSAMPLEVALUE, &max_sv) == 1 && max_sv == 255);
    assert(TIFFGetFieldDefaulted(r, TIFFTAG_ROWSPERSTRIP, &rps) == 1 && rps == 0xffffffffu);

    uint16_t ecnt = 0, *eptr = NULL;
    assert(TIFFGetField(r, TIFFTAG_EXTRASAMPLES, &ecnt, &eptr) == 1 && ecnt == 1 && eptr[0] == EXTRASAMPLE_UNASSALPHA);

    uint32_t *rgba = (uint32_t *)_TIFFmalloc(8 * 4 * 4);
    assert(TIFFReadRGBAImage(r, 8, 4, rgba, 1) == 1);
    uint32_t dh = fnv_step(2166136261u, rgba, 8 * 4 * 4);
    _TIFFfree(rgba);
    TIFFClose(r);
    printf("DEFAULTS_PLANAR_HASH=%08x\n", dh);
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: %s <dir>\n", argv[0]);
        return 2;
    }
    install_extender();

    enum { NTHREADS = 8 };
    pthread_t th[NTHREADS];
    WorkerArg args[NTHREADS];
    for (int i = 0; i < NTHREADS; i++) {
        args[i].tid = i;
        args[i].dir = argv[1];
        args[i].hash = 0;
        args[i].err_count = 0;
        assert(pthread_create(&th[i], NULL, worker_fn, &args[i]) == 0);
    }
    for (int i = 0; i < NTHREADS; i++) {
        assert(pthread_join(th[i], NULL) == 0);
        printf("T%d=%08x\n", i, args[i].hash);
    }
    check_defaults_and_edge_tags(argv[1]);
    return 0;
}
