#define _POSIX_C_SOURCE 200809L
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <tiffio.h>

static int check_configured_codecs(const char *tag) {
    static const uint16_t expected[20] = {
        COMPRESSION_NONE,
        COMPRESSION_CCITTRLE,
        COMPRESSION_CCITTFAX3,
        COMPRESSION_CCITTFAX4,
        COMPRESSION_LZW,
        COMPRESSION_JPEG,
        COMPRESSION_ADOBE_DEFLATE,
        COMPRESSION_NEXT,
        COMPRESSION_CCITTRLEW,
        COMPRESSION_PACKBITS,
        COMPRESSION_THUNDERSCAN,
        COMPRESSION_PIXARLOG,
        COMPRESSION_DEFLATE,
        COMPRESSION_JBIG,
        COMPRESSION_SGILOG,
        COMPRESSION_SGILOG24,
        COMPRESSION_LERC,
        COMPRESSION_LZMA,
        COMPRESSION_ZSTD,
        COMPRESSION_WEBP,
    };
    int fail = 0;
    for (int i = 0; i < 20; i++) {
        if (!TIFFIsCODECConfigured(expected[i])) {
            fprintf(stderr, "FAIL: scheme %u not configured\n", expected[i]);
            fail = 1;
        }
        const TIFFCodec *c = TIFFFindCODEC(expected[i]);
        if (!c || !c->name) {
            fprintf(stderr, "FAIL: TIFFFindCODEC(%u) NULL\n", expected[i]);
            fail = 1;
        }
    }
    int exp_ojpeg = (strcmp(tag, "sys") == 0) ? 1 : 0;
    if (TIFFIsCODECConfigured(COMPRESSION_OJPEG) != exp_ojpeg) {
        fprintf(stderr, "FAIL: OJPEG configured=%d expected=%d (%s)\n",
                TIFFIsCODECConfigured(COMPRESSION_OJPEG), exp_ojpeg, tag);
        fail = 1;
    }
    TIFFCodec *all = TIFFGetConfiguredCODECs();
    if (!all) {
        fprintf(stderr, "FAIL: TIFFGetConfiguredCODECs NULL\n");
        return 1;
    }
    int n = 0;
    for (TIFFCodec *p = all; p->name != NULL; p++) {
        n++;
    }
    if (n < 20) {
        fprintf(stderr, "FAIL: configured codec count %d < 20\n", n);
        fail = 1;
    }
    _TIFFfree(all);
    printf("CODECS:ok=%d,count>=20=%d\n", !fail, n >= 20);
    return fail;
}

static void fill_bilevel(uint8_t *buf, uint32_t w, uint32_t h, uint32_t seed) {
    uint32_t bpl = (w + 7) / 8;
    for (uint32_t y = 0; y < h; y++) {
        for (uint32_t bx = 0; bx < bpl; bx++) {
            uint8_t v = (seed <= 2)
                ? ((bx == 1 || bx == 3 + (seed & 1)) ? ((y & 1) ? 0xff : 0xaa) : 0x00)
                : (((y & 3) == 0) ? 0x55 : (uint8_t)(((bx * 37 + y * 19 + seed) ^ 0xa5)));
            buf[y * bpl + bx] = v;
        }
        if ((w & 7) != 0) {
            buf[y * bpl + bpl - 1] &= (uint8_t)(0xffu << (8 - (w & 7)));
        }
    }
}

static int write_bilevel_file(const char *path, uint16_t comp, uint32_t w, uint32_t h,
                              uint32_t rps, uint16_t fill_order, uint32_t g3opts, uint32_t seed) {
    uint32_t bpl = (w + 7) / 8;
    uint8_t *img = malloc((size_t)bpl * h);
    if (!img) return 1;
    fill_bilevel(img, w, h, seed);

    TIFF *t = TIFFOpen(path, "w");
    if (!t) { free(img); return 1; }
    TIFFSetField(t, TIFFTAG_IMAGEWIDTH, w);
    TIFFSetField(t, TIFFTAG_IMAGELENGTH, h);
    TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 1);
    TIFFSetField(t, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISWHITE);
    TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, rps);
    TIFFSetField(t, TIFFTAG_FILLORDER, fill_order);
    TIFFSetField(t, TIFFTAG_COMPRESSION, comp);
    if (comp == COMPRESSION_CCITTFAX3 && g3opts != 0) {
        TIFFSetField(t, TIFFTAG_GROUP3OPTIONS, g3opts);
    }

    int err = 0;
    for (uint32_t y0 = 0; y0 < h; y0 += rps) {
        uint32_t rows = (y0 + rps <= h) ? rps : (h - y0);
        tstrip_t strip = TIFFComputeStrip(t, y0, 0);
        if (TIFFWriteEncodedStrip(t, strip, img + (size_t)y0 * bpl, (tmsize_t)(rows * bpl)) < 0) {
            err = 1;
            break;
        }
    }
    TIFFClose(t);
    free(img);
    return err;
}

static int verify_bilevel_file(const char *path, uint32_t w, uint32_t h, uint32_t seed) {
    uint32_t bpl = (w + 7) / 8;
    size_t total = (size_t)bpl * h;
    uint8_t *exp = malloc(total);
    uint8_t *got = calloc(1, total);
    if (!exp || !got) { free(exp); free(got); return 1; }
    fill_bilevel(exp, w, h, seed);

    TIFF *t = TIFFOpen(path, "r");
    if (!t) { free(exp); free(got); return 1; }
    int err = 0;
    tstrip_t nstrips = TIFFNumberOfStrips(t);
    size_t pos = 0;
    for (tstrip_t s = 0; s < nstrips; s++) {
        tmsize_t sz = TIFFReadEncodedStrip(t, s, got + pos, (tmsize_t)(total - pos));
        if (sz < 0) {
            fprintf(stderr, "FAIL read bilevel %s strip %u\n", path, s);
            err = 1;
            break;
        }
        pos += (size_t)sz;
    }
    uint8_t last_mask = (w & 7) ? (uint8_t)(0xffu << (8 - (w & 7))) : 0xffu;
    for (uint32_t y = 0; !err && y < h; y++) {
        const uint8_t *row = got + (size_t)y * bpl;
        if (bpl > 1 && memcmp(row, exp + (size_t)y * bpl, bpl - 1) != 0) {
            fprintf(stderr, "FAIL mismatch %s row %u prefix\n", path, y);
            err = 1;
            break;
        }
        if ((row[bpl - 1] & last_mask) != (exp[(size_t)y * bpl + bpl - 1] & last_mask)) {
            fprintf(stderr, "FAIL mismatch %s row %u tail: got=0x%02x exp=0x%02x\n",
                    path, y, row[bpl - 1], exp[(size_t)y * bpl + bpl - 1]);
            err = 1;
            break;
        }
    }
    TIFFClose(t);
    free(exp);
    free(got);
    return err;
}

static int write_next_2bit(const char *path) {
    const uint32_t w = 64, h = 12, bpl = 16;
    uint8_t img[12 * 16];
    for (uint32_t y = 0; y < h; y++) {
        for (uint32_t bx = 0; bx < bpl; bx++) {
            img[y * bpl + bx] = (uint8_t)(((bx % 5 == 0) ? 0x00 : (bx * 43 + y * 17)) & 0xff);
        }
    }
    TIFF *t = TIFFOpen(path, "w");
    if (!t) return 1;
    TIFFSetField(t, TIFFTAG_IMAGEWIDTH, w);
    TIFFSetField(t, TIFFTAG_IMAGELENGTH, h);
    TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 2);
    TIFFSetField(t, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISWHITE);
    TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, 6);
    TIFFSetField(t, TIFFTAG_COMPRESSION, COMPRESSION_NEXT);
    int err = (TIFFWriteEncodedStrip(t, 0, img, 6 * bpl) < 0 ||
               TIFFWriteEncodedStrip(t, 1, img + 6 * bpl, 6 * bpl) < 0);
    TIFFClose(t);
    return err;
}

static int verify_next_2bit(const char *path) {
    const uint32_t h = 12, bpl = 16;
    uint8_t row[16];
    TIFF *t = TIFFOpen(path, "r");
    if (!t) return 1;
    int err = 0;
    for (uint32_t y = 0; y < h; y++) {
        if (TIFFReadScanline(t, row, y, 0) < 0) { err = 1; break; }
        for (uint32_t bx = 0; bx < bpl; bx++) {
            uint8_t exp = (uint8_t)(((bx % 5 == 0) ? 0x00 : (bx * 43 + y * 17)) & 0xff);
            if (row[bx] != exp) {
                fprintf(stderr, "FAIL next %s y=%u bx=%u got=0x%02x exp=0x%02x\n",
                        path, y, bx, row[bx], exp);
                err = 1;
                break;
            }
        }
        if (err) break;
    }
    TIFFClose(t);
    return err;
}

static int write_pixarlog_cases(const char *dir, const char *tag) {
    char p[512];
    // 1) RGB u8 with PIXARLOGDATAFMT_8BIT
    snprintf(p, sizeof(p), "%s/%s_pixar_u8.tif", dir, tag);
    {
        const uint32_t w = 24, h = 12;
        uint8_t buf[24 * 12 * 3];
        for (uint32_t i = 0; i < sizeof(buf); i++) buf[i] = (uint8_t)((i * 29 + 11) % 256);
        TIFF *t = TIFFOpen(p, "w");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_IMAGEWIDTH, w);
        TIFFSetField(t, TIFFTAG_IMAGELENGTH, h);
        TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 3);
        TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 8);
        TIFFSetField(t, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
        TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
        TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, h);
        TIFFSetField(t, TIFFTAG_COMPRESSION, COMPRESSION_PIXARLOG);
        TIFFSetField(t, TIFFTAG_PIXARLOGDATAFMT, PIXARLOGDATAFMT_8BIT);
        TIFFSetField(t, TIFFTAG_PREDICTOR, PREDICTOR_HORIZONTAL);
        int err = (TIFFWriteEncodedStrip(t, 0, buf, sizeof(buf)) < 0);
        TIFFClose(t);
        if (err) return 1;
    }
    // 2) Gray f32 with PIXARLOGDATAFMT_FLOAT
    snprintf(p, sizeof(p), "%s/%s_pixar_f32.tif", dir, tag);
    {
        const uint32_t w = 16, h = 8;
        float buf[16 * 8];
        for (uint32_t i = 0; i < 16 * 8; i++) buf[i] = 0.05f + 0.006f * (float)i;
        TIFF *t = TIFFOpen(p, "w");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_IMAGEWIDTH, w);
        TIFFSetField(t, TIFFTAG_IMAGELENGTH, h);
        TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 1);
        TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 32);
        TIFFSetField(t, TIFFTAG_SAMPLEFORMAT, SAMPLEFORMAT_IEEEFP);
        TIFFSetField(t, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
        TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
        TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, h);
        TIFFSetField(t, TIFFTAG_COMPRESSION, COMPRESSION_PIXARLOG);
        TIFFSetField(t, TIFFTAG_PIXARLOGDATAFMT, PIXARLOGDATAFMT_FLOAT);
        int err = (TIFFWriteEncodedStrip(t, 0, buf, sizeof(buf)) < 0);
        TIFFClose(t);
        if (err) return 1;
    }
    return 0;
}

static int verify_pixarlog_cases(const char *dir, const char *tag) {
    char p[512];
    snprintf(p, sizeof(p), "%s/%s_pixar_u8.tif", dir, tag);
    {
        uint8_t row[24 * 3];
        TIFF *t = TIFFOpen(p, "r");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_PIXARLOGDATAFMT, PIXARLOGDATAFMT_8BIT);
        int err = 0;
        for (uint32_t y = 0; y < 12; y++) {
            if (TIFFReadScanline(t, row, y, 0) < 0) { err = 1; break; }
            for (uint32_t i = 0; i < 24 * 3; i++) {
                uint8_t exp = (uint8_t)(((y * 24 * 3 + i) * 29 + 11) % 256);
                int diff = abs((int)row[i] - (int)exp);
                if (diff > 3) {
                    fprintf(stderr, "FAIL pixar_u8 %s y=%u i=%u got=%u exp=%u\n", p, y, i, row[i], exp);
                    err = 1;
                    break;
                }
            }
            if (err) break;
        }
        TIFFClose(t);
        if (err) return 1;
    }
    snprintf(p, sizeof(p), "%s/%s_pixar_f32.tif", dir, tag);
    {
        float row[16];
        TIFF *t = TIFFOpen(p, "r");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_PIXARLOGDATAFMT, PIXARLOGDATAFMT_FLOAT);
        int err = 0;
        for (uint32_t y = 0; y < 8; y++) {
            if (TIFFReadScanline(t, row, y, 0) < 0) { err = 1; break; }
            for (uint32_t x = 0; x < 16; x++) {
                float exp = 0.05f + 0.006f * (float)(y * 16 + x);
                if (fabsf(row[x] - exp) > 0.02f) {
                    fprintf(stderr, "FAIL pixar_f32 %s got=%.4f exp=%.4f\n", p, row[x], exp);
                    err = 1;
                    break;
                }
            }
            if (err) break;
        }
        TIFFClose(t);
        if (err) return 1;
    }
    return 0;
}

static int write_sgilog_cases(const char *dir, const char *tag) {
    char p[512];
    const float xyz[4 * 3] = {
        0.2f, 0.4f, 0.1f,
        0.95f, 1.0f, 1.08f,
        0.02f, 0.05f, 0.03f,
        0.5f, 0.25f, 0.8f,
    };
    uint16_t comps[2] = { COMPRESSION_SGILOG, COMPRESSION_SGILOG24 };
    const char *names[2] = { "sgilog32", "sgilog24" };
    for (int k = 0; k < 2; k++) {
        snprintf(p, sizeof(p), "%s/%s_%s.tif", dir, tag, names[k]);
        TIFF *t = TIFFOpen(p, "w");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_IMAGEWIDTH, 4);
        TIFFSetField(t, TIFFTAG_IMAGELENGTH, 1);
        TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 3);
        TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 32);
        TIFFSetField(t, TIFFTAG_SAMPLEFORMAT, SAMPLEFORMAT_IEEEFP);
        TIFFSetField(t, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_LOGLUV);
        TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
        TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, 1);
        TIFFSetField(t, TIFFTAG_COMPRESSION, comps[k]);
        TIFFSetField(t, TIFFTAG_SGILOGDATAFMT, SGILOGDATAFMT_FLOAT);
        int err = (TIFFWriteEncodedStrip(t, 0, (void *)xyz, sizeof(xyz)) < 0);
        TIFFClose(t);
        if (err) return 1;
    }
    // Also spp=1 LogL
    snprintf(p, sizeof(p), "%s/%s_sgilog_l.tif", dir, tag);
    {
        const float yv[4] = { 0.0f, 0.2f, 1.0f, 4.0f };
        TIFF *t = TIFFOpen(p, "w");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_IMAGEWIDTH, 4);
        TIFFSetField(t, TIFFTAG_IMAGELENGTH, 1);
        TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 1);
        TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 32);
        TIFFSetField(t, TIFFTAG_SAMPLEFORMAT, SAMPLEFORMAT_IEEEFP);
        TIFFSetField(t, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_LOGL);
        TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
        TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, 1);
        TIFFSetField(t, TIFFTAG_COMPRESSION, COMPRESSION_SGILOG);
        TIFFSetField(t, TIFFTAG_SGILOGDATAFMT, SGILOGDATAFMT_FLOAT);
        int err = (TIFFWriteEncodedStrip(t, 0, (void *)yv, sizeof(yv)) < 0);
        TIFFClose(t);
        if (err) return 1;
    }
    return 0;
}

static int verify_sgilog_cases(const char *dir, const char *tag) {
    char p[512];
    const float xyz[4 * 3] = {
        0.2f, 0.4f, 0.1f,
        0.95f, 1.0f, 1.08f,
        0.02f, 0.05f, 0.03f,
        0.5f, 0.25f, 0.8f,
    };
    const char *names[2] = { "sgilog32", "sgilog24" };
    for (int k = 0; k < 2; k++) {
        snprintf(p, sizeof(p), "%s/%s_%s.tif", dir, tag, names[k]);
        TIFF *t = TIFFOpen(p, "r");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_SGILOGDATAFMT, SGILOGDATAFMT_FLOAT);
        float out[12] = {0};
        if (TIFFReadScanline(t, out, 0, 0) < 0) { TIFFClose(t); return 1; }
        for (int i = 0; i < 12; i++) {
            if (fabsf(out[i] - xyz[i]) > 0.04f) {
                fprintf(stderr, "FAIL %s[%d] got=%.4f exp=%.4f\n", p, i, out[i], xyz[i]);
                TIFFClose(t);
                return 1;
            }
        }
        TIFFClose(t);
        // Check default 16BIT & 8BIT read succeed with expected scanline size
        t = TIFFOpen(p, "r");
        if (!t) return 1;
        if (TIFFScanlineSize(t) != 24) {
            fprintf(stderr, "FAIL %s 16BIT ss=%ld\n", p, (long)TIFFScanlineSize(t));
            TIFFClose(t);
            return 1;
        }
        uint8_t tmp16[24];
        if (TIFFReadScanline(t, tmp16, 0, 0) < 0) { TIFFClose(t); return 1; }
        TIFFClose(t);
        t = TIFFOpen(p, "r");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_SGILOGDATAFMT, SGILOGDATAFMT_8BIT);
        if (TIFFScanlineSize(t) != 12) { TIFFClose(t); return 1; }
        uint8_t tmp8[12];
        if (TIFFReadScanline(t, tmp8, 0, 0) < 0) { TIFFClose(t); return 1; }
        TIFFClose(t);
    }

    snprintf(p, sizeof(p), "%s/%s_sgilog_l.tif", dir, tag);
    {
        const float yv[4] = { 0.0f, 0.2f, 1.0f, 4.0f };
        TIFF *t = TIFFOpen(p, "r");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_SGILOGDATAFMT, SGILOGDATAFMT_FLOAT);
        float out[4] = {0};
        if (TIFFReadScanline(t, out, 0, 0) < 0) { TIFFClose(t); return 1; }
        for (int i = 0; i < 4; i++) {
            if (fabsf(out[i] - yv[i]) > 0.03f) {
                fprintf(stderr, "FAIL %s[%d] got=%.4f exp=%.4f\n", p, i, out[i], yv[i]);
                TIFFClose(t);
                return 1;
            }
        }
        TIFFClose(t);
        t = TIFFOpen(p, "r");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_SGILOGDATAFMT, SGILOGDATAFMT_8BIT);
        uint8_t out8[4] = {0};
        if (TIFFReadScanline(t, out8, 0, 0) < 0 || out8[0] != 0 || out8[2] < 250) {
            fprintf(stderr, "FAIL %s 8BIT out8=[%u,%u,%u,%u]\n", p, out8[0], out8[1], out8[2], out8[3]);
            TIFFClose(t);
            return 1;
        }
        TIFFClose(t);
    }
    return 0;
}

static int write_lzma_cases(const char *dir, const char *tag) {
    char p[512];
    snprintf(p, sizeof(p), "%s/%s_lzma_pred2.tif", dir, tag);
    {
        uint16_t buf[32 * 16];
        for (uint32_t i = 0; i < 32 * 16; i++) buf[i] = (uint16_t)((i * 521 + 17) & 0xffff);
        TIFF *t = TIFFOpen(p, "w");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_IMAGEWIDTH, 32);
        TIFFSetField(t, TIFFTAG_IMAGELENGTH, 16);
        TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 1);
        TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 16);
        TIFFSetField(t, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
        TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
        TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, 16);
        TIFFSetField(t, TIFFTAG_COMPRESSION, COMPRESSION_LZMA);
        TIFFSetField(t, TIFFTAG_LZMAPRESET, 3);
        TIFFSetField(t, TIFFTAG_PREDICTOR, PREDICTOR_HORIZONTAL);
        int err = (TIFFWriteEncodedStrip(t, 0, buf, sizeof(buf)) < 0);
        TIFFClose(t);
        if (err) return 1;
    }
    snprintf(p, sizeof(p), "%s/%s_lzma_f32.tif", dir, tag);
    {
        float buf[16 * 8];
        for (uint32_t i = 0; i < 16 * 8; i++) buf[i] = (float)i * 0.25f - 10.0f;
        TIFF *t = TIFFOpen(p, "w");
        if (!t) return 1;
        TIFFSetField(t, TIFFTAG_IMAGEWIDTH, 16);
        TIFFSetField(t, TIFFTAG_IMAGELENGTH, 8);
        TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 1);
        TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 32);
        TIFFSetField(t, TIFFTAG_SAMPLEFORMAT, SAMPLEFORMAT_IEEEFP);
        TIFFSetField(t, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
        TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
        TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, 8);
        TIFFSetField(t, TIFFTAG_COMPRESSION, COMPRESSION_LZMA);
        TIFFSetField(t, TIFFTAG_PREDICTOR, PREDICTOR_FLOATINGPOINT);
        int err = (TIFFWriteEncodedStrip(t, 0, buf, sizeof(buf)) < 0);
        TIFFClose(t);
        if (err) return 1;
    }
    return 0;
}

static int verify_lzma_cases(const char *dir, const char *tag) {
    char p[512];
    snprintf(p, sizeof(p), "%s/%s_lzma_pred2.tif", dir, tag);
    {
        uint16_t buf[32 * 16];
        TIFF *t = TIFFOpen(p, "r");
        if (!t) return 1;
        if (TIFFReadEncodedStrip(t, 0, buf, sizeof(buf)) < 0) { TIFFClose(t); return 1; }
        TIFFClose(t);
        for (uint32_t i = 0; i < 32 * 16; i++) {
            uint16_t exp = (uint16_t)((i * 521 + 17) & 0xffff);
            if (buf[i] != exp) { fprintf(stderr, "FAIL lzma_pred2 %s\n", p); return 1; }
        }
    }
    snprintf(p, sizeof(p), "%s/%s_lzma_f32.tif", dir, tag);
    {
        float buf[16 * 8];
        TIFF *t = TIFFOpen(p, "r");
        if (!t) return 1;
        if (TIFFReadEncodedStrip(t, 0, buf, sizeof(buf)) < 0) { TIFFClose(t); return 1; }
        TIFFClose(t);
        for (uint32_t i = 0; i < 16 * 8; i++) {
            float exp = (float)i * 0.25f - 10.0f;
            if (buf[i] != exp) { fprintf(stderr, "FAIL lzma_f32 %s\n", p); return 1; }
        }
    }
    return 0;
}

static int write_lerc_case(const char *path, uint16_t spp, uint16_t bps, uint16_t sf,
                           int add_comp, double max_z_error, int with_nan) {
    const uint32_t w = 24, h = 16;
    size_t npx = (size_t)w * h * spp;
    size_t elem = bps / 8;
    uint8_t *buf = malloc(npx * elem);
    if (!buf) return 1;
    for (size_t i = 0; i < npx; i++) {
        if (bps == 8) buf[i] = (uint8_t)((i * 31 + 7) % 256);
        else if (bps == 16 && sf == SAMPLEFORMAT_INT) ((int16_t *)buf)[i] = (int16_t)(((int)i * 19 - 3000));
        else if (bps == 16) ((uint16_t *)buf)[i] = (uint16_t)(i * 47 + 10);
        else if (bps == 32 && sf == SAMPLEFORMAT_INT) ((int32_t *)buf)[i] = (int32_t)i * 1023 - 50000;
        else if (bps == 32) ((float *)buf)[i] = (with_nan && (i % 17 == 3)) ? NAN : ((float)i * 0.125f - 5.0f);
        else ((double *)buf)[i] = (double)i * 0.0625 - 2.0;
    }
    TIFF *t = TIFFOpen(path, "w");
    if (!t) { free(buf); return 1; }
    TIFFSetField(t, TIFFTAG_IMAGEWIDTH, w);
    TIFFSetField(t, TIFFTAG_IMAGELENGTH, h);
    TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, spp);
    TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, bps);
    TIFFSetField(t, TIFFTAG_SAMPLEFORMAT, sf);
    TIFFSetField(t, TIFFTAG_PHOTOMETRIC, spp == 3 ? PHOTOMETRIC_RGB : PHOTOMETRIC_MINISBLACK);
    TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(t, TIFFTAG_ROWSPERSTRIP, h);
    TIFFSetField(t, TIFFTAG_COMPRESSION, COMPRESSION_LERC);
    TIFFSetField(t, TIFFTAG_LERC_ADD_COMPRESSION, add_comp);
    TIFFSetField(t, TIFFTAG_LERC_MAXZERROR, max_z_error);
    int err = (TIFFWriteEncodedStrip(t, 0, buf, (tmsize_t)(npx * elem)) < 0);
    TIFFClose(t);
    free(buf);
    return err;
}

static int verify_lerc_case(const char *path, uint16_t spp, uint16_t bps, uint16_t sf,
                            int exp_add_comp, double tol, int with_nan) {
    const uint32_t w = 24, h = 16;
    size_t npx = (size_t)w * h * spp;
    size_t elem = bps / 8;
    uint8_t *buf = malloc(npx * elem);
    if (!buf) return 1;

    TIFF *t = TIFFOpen(path, "r");
    if (!t) { free(buf); return 1; }
    uint16_t lp_count = 0;
    uint32_t *lp = NULL;
    int param_ok = 0;
    if (TIFFGetField(t, TIFFTAG_LERC_PARAMETERS, &lp_count, &lp) && lp_count == 2 &&
        lp[1] == (uint32_t)exp_add_comp) {
        param_ok = 1;
    }
    int rc = TIFFReadEncodedStrip(t, 0, buf, (tmsize_t)(npx * elem));
    TIFFClose(t);
    if (rc < 0 || !param_ok) {
        fprintf(stderr, "FAIL lerc read/params %s rc=%d param_ok=%d\n", path, rc, param_ok);
        free(buf);
        return 1;
    }
    int err = 0;
    for (size_t i = 0; i < npx; i++) {
        if (bps == 8 && buf[i] != (uint8_t)((i * 31 + 7) % 256)) { err = 1; break; }
        if (bps == 16 && sf == SAMPLEFORMAT_INT && ((int16_t *)buf)[i] != (int16_t)(((int)i * 19 - 3000))) { err = 1; break; }
        if (bps == 16 && sf == SAMPLEFORMAT_UINT && ((uint16_t *)buf)[i] != (uint16_t)(i * 47 + 10)) { err = 1; break; }
        if (bps == 32 && sf == SAMPLEFORMAT_INT && ((int32_t *)buf)[i] != ((int32_t)i * 1023 - 50000)) { err = 1; break; }
        if (bps == 32 && sf == SAMPLEFORMAT_IEEEFP) {
            float got = ((float *)buf)[i];
            if (with_nan && (i % 17 == 3)) {
                if (!isnan(got)) { err = 1; break; }
            } else {
                float exp = (float)i * 0.125f - 5.0f;
                if (isnan(got) || fabsf(got - exp) > (float)tol) { err = 1; break; }
            }
        }
        if (bps == 64 && fabs(((double *)buf)[i] - ((double)i * 0.0625 - 2.0)) > tol) { err = 1; break; }
    }
    if (err) fprintf(stderr, "FAIL lerc pixel mismatch %s\n", path);
    free(buf);
    return err;
}

static int write_all(const char *dir, const char *tag) {
    char p[512];
    int err = 0;
    int e;
    snprintf(p, sizeof(p), "%s/%s_rlew_fo1.tif", dir, tag);
    e = write_bilevel_file(p, COMPRESSION_CCITTRLEW, 128, 16, 16, FILLORDER_MSB2LSB, 0, 1);
    if (e) { fprintf(stderr, "write_all fail rlew_fo1\n"); err |= e; }
    snprintf(p, sizeof(p), "%s/%s_rlew_fo2.tif", dir, tag);
    e = write_bilevel_file(p, COMPRESSION_CCITTRLEW, 128, 16, 6, FILLORDER_LSB2MSB, 0, 2);
    if (e) { fprintf(stderr, "write_all fail rlew_fo2\n"); err |= e; }
    snprintf(p, sizeof(p), "%s/%s_fax3_2d.tif", dir, tag);
    e = write_bilevel_file(p, COMPRESSION_CCITTFAX3, 129, 24, 8, FILLORDER_MSB2LSB,
                           GROUP3OPT_2DENCODING | GROUP3OPT_FILLBITS, 3);
    if (e) { fprintf(stderr, "write_all fail fax3_2d\n"); err |= e; }
    snprintf(p, sizeof(p), "%s/%s_jbig_s.tif", dir, tag);
    e = write_bilevel_file(p, COMPRESSION_JBIG, 128, 48, 48, FILLORDER_MSB2LSB, 0, 4);
    if (e) { fprintf(stderr, "write_all fail jbig_s\n"); err |= e; }
    snprintf(p, sizeof(p), "%s/%s_jbig_lsb.tif", dir, tag);
    e = write_bilevel_file(p, COMPRESSION_JBIG, 131, 25, 25, FILLORDER_LSB2MSB, 0, 5);
    if (e) { fprintf(stderr, "write_all fail jbig_lsb\n"); err |= e; }
    if (strcmp(tag, "rust") == 0) {
        snprintf(p, sizeof(p), "%s/%s_next.tif", dir, tag);
        e = write_next_2bit(p);
        if (e) { fprintf(stderr, "write_all fail next\n"); err |= e; }
    }
    e = write_pixarlog_cases(dir, tag);
    if (e) { fprintf(stderr, "write_all fail pixarlog\n"); err |= e; }
    e = write_sgilog_cases(dir, tag);
    if (e) { fprintf(stderr, "write_all fail sgilog\n"); err |= e; }
    e = write_lzma_cases(dir, tag);
    if (e) { fprintf(stderr, "write_all fail lzma\n"); err |= e; }

    snprintf(p, sizeof(p), "%s/%s_lerc_u8.tif", dir, tag);
    e = write_lerc_case(p, 3, 8, SAMPLEFORMAT_UINT, LERC_ADD_COMPRESSION_NONE, 0.0, 0);
    if (e) { fprintf(stderr, "write_all fail lerc_u8\n"); err |= e; }
    snprintf(p, sizeof(p), "%s/%s_lerc_i16.tif", dir, tag);
    e = write_lerc_case(p, 1, 16, SAMPLEFORMAT_INT, LERC_ADD_COMPRESSION_DEFLATE, 0.0, 0);
    if (e) { fprintf(stderr, "write_all fail lerc_i16\n"); err |= e; }
    snprintf(p, sizeof(p), "%s/%s_lerc_u16.tif", dir, tag);
    e = write_lerc_case(p, 1, 16, SAMPLEFORMAT_UINT, LERC_ADD_COMPRESSION_ZSTD, 0.0, 0);
    if (e) { fprintf(stderr, "write_all fail lerc_u16\n"); err |= e; }
    snprintf(p, sizeof(p), "%s/%s_lerc_i32.tif", dir, tag);
    e = write_lerc_case(p, 1, 32, SAMPLEFORMAT_INT, LERC_ADD_COMPRESSION_NONE, 0.0, 0);
    if (e) { fprintf(stderr, "write_all fail lerc_i32\n"); err |= e; }
    snprintf(p, sizeof(p), "%s/%s_lerc_f64.tif", dir, tag);
    e = write_lerc_case(p, 1, 64, SAMPLEFORMAT_IEEEFP, LERC_ADD_COMPRESSION_NONE, 0.0, 0);
    if (e) { fprintf(stderr, "write_all fail lerc_f64\n"); err |= e; }
    snprintf(p, sizeof(p), "%s/%s_lerc_f32_nan.tif", dir, tag);
    e = write_lerc_case(p, 1, 32, SAMPLEFORMAT_IEEEFP, LERC_ADD_COMPRESSION_ZSTD, 0.05, 1);
    if (e) { fprintf(stderr, "write_all fail lerc_f32\n"); err |= e; }
    return err;
}

static int verify_all(const char *dir, const char *tag) {
    char p[512];
    int err = 0;
    snprintf(p, sizeof(p), "%s/%s_rlew_fo1.tif", dir, tag);
    err |= verify_bilevel_file(p, 128, 16, 1);
    snprintf(p, sizeof(p), "%s/%s_rlew_fo2.tif", dir, tag);
    err |= verify_bilevel_file(p, 128, 16, 2);
    snprintf(p, sizeof(p), "%s/%s_fax3_2d.tif", dir, tag);
    err |= verify_bilevel_file(p, 129, 24, 3);
    snprintf(p, sizeof(p), "%s/%s_jbig_s.tif", dir, tag);
    err |= verify_bilevel_file(p, 128, 48, 4);
    snprintf(p, sizeof(p), "%s/%s_jbig_lsb.tif", dir, tag);
    err |= verify_bilevel_file(p, 131, 25, 5);
    if (strcmp(tag, "rust") == 0) {
        snprintf(p, sizeof(p), "%s/%s_next.tif", dir, tag);
        err |= verify_next_2bit(p);
    }
    err |= verify_pixarlog_cases(dir, tag);
    err |= verify_sgilog_cases(dir, tag);
    err |= verify_lzma_cases(dir, tag);

    snprintf(p, sizeof(p), "%s/%s_lerc_u8.tif", dir, tag);
    err |= verify_lerc_case(p, 3, 8, SAMPLEFORMAT_UINT, LERC_ADD_COMPRESSION_NONE, 0.0, 0);
    snprintf(p, sizeof(p), "%s/%s_lerc_i16.tif", dir, tag);
    err |= verify_lerc_case(p, 1, 16, SAMPLEFORMAT_INT, LERC_ADD_COMPRESSION_DEFLATE, 0.0, 0);
    snprintf(p, sizeof(p), "%s/%s_lerc_u16.tif", dir, tag);
    err |= verify_lerc_case(p, 1, 16, SAMPLEFORMAT_UINT, LERC_ADD_COMPRESSION_ZSTD, 0.0, 0);
    snprintf(p, sizeof(p), "%s/%s_lerc_i32.tif", dir, tag);
    err |= verify_lerc_case(p, 1, 32, SAMPLEFORMAT_INT, LERC_ADD_COMPRESSION_NONE, 0.0, 0);
    snprintf(p, sizeof(p), "%s/%s_lerc_f64.tif", dir, tag);
    err |= verify_lerc_case(p, 1, 64, SAMPLEFORMAT_IEEEFP, LERC_ADD_COMPRESSION_NONE, 0.0, 0);
    snprintf(p, sizeof(p), "%s/%s_lerc_f32_nan.tif", dir, tag);
    err |= verify_lerc_case(p, 1, 32, SAMPLEFORMAT_IEEEFP, LERC_ADD_COMPRESSION_ZSTD, 0.055, 1);
    printf("VERIFY_%s:err=%d\n", tag, err);
    return err;
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr, "usage: %s <query|write|verify> <dir> [tag]\n", argv[0]);
        return 2;
    }
    const char *mode = argv[1];
    const char *dir = argv[2];
    const char *tag = argc >= 4 ? argv[3] : "sys";
    if (strcmp(mode, "query") == 0) {
        return check_configured_codecs(tag);
    }
    if (strcmp(mode, "write") == 0) {
        int err = write_all(dir, tag);
        printf("WRITE_%s:err=%d\n", tag, err);
        return err;
    }
    if (strcmp(mode, "verify") == 0) {
        return verify_all(dir, tag);
    }
    return 2;
}
