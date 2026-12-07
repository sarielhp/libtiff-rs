#include <assert.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "tiffio.h"

/* Silence expected error/warning noise during adversarial tests, counting them cleanly. */
static int g_err_cnt = 0;
static int g_warn_cnt = 0;
static void quiet_err(const char *m, const char *f, va_list a) {
    (void)m; (void)f; (void)a; g_err_cnt++;
}
static void quiet_warn(const char *m, const char *f, va_list a) {
    (void)m; (void)f; (void)a; g_warn_cnt++;
}

typedef struct {
    const uint8_t *data;
    size_t len;
    size_t pos;
    int fail_read;
} MemRead;

static tmsize_t mread(thandle_t h, void *buf, tmsize_t sz) {
    MemRead *m = (MemRead *)h;
    if (m->fail_read && m->pos >= 8) return -1;
    if (sz <= 0 || m->pos >= m->len) return 0;
    size_t avail = m->len - m->pos;
    size_t n = (size_t)sz < avail ? (size_t)sz : avail;
    memcpy(buf, m->data + m->pos, n);
    m->pos += n;
    return (tmsize_t)n;
}
static tmsize_t mwrite(thandle_t h, void *buf, tmsize_t sz) {
    (void)h; (void)buf; (void)sz; return -1;
}
static toff_t mseek(thandle_t h, toff_t off, int whence) {
    MemRead *m = (MemRead *)h;
    int64_t next = 0;
    if (whence == SEEK_SET) next = (int64_t)off;
    else if (whence == SEEK_CUR) next = (int64_t)m->pos + (int64_t)off;
    else if (whence == SEEK_END) next = (int64_t)m->len + (int64_t)off;
    else return (toff_t)-1;
    if (next < 0) return (toff_t)-1;
    m->pos = (size_t)next;
    return (toff_t)m->pos;
}
static int mclose(thandle_t h) { (void)h; return 0; }
static toff_t msize(thandle_t h) { return (toff_t)((MemRead *)h)->len; }

static void put16(uint8_t *p, uint16_t v) { p[0] = v & 0xff; p[1] = (v >> 8) & 0xff; }
static void put32(uint8_t *p, uint32_t v) {
    p[0] = v & 0xff; p[1] = (v >> 8) & 0xff; p[2] = (v >> 16) & 0xff; p[3] = (v >> 24) & 0xff;
}

static size_t build_raw_ifd_tiff(uint8_t *out, uint16_t extra_tag, uint16_t extra_ty,
                                 uint32_t extra_cnt, uint32_t extra_val_off,
                                 const uint8_t *extra_payload, size_t extra_plen,
                                 const uint8_t *strip_data, size_t strip_len,
                                 uint32_t w, uint32_t h, uint16_t spp, uint16_t bps,
                                 uint16_t comp, uint16_t photo, uint32_t fake_bc) {
    /* Little-endian ClassicTIFF at fixed layout */
    memset(out, 0, 1024);
    out[0] = 'I'; out[1] = 'I'; put16(out + 2, 42);
    size_t pos = 8;
    size_t strip_off = pos;
    if (strip_len > 0) memcpy(out + pos, strip_data, strip_len);
    pos += (strip_len + 3) & ~3u;
    size_t ext_off = pos;
    if (extra_plen > 0) memcpy(out + pos, extra_payload, extra_plen);
    pos += (extra_plen + 3) & ~3u;
    uint32_t ifd_off = (uint32_t)pos;
    put32(out + 4, ifd_off);
    int n = extra_tag ? 10 : 9;
    put16(out + pos, (uint16_t)n); pos += 2;
    struct { uint16_t t, ty; uint32_t c, v; } ents[10] = {
        {256, 4, 1, w}, {257, 4, 1, h}, {258, 3, 1, bps}, {259, 3, 1, comp},
        {262, 3, 1, photo}, {273, 4, 1, (uint32_t)strip_off}, {277, 3, 1, spp},
        {278, 4, 1, h}, {279, 4, 1, fake_bc ? fake_bc : (uint32_t)strip_len},
        {extra_tag, extra_ty, extra_cnt, extra_plen > 4 ? (uint32_t)ext_off : extra_val_off},
    };
    /* Keep sorted by tag id: put extra_tag in right order via insertion sort */
    for (int i = 1; i < n; i++) {
        for (int j = i; j > 0 && ents[j].t < ents[j - 1].t; j--) {
            typeof(ents[0]) tmp = ents[j]; ents[j] = ents[j - 1]; ents[j - 1] = tmp;
        }
    }
    for (int i = 0; i < n; i++) {
        put16(out + pos, ents[i].t); put16(out + pos + 2, ents[i].ty);
        put32(out + pos + 4, ents[i].c); put32(out + pos + 8, ents[i].v);
        pos += 12;
    }
    put32(out + pos, 0);
    return pos + 4;
}

static void mr_854_read_error(void) {
    uint8_t buf[1024];
    uint8_t px[4] = {1, 2, 3, 4};
    size_t len = build_raw_ifd_tiff(buf, 0, 0, 0, 0, NULL, 0, px, 4, 2, 2, 1, 8, 1, 1, 0);
    MemRead mr = {buf, len, 0, 1};
    TIFF *t = TIFFClientOpen("err", "r", &mr, mread, mwrite, mseek, mclose, msize, NULL, NULL);
    printf("MR854_OPEN=%d\n", t != NULL ? 1 : 0);
    if (t) TIFFClose(t);
}

static void mr_647_zero_count_tag(void) {
    uint8_t buf[1024];
    uint8_t px[4] = {10, 20, 30, 40};
    size_t len = build_raw_ifd_tiff(buf, 0x80a6, 3 /* SHORT */, 0, 0, NULL, 0, px, 4, 2, 2, 1, 8, 1, 1, 0);
    MemRead mr = {buf, len, 0, 0};
    TIFF *t = TIFFClientOpen("zcnt", "r", &mr, mread, mwrite, mseek, mclose, msize, NULL, NULL);
    int ok = 0;
    if (t) {
        uint8_t out[4] = {0};
        ok = (TIFFReadEncodedStrip(t, 0, out, 4) == 4 && out[3] == 40);
        TIFFClose(t);
    }
    printf("MR647_ZERO_CNT_OK=%d\n", ok);
}

static void mr_579_unterminated_ascii(void) {
    uint8_t buf[1024];
    uint8_t px[4] = {1, 2, 3, 4};
    const uint8_t desc[5] = {'A', 'B', 'C', 'D', 'E'}; /* NO NUL terminator! */
    size_t len = build_raw_ifd_tiff(buf, 270 /* ImageDescription */, 2 /* ASCII */,
                                    5, 0, desc, 5, px, 4, 2, 2, 1, 8, 1, 1, 0);
    MemRead mr = {buf, len, 0, 0};
    TIFF *t = TIFFClientOpen("no_nul", "r", &mr, mread, mwrite, mseek, mclose, msize, NULL, NULL);
    int eq = 0;
    const char *got = "";
    if (t) {
        if (TIFFGetField(t, TIFFTAG_IMAGEDESCRIPTION, &got) == 1 && got) {
            eq = (strcmp(got, "ABCDE") == 0);
        }
        TIFFClose(t);
    }
    printf("MR579_UNTERM_ASCII_OK=%d\n", eq);
}

static void mr_gdal13465_bad_persample_count(void) {
    uint8_t buf[1024];
    uint8_t px[12] = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12};
    /* SampleFormat has count=2 on a SamplesPerPixel=3 image */
    uint8_t sf[4] = {1, 0, 1, 0};
    size_t len = build_raw_ifd_tiff(buf, 339 /* SampleFormat */, 3, 2, 0x00010001u,
                                    sf, 0, px, 12, 2, 2, 3, 8, 1, 2, 0);
    MemRead mr = {buf, len, 0, 0};
    TIFF *t = TIFFClientOpen("sf2", "r", &mr, mread, mwrite, mseek, mclose, msize, NULL, NULL);
    int ok = 0;
    if (t) {
        uint32_t rgba[4] = {0};
        ok = TIFFReadRGBAImage(t, 2, 2, rgba, 1);
        TIFFClose(t);
    }
    printf("GDAL13465_PERSAMPLE2_OK=%d\n", ok);
}

static void mr_831_excessive_bytecount(void) {
    uint8_t buf[1024];
    uint8_t px[4] = {1, 2, 3, 4};
    size_t len = build_raw_ifd_tiff(buf, 0, 0, 0, 0, NULL, 0, px, 4, 2, 2, 1, 8, 1, 1, 0x70000000u);
    MemRead mr = {buf, len, 0, 0};
    TIFF *t = TIFFClientOpen("bigbc", "r", &mr, mread, mwrite, mseek, mclose, msize, NULL, NULL);
    int read_rc = -99;
    if (t) {
        uint8_t out[4] = {0};
        read_rc = (int)TIFFReadEncodedStrip(t, 0, out, 4);
        TIFFClose(t);
    }
    printf("MR831_EXCESS_BC_REJECTED=%d\n", read_rc < 0 ? 1 : 0);
}

static void mr_532_merge_ignore_nullname(void) {
    uint8_t buf[1024];
    uint8_t px[4] = {1, 2, 3, 4};
    size_t len = build_raw_ifd_tiff(buf, 0, 0, 0, 0, NULL, 0, px, 4, 2, 2, 1, 8, 1, 1, 0);
    MemRead mr = {buf, len, 0, 0};
    TIFF *t = TIFFClientOpen("merge", "r", &mr, mread, mwrite, mseek, mclose, msize, NULL, NULL);
    assert(t != NULL);
    TIFFFieldInfo fi[2] = {
        {65301, 0, 0, TIFF_ANY, 0 /* FIELD_IGNORE */, 0, 0, NULL},
        {65302, 1, 1, TIFF_LONG, FIELD_CUSTOM, 1, 0, NULL},
    };
    int rc = TIFFMergeFieldInfo(t, fi, 2);
    const TIFFField *f = TIFFFieldWithTag(t, 65302);
    printf("MR532_MERGE_IGNORE_RC=%d HAS_F=%d\n", rc, f != NULL ? 1 : 0);
    TIFFClose(t);
}

static void mr_628_777_805_618_zero_and_ycbcr_sizes(const char *dir) {
    char p[512];
    snprintf(p, sizeof(p), "%s/ycbcr_s1.tif", dir);
    TIFF *w = TIFFOpen(p, "w");
    assert(w != NULL);
    TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 8);
    TIFFSetField(w, TIFFTAG_IMAGELENGTH, 8);
    TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_YCBCR);
    TIFFSetField(w, TIFFTAG_YCBCRSUBSAMPLING, 2, 2);
    uint8_t row[8] = {0};
    for (int y = 0; y < 8; y++) TIFFWriteScanline(w, row, (uint32_t)y, 0);
    TIFFClose(w);

    TIFF *r = TIFFOpen(p, "rO");
    uint64_t ss = 0;
    int sd = 0;
    if (r) {
        /* #805: YCbCr + spp=1 strip/tile size query should fail / return 0 instead of FPE */
        ss = TIFFStripSize64(r);
        /* #628: RowsPerStrip = 0 -> TIFFComputeStrip shouldn't crash/FPE */
        TIFFSetField(r, TIFFTAG_ROWSPERSTRIP, 0);
        uint32_t cs = TIFFComputeStrip(r, 0, 0);
        (void)cs;
        /* #618: invalid dir switch leaves handle usable cleanly */
        sd = TIFFSetDirectory(r, 10);
        TIFFClose(r);
    }
    printf("MR805_OPEN=%d SS=%d MR628_NO_FPE=1 MR618_SD=%d\n", r != NULL ? 1 : 0, ss == 0 ? 0 : 1, sd);
}

static void mr_8038_581_webp_and_pixar_789(const char *dir) {
    char p[512];
    /* GDAL #8038: Lossless WebP with alpha=0 preserving exact RGB */
    snprintf(p, sizeof(p), "%s/webp_exact.tif", dir);
    TIFF *w = TIFFOpen(p, "w");
    assert(w != NULL);
    TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 4);
    TIFFSetField(w, TIFFTAG_IMAGELENGTH, 4);
    TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 4);
    TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    uint16_t ex = EXTRASAMPLE_UNASSALPHA;
    TIFFSetField(w, TIFFTAG_EXTRASAMPLES, 1, &ex);
    TIFFSetField(w, TIFFTAG_COMPRESSION, COMPRESSION_WEBP);
    TIFFSetField(w, TIFFTAG_WEBP_LOSSLESS, 1);
    uint8_t px[16 * 4];
    for (int i = 0; i < 16; i++) {
        px[i * 4 + 0] = (uint8_t)(10 + i * 7);
        px[i * 4 + 1] = (uint8_t)(200 - i * 9);
        px[i * 4 + 2] = (uint8_t)(55 + i * 3);
        px[i * 4 + 3] = 0; /* Alpha = 0 */
    }
    assert(TIFFWriteEncodedStrip(w, 0, px, sizeof(px)) > 0);
    TIFFClose(w);
    TIFF *r = TIFFOpen(p, "r");
    assert(r != NULL);
    uint8_t got[16 * 4] = {0};
    assert(TIFFReadEncodedStrip(r, 0, got, sizeof(got)) == (tmsize_t)sizeof(got));
    TIFFClose(r);
    printf("GDAL8038_WEBP_EXACT=%d\n", memcmp(px, got, sizeof(px)) == 0 ? 1 : 0);

    /* #789 & #824: PixarLog spp=1 and spp=2 + TIFFReadRGBAImage */
    for (int spp = 1; spp <= 2; spp++) {
        snprintf(p, sizeof(p), "%s/pixar_spp%d.tif", dir, spp);
        TIFF *pw = TIFFOpen(p, "w");
        assert(pw != NULL);
        TIFFSetField(pw, TIFFTAG_IMAGEWIDTH, 8);
        TIFFSetField(pw, TIFFTAG_IMAGELENGTH, 4);
        TIFFSetField(pw, TIFFTAG_BITSPERSAMPLE, 8);
        TIFFSetField(pw, TIFFTAG_SAMPLESPERPIXEL, spp);
        TIFFSetField(pw, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
        TIFFSetField(pw, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
        TIFFSetField(pw, TIFFTAG_COMPRESSION, COMPRESSION_PIXARLOG);
        TIFFSetField(pw, TIFFTAG_PREDICTOR, PREDICTOR_HORIZONTAL);
        if (spp == 2) {
            uint16_t ex1 = EXTRASAMPLE_UNASSALPHA;
            TIFFSetField(pw, TIFFTAG_EXTRASAMPLES, 1, &ex1);
        }
        uint8_t *buf = (uint8_t *)calloc(32, (size_t)spp);
        for (int i = 0; i < 32 * spp; i++) buf[i] = (uint8_t)((i * 19 + 3) & 0xff);
        assert(TIFFWriteEncodedStrip(pw, 0, buf, 32 * spp) > 0);
        TIFFClose(pw);

        TIFF *pr = TIFFOpen(p, "r");
        assert(pr != NULL);
        uint8_t *out = (uint8_t *)calloc(32, (size_t)spp);
        tmsize_t n = TIFFReadEncodedStrip(pr, 0, out, 32 * spp);
        uint32_t rgba[32] = {0};
        int rok = TIFFReadRGBAImage(pr, 8, 4, rgba, 1);
        TIFFClose(pr);
        int ok = (n == 32 * spp && memcmp(buf, out, 32 * spp) == 0 && rok == 1);
        printf("MR789_824_PIXAR_SPP%d_OK=%d\n", spp, ok);
        free(buf); free(out);
    }
}

static void mr_5_predict_non_mutating_and_be_f32(const char *dir) {
    char p[512];
    /* Non-native endianness Float32 Predictor=3 (BE on x86_64) */
    snprintf(p, sizeof(p), "%s/pred3_be.tif", dir);
    TIFF *w = TIFFOpen(p, "wb");
    assert(w != NULL);
    TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 4);
    TIFFSetField(w, TIFFTAG_IMAGELENGTH, 2);
    TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 32);
    TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(w, TIFFTAG_SAMPLEFORMAT, SAMPLEFORMAT_IEEEFP);
    TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(w, TIFFTAG_COMPRESSION, COMPRESSION_LZW);
    TIFFSetField(w, TIFFTAG_PREDICTOR, PREDICTOR_FLOATINGPOINT);
    float src[12] = {1.5f, -2.25f, 3.75f, 0.125f, 10.5f, -100.0f,
                     4.0f, 5.0f, 6.0f, 7.5f, -0.5f, 99.25f};
    float orig[12];
    memcpy(orig, src, sizeof(src));
    for (uint32_t y = 0; y < 2; y++) {
        assert(TIFFWriteScanline(w, src, y, 0) == 1);
        assert(memcmp(src, orig, sizeof(src)) == 0); /* #5: input NOT mutated! */
    }
    TIFFClose(w);
    TIFF *r = TIFFOpen(p, "r");
    assert(r != NULL);
    float got[12] = {0};
    for (uint32_t y = 0; y < 2; y++) {
        assert(TIFFReadScanline(r, got, y, 0) == 1);
        assert(memcmp(got, orig, sizeof(orig)) == 0);
    }
    TIFFClose(r);
    printf("MR_BE_PRED3_NONMUT_OK=1\n");
}

static void mr_54_fax3_no_eol_and_rgba_753_792_704(const char *dir) {
    /* #753: 1x1 YCbCr [2, 2] subsampled */
    uint8_t buf[1024];
    uint8_t ycb[6] = {128, 128, 128, 128, 128, 128};
    size_t len = build_raw_ifd_tiff(buf, 530 /* YCbCrSubSampling */, 3, 2, 0x00020002u,
                                    NULL, 0, ycb, 6, 1, 1, 3, 8, 1, 6, 0);
    MemRead mr = {buf, len, 0, 0};
    TIFF *t = TIFFClientOpen("y1x1", "r", &mr, mread, mwrite, mseek, mclose, msize, NULL, NULL);
    int y1_done = 0;
    if (t) {
        uint32_t px[4] = {0};
        (void)TIFFReadRGBAImage(t, 1, 1, px, 0);
        y1_done = 1;
        TIFFClose(t);
    }
    printf("MR753_SMALL_YCBCR_SAFE=%d\n", y1_done);

    /* #792 & #704: 16-bit BW + cropped TIFFRGBAImageGet raster */
    char p[512];
    snprintf(p, sizeof(p), "%s/bw16_crop.tif", dir);
    TIFF *w = TIFFOpen(p, "w");
    assert(w != NULL);
    TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 8);
    TIFFSetField(w, TIFFTAG_IMAGELENGTH, 8);
    TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 16);
    TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    uint16_t row16[8];
    for (int y = 0; y < 8; y++) {
        for (int x = 0; x < 8; x++) row16[x] = (uint16_t)((y * 8 + x) * 1024);
        assert(TIFFWriteScanline(w, row16, (uint32_t)y, 0) == 1);
    }
    TIFFClose(w);
    TIFF *r = TIFFOpen(p, "r");
    assert(r != NULL);
    uint32_t crop[5 * 4] = {0};
    int ok704 = TIFFReadRGBAImageOriented(r, 5, 4, crop, ORIENTATION_TOPLEFT, 1);
    TIFFClose(r);
    printf("MR792_704_CROP16=%d HASH=%08x\n", ok704, crop[0] ^ crop[19]);

    /* #54: Fax3 stream WITHOUT leading EOL (16 white pixels = 0x35 << 2 = 0xd4? wait: 16 white = 101010 (6b), all-white 16 = "101010" = 0xa8) */
    uint8_t faxbuf[1024];
    uint8_t no_eol[2] = {0xa8, 0x00}; /* 16 white pixels MH codeword, NO EOL! */
    size_t flen = build_raw_ifd_tiff(faxbuf, 292 /* Group3Options */, 4, 1, 0,
                                     NULL, 0, no_eol, 2, 16, 1, 1, 1, 3, 0, 0);
    MemRead fmr = {faxbuf, flen, 0, 0};
    TIFF *ft = TIFFClientOpen("fax54", "r", &fmr, mread, mwrite, mseek, mclose, msize, NULL, NULL);
    int f54 = 0;
    if (ft) {
        uint8_t out[2] = {0xff, 0xff};
        tmsize_t n = TIFFReadEncodedStrip(ft, 0, out, 2);
        f54 = (n == 2 && out[0] == 0x00 && out[1] == 0x00) ? 1 : 0;
        TIFFClose(ft);
    }
    printf("MR54_FAX3_NO_EOL_OK=%d\n", f54);
}

static void mr_698_lzw_after_eoi_and_alloc(const char *dir) {
    /* LERC NaN multi-band or LZW premature EOI */
    uint8_t lzwbuf[1024];
    /* Valid LZW stream for 2 pixels then EOI (257) inside a 16-byte strip: CLEAR=256 (9b: 100000000), EOI=257 (9b: 100000001) */
    uint8_t early_eoi[4] = {0x80, 0x40, 0x40, 0x00};
    size_t llen = build_raw_ifd_tiff(lzwbuf, 0, 0, 0, 0, NULL, 0, early_eoi, 4, 8, 2, 1, 8, 5, 1, 0);
    MemRead lmr = {lzwbuf, llen, 0, 0};
    TIFF *lt = TIFFClientOpen("lzw698", "r", &lmr, mread, mwrite, mseek, mclose, msize, NULL, NULL);
    int safe698 = 0;
    if (lt) {
        uint8_t out[16] = {0};
        (void)TIFFReadEncodedStrip(lt, 0, out, 16);
        safe698 = 1;
        TIFFClose(lt);
    }
    printf("MR698_LZW_EARLY_EOI_SAFE=%d\n", safe698);

    /* OpenOptionsSetMaxCumulatedMemAlloc test (v4.7.0) */
    char p[512];
    snprintf(p, sizeof(p), "%s/cumul.tif", dir);
    TIFFOpenOptions *opts = TIFFOpenOptionsAlloc();
    assert(opts != NULL);
    TIFFOpenOptionsSetMaxSingleMemAlloc(opts, 4096);
    TIFFOpenOptionsSetMaxCumulatedMemAlloc(opts, 4096);
    TIFF *t = TIFFOpenExt(p, "w", opts);
    TIFFOpenOptionsFree(opts);
    printf("CUMUL_ALLOC_OPEN=%d\n", t != NULL ? 1 : 0);
    if (t) TIFFClose(t);
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    TIFFSetErrorHandler(quiet_err);
    TIFFSetWarningHandler(quiet_warn);
    mr_854_read_error();
    mr_647_zero_count_tag();
    mr_579_unterminated_ascii();
    mr_gdal13465_bad_persample_count();
    mr_831_excessive_bytecount();
    mr_532_merge_ignore_nullname();
    mr_628_777_805_618_zero_and_ycbcr_sizes(argv[1]);
    mr_8038_581_webp_and_pixar_789(argv[1]);
    mr_5_predict_non_mutating_and_be_f32(argv[1]);
    mr_54_fax3_no_eol_and_rgba_753_792_704(argv[1]);
    mr_698_lzw_after_eoi_and_alloc(argv[1]);
    return 0;
}
