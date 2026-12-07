#define _POSIX_C_SOURCE 200809L
#include <dlfcn.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <tiffio.h>

/* GeoTIFF tagtype_t constants from geotiff.h */
#define GT_TYPE_SHORT  2
#define GT_TYPE_ASCII  5
#define GT_TYPE_DOUBLE 7

/* GeoTIFF keys */
#define GT_MODEL_TYPE_KEY        1024
#define GT_RASTER_TYPE_KEY       1025
#define GT_CITATION_KEY          1026
#define GT_PROJECTED_CS_TYPE_KEY 3072
#define GT_MODEL_PROJECTED       1
#define GT_RASTER_PIXEL_AREA     1

/* GeoTIFF custom TIFF tags */
#define TIFFTAG_GEOPIXELSCALE  33550
#define TIFFTAG_GEOTIEPOINTS   33922

/* GDAL enums */
#define GA_READONLY 0
#define GF_READ     0
#define GF_WRITE    1
#define GDT_BYTE    1
#define GDT_FLOAT32 6

typedef struct gtiff_t GTIF;

static int test_libgeotiff(const char *dir, const char *write_tag, const char *read_tag) {
    void *h = dlopen("libgeotiff.so.5", RTLD_NOW | RTLD_GLOBAL);
    if (!h) {
        fprintf(stderr, "dlopen libgeotiff.so.5 failed: %s\n", dlerror());
        return 1;
    }
    TIFF *(*pXTIFFOpen)(const char *, const char *) = dlsym(h, "XTIFFOpen");
    void (*pXTIFFClose)(TIFF *) = dlsym(h, "XTIFFClose");
    GTIF *(*pGTIFNew)(void *) = dlsym(h, "GTIFNew");
    int (*pGTIFKeySet)(GTIF *, uint16_t, int, int, ...) = dlsym(h, "GTIFKeySet");
    int (*pGTIFKeyGetSHORT)(GTIF *, uint16_t, unsigned short *, int, int) = dlsym(h, "GTIFKeyGetSHORT");
    int (*pGTIFKeyGetASCII)(GTIF *, uint16_t, char *, int) = dlsym(h, "GTIFKeyGetASCII");
    int (*pGTIFWriteKeys)(GTIF *) = dlsym(h, "GTIFWriteKeys");
    void (*pGTIFFree)(GTIF *) = dlsym(h, "GTIFFree");
    if (!pXTIFFOpen || !pXTIFFClose || !pGTIFNew || !pGTIFKeySet ||
        !pGTIFKeyGetSHORT || !pGTIFKeyGetASCII || !pGTIFWriteKeys || !pGTIFFree) {
        fprintf(stderr, "missing libgeotiff symbol\n");
        return 1;
    }

    char path[512];
    snprintf(path, sizeof(path), "%s/gtiff_%s.tif", dir, write_tag);

    if (strcmp(write_tag, read_tag) == 0) {
        TIFF *tif = pXTIFFOpen(path, "w");
        if (!tif) { fprintf(stderr, "XTIFFOpen(w) failed: %s\n", path); return 1; }
        TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 32);
        TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 16);
        TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
        TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
        TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
        TIFFSetField(tif, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
        TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, 8);
        TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_LZW);

        double scale[3] = { 10.0, 10.0, 0.0 };
        double tie[6] = { 0.0, 0.0, 0.0, 500000.0, 4000000.0, 0.0 };
        TIFFSetField(tif, TIFFTAG_GEOPIXELSCALE, 3, scale);
        TIFFSetField(tif, TIFFTAG_GEOTIEPOINTS, 6, tie);

        GTIF *gt = pGTIFNew(tif);
        if (!gt) { fprintf(stderr, "GTIFNew(w) failed\n"); pXTIFFClose(tif); return 1; }
        pGTIFKeySet(gt, GT_MODEL_TYPE_KEY, GT_TYPE_SHORT, 1, GT_MODEL_PROJECTED);
        pGTIFKeySet(gt, GT_RASTER_TYPE_KEY, GT_TYPE_SHORT, 1, GT_RASTER_PIXEL_AREA);
        pGTIFKeySet(gt, GT_PROJECTED_CS_TYPE_KEY, GT_TYPE_SHORT, 1, 32632);
        pGTIFKeySet(gt, GT_CITATION_KEY, GT_TYPE_ASCII, 0, "WGS 84 / UTM zone 32N");
        pGTIFWriteKeys(gt);

        uint8_t img[32 * 16];
        for (int i = 0; i < 32 * 16; i++) img[i] = (uint8_t)((i * 13 + 5) & 0xff);
        if (TIFFWriteEncodedStrip(tif, 0, img, 32 * 8) < 0 ||
            TIFFWriteEncodedStrip(tif, 1, img + 32 * 8, 32 * 8) < 0) {
            fprintf(stderr, "XTIFF write strip failed\n");
            return 1;
        }
        pGTIFFree(gt);
        pXTIFFClose(tif);
    }

    /* Read back via XTIFFOpen (tests TIFFSetTagExtender + GeoKeys + LZW strips) */
    TIFF *rt = pXTIFFOpen(path, "r");
    if (!rt) { fprintf(stderr, "XTIFFOpen(r) failed: %s\n", path); return 1; }
    uint16_t cnt = 0;
    double *rscale = NULL, *rtie = NULL;
    if (!TIFFGetField(rt, TIFFTAG_GEOPIXELSCALE, &cnt, &rscale) || cnt != 3 ||
        fabs(rscale[0] - 10.0) > 1e-9 || fabs(rscale[1] - 10.0) > 1e-9) {
        fprintf(stderr, "GEOPIXELSCALE mismatch on %s\n", path);
        pXTIFFClose(rt);
        return 1;
    }
    if (!TIFFGetField(rt, TIFFTAG_GEOTIEPOINTS, &cnt, &rtie) || cnt != 6 ||
        fabs(rtie[3] - 500000.0) > 1e-9 || fabs(rtie[4] - 4000000.0) > 1e-9) {
        fprintf(stderr, "GEOTIEPOINTS mismatch on %s\n", path);
        pXTIFFClose(rt);
        return 1;
    }
    GTIF *rgt = pGTIFNew(rt);
    if (!rgt) { fprintf(stderr, "GTIFNew(r) failed\n"); pXTIFFClose(rt); return 1; }
    unsigned short model = 0, pcs = 0;
    char cit[128] = {0};
    if (!pGTIFKeyGetSHORT(rgt, GT_MODEL_TYPE_KEY, &model, 0, 1) || model != GT_MODEL_PROJECTED ||
        !pGTIFKeyGetSHORT(rgt, GT_PROJECTED_CS_TYPE_KEY, &pcs, 0, 1) || pcs != 32632 ||
        pGTIFKeyGetASCII(rgt, GT_CITATION_KEY, cit, sizeof(cit)) <= 0 ||
        strncmp(cit, "WGS 84 / UTM zone 32N", 21) != 0) {
        fprintf(stderr, "GeoKey mismatch model=%u pcs=%u cit='%s'\n", model, pcs, cit);
        pGTIFFree(rgt);
        pXTIFFClose(rt);
        return 1;
    }
    uint8_t got[32 * 16];
    if (TIFFReadEncodedStrip(rt, 0, got, 32 * 8) != 32 * 8 ||
        TIFFReadEncodedStrip(rt, 1, got + 32 * 8, 32 * 8) != 32 * 8) {
        fprintf(stderr, "XTIFF read strip failed\n");
        pGTIFFree(rgt);
        pXTIFFClose(rt);
        return 1;
    }
    for (int i = 0; i < 32 * 16; i++) {
        uint8_t exp = (uint8_t)((i * 13 + 5) & 0xff);
        if (got[i] != exp) {
            fprintf(stderr, "gtiff pixel mismatch at %d: got=%u exp=%u\n", i, got[i], exp);
            pGTIFFree(rgt);
            pXTIFFClose(rt);
            return 1;
        }
    }
    pGTIFFree(rgt);
    pXTIFFClose(rt);
    return 0;
}

typedef struct {
    const char *name;
    int dtype;
    int bands;
    const char *opts[8];
} GdalCase;

static int test_gdal(const char *dir, const char *write_tag, const char *read_tag) {
    void *h = dlopen("libgdal.so.39", RTLD_NOW | RTLD_GLOBAL);
    if (!h) {
        fprintf(stderr, "dlopen libgdal.so.39 failed: %s\n", dlerror());
        return 1;
    }
    void (*pGDALAllRegister)(void) = dlsym(h, "GDALAllRegister");
    void *(*pGDALGetDriverByName)(const char *) = dlsym(h, "GDALGetDriverByName");
    void *(*pGDALCreate)(void *, const char *, int, int, int, int, char **) = dlsym(h, "GDALCreate");
    void *(*pGDALOpen)(const char *, int) = dlsym(h, "GDALOpen");
    int (*pGDALClose)(void *) = dlsym(h, "GDALClose");
    int (*pGDALSetGeoTransform)(void *, double *) = dlsym(h, "GDALSetGeoTransform");
    int (*pGDALGetGeoTransform)(void *, double *) = dlsym(h, "GDALGetGeoTransform");
    int (*pGDALSetProjection)(void *, const char *) = dlsym(h, "GDALSetProjection");
    const char *(*pGDALGetProjectionRef)(void *) = dlsym(h, "GDALGetProjectionRef");
    void *(*pGDALGetRasterBand)(void *, int) = dlsym(h, "GDALGetRasterBand");
    int (*pGDALRasterIO)(void *, int, int, int, int, int, void *, int, int, int, int, int) =
        dlsym(h, "GDALRasterIO");
    int (*pGDALGetRasterXSize)(void *) = dlsym(h, "GDALGetRasterXSize");
    int (*pGDALGetRasterYSize)(void *) = dlsym(h, "GDALGetRasterYSize");
    int (*pGDALGetRasterCount)(void *) = dlsym(h, "GDALGetRasterCount");
    int (*pGDALBuildOverviews)(void *, const char *, int, const int *, int, const int *, void *, void *) =
        dlsym(h, "GDALBuildOverviews");
    int (*pGDALGetOverviewCount)(void *) = dlsym(h, "GDALGetOverviewCount");
    if (!pGDALAllRegister || !pGDALGetDriverByName || !pGDALCreate || !pGDALOpen ||
        !pGDALClose || !pGDALSetGeoTransform || !pGDALGetGeoTransform ||
        !pGDALSetProjection || !pGDALGetProjectionRef || !pGDALGetRasterBand ||
        !pGDALRasterIO || !pGDALGetRasterXSize || !pGDALGetRasterYSize ||
        !pGDALGetRasterCount || !pGDALBuildOverviews || !pGDALGetOverviewCount) {
        fprintf(stderr, "missing GDAL symbol\n");
        return 1;
    }

    pGDALAllRegister();
    void *drv = pGDALGetDriverByName("GTiff");
    if (!drv) { fprintf(stderr, "GTiff driver not found\n"); return 1; }

    static const GdalCase cases[] = {
        { "lzw_tiled_ovr", GDT_BYTE, 3, { "COMPRESS=LZW", "PREDICTOR=2", "TILED=YES", "BLOCKXSIZE=32", "BLOCKYSIZE=32", NULL } },
        { "deflate_f32_p3", GDT_FLOAT32, 1, { "COMPRESS=DEFLATE", "PREDICTOR=3", NULL } },
        { "zstd_bigtiff", GDT_BYTE, 1, { "COMPRESS=ZSTD", "PREDICTOR=2", "BIGTIFF=YES", NULL } },
        { "lerc_f32", GDT_FLOAT32, 1, { "COMPRESS=LERC", "MAX_Z_ERROR=0", NULL } },
    };
    const int W = 64, H = 64;
    const char *wkt = "GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433]]";
    double gt[6] = { -10.0, 0.25, 0.0, 50.0, 0.0, -0.25 };

    for (size_t c = 0; c < sizeof(cases) / sizeof(cases[0]); c++) {
        char path[512];
        snprintf(path, sizeof(path), "%s/gdal_%s_%s.tif", dir, cases[c].name, write_tag);
        if (strcmp(write_tag, read_tag) == 0) {
            void *ds = pGDALCreate(drv, path, W, H, cases[c].bands, cases[c].dtype,
                                   (char **)cases[c].opts);
            if (!ds) { fprintf(stderr, "GDALCreate failed: %s\n", path); return 1; }
            pGDALSetGeoTransform(ds, gt);
            pGDALSetProjection(ds, wkt);
            for (int b = 1; b <= cases[c].bands; b++) {
                void *band = pGDALGetRasterBand(ds, b);
                if (cases[c].dtype == GDT_BYTE) {
                    uint8_t *buf = malloc((size_t)W * H);
                    for (int y = 0; y < H; y++) {
                        for (int x = 0; x < W; x++) {
                            buf[y * W + x] = (uint8_t)((x * 5 + y * 9 + b * 17) & 0xff);
                        }
                    }
                    if (pGDALRasterIO(band, GF_WRITE, 0, 0, W, H, buf, W, H, GDT_BYTE, 0, 0) != 0) {
                        free(buf);
                        fprintf(stderr, "GDAL write byte failed: %s\n", path);
                        return 1;
                    }
                    free(buf);
                } else {
                    float *buf = malloc((size_t)W * H * sizeof(float));
                    for (int y = 0; y < H; y++) {
                        for (int x = 0; x < W; x++) {
                            buf[y * W + x] = 1.25f + 0.5f * (float)x - 0.125f * (float)y;
                        }
                    }
                    if (pGDALRasterIO(band, GF_WRITE, 0, 0, W, H, buf, W, H, GDT_FLOAT32, 0, 0) != 0) {
                        free(buf);
                        fprintf(stderr, "GDAL write float failed: %s\n", path);
                        return 1;
                    }
                    free(buf);
                }
            }
            if (strcmp(cases[c].name, "lzw_tiled_ovr") == 0) {
                const int ovr[2] = { 2, 4 };
                if (pGDALBuildOverviews(ds, "AVERAGE", 2, ovr, 0, NULL, NULL, NULL) != 0) {
                    fprintf(stderr, "GDALBuildOverviews failed: %s\n", path);
                    return 1;
                }
            }
            pGDALClose(ds);
        }

        void *rds = pGDALOpen(path, GA_READONLY);
        if (!rds) { fprintf(stderr, "GDALOpen failed: %s\n", path); return 1; }
        if (pGDALGetRasterXSize(rds) != W || pGDALGetRasterYSize(rds) != H ||
            pGDALGetRasterCount(rds) != cases[c].bands) {
            fprintf(stderr, "GDAL dims mismatch: %s\n", path);
            pGDALClose(rds);
            return 1;
        }
        double rgt[6] = {0};
        pGDALGetGeoTransform(rds, rgt);
        if (fabs(rgt[0] - gt[0]) > 1e-9 || fabs(rgt[1] - gt[1]) > 1e-9 ||
            fabs(rgt[3] - gt[3]) > 1e-9 || fabs(rgt[5] - gt[5]) > 1e-9) {
            fprintf(stderr, "GDAL GeoTransform mismatch: %s\n", path);
            pGDALClose(rds);
            return 1;
        }
        const char *rproj = pGDALGetProjectionRef(rds);
        if (!rproj || strstr(rproj, "WGS 84") == NULL) {
            fprintf(stderr, "GDAL ProjectionRef mismatch: %s (%s)\n", path, rproj ? rproj : "NULL");
            pGDALClose(rds);
            return 1;
        }
        for (int b = 1; b <= cases[c].bands; b++) {
            void *band = pGDALGetRasterBand(rds, b);
            if (strcmp(cases[c].name, "lzw_tiled_ovr") == 0 && pGDALGetOverviewCount(band) != 2) {
                fprintf(stderr, "GDAL overview count=%d expected=2 (%s)\n",
                        pGDALGetOverviewCount(band), path);
                pGDALClose(rds);
                return 1;
            }
            if (cases[c].dtype == GDT_BYTE) {
                uint8_t *buf = malloc((size_t)W * H);
                if (pGDALRasterIO(band, GF_READ, 0, 0, W, H, buf, W, H, GDT_BYTE, 0, 0) != 0) {
                    free(buf);
                    pGDALClose(rds);
                    return 1;
                }
                for (int y = 0; y < H; y++) {
                    for (int x = 0; x < W; x++) {
                        uint8_t exp = (uint8_t)((x * 5 + y * 9 + b * 17) & 0xff);
                        if (buf[y * W + x] != exp) {
                            fprintf(stderr, "GDAL byte mismatch %s (%d,%d) b=%d got=%u exp=%u\n",
                                    path, x, y, b, buf[y * W + x], exp);
                            free(buf);
                            pGDALClose(rds);
                            return 1;
                        }
                    }
                }
                free(buf);
            } else {
                float *buf = malloc((size_t)W * H * sizeof(float));
                if (pGDALRasterIO(band, GF_READ, 0, 0, W, H, buf, W, H, GDT_FLOAT32, 0, 0) != 0) {
                    free(buf);
                    pGDALClose(rds);
                    return 1;
                }
                for (int y = 0; y < H; y++) {
                    for (int x = 0; x < W; x++) {
                        float exp = 1.25f + 0.5f * (float)x - 0.125f * (float)y;
                        if (fabsf(buf[y * W + x] - exp) > 1e-5f) {
                            fprintf(stderr, "GDAL f32 mismatch %s (%d,%d) got=%f exp=%f\n",
                                    path, x, y, buf[y * W + x], exp);
                            free(buf);
                            pGDALClose(rds);
                            return 1;
                        }
                    }
                }
                free(buf);
            }
        }
        pGDALClose(rds);
    }
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 4) {
        fprintf(stderr, "usage: %s <dir> <write_tag> <read_tag>\n", argv[0]);
        return 2;
    }
    const char *dir = argv[1];
    const char *write_tag = argv[2];
    const char *read_tag = argv[3];
    if (test_libgeotiff(dir, write_tag, read_tag) != 0) return 1;
    if (test_gdal(dir, write_tag, read_tag) != 0) return 1;
    printf("ECOSYS_GEO_GDAL:write=%s,read=%s,ok=1\n", write_tag, read_tag);
    return 0;
}
