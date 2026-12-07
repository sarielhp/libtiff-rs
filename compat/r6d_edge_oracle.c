#include <assert.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "tiffio.h"

extern const TIFFFieldArray *_TIFFGetExifFields(void);

static uint32_t fnv(uint32_t h, const void *buf, size_t n) {
    const uint8_t *p = (const uint8_t *)buf;
    for (size_t i = 0; i < n; i++) {
        h ^= p[i];
        h *= 16777619u;
    }
    return h;
}

typedef struct {
    uint8_t *buf;
    size_t len;
    size_t cap;
    size_t pos;
} MemBuf;

static tmsize_t mem_read(thandle_t h, void *data, tmsize_t sz) {
    MemBuf *m = (MemBuf *)h;
    if (sz <= 0 || m->pos >= m->len) return 0;
    size_t avail = m->len - m->pos;
    size_t n = (size_t)sz < avail ? (size_t)sz : avail;
    memcpy(data, m->buf + m->pos, n);
    m->pos += n;
    return (tmsize_t)n;
}

static tmsize_t mem_write(thandle_t h, void *data, tmsize_t sz) {
    MemBuf *m = (MemBuf *)h;
    if (sz <= 0) return 0;
    size_t need = m->pos + (size_t)sz;
    if (need > m->cap) {
        size_t ncap = m->cap ? m->cap * 2 : 4096;
        while (ncap < need) ncap *= 2;
        m->buf = (uint8_t *)realloc(m->buf, ncap);
        m->cap = ncap;
    }
    memcpy(m->buf + m->pos, data, (size_t)sz);
    m->pos += (size_t)sz;
    if (m->pos > m->len) m->len = m->pos;
    return sz;
}

static toff_t mem_seek(thandle_t h, toff_t off, int whence) {
    MemBuf *m = (MemBuf *)h;
    int64_t next = 0;
    if (whence == SEEK_SET) next = (int64_t)off;
    else if (whence == SEEK_CUR) next = (int64_t)m->pos + (int64_t)off;
    else if (whence == SEEK_END) next = (int64_t)m->len + (int64_t)off;
    else return (toff_t)-1;
    if (next < 0) return (toff_t)-1;
    m->pos = (size_t)next;
    return (toff_t)m->pos;
}

static int mem_close(thandle_t h) { (void)h; return 0; }
static toff_t mem_size(thandle_t h) { return (toff_t)((MemBuf *)h)->len; }

static void test_custom_dir_and_client(void) {
    MemBuf mb = {0};
    TIFF *w = TIFFClientOpen("mem", "w", &mb, mem_read, mem_write, mem_seek, mem_close, mem_size, NULL, NULL);
    assert(w != NULL);
    assert(TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 8) == 1);
    assert(TIFFSetField(w, TIFFTAG_IMAGELENGTH, 4) == 1);
    assert(TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 8) == 1);
    assert(TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 1) == 1);
    assert(TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK) == 1);
    assert(TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG) == 1);
    uint64_t cf_off = 0;
    assert(TIFFSetField(w, TIFFTAG_EXIFIFD, cf_off) == 1);
    uint8_t row[8] = {10, 20, 30, 40, 50, 60, 70, 80};
    for (uint32_t y = 0; y < 4; y++) assert(TIFFWriteScanline(w, row, y, 0) == 1);
    assert(TIFFWriteDirectory(w) == 1);

    assert(TIFFCreateCustomDirectory(w, _TIFFGetExifFields()) == 0);
    assert(TIFFSetField(w, EXIFTAG_EXIFVERSION, "0231") == 1);
    assert(TIFFSetField(w, EXIFTAG_EXPOSURETIME, 0.0125f) == 1);
    static const uint8_t ucomment[] = "ASCII\0\0\0custom-ok";
    assert(TIFFSetField(w, EXIFTAG_USERCOMMENT, (uint16_t)(sizeof(ucomment) - 1), ucomment) == 1);
    assert(TIFFWriteCustomDirectory(w, &cf_off) == 1);
    assert(cf_off > 0);

    assert(TIFFSetDirectory(w, 0) == 1);
    assert(TIFFSetField(w, TIFFTAG_EXIFIFD, cf_off) == 1);
    assert(TIFFRewriteDirectory(w) == 1);
    TIFFClose(w);

    mb.pos = 0;
    TIFF *r = TIFFClientOpen("mem", "r", &mb, mem_read, mem_write, mem_seek, mem_close, mem_size, NULL, NULL);
    assert(r != NULL);
    uint64_t got_off = 0;
    assert(TIFFGetField(r, TIFFTAG_EXIFIFD, &got_off) == 1 && got_off == cf_off);
    assert(TIFFReadCustomDirectory(r, got_off, _TIFFGetExifFields()) == 1);
    float exp_t = 0.0f;
    assert(TIFFGetField(r, EXIFTAG_EXPOSURETIME, &exp_t) == 1 && fabsf(exp_t - 0.0125f) < 1e-6f);
    uint16_t ucnt = 0;
    void *ubuf = NULL;
    assert(TIFFGetField(r, EXIFTAG_USERCOMMENT, &ucnt, &ubuf) == 1 && ucnt == 17);
    TIFFClose(r);
    free(mb.buf);
    printf("CUSTOM_CLIENT_OK=1 VER_MATCH=%d\n", strstr(TIFFGetVersion(), "4.7.") != NULL);
}

static void test_unlink_and_formats(const char *dir) {
    char path[512];
    snprintf(path, sizeof(path), "%s/edge_formats.tif", dir);
    TIFF *w = TIFFOpen(path, "w");
    assert(w != NULL);

    /* IFD 0: 2-bpp gray strip */
    assert(TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 13) == 1);
    assert(TIFFSetField(w, TIFFTAG_IMAGELENGTH, 5) == 1);
    assert(TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 2) == 1);
    assert(TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 1) == 1);
    assert(TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK) == 1);
    assert(TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG) == 1);
    uint8_t r2[4] = {0x1b, 0xe4, 0x55, 0x80};
    for (uint32_t y = 0; y < 5; y++) assert(TIFFWriteScanline(w, r2, y, 0) == 1);
    assert(TIFFWriteDirectory(w) == 1);

    /* IFD 1: dummy middle directory to unlink */
    assert(TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 4) == 1);
    assert(TIFFSetField(w, TIFFTAG_IMAGELENGTH, 2) == 1);
    assert(TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 8) == 1);
    assert(TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 1) == 1);
    assert(TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK) == 1);
    assert(TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG) == 1);
    uint8_t r8[4] = {1, 2, 3, 4};
    for (uint32_t y = 0; y < 2; y++) assert(TIFFWriteScanline(w, r8, y, 0) == 1);
    assert(TIFFWriteDirectory(w) == 1);

    /* IFD 2: tiled float32 separate 2 planes */
    assert(TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 20) == 1);
    assert(TIFFSetField(w, TIFFTAG_IMAGELENGTH, 12) == 1);
    assert(TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 32) == 1);
    assert(TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 2) == 1);
    assert(TIFFSetField(w, TIFFTAG_SAMPLEFORMAT, SAMPLEFORMAT_IEEEFP) == 1);
    assert(TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK) == 1);
    assert(TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_SEPARATE) == 1);
    assert(TIFFSetField(w, TIFFTAG_TILEWIDTH, 16) == 1);
    assert(TIFFSetField(w, TIFFTAG_TILELENGTH, 16) == 1);
    assert(TIFFSetField(w, TIFFTAG_COMPRESSION, COMPRESSION_LZW) == 1);
    assert(TIFFSetField(w, TIFFTAG_PREDICTOR, PREDICTOR_FLOATINGPOINT) == 1);
    float tile[16 * 16];
    for (uint16_t s = 0; s < 2; s++) {
        for (uint32_t tx = 0; tx < 2; tx++) {
            for (int i = 0; i < 256; i++) tile[i] = (float)(s * 100 + tx * 10 + (i % 7)) * 0.25f;
            assert(TIFFWriteEncodedTile(w, TIFFComputeTile(w, tx * 16, 0, 0, s), tile, sizeof(tile)) > 0);
        }
    }
    assert(TIFFWriteDirectory(w) == 1);
    TIFFClose(w);

    /* Unlink middle directory 2 (1-based) */
    TIFF *u = TIFFOpen(path, "r+");
    assert(u != NULL);
    assert(TIFFNumberOfDirectories(u) == 3);
    assert(TIFFUnlinkDirectory(u, 2) == 1);
    TIFFClose(u);

    TIFF *r = TIFFOpen(path, "r");
    assert(r != NULL);
    assert(TIFFNumberOfDirectories(r) == 2);
    uint32_t h = 2166136261u;
    uint32_t rgba0[13 * 5];
    assert(TIFFReadRGBAImage(r, 13, 5, rgba0, 1) == 1);
    h = fnv(h, rgba0, sizeof(rgba0));

    assert(TIFFSetDirectory(r, 1) == 1);
    uint32_t tw = 0, tl = 0;
    assert(TIFFGetField(r, TIFFTAG_TILEWIDTH, &tw) && tw == 16);
    assert(TIFFGetField(r, TIFFTAG_TILELENGTH, &tl) && tl == 16);
    float rtile[256];
    for (uint32_t ti = 0; ti < TIFFNumberOfTiles(r); ti++) {
        tmsize_t got = TIFFReadEncodedTile(r, ti, rtile, sizeof(rtile));
        assert(got == (tmsize_t)sizeof(rtile));
        h = fnv(h, rtile, (size_t)got);
    }
    TIFFClose(r);
    printf("EDGE_FORMATS_HASH=%08x\n", h);
}

static void test_geom_queries(const char *dir) {
    char path[512];
    snprintf(path, sizeof(path), "%s/geom.tif", dir);
    TIFF *t = TIFFOpen(path, "w");
    assert(t != NULL);
    TIFFSetField(t, TIFFTAG_IMAGEWIDTH, 13);
    TIFFSetField(t, TIFFTAG_IMAGELENGTH, 9);
    TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 4);
    TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    uint32_t def_rps = TIFFDefaultStripSize(t, 0);
    uint64_t sl = (uint64_t)TIFFScanlineSize64(t);
    uint64_t rsl = (uint64_t)TIFFRasterScanlineSize64(t);
    uint64_t vs = (uint64_t)TIFFVStripSize64(t, 5);
    uint32_t tw = 0, tl = 0;
    TIFFDefaultTileSize(t, &tw, &tl);
    printf("GEOM def_rps=%u sl=%llu rsl=%llu vs=%llu dtw=%u dtl=%u\n",
           def_rps, (unsigned long long)sl, (unsigned long long)rsl,
           (unsigned long long)vs, tw, tl);
    TIFFClose(t);
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    test_custom_dir_and_client();
    test_unlink_and_formats(argv[1]);
    test_geom_queries(argv[1]);
    return 0;
}
