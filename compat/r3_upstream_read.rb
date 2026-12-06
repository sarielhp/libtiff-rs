#!/usr/bin/env ruby
# frozen_string_literal: true

# C source for the focused read-compatibility suite.
R3_API_SUITE_C = <<~'C_SUITE'
  /*
   * r3_api_suite.c -- focused upstream-derived read checks for libtiff.
   *
   * Generated and compiled by compat/r3_upstream_read.rb.  Link against the
   * system libtiff.so.6 and run once normally, once with LD_PRELOAD set to
   * the Rust replacement library.
   *
   * Every check prints exactly one line:
   *   PASS <name>
   *   FAIL <name>: <detail>
   */

  #include <stdio.h>
  #include <stdlib.h>
  #include <string.h>

  #include <tiffio.h>

  #define PATHBUF 2048

  static const char *g_root;
  static int g_total;
  static int g_failed;

  static const char *const MINISBLACK =
      "upstream/libtiff/test/images/minisblack-1c-8b.tiff";
  static const char *const RGB_STRIP =
      "upstream/libtiff/test/images/rgb-3c-8b.tiff";
  static const char *const QUAD_TILE =
      "upstream/libtiff/test/images/quad-tile.jpg.tiff";
  static const char *const TWO_IFDS =
      "upstream/libtiff/test/images/test_two_ifds.tif";
  static const char *const CUSTOM_DIR =
      "upstream/libtiff/test/images/custom_dir_EXIF_GPS.tiff";
  static const char *const LOOP_FIRST =
      "upstream/libtiff/test/images/test_ifd_loop_to_first.tif";
  static const char *const LOOP_SELF =
      "upstream/libtiff/test/images/test_ifd_loop_to_self.tif";
  static const char *const TILED_RGB =
      "upstream/image-tiff/tests/images/tiled-rgb-u8.tif";

  static void record(int ok, const char *name, const char *detail)
  {
      g_total++;
      if (ok)
          printf("PASS %s\n", name);
      else
      {
          g_failed++;
          printf("FAIL %s: %s\n", name, detail);
      }
      fflush(stdout);
  }

  static int make_path(char *dst, size_t size, const char *relative)
  {
      int written = snprintf(dst, size, "%s/%s", g_root, relative);
      return written > 0 && (size_t)written < size;
  }

  static TIFF *open_checked(const char *relative, const char *check_name)
  {
      char path[PATHBUF];
      char detail[PATHBUF + 64];
      TIFF *tif;

      if (!make_path(path, sizeof(path), relative))
      {
          record(0, check_name, "input path is too long");
          return NULL;
      }
      tif = TIFFOpen(path, "r");
      if (tif == NULL)
      {
          snprintf(detail, sizeof(detail), "TIFFOpen failed for %s", path);
          record(0, check_name, detail);
      }
      return tif;
  }

  /* (a) Open options. */

  static void check_open_options(void)
  {
      char path[PATHBUF];
      char detail[512];
      TIFFOpenOptions *opts;
      TIFF *tif;
      uint32_t width = 0;
      uint32_t height = 0;
      int width_ok;
      int height_ok;

      if (!make_path(path, sizeof(path), MINISBLACK))
      {
          record(0, "open_options_alloc", "input path is too long");
          return;
      }

      opts = TIFFOpenOptionsAlloc();
      record(opts != NULL, "open_options_alloc",
             "TIFFOpenOptionsAlloc returned NULL");
      if (opts == NULL)
          return;

      TIFFOpenOptionsSetMaxSingleMemAlloc(opts, 64 * 1024 * 1024);
      TIFFOpenOptionsSetMaxCumulatedMemAlloc(opts, 256 * 1024 * 1024);
      TIFFOpenOptionsSetWarnAboutUnknownTags(opts, 0);

      tif = TIFFOpenExt(path, "r", opts);
      snprintf(detail, sizeof(detail), "TIFFOpenExt returned NULL for %s", path);
      record(tif != NULL, "open_options_ext_open", detail);
      if (tif != NULL)
      {
          width_ok = TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &width);
          height_ok = TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &height);
          snprintf(detail, sizeof(detail),
                   "width=%u height=%u get_width=%d get_height=%d "
                   "(expected 157x151)",
                   width, height, width_ok, height_ok);
          record(width_ok == 1 && height_ok == 1 &&
                     width == 157 && height == 151,
                 "open_options_ext_geometry", detail);
          TIFFClose(tif);
      }

      TIFFOpenOptionsSetWarnAboutUnknownTags(opts, 1);
      tif = TIFFOpenExt(path, "r", opts);
      record(tif != NULL, "open_options_warn_unknown_tags",
             "TIFFOpenExt with WarnAboutUnknownTags returned NULL");
      if (tif != NULL)
          TIFFClose(tif);
      TIFFOpenOptionsFree(opts);

      opts = TIFFOpenOptionsAlloc();
      if (opts == NULL)
          return;
      TIFFOpenOptionsSetMaxSingleMemAlloc(opts, 1);
      TIFFOpenOptionsSetMaxCumulatedMemAlloc(opts, 1);
      tif = TIFFOpenExt(path, "r", opts);
      record(tif == NULL, "open_options_small_limit_rejected",
             "TIFFOpenExt unexpectedly succeeded with a 1-byte allocation limit");
      if (tif != NULL)
          TIFFClose(tif);
      TIFFOpenOptionsFree(opts);
  }

  /* (b) Directory navigation and custom IFDs. */

  static void check_two_ifds(void)
  {
      TIFF *tif = open_checked(TWO_IFDS, "dir_two_ifds_count");
      char detail[512];
      uint32_t ndirs;
      int read1;
      int last1;
      int read2;
      int set1;
      int set2;

      if (tif == NULL)
      {
          record(0, "dir_two_ifds_navigation", "TIFFOpen returned NULL");
          return;
      }
      ndirs = TIFFNumberOfDirectories(tif);
      snprintf(detail, sizeof(detail),
               "TIFFNumberOfDirectories=%u (expected 2)", ndirs);
      record(ndirs == 2, "dir_two_ifds_count", detail);

      read1 = TIFFReadDirectory(tif);
      last1 = TIFFLastDirectory(tif);
      read2 = TIFFReadDirectory(tif);
      set1 = TIFFSetDirectory(tif, 1);
      set2 = TIFFSetDirectory(tif, 2);
      snprintf(detail, sizeof(detail),
               "read=%d last=%d read_again=%d set1=%d set2=%d "
               "(expected 1,1,0,1,0)",
               read1, last1, read2, set1, set2);
      record(read1 == 1 && last1 == 1 && read2 == 0 &&
                 set1 == 1 && set2 == 0,
             "dir_two_ifds_navigation", detail);
      TIFFClose(tif);
  }

  static void check_loop_first(void)
  {
      TIFF *tif = open_checked(LOOP_FIRST, "dir_loop_first_count");
      char detail[512];
      uint32_t ndirs;
      int read1;
      int read2;
      int set1;
      int set2;

      if (tif == NULL)
      {
          record(0, "dir_loop_first_navigation", "TIFFOpen returned NULL");
          return;
      }
      ndirs = TIFFNumberOfDirectories(tif);
      snprintf(detail, sizeof(detail),
               "TIFFNumberOfDirectories=%u (expected 2)", ndirs);
      record(ndirs == 2, "dir_loop_first_count", detail);

      read1 = TIFFReadDirectory(tif);
      read2 = TIFFReadDirectory(tif);
      set1 = TIFFSetDirectory(tif, 1);
      set2 = TIFFSetDirectory(tif, 2);
      snprintf(detail, sizeof(detail),
               "read=%d read_again=%d set1=%d set2=%d (expected 1,0,1,0)",
               read1, read2, set1, set2);
      record(read1 == 1 && read2 == 0 && set1 == 1 && set2 == 0,
             "dir_loop_first_navigation", detail);
      TIFFClose(tif);
  }

  static void check_loop_self(void)
  {
      char path[PATHBUF];
      char detail[512];
      TIFF *tif;
      uint32_t ndirs;
      int read_once;
      int set_one;

      if (!make_path(path, sizeof(path), LOOP_SELF))
      {
          record(0, "dir_loop_self_open", "input path is too long");
          return;
      }
      tif = TIFFOpen(path, "r");
      snprintf(detail, sizeof(detail), "TIFFOpen returned NULL for %s", path);
      record(tif != NULL, "dir_loop_self_open", detail);
      if (tif == NULL)
      {
          record(0, "dir_loop_self_read", "TIFFOpen returned NULL");
          return;
      }
      ndirs = TIFFNumberOfDirectories(tif);
      read_once = TIFFReadDirectory(tif);
      set_one = TIFFSetDirectory(tif, 1);
      snprintf(detail, sizeof(detail),
               "TIFFNumberOfDirectories=%u read=%d set1=%d (expected 1,0,0)",
               ndirs, read_once, set_one);
      record(ndirs == 1 && read_once == 0 && set_one == 0,
             "dir_loop_self_read", detail);
      TIFFClose(tif);
  }

  static void check_custom_exif(TIFF *tif, toff_t exif_offset)
  {
      char detail[512];
      char *value = NULL;
      unsigned char *version = NULL;
      int read_ok;
      int date_ok;
      int version_ok;

      read_ok = TIFFReadEXIFDirectory(tif, exif_offset);
      date_ok = TIFFGetField(tif, EXIFTAG_DATETIMEORIGINAL, &value);
      version_ok = TIFFGetField(tif, EXIFTAG_EXIFVERSION, &version);
      snprintf(detail, sizeof(detail),
               "read=%d date_get=%d date=%s version_get=%d",
               read_ok, date_ok, (value != NULL) ? value : "(null)",
               version_ok);
      record(read_ok == 1 && date_ok == 1 && value != NULL &&
                 strcmp(value, "N13-String-13_ttttt") == 0 &&
                 version_ok == 1 && version != NULL &&
                 memcmp(version, "0231", 4) == 0,
             "dir_custom_exif_read", detail);
  }

  static void check_custom_gps(TIFF *tif, toff_t gps_offset)
  {
      char detail[512];
      char *lat_ref = NULL;
      char *lon_ref = NULL;
      void *latitudes = NULL;
      double *lat;
      int read_ok;
      int lat_ref_ok;
      int lon_ref_ok;
      int lat_ok;
      double first = -1.0;
      double second = -1.0;
      double third = -1.0;
      int values_ok;

      read_ok = TIFFReadGPSDirectory(tif, gps_offset);
      lat_ref_ok = TIFFGetField(tif, GPSTAG_LATITUDEREF, &lat_ref);
      lon_ref_ok = TIFFGetField(tif, GPSTAG_LONGITUDEREF, &lon_ref);
      lat_ok = TIFFGetField(tif, GPSTAG_LATITUDE, &latitudes);

      if (latitudes != NULL)
      {
          lat = (double *)latitudes;
          first = lat[0];
          second = lat[1];
          third = lat[2];
      }
      values_ok = lat_ok == 1 && latitudes != NULL &&
                  first > 0.14285 && first < 0.14286 &&
                  second > 61.2345 && second < 61.2346 &&
                  third > 61.9999 && third < 62.0001;

      snprintf(detail, sizeof(detail),
               "read=%d lat_ref=%s lon_ref=%s lat=%f,%f,%f "
               "(expected N,W and 0.142857,61.234568,62.000000)",
               read_ok, (lat_ref != NULL) ? lat_ref : "(null)",
               (lon_ref != NULL) ? lon_ref : "(null)",
               first, second, third);
      record(read_ok == 1 && lat_ref_ok == 1 && lat_ref != NULL &&
                 strcmp(lat_ref, "N") == 0 && lon_ref_ok == 1 &&
                 lon_ref != NULL && strcmp(lon_ref, "W") == 0 &&
                 values_ok,
             "dir_custom_gps_read", detail);
  }

  static void check_custom_dir(void)
  {
      TIFF *tif = open_checked(CUSTOM_DIR, "dir_custom_offsets");
      char detail[512];
      toff_t exif_offset = 0;
      toff_t gps_offset = 0;
      int exif_ok;
      int gps_ok;

      if (tif == NULL)
      {
          record(0, "dir_custom_exif_read", "TIFFOpen returned NULL");
          record(0, "dir_custom_gps_read", "TIFFOpen returned NULL");
          return;
      }
      exif_ok = TIFFGetField(tif, TIFFTAG_EXIFIFD, &exif_offset);
      gps_ok = TIFFGetField(tif, TIFFTAG_GPSIFD, &gps_offset);
      snprintf(detail, sizeof(detail),
               "EXIFIFD get=%d offset=%llu GPSIFD get=%d offset=%llu",
               exif_ok, (unsigned long long)exif_offset,
               gps_ok, (unsigned long long)gps_offset);
      record(exif_ok == 1 && gps_ok == 1 &&
                 exif_offset > 0 && gps_offset > 0,
             "dir_custom_offsets", detail);

      check_custom_exif(tif, exif_offset);
      check_custom_gps(tif, gps_offset);
      TIFFClose(tif);
  }

  static void check_directories(void)
  {
      check_two_ifds();
      check_loop_first();
      check_loop_self();
      check_custom_dir();
  }

  /* (c) RGBA conversion. */

  static void check_rgba_image(const char *relative, const char *check_name,
                               uint32_t expected_first, uint32_t expected_mid,
                               uint32_t expected_last)
  {
      TIFF *tif = open_checked(relative, check_name);
      TIFFRGBAImage image;
      char message[1024] = {0};
      char detail[512];
      uint32_t width = 0;
      uint32_t height = 0;
      uint32_t *raster;
      int begin_ok;
      int get_ok;
      size_t mid_index;
      size_t last_index;

      if (tif == NULL)
          return;
      TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &width);
      TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &height);
      begin_ok = TIFFRGBAImageBegin(&image, tif, 1, message);
      get_ok = 0;
      if (begin_ok == 1 && width > 0 && height > 0)
      {
          raster = (uint32_t *)calloc((size_t)width * height,
                                      sizeof(uint32_t));
          if (raster != NULL)
          {
              get_ok = TIFFRGBAImageGet(&image, raster, width, height);
              mid_index = (size_t)(height / 2) * width + width / 2;
              last_index = (size_t)width * height - 1;
              snprintf(detail, sizeof(detail),
                       "begin=%d get=%d first=%08x mid=%08x last=%08x "
                       "(expected %08x %08x %08x) message=%s",
                       begin_ok, get_ok, raster[0], raster[mid_index],
                       raster[last_index], expected_first, expected_mid,
                       expected_last, message);
              record(begin_ok == 1 && get_ok == 1 &&
                         raster[0] == expected_first &&
                         raster[mid_index] == expected_mid &&
                         raster[last_index] == expected_last,
                     check_name, detail);
              free(raster);
          }
          else
          {
              record(0, check_name, "calloc for RGBA raster failed");
          }
      }
      else
      {
          snprintf(detail, sizeof(detail),
                   "begin=%d width=%u height=%u message=%s",
                   begin_ok, width, height, message);
          record(0, check_name, detail);
      }
      if (begin_ok == 1)
          TIFFRGBAImageEnd(&image);
      TIFFClose(tif);
  }

  static void check_rgba_strip(void)
  {
      TIFF *tif = open_checked(RGB_STRIP, "rgba_strip_rgb");
      char detail[512];
      uint32_t width = 0;
      uint32_t rows = 0;
      uint32_t *raster;
      int read_ok;

      if (tif == NULL)
          return;
      TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &width);
      TIFFGetFieldDefaulted(tif, TIFFTAG_ROWSPERSTRIP, &rows);
      raster = (uint32_t *)calloc((size_t)width * rows, sizeof(uint32_t));
      if (raster == NULL)
      {
          record(0, "rgba_strip_rgb", "calloc for RGBA strip failed");
          TIFFClose(tif);
          return;
      }
      read_ok = TIFFReadRGBAStrip(tif, 0, raster);
      snprintf(detail, sizeof(detail),
               "read=%d first=%08x (expected 1 ff318a99)",
               read_ok, raster[0]);
      record(read_ok == 1 && raster[0] == 0xff318a99U,
             "rgba_strip_rgb", detail);
      free(raster);
      TIFFClose(tif);
  }

  static void check_rgba_tile(void)
  {
      TIFF *tif = open_checked(QUAD_TILE, "rgba_tile_jpeg");
      char detail[512];
      uint32_t width = 0;
      uint32_t height = 0;
      uint32_t *raster;
      int read_ok;

      if (tif == NULL)
          return;
      TIFFGetField(tif, TIFFTAG_TILEWIDTH, &width);
      TIFFGetField(tif, TIFFTAG_TILELENGTH, &height);
      raster = (uint32_t *)calloc((size_t)width * height, sizeof(uint32_t));
      if (raster == NULL)
      {
          record(0, "rgba_tile_jpeg", "calloc for RGBA tile failed");
          TIFFClose(tif);
          return;
      }
      read_ok = TIFFReadRGBATile(tif, 0, 0, raster);
      snprintf(detail, sizeof(detail),
               "read=%d first=%08x (expected 1 ff000200)",
               read_ok, raster[0]);
      record(read_ok == 1 && raster[0] == 0xff000200U,
             "rgba_tile_jpeg", detail);
      free(raster);
      TIFFClose(tif);
  }

  static void check_rgba(void)
  {
      check_rgba_image(RGB_STRIP, "rgba_image_rgb",
                       0xff25607bU, 0xff0d0f49U, 0xff699392U);
      check_rgba_strip();
      check_rgba_image(QUAD_TILE, "rgba_image_jpeg_tile",
                       0xff000000U, 0xffc7e875U, 0xff000000U);
      check_rgba_tile();
  }

  /* (d) Raw strip and tile reads. */

  static void check_raw_strip(void)
  {
      TIFF *tif = open_checked(RGB_STRIP, "raw_strip_size_rgb");
      char detail[512];
      uint64_t size;
      unsigned char *buffer;
      tmsize_t read_size;

      if (tif == NULL)
      {
          record(0, "raw_strip_read_rgb", "TIFFOpen returned NULL");
          return;
      }
      size = TIFFRawStripSize64(tif, 0);
      snprintf(detail, sizeof(detail),
               "TIFFRawStripSize64=%llu (expected 8007)",
               (unsigned long long)size);
      record(size == 8007U, "raw_strip_size_rgb", detail);

      if (size == 0 || size == (uint64_t)-1)
      {
          record(0, "raw_strip_read_rgb", "no usable raw strip size");
          TIFFClose(tif);
          return;
      }
      buffer = (unsigned char *)malloc((size_t)size);
      if (buffer == NULL)
      {
          record(0, "raw_strip_read_rgb", "malloc for raw strip failed");
          TIFFClose(tif);
          return;
      }
      read_size = TIFFReadRawStrip(tif, 0, buffer, (tmsize_t)size);
      snprintf(detail, sizeof(detail),
               "TIFFReadRawStrip=%lld first=%02x (expected 8007 and a2)",
               (long long)read_size, buffer[0]);
      record(read_size == (tmsize_t)size && buffer[0] == 0xa2U,
             "raw_strip_read_rgb", detail);
      free(buffer);
      TIFFClose(tif);
  }

  static void check_raw_tile(void)
  {
      TIFF *tif = open_checked(TILED_RGB, "raw_tile_read");
      char detail[512];
      uint64_t size;
      uint64_t raw_size;
      unsigned char *buffer;
      tmsize_t read_size;

      if (tif == NULL)
          return;
      size = TIFFTileSize64(tif);
      raw_size = TIFFRawStripSize64(tif, 0);
      buffer = (unsigned char *)malloc((size_t)((size > 0) ? size : 1));
      if (buffer == NULL)
      {
          record(0, "raw_tile_read", "malloc for raw tile failed");
          TIFFClose(tif);
          return;
      }
      read_size = TIFFReadRawTile(tif, 0, buffer, (tmsize_t)size);
      snprintf(detail, sizeof(detail),
               "TIFFReadRawTile=%lld first=%02x tilesize=%llu "
               "(expected 1310 and 80)",
               (long long)read_size, buffer[0],
               (unsigned long long)size);
      record(read_size == 1310 && buffer[0] == 0x80U,
             "raw_tile_read", detail);
      free(buffer);

      snprintf(detail, sizeof(detail),
               "TIFFRawStripSize64(tile 0)=%llu "
               "(expected first tile byte count 1310)",
               (unsigned long long)raw_size);
      record(raw_size == 1310U, "raw_strip_size_tiled", detail);
      TIFFClose(tif);
  }

  static void check_raw(void)
  {
      check_raw_strip();
      check_raw_tile();
  }

  /* (e) Field introspection and merging. */

  static void check_fields(void)
  {
      static const TIFFFieldInfo custom_info[] = {
          {65000, -1, -1, TIFF_ASCII, 0, 1, 1, "R3CustomTag"}};
      TIFF *tif = open_checked(MINISBLACK, "field_find_width");
      char detail[512];
      const TIFFField *field;
      const TIFFField *any_field;
      const TIFFField *custom_field;
      int merge_result;

      if (tif == NULL)
          return;

      field = TIFFFindField(tif, TIFFTAG_IMAGEWIDTH, TIFF_LONG);
      snprintf(detail, sizeof(detail),
               "TIFFFindField(ImageWidth,LONG)=%p tag=%u name=%s",
               (const void *)field,
               (field != NULL) ? TIFFFieldTag(field) : 0U,
               (field != NULL) ? TIFFFieldName(field) : "(null)");
      record(field != NULL && TIFFFieldTag(field) == TIFFTAG_IMAGEWIDTH &&
                 strcmp(TIFFFieldName(field), "ImageWidth") == 0,
             "field_find_width", detail);

      any_field = TIFFFindField(tif, TIFFTAG_IMAGEWIDTH, TIFF_ANY);
      snprintf(detail, sizeof(detail),
               "TIFFFindField(ImageWidth,ANY)=%p tag=%u name=%s",
               (const void *)any_field,
               (any_field != NULL) ? TIFFFieldTag(any_field) : 0U,
               (any_field != NULL) ? TIFFFieldName(any_field) : "(null)");
      record(any_field != NULL &&
                 TIFFFieldTag(any_field) == TIFFTAG_IMAGEWIDTH &&
                 strcmp(TIFFFieldName(any_field), "ImageWidth") == 0,
             "field_find_any", detail);

      merge_result = TIFFMergeFieldInfo(tif, custom_info, 1);
      snprintf(detail, sizeof(detail),
               "TIFFMergeFieldInfo returned %d (expected 0)", merge_result);
      record(merge_result == 0, "field_merge_return", detail);

      custom_field = TIFFFindField(tif, 65000, TIFF_ASCII);
      snprintf(detail, sizeof(detail),
               "TIFFFindField(65000,ASCII)=%p tag=%u name=%s",
               (const void *)custom_field,
               (custom_field != NULL) ? TIFFFieldTag(custom_field) : 0U,
               (custom_field != NULL) ? TIFFFieldName(custom_field) : "(null)");
      record(custom_field != NULL && TIFFFieldTag(custom_field) == 65000U &&
                 strcmp(TIFFFieldName(custom_field), "R3CustomTag") == 0,
             "field_merge_findable", detail);
      TIFFClose(tif);
  }

  int main(int argc, char **argv)
  {
      if (argc < 2)
      {
          fprintf(stderr, "usage: %s <repository-root>\n", argv[0]);
          return 2;
      }
      g_root = argv[1];
      g_total = 0;
      g_failed = 0;

      check_open_options();
      check_directories();
      check_rgba();
      check_raw();
      check_fields();

      printf("SUMMARY total=%d failed=%d\n", g_total, g_failed);
      return (g_failed == 0) ? 0 : 1;
  }
C_SUITE

# compat/r3_upstream_read.rb -- Milestone R3 upstream-derived read checks.
#
# Compiles the upstream raw_decode test and a focused C read-compatibility
# suite, then runs both against the system libtiff.so.6 and against the Rust
# replacement library via LD_PRELOAD.  Results are written to
# compat/r3_upstream_summary.json and compat/r3_upstream_report.md.
#
# The suite covers:
#   a) TIFFOpenOptions* and TIFFOpenExt on minisblack-1c-8b.tiff.
#   b) Directory navigation, IFD-loop handling, and EXIF/GPS custom IFDs.
#   c) TIFFRGBAImage* plus TIFFReadRGBAStrip / TIFFReadRGBATile.
#   d) TIFFReadRawStrip / TIFFReadRawTile / TIFFRawStripSize64.
#   e) TIFFFindField / TIFFMergeFieldInfo / TIFFFieldTag / TIFFFieldName.
#
# All generated files live under /tmp/sariel/libtiff/r3_upstream.

require 'fileutils'
require 'json'
require 'open3'

# Builds and runs the R3 upstream read compatibility checks.
module R3UpstreamRead
  ROOT = File.expand_path('..', __dir__)
  TMP_DIR = '/tmp/sariel/libtiff/r3_upstream'
  RUST_LIB = '/tmp/sariel/libtiff/libtiff.so.6'
  SUMMARY_PATH = File.join(ROOT, 'compat/r3_upstream_summary.json')
  REPORT_PATH = File.join(ROOT, 'compat/r3_upstream_report.md')
  RAW_DECODE_SOURCE = 'upstream/libtiff/test/raw_decode.c'
  RAW_DECODE_BINARY = File.join(TMP_DIR, 'raw_decode')
  SUITE_SOURCE = File.join(TMP_DIR, 'r3_api_suite.c')
  SUITE_BINARY = File.join(TMP_DIR, 'r3_api_suite')
  RAW_DECODE_SRCDIR = 'upstream/libtiff/test'
  SYSTEM_LIB_CANDIDATES = [
    '/usr/lib/x86_64-linux-gnu/libtiff.so.6',
    '/usr/lib64/libtiff.so.6',
    '/usr/lib/libtiff.so.6'
  ].freeze
  CHECK_PATTERN = /\A(PASS|FAIL) ([^:\s]+)(?::\s*(.*))?\z/

  SUITE_C_SOURCE = R3_API_SUITE_C

  class << self
    def main
      if %w[-h --help].include?(ARGV.first.to_s)
        print_usage
        return
      end
      abort "missing Rust library: #{RUST_LIB}" unless File.exist?(RUST_LIB)

      FileUtils.mkdir_p(TMP_DIR)
      compilation = compile_all
      runs = execute_runs
      document = build_document(compilation, runs)
      write_outputs(document)
      print_summary(document)
    end

    def print_usage
      puts 'Usage: compat/r3_upstream_read.rb'
      puts 'Runs upstream-derived TIFF read checks against system and Rust libtiff.'
      puts "Outputs: #{SUMMARY_PATH} and #{REPORT_PATH}"
    end

    def system_library
      @system_library ||= SYSTEM_LIB_CANDIDATES.find { |path| File.exist?(path) } ||
                          SYSTEM_LIB_CANDIDATES.first
    end

    def clean_env
      @clean_env ||= ENV.to_h.except('LD_PRELOAD', 'LD_LIBRARY_PATH')
    end

    def compile_all
      { 'raw_decode' => compile_raw_decode, 'r3_api_suite' => compile_api_suite }
    end

    def compile_raw_decode
      compile!('raw_decode', ['cc', '-O2', '-Iinclude',
                              '-Ifuzz/build-c-libtiff/libtiff',
                              RAW_DECODE_SOURCE, '-ltiff',
                              '-o', RAW_DECODE_BINARY])
    end

    def compile_api_suite
      File.write(SUITE_SOURCE, SUITE_C_SOURCE)
      compile!('r3_api_suite', ['cc', '-O2', '-Iinclude', SUITE_SOURCE,
                                '-ltiff', '-o', SUITE_BINARY])
    end

    def compile!(label, command, chdir: ROOT)
      _out, err, status = Open3.capture3(clean_env, *command, chdir: chdir)
      raise "#{label} compilation failed (exit #{status.exitstatus}):\n#{err}" unless status.success?

      { 'command' => command.join(' '), 'success' => true, 'stderr' => err.strip }
    end

    def execute_runs
      raw = run_variants([RAW_DECODE_BINARY], raw_decode_env)
      suite = run_variants([SUITE_BINARY, ROOT], clean_env)
      { 'raw_decode' => describe_raw_runs(raw),
        'r3_api_suite' => describe_suite_runs(suite) }
    end

    def raw_decode_env
      clean_env.merge('srcdir' => RAW_DECODE_SRCDIR)
    end

    def run_variants(command, base_env)
      { 'system' => capture(base_env, command),
        'rust' => capture(base_env.merge('LD_PRELOAD' => RUST_LIB), command) }
    end

    def capture(env, command, chdir: ROOT)
      out, err, status = Open3.capture3(env, *command, chdir: chdir)
      { 'command' => command.join(' '), 'exit_status' => status.exitstatus,
        'stdout' => out, 'stderr' => err }
    rescue SystemCallError => e
      { 'command' => command.join(' '), 'exit_status' => 127,
        'stdout' => '', 'stderr' => e.message }
    end

    def describe_raw_runs(runs)
      runs.transform_values { |run| run.merge('passed' => run['exit_status'].zero?) }
    end

    def describe_suite_runs(runs)
      runs.transform_values do |run|
        checks = parse_checks(run['stdout'])
        summary = tally(checks)
        passed = run['exit_status'].zero? && summary['total'].positive? &&
                 summary['failed'].zero?
        run.merge('checks' => checks, 'summary' => summary, 'passed' => passed)
      end
    end

    def parse_checks(stdout)
      stdout.each_line.filter_map do |line|
        match = CHECK_PATTERN.match(line.strip)
        next if match.nil?

        { 'name' => match[2], 'status' => match[1], 'detail' => match[3].to_s }
      end
    end

    def tally(checks)
      passed = checks.count { |check| check['status'] == 'PASS' }
      { 'total' => checks.size, 'passed' => passed,
        'failed' => checks.size - passed }
    end

    def divergences(system_checks, rust_checks)
      rust_by_name = rust_checks.to_h { |check| [check['name'], check] }
      system_checks.filter_map do |system|
        rust = rust_by_name[system['name']]
        next if rust && rust['status'] == system['status']

        { 'name' => system['name'], 'system' => system['status'],
          'system_detail' => system['detail'],
          'rust' => rust ? rust['status'] : 'MISSING',
          'rust_detail' => rust ? rust['detail'] : '' }
      end
    end

    def build_document(compilation, runs)
      suite = runs['r3_api_suite']
      raw = runs['raw_decode']
      { 'generated_by' => 'compat/r3_upstream_read.rb',
        'environment' => environment_info,
        'compilation' => compilation,
        'runs' => runs,
        'comparison' => comparison(suite, raw) }
    end

    def environment_info
      { 'source_root' => ROOT, 'tmp_dir' => TMP_DIR,
        'system_library' => system_library, 'rust_library' => RUST_LIB,
        'rust_library_exists' => File.exist?(RUST_LIB),
        'raw_decode_source' => RAW_DECODE_SOURCE }
    end

    def comparison(suite, raw)
      { 'system' => suite['system']['summary'],
        'rust' => suite['rust']['summary'],
        'raw_decode' => { 'system_passed' => raw['system']['passed'],
                          'rust_passed' => raw['rust']['passed'] },
        'divergences' => divergences(suite['system']['checks'],
                                     suite['rust']['checks']) }
    end

    def write_outputs(document)
      File.write(SUMMARY_PATH, "#{JSON.pretty_generate(document)}\n")
      File.write(REPORT_PATH, build_report(document))
    end

    def build_report(document)
      sections = [report_header(document), report_raw_decode(document),
                  report_suite(document), report_divergences(document)]
      "#{sections.join("\n")}\n"
    end

    def report_header(document)
      env = document['environment']
      <<~MARKDOWN
        # R3 upstream read compatibility report

        Generated by `compat/r3_upstream_read.rb`.

        | Item | Value |
        | --- | --- |
        | Source root | `#{env['source_root']}` |
        | System library | `#{env['system_library']}` |
        | Rust library | `#{env['rust_library']}` |
        | Rust library exists | #{env['rust_library_exists']} |
        | Temporary directory | `#{env['tmp_dir']}` |
      MARKDOWN
    end

    def report_raw_decode(document)
      raw = document['runs']['raw_decode']
      <<~MARKDOWN
        ## raw_decode

        Upstream `test/raw_decode.c` compares raw subsampled Cb/Cr clusters from
        the JPEG decoder against fixed expectations.

        | Library | Exit status | Result |
        | --- | --- | --- |
        | system | #{raw['system']['exit_status']} | #{raw['system']['passed'] ? 'PASS' : 'FAIL'} |
        | Rust | #{raw['rust']['exit_status']} | #{raw['rust']['passed'] ? 'PASS' : 'FAIL'} |

        ### raw_decode system stderr

        ```text
        #{raw['system']['stderr'].strip}
        ```

        ### raw_decode Rust stderr

        ```text
        #{raw['rust']['stderr'].strip}
        ```
      MARKDOWN
    end

    def report_suite(document)
      suite = document['runs']['r3_api_suite']
      <<~MARKDOWN
        ## r3_api_suite

        | Library | Total | Passed | Failed |
        | --- | --- | --- | --- |
        | system | #{suite['system']['summary']['total']} | #{suite['system']['summary']['passed']} | #{suite['system']['summary']['failed']} |
        | Rust | #{suite['rust']['summary']['total']} | #{suite['rust']['summary']['passed']} | #{suite['rust']['summary']['failed']} |

        ### Check results

        | Check | System | Rust | Rust failure detail |
        | --- | --- | --- | --- |
        #{check_rows(suite['system']['checks'], suite['rust']['checks'])}
      MARKDOWN
    end

    def check_rows(system_checks, rust_checks)
      rust_by_name = rust_checks.to_h { |check| [check['name'], check] }
      system_checks.map do |system|
        rust = rust_by_name[system['name']]
        status = rust ? rust['status'] : 'MISSING'
        detail = rust && rust['status'] == 'FAIL' ? markdown_cell(rust['detail']) : ''
        "| `#{system['name']}` | #{system['status']} | #{status} | #{detail} |"
      end.join("\n")
    end

    def report_divergences(document)
      rows = document['comparison']['divergences'].map do |entry|
        suffix = entry['rust_detail'].empty? ? '' : " (#{entry['rust_detail']})"
        "- `#{entry['name']}`: system=#{entry['system']}, Rust=#{entry['rust']}#{suffix}"
      end
      body = rows.empty? ? '- None.' : rows.join("\n")
      "## Divergences\n\n#{body}\n"
    end

    def markdown_cell(value)
      value.to_s.gsub('|', '\\|').gsub("\n", ' ').strip
    end

    def print_summary(document)
      raw = document['runs']['raw_decode']
      suite = document['runs']['r3_api_suite']
      puts "Wrote #{SUMMARY_PATH}"
      puts "Wrote #{REPORT_PATH}"
      puts "raw_decode: system=#{verdict(raw['system']['passed'])} " \
           "rust=#{verdict(raw['rust']['passed'])}"
      print_suite_summary('system', suite['system']['summary'])
      print_suite_summary('rust', suite['rust']['summary'])
      print_divergences(document['comparison']['divergences'])
      print_raw_stderr('system', raw['system']['stderr'])
      print_raw_stderr('rust', raw['rust']['stderr'])
    end

    def print_suite_summary(label, summary)
      puts "r3_api_suite #{label}: #{summary['passed']}/#{summary['total']} passed, " \
           "#{summary['failed']} failed"
    end

    def print_divergences(divergences)
      puts "divergences: #{divergences.size}"
      divergences.each do |entry|
        puts "  #{entry['name']}: system=#{entry['system']} rust=#{entry['rust']}"
      end
    end

    def print_raw_stderr(label, stderr)
      text = stderr.strip
      return if text.empty?

      puts "raw_decode #{label} stderr:"
      text.each_line { |line| puts "  #{line}" }
    end

    def verdict(passed)
      passed ? 'PASS' : 'FAIL'
    end
  end
end

R3UpstreamRead.main if __FILE__ == $PROGRAM_NAME
