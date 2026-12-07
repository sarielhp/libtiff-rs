#include <assert.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "tiffio.h"

static void qerr(const char *m, const char *f, va_list a) { (void)m; (void)f; (void)a; }
static void qwarn(const char *m, const char *f, va_list a) { (void)m; (void)f; (void)a; }

static void test_mr_be_bigtiff(const char *dir) {
    char p[512];
    snprintf(p, sizeof(p), "%s/be_big.tif", dir);
    TIFF *w = TIFFOpen(p, "w8b");
    assert(w != NULL);
    int is_big_w = TIFFIsBigTIFF(w);
    int is_sw_w = TIFFIsByteSwapped(w);
    TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 4);
    TIFFSetField(w, TIFFTAG_IMAGELENGTH, 2);
    TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 16);
    TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    const uint16_t src_row[4] = {1000, 2000, 3000, 4000};
    uint16_t wbuf0[4], wbuf1[4];
    memcpy(wbuf0, src_row, sizeof(src_row));
    memcpy(wbuf1, src_row, sizeof(src_row));
    assert(TIFFWriteScanline(w, wbuf0, 0, 0) == 1);
    assert(TIFFWriteScanline(w, wbuf1, 1, 0) == 1);
    TIFFClose(w);

    TIFF *r = TIFFOpen(p, "r");
    assert(r != NULL);
    int is_big_r = TIFFIsBigTIFF(r);
    int is_sw_r = TIFFIsByteSwapped(r);
    uint16_t got[4] = {0};
    int rrc = TIFFReadScanline(r, got, 1, 0);
    TIFFClose(r);
    printf("MR_BE_BIGTIFF w=(%d,%d) r=(%d,%d) rrc=%d got3=%u\n",
           is_big_w, is_sw_w, is_big_r, is_sw_r, rrc, got[3]);
}

static void test_mr_622_rgba_oob_and_crop(const char *dir) {
    char p[512];
    snprintf(p, sizeof(p), "%s/rgba_tiled.tif", dir);
    TIFF *w = TIFFOpen(p, "w");
    assert(w != NULL);
    TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 16);
    TIFFSetField(w, TIFFTAG_IMAGELENGTH, 16);
    TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(w, TIFFTAG_TILEWIDTH, 16);
    TIFFSetField(w, TIFFTAG_TILELENGTH, 16);
    uint8_t px[16 * 16 * 3];
    for (int i = 0; i < 16 * 16; i++) {
        px[i * 3 + 0] = (uint8_t)(i & 0xff);
        px[i * 3 + 1] = (uint8_t)((i * 3) & 0xff);
        px[i * 3 + 2] = (uint8_t)((i ^ 0x5a) & 0xff);
    }
    assert(TIFFWriteEncodedTile(w, 0, px, sizeof(px)) > 0);
    TIFFClose(w);

    TIFF *r = TIFFOpen(p, "r");
    assert(r != NULL);
    uint32_t tile[16 * 16] = {0};
    /* #622 / CVE-2023-52356: OOB row/col MUST fail cleanly (=0) without OOB */
    int oob1 = TIFFReadRGBATile(r, 32, 0, tile);
    int oob2 = TIFFReadRGBATile(r, 0, 32, tile);
    int inb = TIFFReadRGBATile(r, 0, 0, tile);
    /* #798 / #792: Cropped subwindow with ORIENTATION_TOPLEFT */
    TIFFRGBAImage img;
    char emsg[1024] = {0};
    int beg = TIFFRGBAImageBegin(&img, r, 1, emsg);
    uint32_t sub[7 * 5] = {0};
    int sub_ok = 0;
    if (beg) {
        img.col_offset = 3;
        img.row_offset = 2;
        img.req_orientation = ORIENTATION_TOPLEFT;
        sub_ok = TIFFRGBAImageGet(&img, sub, 7, 5);
        TIFFRGBAImageEnd(&img);
    }
    TIFFClose(r);
    printf("MR622_OOB=(%d,%d,%d) SUB=(%d,%08x)\n", oob1, oob2, inb, sub_ok, sub[0] ^ sub[34]);
}

static void test_mr_375_zero_init_on_err_and_749_empty(const char *dir) {
    char p[512];
    /* #749: opening "w" and closing without writing dimensions or strips */
    snprintf(p, sizeof(p), "%s/empty_749.tif", dir);
    TIFF *ew = TIFFOpen(p, "w");
    assert(ew != NULL);
    int wd_rc = TIFFWriteDirectory(ew);
    TIFFClose(ew);

    /* #375: Truncated compressed strip should fail and NOT panic; buffer check */
    snprintf(p, sizeof(p), "%s/corrupt_deflate.tif", dir);
    TIFF *cw = TIFFOpen(p, "w");
    assert(cw != NULL);
    TIFFSetField(cw, TIFFTAG_IMAGEWIDTH, 8);
    TIFFSetField(cw, TIFFTAG_IMAGELENGTH, 4);
    TIFFSetField(cw, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(cw, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(cw, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    TIFFSetField(cw, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(cw, TIFFTAG_COMPRESSION, COMPRESSION_ADOBE_DEFLATE);
    uint8_t bad[4] = {0xde, 0xad, 0xbe, 0xef};
    TIFFWriteRawStrip(cw, 0, bad, 4);
    TIFFClose(cw);

    TIFF *cr = TIFFOpen(p, "r");
    assert(cr != NULL);
    uint8_t out[32];
    memset(out, 0xaa, sizeof(out));
    tmsize_t rrc = TIFFReadEncodedStrip(cr, 0, out, sizeof(out));
    TIFFClose(cr);
    printf("MR749_WDRC=%d MR375_FAIL=%d\n", wd_rc, rrc < 0 ? 1 : 0);
}

static void test_mr_581_webp_mismatch_and_lerc_nan(const char *dir) {
    char p[512];
    /* #581/#582: Write 8x8 RGB WebP raw strip into a 16x16 RGBA TIFF header */
    snprintf(p, sizeof(p), "%s/webp_src.tif", dir);
    TIFF *sw = TIFFOpen(p, "w");
    assert(sw != NULL);
    TIFFSetField(sw, TIFFTAG_IMAGEWIDTH, 8);
    TIFFSetField(sw, TIFFTAG_IMAGELENGTH, 8);
    TIFFSetField(sw, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(sw, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(sw, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(sw, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(sw, TIFFTAG_COMPRESSION, COMPRESSION_WEBP);
    uint8_t rgb8[8 * 8 * 3];
    memset(rgb8, 0x42, sizeof(rgb8));
    assert(TIFFWriteEncodedStrip(sw, 0, rgb8, sizeof(rgb8)) > 0);
    TIFFClose(sw);

    TIFF *sr = TIFFOpen(p, "r");
    assert(sr != NULL);
    uint64_t rsz = (uint64_t)TIFFRawStripSize(sr, 0);
    uint8_t *wblob = (uint8_t *)malloc((size_t)rsz);
    tmsize_t got_raw = TIFFReadRawStrip(sr, 0, wblob, (tmsize_t)rsz);
    assert(got_raw > 0);
    TIFFClose(sr);

    snprintf(p, sizeof(p), "%s/webp_mismatch.tif", dir);
    TIFF *mw = TIFFOpen(p, "w");
    assert(mw != NULL);
    TIFFSetField(mw, TIFFTAG_IMAGEWIDTH, 16);
    TIFFSetField(mw, TIFFTAG_IMAGELENGTH, 16);
    TIFFSetField(mw, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(mw, TIFFTAG_SAMPLESPERPIXEL, 4);
    TIFFSetField(mw, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(mw, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    uint16_t ex = EXTRASAMPLE_UNASSALPHA;
    TIFFSetField(mw, TIFFTAG_EXTRASAMPLES, 1, &ex);
    TIFFSetField(mw, TIFFTAG_COMPRESSION, COMPRESSION_WEBP);
    TIFFWriteRawStrip(mw, 0, wblob, got_raw);
    TIFFClose(mw);
    free(wblob);

    TIFF *mr = TIFFOpen(p, "r");
    assert(mr != NULL);
    uint8_t big_out[16 * 16 * 4] = {0};
    tmsize_t mrc = TIFFReadEncodedStrip(mr, 0, big_out, sizeof(big_out));
    TIFFClose(mr);
    printf("MR581_WEBP_MISMATCH_REJECT=%d\n", mrc < 0 ? 1 : 0);

    /* v4.7.0 LERC multi-band contig with NaN float32 values */
    snprintf(p, sizeof(p), "%s/lerc_nan.tif", dir);
    TIFF *lw = TIFFOpen(p, "w");
    assert(lw != NULL);
    TIFFSetField(lw, TIFFTAG_IMAGEWIDTH, 4);
    TIFFSetField(lw, TIFFTAG_IMAGELENGTH, 2);
    TIFFSetField(lw, TIFFTAG_BITSPERSAMPLE, 32);
    TIFFSetField(lw, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(lw, TIFFTAG_SAMPLEFORMAT, SAMPLEFORMAT_IEEEFP);
    TIFFSetField(lw, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(lw, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(lw, TIFFTAG_COMPRESSION, COMPRESSION_LERC);
    float lpx[4 * 2 * 3];
    for (int i = 0; i < 24; i++) {
        lpx[i] = (i % 5 == 0) ? NAN : (float)i * 0.5f;
    }
    int lw_ok = TIFFWriteEncodedStrip(lw, 0, lpx, sizeof(lpx)) > 0;
    TIFFClose(lw);

    TIFF *lr = TIFFOpen(p, "r");
    int lr_ok = 0;
    if (lr) {
        float lout[24] = {0};
        tmsize_t ln = TIFFReadEncodedStrip(lr, 0, lout, sizeof(lout));
        if (ln == (tmsize_t)sizeof(lout)) {
            int match = 1;
            for (int i = 0; i < 24; i++) {
                if (isnan(lpx[i])) {
                    if (!isnan(lout[i])) match = 0;
                } else if (fabsf(lpx[i] - lout[i]) > 1e-4f) {
                    match = 0;
                }
            }
            lr_ok = match;
        }
        TIFFClose(lr);
    }
    printf("LERC_MULTIBAND_NAN=%d,%d\n", lw_ok, lr_ok);
}

static void test_mr_logluv_and_computestrip_overflow(const char *dir) {
    /* #644: TIFFXYZToRGB extreme CIE XYZ values */
    TIFFCIELabToRGB *cielab = (TIFFCIELabToRGB *)_TIFFmalloc(sizeof(TIFFCIELabToRGB));
    TIFFDisplay disp = {
        {{3.2410f, -1.5374f, -0.4986f},
         {-0.9692f, 1.8760f, 0.0416f},
         {0.0556f, -0.2040f, 1.0570f}},
        100.0f, 100.0f, 100.0f,
        255u, 255u, 255u,
        1.0f, 1.0f, 1.0f,
        2.2f, 2.2f, 2.2f,
    };
    float rw[3] = {0.95047f, 1.00000f, 1.08883f};
    TIFFCIELabToRGBInit(cielab, &disp, rw);
    uint32_t r0 = 0, g0 = 0, b0 = 0;
    TIFFXYZToRGB(cielab, 1e12f, 1e12f, -1e12f, &r0, &g0, &b0);
    _TIFFfree(cielab);

    /* ComputeStrip/ComputeTile u32 overflow check */
    char p[512];
    snprintf(p, sizeof(p), "%s/huge_dim_geom.tif", dir);
    TIFF *t = TIFFOpen(p, "w");
    assert(t != NULL);
    TIFFSetField(t, TIFFTAG_IMAGEWIDTH, 0x100000u);
    TIFFSetField(t, TIFFTAG_IMAGELENGTH, 0x100000u);
    TIFFSetField(t, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(t, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(t, TIFFTAG_PLANARCONFIG, PLANARCONFIG_SEPARATE);
    TIFFSetField(t, TIFFTAG_TILEWIDTH, 16);
    TIFFSetField(t, TIFFTAG_TILELENGTH, 16);
    uint32_t ct = TIFFComputeTile(t, 0, 0, 0, 1);
    uint32_t nt = TIFFNumberOfTiles(t);
    TIFFClose(t);
    printf("MR644_XYZ=(%u,%u,%u) HUGE_TILE=(%u,%u)\n", r0, g0, b0, ct, nt);
}

static void test_mr_jpeg_small_sof(const char *dir) {
    /* #826 / #892: JPEG stream whose SOF is 8x8 inside a 16x16 JPEG-in-TIFF strip */
    char p[512];
    snprintf(p, sizeof(p), "%s/j_8x8.tif", dir);
    TIFF *sw = TIFFOpen(p, "w");
    assert(sw != NULL);
    TIFFSetField(sw, TIFFTAG_IMAGEWIDTH, 8);
    TIFFSetField(sw, TIFFTAG_IMAGELENGTH, 8);
    TIFFSetField(sw, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(sw, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(sw, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(sw, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(sw, TIFFTAG_COMPRESSION, COMPRESSION_JPEG);
    uint8_t px[8 * 8 * 3];
    memset(px, 0x77, sizeof(px));
    assert(TIFFWriteEncodedStrip(sw, 0, px, sizeof(px)) > 0);
    TIFFClose(sw);

    TIFF *sr = TIFFOpen(p, "r");
    assert(sr != NULL);
    uint64_t rsz = (uint64_t)TIFFRawStripSize(sr, 0);
    uint8_t *jblob = (uint8_t *)malloc((size_t)rsz);
    tmsize_t jn = TIFFReadRawStrip(sr, 0, jblob, (tmsize_t)rsz);
    assert(jn > 0);
    TIFFClose(sr);

    snprintf(p, sizeof(p), "%s/j_mismatch.tif", dir);
    TIFF *mw = TIFFOpen(p, "w");
    assert(mw != NULL);
    TIFFSetField(mw, TIFFTAG_IMAGEWIDTH, 16);
    TIFFSetField(mw, TIFFTAG_IMAGELENGTH, 16);
    TIFFSetField(mw, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(mw, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(mw, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(mw, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(mw, TIFFTAG_COMPRESSION, COMPRESSION_JPEG);
    TIFFWriteRawStrip(mw, 0, jblob, jn);
    TIFFClose(mw);
    free(jblob);

    TIFF *mr = TIFFOpen(p, "r");
    assert(mr != NULL);
    uint8_t out[16 * 16 * 3];
    memset(out, 0xaa, sizeof(out));
    tmsize_t r = TIFFReadEncodedStrip(mr, 0, out, sizeof(out));
    TIFFClose(mr);
    printf("MR826_J_SMALL_SOF_SAFE=1 RC_POS=%d\n", r > 0 ? 1 : 0);
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    TIFFSetErrorHandler(qerr);
    TIFFSetWarningHandler(qwarn);
    test_mr_be_bigtiff(argv[1]);
    test_mr_622_rgba_oob_and_crop(argv[1]);
    test_mr_375_zero_init_on_err_and_749_empty(argv[1]);
    test_mr_581_webp_mismatch_and_lerc_nan(argv[1]);
    test_mr_logluv_and_computestrip_overflow(argv[1]);
    test_mr_jpeg_small_sof(argv[1]);
    return 0;
}
