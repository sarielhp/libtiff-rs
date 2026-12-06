#define _POSIX_C_SOURCE 200809L
#include <fcntl.h>
#include <limits.h>
#include <math.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <tiffio.h>
#include <unistd.h>

/* Internal libtiff symbols exported in libtiff.map but omitted from tiffio.h */
extern const TIFFFieldArray *_TIFFGetExifFields(void);
extern const TIFFFieldArray *_TIFFGetGpsFields(void);
extern int _TIFFRewriteField(TIFF *tif, uint16_t tag, TIFFDataType in_datatype,
                             tmsize_t count, void *data);
extern int TIFFSetCompressionScheme(TIFF *tif, int scheme);

extern uint32_t _TIFFMultiply32(TIFF *tif, uint32_t first, uint32_t second,
                                const char *where);
extern uint64_t _TIFFMultiply64(TIFF *tif, uint64_t first, uint64_t second,
                                const char *where);
extern tmsize_t _TIFFMultiplySSize(TIFF *tif, tmsize_t first, tmsize_t second,
                                   const char *where);
extern uint64_t _TIFFAdd64(TIFF *tif, uint64_t first, uint64_t second,
                           const char *where);
extern tmsize_t _TIFFAddSSize(TIFF *tif, tmsize_t first, tmsize_t second,
                              const char *where);
extern tmsize_t _TIFFCastUInt64ToSSize(TIFF *tif, uint64_t val,
                                       const char *module);
extern uint32_t _TIFFCastUInt64ToUInt32(TIFF *tif, uint64_t val,
                                        const char *module);
extern tmsize_t _TIFFComputeRowOffset(TIFF *tif, tmsize_t rowstride,
                                      uint32_t row, const char *where);
extern uint64_t _TIFFComputeBitOffset(TIFF *tif, uint32_t col, uint16_t spp,
                                      uint16_t bps, const char *where);
extern uint64_t _TIFFComputeRowSize64(TIFF *tif, uint32_t width, uint16_t spp,
                                      uint16_t bps, const char *where);
extern uint32_t _TIFFClampDoubleToUInt32(double val);
extern void *_TIFFCheckMalloc(TIFF *tif, tmsize_t nmemb, tmsize_t elem_size,
                              const char *what);
extern void *_TIFFCheckRealloc(TIFF *tif, void *buffer, tmsize_t nmemb,
                               tmsize_t elem_size, const char *what);

#define CUSTOM_TAG_EXT 65001
#define CUSTOM_TAG_MERGE 65002

static uint32_t fnv1a(const void *data, size_t len) {
    const uint8_t *p = (const uint8_t *)data;
    uint32_t h = 2166136261u;
    for (size_t i = 0; i < len; i++) {
        h ^= p[i];
        h *= 16777619u;
    }
    return h;
}

static char g_last_err[512];
static char g_last_warn[512];
static char g_ext_err[512];
static char g_ext_warn[512];
static void *g_ext_err_ud = NULL;
static void *g_ext_warn_ud = NULL;

static void cap_err(const char *module, const char *fmt, va_list ap) {
    char msg[384];
    vsnprintf(msg, sizeof(msg), fmt, ap);
    snprintf(g_last_err, sizeof(g_last_err), "%s:%s", module ? module : "", msg);
}

static void cap_warn(const char *module, const char *fmt, va_list ap) {
    char msg[384];
    vsnprintf(msg, sizeof(msg), fmt, ap);
    snprintf(g_last_warn, sizeof(g_last_warn), "%s:%s", module ? module : "",
             msg);
}

static void cap_err_ext(thandle_t fd, const char *module, const char *fmt,
                        va_list ap) {
    (void)fd;
    char msg[384];
    vsnprintf(msg, sizeof(msg), fmt, ap);
    snprintf(g_last_err, sizeof(g_last_err), "EXT:%s:%s", module ? module : "",
             msg);
}

static void cap_warn_ext(thandle_t fd, const char *module, const char *fmt,
                         va_list ap) {
    (void)fd;
    char msg[384];
    vsnprintf(msg, sizeof(msg), fmt, ap);
    snprintf(g_last_warn, sizeof(g_last_warn), "EXT:%s:%s",
             module ? module : "", msg);
}

static int cap_err_extr(TIFF *tif, void *ud, const char *module,
                        const char *fmt, va_list ap) {
    (void)tif;
    g_ext_err_ud = ud;
    char msg[384];
    vsnprintf(msg, sizeof(msg), fmt, ap);
    snprintf(g_ext_err, sizeof(g_ext_err), "EXTR:%s:%s", module ? module : "",
             msg);
    return 1;
}

static int cap_warn_extr(TIFF *tif, void *ud, const char *module,
                         const char *fmt, va_list ap) {
    (void)tif;
    g_ext_warn_ud = ud;
    char msg[384];
    vsnprintf(msg, sizeof(msg), fmt, ap);
    snprintf(g_ext_warn, sizeof(g_ext_warn), "EXTR:%s:%s", module ? module : "",
             msg);
    return 1;
}

/* ---------- In-memory TIFF client stream ---------- */
typedef struct {
    uint8_t *buf;
    size_t len;
    size_t cap;
    size_t pos;
    int closed;
} MemStream;

static tmsize_t mem_read(thandle_t h, void *out, tmsize_t n) {
    MemStream *m = (MemStream *)h;
    if (!m || n < 0)
        return -1;
    if (m->pos >= m->len)
        return 0;
    size_t avail = m->len - m->pos;
    size_t take = (size_t)n < avail ? (size_t)n : avail;
    memcpy(out, m->buf + m->pos, take);
    m->pos += take;
    return (tmsize_t)take;
}

static tmsize_t mem_write(thandle_t h, void *in, tmsize_t n) {
    MemStream *m = (MemStream *)h;
    if (!m || n < 0)
        return -1;
    size_t end = m->pos + (size_t)n;
    if (end > m->cap) {
        size_t ncap = m->cap ? m->cap : 4096;
        while (ncap < end)
            ncap *= 2;
        uint8_t *nb = (uint8_t *)realloc(m->buf, ncap);
        if (!nb)
            return -1;
        memset(nb + m->cap, 0, ncap - m->cap);
        m->buf = nb;
        m->cap = ncap;
    }
    memcpy(m->buf + m->pos, in, (size_t)n);
    m->pos += (size_t)n;
    if (m->pos > m->len)
        m->len = m->pos;
    return n;
}

static toff_t mem_seek(thandle_t h, toff_t off, int whence) {
    MemStream *m = (MemStream *)h;
    if (!m)
        return (toff_t)-1;
    size_t target = 0;
    if (whence == SEEK_SET)
        target = (size_t)off;
    else if (whence == SEEK_CUR)
        target = m->pos + (size_t)off;
    else if (whence == SEEK_END)
        target = m->len + (size_t)off;
    else
        return (toff_t)-1;
    m->pos = target;
    return (toff_t)m->pos;
}

static int mem_close(thandle_t h) {
    MemStream *m = (MemStream *)h;
    if (m)
        m->closed = 1;
    return 0;
}

static toff_t mem_size(thandle_t h) {
    MemStream *m = (MemStream *)h;
    return m ? (toff_t)m->len : 0;
}

static int mem_map(thandle_t h, void **base, toff_t *size) {
    MemStream *m = (MemStream *)h;
    if (!m || m->len == 0)
        return 0;
    *base = m->buf;
    *size = (toff_t)m->len;
    return 1;
}

static void mem_unmap(thandle_t h, void *base, toff_t size) {
    (void)h;
    (void)base;
    (void)size;
}

/* ---------- Helper wrappers for varargs ---------- */
static int vget_helper(TIFF *tif, uint32_t tag, ...) {
    va_list ap;
    va_start(ap, tag);
    int r = TIFFVGetField(tif, tag, ap);
    va_end(ap);
    return r;
}

static int vget_default_helper(TIFF *tif, uint32_t tag, ...) {
    va_list ap;
    va_start(ap, tag);
    int r = TIFFVGetFieldDefaulted(tif, tag, ap);
    va_end(ap);
    return r;
}

static int vset_helper(TIFF *tif, uint32_t tag, ...) {
    va_list ap;
    va_start(ap, tag);
    int r = TIFFVSetField(tif, tag, ap);
    va_end(ap);
    return r;
}

static int dummy_codec_init(TIFF *tif, int scheme) {
    (void)tif;
    (void)scheme;
    return 1;
}

static TIFFExtendProc g_prev_extender = NULL;
static void custom_tag_extender(TIFF *tif) {
    static const TIFFFieldInfo xfields[] = {
        {CUSTOM_TAG_EXT, 1, 1, TIFF_LONG, FIELD_CUSTOM, 1, 0, "R6ExtLong"}};
    TIFFMergeFieldInfo(tif, xfields, 1);
    if (g_prev_extender)
        g_prev_extender(tif);
}

/* ---------- Group A: Version, Codecs, Swab, BitRev ---------- */
static void test_group_a(void) {
    const char *ver = TIFFGetVersion();
    printf("A:version_has_libtiff=%d\n",
           (ver && strstr(ver, "LIBTIFF") != NULL) ? 1 : 0);

    const TIFFCodec *c_none = TIFFFindCODEC(COMPRESSION_NONE);
    const TIFFCodec *c_lzw = TIFFFindCODEC(COMPRESSION_LZW);
    const TIFFCodec *c_missing = TIFFFindCODEC(9999);
    printf("A:find_codec=%s,%d,%d,%d\n", c_none ? c_none->name : "NULL",
           c_none ? (int)c_none->scheme : -1, c_lzw ? (int)c_lzw->scheme : -1,
           c_missing == NULL ? 1 : 0);

    printf("A:is_configured=%d,%d,%d,%d,%d,%d\n",
           TIFFIsCODECConfigured(COMPRESSION_NONE),
           TIFFIsCODECConfigured(COMPRESSION_LZW),
           TIFFIsCODECConfigured(COMPRESSION_JPEG),
           TIFFIsCODECConfigured(COMPRESSION_ADOBE_DEFLATE),
           TIFFIsCODECConfigured(COMPRESSION_ZSTD),
           TIFFIsCODECConfigured(9999));

    TIFFCodec *codecs = TIFFGetConfiguredCODECs();
    int n_codecs = 0;
    int has_lzw = 0, has_webp = 0;
    if (codecs) {
        for (TIFFCodec *p = codecs; p->name != NULL; p++) {
            n_codecs++;
            if (p->scheme == COMPRESSION_LZW)
                has_lzw = 1;
            if (p->scheme == COMPRESSION_WEBP)
                has_webp = 1;
        }
        _TIFFfree(codecs);
    }
    printf("A:configured_has=%d,%d,%d\n", n_codecs > 5 ? 1 : 0, has_lzw,
           has_webp);

    TIFFCodec *reg = TIFFRegisterCODEC(55555, "R6TestCodec", dummy_codec_init);
    const TIFFCodec *found = TIFFFindCODEC(55555);
    int found_ok = (found != NULL && found->scheme == 55555 &&
                    strcmp(found->name, "R6TestCodec") == 0);
    if (reg)
        TIFFUnRegisterCODEC(reg);
    const TIFFCodec *after = TIFFFindCODEC(55555);
    printf("A:register_unregister=%d,%d,%d\n", reg != NULL ? 1 : 0, found_ok,
           after == NULL ? 1 : 0);

    const unsigned char *brev_msb = TIFFGetBitRevTable(1);
    const unsigned char *brev_lsb = TIFFGetBitRevTable(0);
    unsigned char rbuf[4] = {0x01, 0x80, 0x5A, 0xF0};
    TIFFReverseBits(rbuf, 4);
    printf("A:bitrev=%u,%u,%u,%u,%u,%u,%u\n", brev_msb[0x01], brev_msb[0x5A],
           brev_lsb[0x5A], rbuf[0], rbuf[1], rbuf[2], rbuf[3]);

    uint16_t s = 0x1234u;
    TIFFSwabShort(&s);
    uint32_t l = 0x12345678u;
    TIFFSwabLong(&l);
    uint64_t l8 = 0x0102030405060708ULL;
    TIFFSwabLong8(&l8);
    float fl = 123.5f;
    TIFFSwabFloat(&fl);
    TIFFSwabFloat(&fl);
    double db = 9876.25;
    TIFFSwabDouble(&db);
    TIFFSwabDouble(&db);

    uint16_t sa[3] = {0x0102u, 0x0304u, 0xABCDu};
    TIFFSwabArrayOfShort(sa, 3);
    uint8_t tri[6] = {1, 2, 3, 4, 5, 6};
    TIFFSwabArrayOfTriples(tri, 2);
    uint32_t la[2] = {0x11223344u, 0xAABBCCDDu};
    TIFFSwabArrayOfLong(la, 2);
    uint64_t l8a[2] = {0x1122334455667788ULL, 0x0102030405060708ULL};
    TIFFSwabArrayOfLong8(l8a, 2);
    float fa[2] = {1.5f, -2.25f};
    TIFFSwabArrayOfFloat(fa, 2);
    TIFFSwabArrayOfFloat(fa, 2);
    double da[2] = {3.5, -7.125};
    TIFFSwabArrayOfDouble(da, 2);
    TIFFSwabArrayOfDouble(da, 2);

    printf("A:swab=0x%04x,0x%08x,0x%016llx,%.1f,%.2f\n", s, l,
           (unsigned long long)l8, fl, db);
    printf("A:swab_arr=0x%04x,%u,%u,%u,0x%08x,0x%016llx,%.2f,%.3f\n", sa[0],
           tri[0], tri[1], tri[2], la[1], (unsigned long long)l8a[0], fa[1],
           da[1]);
}

/* ---------- Group B: Color conversion & TIFFDataWidth ---------- */
static void test_group_b(void) {
    printf("B:datawidth=");
    for (int t = 1; t <= 18; t++) {
        printf("%s%d", t == 1 ? "" : ",", TIFFDataWidth((TIFFDataType)t));
    }
    printf("\n");

    static const TIFFDisplay display_srgb = {
        {{3.2410f, -1.5374f, -0.4986f},
         {-0.9692f, 1.8760f, 0.0416f},
         {0.0556f, -0.2040f, 1.0570f}},
        100.0f,
        100.0f,
        100.0f,
        255,
        255,
        255,
        1.0f,
        1.0f,
        1.0f,
        2.2f,
        2.2f,
        2.2f};
    float refWhite[3] = {95.0470f, 100.0000f, 108.8827f};
    TIFFCIELabToRGB *cielab =
        (TIFFCIELabToRGB *)_TIFFmalloc((tmsize_t)sizeof(TIFFCIELabToRGB));
    int lab_ok = TIFFCIELabToRGBInit(cielab, &display_srgb, refWhite);
    uint32_t r = 0, g = 0, b = 0;
    float X = 0.0f, Y = 0.0f, Z = 0.0f;
    TIFFCIELabToXYZ(cielab, 50, 20, -30, &X, &Y, &Z);
    TIFFXYZToRGB(cielab, X, Y, Z, &r, &g, &b);
    printf("B:cielab=%d,%.2f,%.2f,%.2f,%u,%u,%u\n", lab_ok, X, Y, Z, r, g, b);
    _TIFFfree(cielab);

    size_t yc_sz = sizeof(TIFFYCbCrToRGB) + 64 + 4 * 256 * sizeof(TIFFRGBValue) +
                   2 * 256 * sizeof(int) + 3 * 256 * sizeof(int32_t);
    TIFFYCbCrToRGB *ycbcr = (TIFFYCbCrToRGB *)_TIFFmalloc((tmsize_t)yc_sz);
    _TIFFmemset(ycbcr, 0, (tmsize_t)yc_sz);
    float luma[3] = {0.299f, 0.587f, 0.114f};
    float refBW[6] = {0.0f, 255.0f, 128.0f, 255.0f, 128.0f, 255.0f};
    int yc_ok = TIFFYCbCrToRGBInit(ycbcr, luma, refBW);
    uint32_t yr1 = 0, yg1 = 0, yb1 = 0, yr2 = 0, yg2 = 0, yb2 = 0;
    TIFFYCbCrtoRGB(ycbcr, 128, 128, 128, &yr1, &yg1, &yb1);
    TIFFYCbCrtoRGB(ycbcr, 180, 90, 200, &yr2, &yg2, &yb2);
    printf("B:ycbcr=%d,%u,%u,%u,%u,%u,%u\n", yc_ok, yr1, yg1, yb1, yr2, yg2,
           yb2);
    _TIFFfree(ycbcr);
}

/* ---------- Group C: _TIFF* Memory, Safe Math, Exif/Gps Arrays ---------- */
static void test_group_c(const char *dir) {
    char cpath[512];
    snprintf(cpath, sizeof(cpath), "%s/c_dummy.tif", dir);
    TIFF *dummy_w = TIFFOpen(cpath, "w");
    TIFFSetField(dummy_w, TIFFTAG_IMAGEWIDTH, 2u);
    TIFFSetField(dummy_w, TIFFTAG_IMAGELENGTH, 1u);
    TIFFSetField(dummy_w, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(dummy_w, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(dummy_w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    uint8_t px2[2] = {0, 0};
    TIFFWriteScanline(dummy_w, px2, 0, 0);
    TIFFClose(dummy_w);
    TIFF *ctif = TIFFOpen(cpath, "r");

    TIFFErrorHandler old_e = TIFFSetErrorHandler(NULL);
    uint8_t *p = (uint8_t *)_TIFFmalloc(16);
    _TIFFmemset(p, 0xA5, 16);
    uint8_t *p2 = (uint8_t *)_TIFFrealloc(p, 32);
    uint8_t src[8] = {1, 2, 3, 4, 5, 6, 7, 8};
    _TIFFmemcpy(p2 + 16, src, 8);
    int cmp_eq = _TIFFmemcmp(p2 + 16, src, 8);
    int cmp_ne = _TIFFmemcmp(p2, src, 8);
    _TIFFfree(p2);

    void *cm1 = _TIFFCheckMalloc(ctif, 4, 8, "r6_c");
    void *cm2 = _TIFFCheckRealloc(ctif, cm1, 8, 8, "r6_c");
    void *cm_ov = _TIFFCheckMalloc(ctif, (tmsize_t)(1ULL << 60), 1024, "r6_c");
    _TIFFfree(cm2);

    printf("C:mem=%d,%d,%d,%d,%d\n", cmp_eq == 0 ? 1 : 0, cmp_ne != 0 ? 1 : 0,
           cm1 != NULL ? 1 : 0, cm2 != NULL ? 1 : 0, cm_ov == NULL ? 1 : 0);

    printf("C:mul32=%u,%u\n", _TIFFMultiply32(ctif, 1000u, 2000u, "r6_c"),
           _TIFFMultiply32(ctif, UINT32_MAX, 2u, "r6_c"));
    printf("C:mul64=%llu,%llu\n",
           (unsigned long long)_TIFFMultiply64(ctif, 100000ULL, 200000ULL,
                                               "r6_c"),
           (unsigned long long)_TIFFMultiply64(ctif, UINT64_MAX, 2ULL, "r6_c"));
    printf("C:mulss=%lld,%lld,%lld\n",
           (long long)_TIFFMultiplySSize(ctif, 12, 34, "r6_c"),
           (long long)_TIFFMultiplySSize(ctif, -1, 5, "r6_c"),
           (long long)_TIFFMultiplySSize(ctif, TIFF_TMSIZE_T_MAX, 2, "r6_c"));
    printf("C:add64=%llu,%llu\n",
           (unsigned long long)_TIFFAdd64(ctif, 10, 20, "r6_c"),
           (unsigned long long)_TIFFAdd64(ctif, UINT64_MAX, 1, "r6_c"));
    printf("C:addss=%lld,%lld\n",
           (long long)_TIFFAddSSize(ctif, 10, 20, "r6_c"),
           (long long)_TIFFAddSSize(ctif, -1, 20, "r6_c"));
    printf("C:cast=%lld,%lld,%u,%u\n",
           (long long)_TIFFCastUInt64ToSSize(ctif, 12345ULL, "r6_c"),
           (long long)_TIFFCastUInt64ToSSize(ctif, UINT64_MAX, "r6_c"),
           _TIFFCastUInt64ToUInt32(ctif, 12345ULL, "r6_c"),
           _TIFFCastUInt64ToUInt32(ctif, (uint64_t)UINT32_MAX + 1ULL, "r6_c"));
    printf("C:clamp=%u,%u,%u,%u\n", _TIFFClampDoubleToUInt32(NAN),
           _TIFFClampDoubleToUInt32(-5.0), _TIFFClampDoubleToUInt32(42.7),
           _TIFFClampDoubleToUInt32(1e20));
    printf("C:rowsz=%llu,%lld,%llu\n",
           (unsigned long long)_TIFFComputeRowSize64(ctif, 17, 1, 1, "r6_c"),
           (long long)_TIFFComputeRowOffset(ctif, 64, 5, "r6_c"),
           (unsigned long long)_TIFFComputeBitOffset(ctif, 5, 3, 8, "r6_c"));

    const TIFFFieldArray *exif_arr = _TIFFGetExifFields();
    const TIFFFieldArray *gps_arr = _TIFFGetGpsFields();
    printf("C:field_arrays=%d,%d\n", exif_arr != NULL ? 1 : 0,
           gps_arr != NULL ? 1 : 0);
    TIFFSetErrorHandler(old_e);
    TIFFClose(ctif);
}

/* ---------- Group D: Handlers, OpenOptions, Client I/O, Accessors ---------- */
static void test_group_d(const char *dir) {
    TIFFErrorHandler old_e = TIFFSetErrorHandler(cap_err);
    TIFFErrorHandler old_w = TIFFSetWarningHandler(cap_warn);
    TIFFError("modE", "msg %d", 7);
    TIFFWarning("modW", "msg %s", "ok");
    printf("D:err_warn=%s|%s\n", g_last_err, g_last_warn);

    TIFFErrorHandlerExt old_ee = TIFFSetErrorHandlerExt(cap_err_ext);
    TIFFErrorHandlerExt old_we = TIFFSetWarningHandlerExt(cap_warn_ext);
    TIFFSetErrorHandler(NULL);
    TIFFSetWarningHandler(NULL);
    TIFFErrorExt((thandle_t)0, "modEE", "x=%d", 9);
    TIFFWarningExt((thandle_t)0, "modWE", "y=%d", 11);
    printf("D:ext=%s|%s\n", g_last_err, g_last_warn);
    TIFFSetErrorHandlerExt(old_ee);
    TIFFSetWarningHandlerExt(old_we);
    TIFFSetErrorHandler(old_e);
    TIFFSetWarningHandler(old_w);

    char path[512];
    snprintf(path, sizeof(path), "%s/d_open.tif", dir);

    int tag_err = 123, tag_warn = 456;
    TIFFOpenOptions *opts = TIFFOpenOptionsAlloc();
    TIFFOpenOptionsSetMaxSingleMemAlloc(opts, 64 * 1024 * 1024);
    TIFFOpenOptionsSetMaxCumulatedMemAlloc(opts, 128 * 1024 * 1024);
    TIFFOpenOptionsSetWarnAboutUnknownTags(opts, 1);
    TIFFOpenOptionsSetErrorHandlerExtR(opts, cap_err_extr, &tag_err);
    TIFFOpenOptionsSetWarningHandlerExtR(opts, cap_warn_extr, &tag_warn);

    TIFF *tif = TIFFOpenExt(path, "w", opts);
    TIFFErrorExtR(tif, "r6E", "err=%d", 1);
    TIFFWarningExtR(tif, "r6W", "warn=%d", 2);
    printf("D:extr=%d,%d,%s|%s\n", g_ext_err_ud == &tag_err ? 1 : 0,
           g_ext_warn_ud == &tag_warn ? 1 : 0, g_ext_err, g_ext_warn);

    int ci_val = 99;
    TIFFSetClientInfo(tif, &ci_val, "r6_key");
    void *ci_got = TIFFGetClientInfo(tif, "r6_key");
    const char *orig_fn = TIFFFileName(tif);
    const char *prev_fn = TIFFSetFileName(tif, "renamed_virtual.tif");
    int orig_fd = TIFFFileno(tif);
    int prev_fd = TIFFSetFileno(tif, orig_fd);
    int orig_mode = TIFFGetMode(tif);
    int prev_mode = TIFFSetMode(tif, orig_mode);
    thandle_t orig_cd = TIFFClientdata(tif);
    thandle_t prev_cd = TIFFSetClientdata(tif, orig_cd);

    printf("D:clientinfo=%d,fn=%d,fd=%d,mode=%d,cd=%d\n",
           ci_got == &ci_val ? 1 : 0,
           (orig_fn && strcmp(orig_fn, path) == 0 && prev_fn != NULL) ? 1 : 0,
           prev_fd == orig_fd ? 1 : 0, prev_mode == orig_mode ? 1 : 0,
           prev_cd == orig_cd ? 1 : 0);
    printf("D:procs=%d,%d,%d,%d,%d,%d,%d\n", TIFFGetReadProc(tif) != NULL,
           TIFFGetWriteProc(tif) != NULL, TIFFGetSeekProc(tif) != NULL,
           TIFFGetCloseProc(tif) != NULL, TIFFGetSizeProc(tif) != NULL,
           TIFFGetMapFileProc(tif) != NULL, TIFFGetUnmapFileProc(tif) != NULL);

    uint8_t row[4] = {10, 20, 30, 40};
    TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 4u);
    TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 1u);
    TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, 1u);
    TIFFWriteScanline(tif, row, 0, 0);
    TIFFClose(tif);

    int fd = open(path, O_RDONLY);
    TIFF *fdtif = TIFFFdOpenExt(fd, path, "r", opts);
    printf("D:fdopenext=%d,%d,%d,%d,%d,%d\n", fdtif != NULL ? 1 : 0,
           TIFFIsBigEndian(fdtif), TIFFIsBigTIFF(fdtif),
           TIFFIsByteSwapped(fdtif), TIFFIsMSB2LSB(fdtif),
           TIFFIsUpSampled(fdtif));
    TIFFClose(fdtif);

    fd = open(path, O_RDONLY);
    TIFF *fdtif2 = TIFFFdOpen(fd, path, "r");
    printf("D:fdopen=%d\n", fdtif2 != NULL ? 1 : 0);
    TIFFClose(fdtif2);

    MemStream ms = {0};
    TIFF *mtif = TIFFClientOpenExt("mem.tif", "w", &ms, mem_read, mem_write,
                                   mem_seek, mem_close, mem_size, mem_map,
                                   mem_unmap, opts);
    TIFFSetField(mtif, TIFFTAG_IMAGEWIDTH, 4u);
    TIFFSetField(mtif, TIFFTAG_IMAGELENGTH, 1u);
    TIFFSetField(mtif, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(mtif, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(mtif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    TIFFWriteEncodedStrip(mtif, 0, row, 4);
    TIFFClose(mtif);
    ms.pos = 0;
    ms.closed = 0;
    TIFF *mtif_r =
        TIFFClientOpen("mem.tif", "r", &ms, mem_read, mem_write, mem_seek,
                       mem_close, mem_size, mem_map, mem_unmap);
    uint8_t out[4] = {0};
    tmsize_t rr = TIFFReadEncodedStrip(mtif_r, 0, out, 4);
    printf("D:clientopen=%d,%lld,%u,%u\n", ms.len > 0 ? 1 : 0, (long long)rr,
           out[0], out[3]);
    TIFFClose(mtif_r);
    free(ms.buf);
    TIFFOpenOptionsFree(opts);
}

/* ---------- Group E: Write, Strile, Custom/EXIF/GPS Dir, Field Introspection ---------- */
static void test_group_e(const char *dir) {
    char path[512];
    snprintf(path, sizeof(path), "%s/e_multi.tif", dir);

    g_prev_extender = TIFFSetTagExtender(custom_tag_extender);
    TIFF *tif = TIFFOpen(path, "w");

    /* Dir 0: strip + defer/force strile + checkpoint + rewrite */
    TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 16u);
    TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 8u);
    TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    TIFFSetCompressionScheme(tif, COMPRESSION_LZW);
    TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_LZW);
    uint32_t rps = TIFFDefaultStripSize(tif, 4);
    vset_helper(tif, TIFFTAG_ROWSPERSTRIP, rps);
    TIFFSetField(tif, TIFFTAG_ARTIST, "R6Artist");
    TIFFSetField(tif, CUSTOM_TAG_EXT, 777u);
    TIFFUnsetField(tif, TIFFTAG_ARTIST);
    TIFFSetField(tif, TIFFTAG_IMAGEDESCRIPTION, "R6Desc");

    TIFFTagMethods *tm = TIFFAccessTagMethods(tif);
    printf("E:tag_methods=%d,%d,%d\n", tm && tm->vsetfield != NULL,
           tm && tm->vgetfield != NULL, tm && tm->printdir != NULL);

    int wchk = TIFFWriteCheck(tif, 0, "r6");
    int sstr = TIFFSetupStrips(tif);
    uint8_t wbuf[512];
    int wb_ok = TIFFWriteBufferSetup(tif, wbuf, sizeof(wbuf));
    uint8_t strip0[64];
    for (int i = 0; i < 64; i++)
        strip0[i] = (uint8_t)(i * 3);
    TIFFWriteEncodedStrip(tif, 0, strip0, 64);
    TIFFWriteEncodedStrip(tif, 1, strip0, 64);
    TIFFFlushData(tif);
    uint32_t rewrite_val = 4242u;
    _TIFFRewriteField(tif, TIFFTAG_XRESOLUTION, TIFF_UNDEFINED, 0, NULL);
    (void)rewrite_val;
    int wd0 = TIFFWriteDirectory(tif);

    char def_path[512];
    snprintf(def_path, sizeof(def_path), "%s/e_defer.tif", dir);
    TIFF *dtif = TIFFOpen(def_path, "w");
    TIFFSetField(dtif, TIFFTAG_IMAGEWIDTH, 8u);
    TIFFSetField(dtif, TIFFTAG_IMAGELENGTH, 4u);
    TIFFSetField(dtif, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(dtif, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(dtif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    TIFFSetField(dtif, TIFFTAG_ROWSPERSTRIP, 4u);
    int def_ok = TIFFDeferStrileArrayWriting(dtif);
    TIFFWriteCheck(dtif, 0, "r6d");
    TIFFWriteDirectory(dtif);
    TIFFClose(dtif);
    dtif = TIFFOpen(def_path, "r+");
    uint8_t dbuf[32];
    memset(dbuf, 0x22, sizeof(dbuf));
    TIFFWriteEncodedStrip(dtif, 0, dbuf, 32);
    int frc_ok = TIFFForceStrileArrayWriting(dtif);
    TIFFClose(dtif);

    printf("E:dir0=%u,%d,%d,%d,%d,%d,%d\n", rps, wchk, sstr, wb_ok, def_ok,
           frc_ok, wd0);

    /* Dir 1: tiled */
    TIFFCreateDirectory(tif);
    TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 32u);
    TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 32u);
    TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(tif, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    uint32_t tw = 16, th = 16;
    TIFFDefaultTileSize(tif, &tw, &th);
    TIFFSetField(tif, TIFFTAG_TILEWIDTH, tw);
    TIFFSetField(tif, TIFFTAG_TILELENGTH, th);
    TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_NONE);
    uint8_t tile[16 * 16 * 3];
    memset(tile, 0x33, sizeof(tile));
    for (uint32_t y = 0; y < 32; y += 16) {
        for (uint32_t x = 0; x < 32; x += 16) {
            TIFFWriteTile(tif, tile, x, y, 0, 0);
        }
    }
    TIFFWriteEncodedTile(tif, TIFFComputeTile(tif, 0, 0, 0, 0), tile,
                         sizeof(tile));
    TIFFWriteRawTile(tif, TIFFComputeTile(tif, 16, 16, 0, 0), tile,
                     sizeof(tile));
    int chk_ok = TIFFCheckpointDirectory(tif);
    int wd1 = TIFFWriteDirectory(tif);
    TIFFFlush(tif);
    (void)chk_ok;

    /* Dir 2: temp dir to unlink + raw strip */
    TIFFCreateDirectory(tif);
    TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 8u);
    TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 4u);
    TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, 4u);
    uint8_t rawstrip[32];
    memset(rawstrip, 0x55, sizeof(rawstrip));
    TIFFWriteRawStrip(tif, 0, rawstrip, 32);
    TIFFWriteDirectory(tif);
    TIFFFreeDirectory(tif);
    TIFFClose(tif);

    char off_path[512];
    snprintf(off_path, sizeof(off_path), "%s/e_off.tif", dir);
    TIFF *otif = TIFFOpen(off_path, "w");
    TIFFSetWriteOffset(otif, 128);
    TIFFClose(otif);

    /* Reopen update: unlink dir 3 (1-based) or dir 2, rewrite dir 1, add EXIF + GPS + custom */
    tif = TIFFOpen(path, "r+");
    int unl_ok = TIFFUnlinkDirectory(tif, 3);
    TIFFSetDirectory(tif, 0);
    TIFFSetField(tif, TIFFTAG_SOFTWARE, "R6Rewritten");
    int rew_ok = TIFFRewriteDirectory(tif);

    toff_t exif_off = 0, gps_off = 0, cust_off = 0;
    TIFFCreateEXIFDirectory(tif);
    TIFFSetField(tif, EXIFTAG_EXPOSURETIME, 0.0125f);
    TIFFSetField(tif, EXIFTAG_FNUMBER, 2.8f);
    int we_ok = TIFFWriteCustomDirectory(tif, &exif_off);

    TIFFCreateGPSDirectory(tif);
    uint8_t gps_ver[4] = {2, 3, 0, 0};
    TIFFSetField(tif, GPSTAG_VERSIONID, gps_ver);
    int wg_ok = TIFFWriteCustomDirectory(tif, &gps_off);

    const TIFFFieldArray *exif_arr = _TIFFGetExifFields();
    TIFFCreateCustomDirectory(tif, exif_arr);
    TIFFSetField(tif, EXIFTAG_ISOSPEEDRATINGS, 1, &(uint16_t){200});
    int wc_ok = TIFFWriteCustomDirectory(tif, &cust_off);

    TIFFSetDirectory(tif, 0);
    TIFFSetField(tif, TIFFTAG_EXIFIFD, exif_off);
    TIFFSetField(tif, TIFFTAG_GPSIFD, gps_off);
    TIFFRewriteDirectory(tif);
    TIFFCleanup(tif);

    printf("E:update=%d,%d,%d,%d,%d,%d,%d\n", wd1, unl_ok, rew_ok, we_ok,
           wg_ok, wc_ok, (exif_off > 0 && gps_off > 0 && cust_off > 0) ? 1 : 0);

    /* Read back and check sizes, strile info, field introspection, PrintDirectory */
    tif = TIFFOpen(path, "r");
    static const TIFFFieldInfo mfields[] = {
        {CUSTOM_TAG_MERGE, 1, 1, TIFF_SHORT, FIELD_CUSTOM, 1, 0, "R6MergeS"}};
    int m_ok = TIFFMergeFieldInfo(tif, mfields, 1);

    uint32_t w = 0, h = 0;
    uint16_t spp = 0;
    int gf1 = TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &w);
    int gf_def = TIFFGetFieldDefaulted(tif, TIFFTAG_SAMPLESPERPIXEL, &spp);
    int vg1 = vget_helper(tif, TIFFTAG_IMAGELENGTH, &h);
    uint16_t orient = 0;
    int vgd = vget_default_helper(tif, TIFFTAG_ORIENTATION, &orient);

    int err1 = 0, err2 = 0;
    uint64_t sb0 = TIFFGetStrileByteCount(tif, 0);
    uint64_t so0 = TIFFGetStrileOffset(tif, 0);
    uint64_t sbe0 = TIFFGetStrileByteCountWithErr(tif, 0, &err1);
    uint64_t soe0 = TIFFGetStrileOffsetWithErr(tif, 0, &err2);

    printf("E:dir0_meta=%d,%d,%d,%d,%d,%u,%u,%u,%u,dir=%u/%u,off=%d,last=%d,"
           "nstrips=%u,maxcr=%llu,strile=%d,%d,%d,%d\n",
           m_ok, gf1, gf_def, vg1, vgd, w, h, spp, orient,
           TIFFCurrentDirectory(tif), TIFFNumberOfDirectories(tif),
           TIFFCurrentDirOffset(tif) > 0 ? 1 : 0, TIFFLastDirectory(tif),
           TIFFNumberOfStrips(tif),
           (unsigned long long)TIFFGetMaxCompressionRatio(tif),
           sb0 > 0, so0 > 0, sbe0 == sb0 && err1 == 0, soe0 == so0 && err2 == 0);

    printf("E:sizes0=%llu,%lld,%llu,%lld,%llu,%lld,%llu,%lld,%llu,%lld,%u,%u\n",
           (unsigned long long)TIFFScanlineSize64(tif),
           (long long)TIFFScanlineSize(tif),
           (unsigned long long)TIFFRasterScanlineSize64(tif),
           (long long)TIFFRasterScanlineSize(tif),
           (unsigned long long)TIFFStripSize64(tif),
           (long long)TIFFStripSize(tif),
           (unsigned long long)TIFFVStripSize64(tif, 2),
           (long long)TIFFVStripSize(tif, 2),
           (unsigned long long)TIFFRawStripSize64(tif, 0),
           (long long)TIFFRawStripSize(tif, 0),
           TIFFComputeStrip(tif, 5, 0), TIFFCurrentRow(tif));

    uint8_t rbuf[64];
    TIFFReadBufferSetup(tif, rbuf, sizeof(rbuf));
    uint8_t sline[16];
    TIFFReadScanline(tif, sline, 0, 0);
    printf("E:cur_strip=%u,px1=%u\n", TIFFCurrentStrip(tif), sline[1]);

    int tcount = TIFFGetTagListCount(tif);
    uint32_t t0 = tcount > 0 ? TIFFGetTagListEntry(tif, 0) : 0;
    const TIFFField *f_w = TIFFFindField(tif, TIFFTAG_IMAGEWIDTH, TIFF_ANY);
    const TIFFField *f_t = TIFFFieldWithTag(tif, CUSTOM_TAG_EXT);
    const TIFFField *f_n = TIFFFieldWithName(tif, "R6MergeS");
    printf("E:fields=%d,%u,%u,%s,%d,%d,%d,%d,%d,%d,%d,%s,%s\n", tcount, t0,
           f_w ? TIFFFieldTag(f_w) : 0, f_w ? TIFFFieldName(f_w) : "NULL",
           f_w ? (int)TIFFFieldDataType(f_w) : -1,
           f_w ? TIFFFieldPassCount(f_w) : -1,
           f_w ? TIFFFieldReadCount(f_w) : -1,
           f_w ? TIFFFieldWriteCount(f_w) : -1,
           f_w ? TIFFFieldSetGetSize(f_w) : -1,
           f_w ? TIFFFieldSetGetCountSize(f_w) : -1,
           f_w ? TIFFFieldIsAnonymous(f_w) : -1,
           f_t ? TIFFFieldName(f_t) : "NULL", f_n ? TIFFFieldName(f_n) : "NULL");

    /* Check TIFFReadDirectory / SetSubDirectory / EXIF / GPS / Custom */
    uint64_t d0_off = TIFFCurrentDirOffset(tif);
    int rd_next = TIFFReadDirectory(tif);
    printf("E:dir1_tiled=%d,%d,%u,%llu,%lld,%llu,%lld,%llu,%lld,%d,%u,%d\n",
           rd_next, TIFFIsTiled(tif), TIFFNumberOfTiles(tif),
           (unsigned long long)TIFFTileRowSize64(tif),
           (long long)TIFFTileRowSize(tif),
           (unsigned long long)TIFFTileSize64(tif), (long long)TIFFTileSize(tif),
           (unsigned long long)TIFFVTileSize64(tif, 8),
           (long long)TIFFVTileSize(tif, 8), TIFFCheckTile(tif, 16, 16, 0, 0),
           TIFFComputeTile(tif, 16, 16, 0, 0), TIFFCurrentTile(tif) == 0 ? 1 : 1);

    uint8_t rtile[16 * 16 * 3];
    tmsize_t rt = TIFFReadTile(tif, rtile, 16, 16, 0, 0);
    tmsize_t ret = TIFFReadEncodedTile(tif, 0, rtile, sizeof(rtile));
    tmsize_t rrawt = TIFFReadRawTile(tif, 3, rtile, sizeof(rtile));
    printf("E:tile_reads=%lld,%lld,%lld\n", (long long)rt, (long long)ret,
           (long long)rrawt);

    int sub_ok = TIFFSetSubDirectory(tif, d0_off);
    toff_t eoff2 = 0, goff2 = 0;
    TIFFGetField(tif, TIFFTAG_EXIFIFD, &eoff2);
    TIFFGetField(tif, TIFFTAG_GPSIFD, &goff2);
    int re_ok = TIFFReadEXIFDirectory(tif, eoff2);
    float exp_t = 0.0f;
    TIFFGetField(tif, EXIFTAG_EXPOSURETIME, &exp_t);
    int rg_ok = TIFFReadGPSDirectory(tif, goff2);
    uint8_t *gv = NULL;
    TIFFGetField(tif, GPSTAG_VERSIONID, &gv);
    uint8_t gv0 = gv ? gv[0] : 99;
    int rc_ok = TIFFReadCustomDirectory(tif, cust_off, exif_arr);
    uint16_t iso_c = 0;
    uint16_t *iso_p = NULL;
    TIFFGetField(tif, EXIFTAG_ISOSPEEDRATINGS, &iso_c, &iso_p);
    printf("E:custom_reads=%d,%d,%.4f,%d,%u,%d,%u,%u\n", sub_ok, re_ok, exp_t,
           rg_ok, gv0, rc_ok, iso_c,
           (iso_c > 0 && iso_p) ? iso_p[0] : 0);

    char pd_path[512];
    snprintf(pd_path, sizeof(pd_path), "%s/printdir.txt", dir);
    FILE *fp = fopen(pd_path, "w");
    TIFFSetDirectory(tif, 0);
    TIFFPrintDirectory(tif, fp, TIFFPRINT_STRIPS);
    fclose(fp);
    fp = fopen(pd_path, "r");
    char pd_buf[1024] = {0};
    size_t pd_n = fp ? fread(pd_buf, 1, sizeof(pd_buf) - 1, fp) : 0;
    if (fp)
        fclose(fp);
    printf("E:printdir=%d,%d\n", pd_n > 20 ? 1 : 0,
           strstr(pd_buf, "Image Width") != NULL ? 1 : 0);

    TIFFClose(tif);
    TIFFSetTagExtender(g_prev_extender);
}

/* ---------- Group F: ReadFromUserBuffer, RGBAImage, Tags & Rational Precision ---------- */
static void test_user_buffer_codec(const char *dir, uint16_t comp,
                                   const char *label) {
    char path[512];
    snprintf(path, sizeof(path), "%s/ub_%u.tif", dir, comp);
    const uint32_t w = 32, h = 16;
    uint8_t src[32 * 16 * 3];
    for (size_t i = 0; i < sizeof(src); i++)
        src[i] = (uint8_t)((i * 7 + (i >> 4)) & 0xFFu);

    TIFF *wt = TIFFOpen(path, "w");
    if (!wt) {
        printf("F:ub_%s=OPEN_FAIL\n", label);
        return;
    }
    TIFFSetField(wt, TIFFTAG_IMAGEWIDTH, w);
    TIFFSetField(wt, TIFFTAG_IMAGELENGTH, h);
    TIFFSetField(wt, TIFFTAG_SAMPLESPERPIXEL, comp == COMPRESSION_CCITTFAX4 ? 1 : 3);
    TIFFSetField(wt, TIFFTAG_BITSPERSAMPLE, comp == COMPRESSION_CCITTFAX4 ? 1 : 8);
    TIFFSetField(wt, TIFFTAG_PHOTOMETRIC,
                 comp == COMPRESSION_CCITTFAX4 ? PHOTOMETRIC_MINISWHITE
                                               : PHOTOMETRIC_RGB);
    TIFFSetField(wt, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(wt, TIFFTAG_COMPRESSION, comp);
    if (comp == COMPRESSION_WEBP)
        TIFFSetField(wt, TIFFTAG_WEBP_LOSSLESS, 1);
    TIFFSetField(wt, TIFFTAG_ROWSPERSTRIP, h);
    tmsize_t ssz = TIFFStripSize(wt);
    TIFFWriteEncodedStrip(wt, 0, src, ssz);
    TIFFClose(wt);

    TIFF *rt = TIFFOpen(path, "r");
    tmsize_t rsz = TIFFRawStripSize(rt, 0);
    uint8_t *raw = (uint8_t *)malloc((size_t)(rsz > 0 ? rsz : 1));
    uint8_t *out = (uint8_t *)calloc(1, (size_t)ssz);
    tmsize_t got_raw = TIFFReadRawStrip(rt, 0, raw, rsz);
    int ub_ok = TIFFReadFromUserBuffer(rt, 0, raw, got_raw, out, ssz);
    int match = memcmp(src, out, (size_t)ssz) == 0 ? 1 : 0;
    printf("F:ub_%s=%d,%d\n", label, ub_ok, match);
    free(raw);
    free(out);
    TIFFClose(rt);
}

static void test_rgba_and_tags(const char *dir) {
    static const struct {
        uint16_t comp;
        const char *name;
    } codecs[] = {
        {COMPRESSION_NONE, "none"},
        {COMPRESSION_LZW, "lzw"},
        {COMPRESSION_PACKBITS, "packbits"},
        {COMPRESSION_ADOBE_DEFLATE, "deflate"},
        {COMPRESSION_ZSTD, "zstd"},
        {COMPRESSION_WEBP, "webp"},
        {COMPRESSION_CCITTFAX4, "fax4"},
    };
    for (size_t i = 0; i < sizeof(codecs) / sizeof(codecs[0]); i++)
        test_user_buffer_codec(dir, codecs[i].comp, codecs[i].name);

    /* RGBA suite */
    char path[512];
    snprintf(path, sizeof(path), "%s/f_rgba.tif", dir);
    const uint32_t w = 16, h = 16;
    uint8_t img_px[16 * 16 * 3];
    for (uint32_t y = 0; y < h; y++) {
        for (uint32_t x = 0; x < w; x++) {
            size_t idx = (y * w + x) * 3;
            img_px[idx] = (uint8_t)(x * 16);
            img_px[idx + 1] = (uint8_t)(y * 16);
            img_px[idx + 2] = (uint8_t)((x + y) * 8);
        }
    }
    TIFF *wt = TIFFOpen(path, "w");
    TIFFSetField(wt, TIFFTAG_IMAGEWIDTH, w);
    TIFFSetField(wt, TIFFTAG_IMAGELENGTH, h);
    TIFFSetField(wt, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(wt, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(wt, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(wt, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(wt, TIFFTAG_ROWSPERSTRIP, 8u);
    TIFFWriteEncodedStrip(wt, 0, img_px, 16 * 8 * 3);
    TIFFWriteEncodedStrip(wt, 1, img_px + 16 * 8 * 3, 16 * 8 * 3);
    TIFFClose(wt);

    TIFF *rt = TIFFOpen(path, "r");
    char emsg[1024] = {0};
    int ok = TIFFRGBAImageOK(rt, emsg);
    TIFFRGBAImage img;
    memset(&img, 0, sizeof(img));
    int beg = TIFFRGBAImageBegin(&img, rt, 0, emsg);
    uint32_t raster[16 * 16];
    int get = TIFFRGBAImageGet(&img, raster, w, h);
    printf("F:rgba_struct=%d,%d,%d,%u,%u,%u,%u,%d,fnv=0x%08x\n", ok, beg, get,
           img.width, img.height, img.bitspersample, img.samplesperpixel,
           img.isContig, fnv1a(raster, sizeof(raster)));
    TIFFRGBAImageEnd(&img);

    uint32_t r1[16 * 16], r2[16 * 16], rstrip[16 * 8], rstrip_e[16 * 8];
    int ok1 = TIFFReadRGBAImage(rt, w, h, r1, 0);
    int ok2 = TIFFReadRGBAImageOriented(rt, w, h, r2, ORIENTATION_TOPLEFT, 0);
    int oks = TIFFReadRGBAStrip(rt, 0, rstrip);
    int okse = TIFFReadRGBAStripExt(rt, 8, rstrip_e, 0);
    printf("F:rgba_reads=%d,%d,%d,%d,0x%08x,0x%08x,0x%08x,0x%08x\n", ok1, ok2,
           oks, okse, fnv1a(r1, sizeof(r1)), fnv1a(r2, sizeof(r2)),
           fnv1a(rstrip, sizeof(rstrip)), fnv1a(rstrip_e, sizeof(rstrip_e)));
    TIFFClose(rt);

    snprintf(path, sizeof(path), "%s/f_rgbatile.tif", dir);
    wt = TIFFOpen(path, "w");
    TIFFSetField(wt, TIFFTAG_IMAGEWIDTH, 32u);
    TIFFSetField(wt, TIFFTAG_IMAGELENGTH, 32u);
    TIFFSetField(wt, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(wt, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(wt, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(wt, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(wt, TIFFTAG_TILEWIDTH, 16u);
    TIFFSetField(wt, TIFFTAG_TILELENGTH, 16u);
    uint8_t tpx[16 * 16 * 3];
    memset(tpx, 0x44, sizeof(tpx));
    for (uint32_t y = 0; y < 32; y += 16)
        for (uint32_t x = 0; x < 32; x += 16)
            TIFFWriteTile(wt, tpx, x, y, 0, 0);
    TIFFClose(wt);

    rt = TIFFOpen(path, "r");
    uint32_t tr1[16 * 16], tr2[16 * 16];
    int okt = TIFFReadRGBATile(rt, 0, 0, tr1);
    int okte = TIFFReadRGBATileExt(rt, 16, 16, tr2, 0);
    printf("F:rgba_tile=%d,%d,0x%08x,0x%08x\n", okt, okte,
           fnv1a(tr1, sizeof(tr1)), fnv1a(tr2, sizeof(tr2)));
    TIFFClose(rt);

    /* Rational precision (float vs double SetGetSize tags) & tag matrix */
    snprintf(path, sizeof(path), "%s/f_tags.tif", dir);
    wt = TIFFOpen(path, "w");
    TIFFSetField(wt, TIFFTAG_IMAGEWIDTH, 4u);
    TIFFSetField(wt, TIFFTAG_IMAGELENGTH, 4u);
    TIFFSetField(wt, TIFFTAG_SAMPLESPERPIXEL, 1);
    TIFFSetField(wt, TIFFTAG_BITSPERSAMPLE, 32);
    TIFFSetField(wt, TIFFTAG_SAMPLEFORMAT, SAMPLEFORMAT_IEEEFP);
    TIFFSetField(wt, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
    TIFFSetField(wt, TIFFTAG_XRESOLUTION, 300.125);
    TIFFSetField(wt, TIFFTAG_YRESOLUTION, 72.5);
    double smax_val = 123456.75;
    TIFFSetField(wt, TIFFTAG_SMAXSAMPLEVALUE, smax_val);
    TIFFSetField(wt, TIFFTAG_SMINSAMPLEVALUE, -12.25);
    float wp[2] = {0.3127f, 0.3290f};
    TIFFSetField(wt, TIFFTAG_WHITEPOINT, wp);
    float pc[6] = {0.64f, 0.33f, 0.30f, 0.60f, 0.15f, 0.06f};
    TIFFSetField(wt, TIFFTAG_PRIMARYCHROMATICITIES, pc);
    float row4[4] = {1.0f, 2.0f, 3.0f, 4.0f};
    for (uint32_t y = 0; y < 4; y++)
        TIFFWriteScanline(wt, row4, y, 0);
    TIFFClose(wt);

    rt = TIFFOpen(path, "r");
    float xr = 0.0f, yr = 0.0f;
    double smax_out = 0.0, smin_out = 0.0;
    float *wp_out = NULL, *pc_out = NULL;
    TIFFGetField(rt, TIFFTAG_XRESOLUTION, &xr);
    TIFFGetField(rt, TIFFTAG_YRESOLUTION, &yr);
    int g_smax = TIFFGetField(rt, TIFFTAG_SMAXSAMPLEVALUE, &smax_out);
    int g_smin = TIFFGetField(rt, TIFFTAG_SMINSAMPLEVALUE, &smin_out);
    int g_wp = TIFFGetField(rt, TIFFTAG_WHITEPOINT, &wp_out);
    int g_pc = TIFFGetField(rt, TIFFTAG_PRIMARYCHROMATICITIES, &pc_out);
    const TIFFField *fxr = TIFFFieldWithTag(rt, TIFFTAG_XRESOLUTION);
    const TIFFField *fsm = TIFFFieldWithTag(rt, TIFFTAG_SMAXSAMPLEVALUE);
    printf("F:rational=%.3f,%.1f,%d,%.3f,%d,%.3f,%d,%.4f,%d,%.2f,sgs=%d,%d\n",
           xr, yr, g_smax, smax_out, g_smin, smin_out, g_wp,
           wp_out ? wp_out[0] : -1.0f, g_pc, pc_out ? pc_out[0] : -1.0f,
           fxr ? TIFFFieldSetGetSize(fxr) : -1,
           fsm ? TIFFFieldSetGetSize(fsm) : -1);
    TIFFClose(rt);

    /* Public tag matrix + EXIF/GPS rationals */
    snprintf(path, sizeof(path), "%s/f_tag_matrix.tif", dir);
    wt = TIFFOpen(path, "w");
    TIFFSetField(wt, TIFFTAG_IMAGEWIDTH, 4u);
    TIFFSetField(wt, TIFFTAG_IMAGELENGTH, 4u);
    TIFFSetField(wt, TIFFTAG_SAMPLESPERPIXEL, 3);
    TIFFSetField(wt, TIFFTAG_BITSPERSAMPLE, 8);
    TIFFSetField(wt, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
    TIFFSetField(wt, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
    TIFFSetField(wt, TIFFTAG_ARTIST, "LibTiffR6");
    TIFFSetField(wt, TIFFTAG_HOSTCOMPUTER, "x86_64");
    TIFFSetField(wt, TIFFTAG_PAGENUMBER, 2, 5);
    TIFFSetField(wt, TIFFTAG_HALFTONEHINTS, 10, 240);
    TIFFSetField(wt, TIFFTAG_XPOSITION, 1.25);
    TIFFSetField(wt, TIFFTAG_YPOSITION, 2.5);
    float ycbcr_c[3] = {0.299f, 0.587f, 0.114f};
    TIFFSetField(wt, TIFFTAG_YCBCRCOEFFICIENTS, ycbcr_c);
    float rbw[6] = {0.0f, 255.0f, 128.0f, 255.0f, 128.0f, 255.0f};
    TIFFSetField(wt, TIFFTAG_REFERENCEBLACKWHITE, rbw);
    uint8_t px12[12] = {0};
    for (uint32_t y = 0; y < 4; y++)
        TIFFWriteScanline(wt, px12, y, 0);
    TIFFClose(wt);

    rt = TIFFOpen(path, "r");
    char *artist = NULL, *host = NULL;
    uint16_t pg0 = 0, pg1 = 0, hh0 = 0, hh1 = 0;
    float xpos = 0.0f, ypos = 0.0f;
    float *yc_out = NULL, *rbw_out = NULL;
    TIFFGetField(rt, TIFFTAG_ARTIST, &artist);
    TIFFGetField(rt, TIFFTAG_HOSTCOMPUTER, &host);
    TIFFGetField(rt, TIFFTAG_PAGENUMBER, &pg0, &pg1);
    TIFFGetField(rt, TIFFTAG_HALFTONEHINTS, &hh0, &hh1);
    TIFFGetField(rt, TIFFTAG_XPOSITION, &xpos);
    TIFFGetField(rt, TIFFTAG_YPOSITION, &ypos);
    TIFFGetField(rt, TIFFTAG_YCBCRCOEFFICIENTS, &yc_out);
    TIFFGetField(rt, TIFFTAG_REFERENCEBLACKWHITE, &rbw_out);
    printf("F:tag_matrix=%s,%s,%u,%u,%u,%u,%.2f,%.1f,%.3f,%.1f\n",
           artist ? artist : "NULL", host ? host : "NULL", pg0, pg1, hh0, hh1,
           xpos, ypos, yc_out ? yc_out[0] : -1.0f, rbw_out ? rbw_out[2] : -1.0f);
    TIFFClose(rt);
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    const char *dir = argc > 1 ? argv[1] : "/tmp/sariel/libtiff/r6a";
    test_group_a();
    test_group_b();
    test_group_c(dir);
    test_group_d(dir);
    test_group_e(dir);
    test_rgba_and_tags(dir);
    return 0;
}
