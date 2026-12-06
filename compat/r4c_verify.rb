#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'json'
require 'open3'

ROOT = File.expand_path('..', __dir__)
LIB_PATH = '/tmp/sariel/libtiff/libtiff.so.6'
WORK_DIR = '/tmp/sariel/libtiff/r4c_verify'
CORPUS_DIR = '/tmp/sariel/libtiff/r3p_corpora/libtiffpic'
SUMMARY_PATH = File.join(ROOT, 'compat/r4c_summary.json')

UPSTREAM_TESTS = [
  { name: 'rewrite_tag', srcs: ['rewrite_tag.c'] },
  { name: 'test_IFD_enlargement', srcs: ['test_IFD_enlargement.c'] },
  { name: 'test_ifd_loop_detection', srcs: ['test_ifd_loop_detection.c'] },
  { name: 'test_RGBAImage', srcs: ['test_RGBAImage.c'] },
  { name: 'defer_strile_loading', srcs: ['defer_strile_loading.c'] },
  { name: 'testtypes', srcs: ['testtypes.c'] }
].freeze

CODEC_ORACLE_C = <<~'C_CODE'
  #include <math.h>
  #include <stdint.h>
  #include <stdio.h>
  #include <stdlib.h>
  #include <string.h>
  #include <tiffio.h>

  static uint32_t fnv1a(const uint8_t *p, size_t n) {
      uint32_t h = 2166136261u;
      for (size_t i = 0; i < n; i++) {
          h ^= p[i];
          h *= 16777619u;
      }
      return h;
  }

  static void make_rgb(uint8_t *buf, uint32_t w, uint32_t h) {
      for (uint32_t y = 0; y < h; y++) {
          for (uint32_t x = 0; x < w; x++) {
              size_t i = ((size_t)y * w + x) * 3;
              buf[i]     = (uint8_t)((x * 255u) / (w > 1 ? w - 1 : 1));
              buf[i + 1] = (uint8_t)((y * 255u) / (h > 1 ? h - 1 : 1));
              buf[i + 2] = (uint8_t)(((x + y) * 127u) / ((w + h) > 2 ? (w + h - 2) : 1));
          }
      }
  }

  static int write_jpeg_gray(const char *path) {
      const uint32_t w = 37, h = 29;
      TIFF *tif = TIFFOpen(path, "w");
      if (!tif) return 1;
      TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, w);
      TIFFSetField(tif, TIFFTAG_IMAGELENGTH, h);
      TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_JPEG);
      TIFFSetField(tif, TIFFTAG_JPEGQUALITY, 90);
      TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, h);
      uint8_t *buf = malloc((size_t)w * h);
      for (uint32_t y = 0; y < h; y++)
          for (uint32_t x = 0; x < w; x++)
              buf[y * w + x] = (uint8_t)(((x + y) * 255u) / (w + h - 2));
      int ok = TIFFWriteEncodedStrip(tif, 0, buf, (tmsize_t)(w * h)) > 0;
      free(buf);
      TIFFClose(tif);
      return ok ? 0 : 1;
  }

  static int write_jpeg_color(const char *path, int tiled, int ycbcr) {
      const uint32_t w = 32, h = 32;
      TIFF *tif = TIFFOpen(path, "w");
      if (!tif) return 1;
      TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, w);
      TIFFSetField(tif, TIFFTAG_IMAGELENGTH, h);
      TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 3);
      TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(tif, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
      TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_JPEG);
      TIFFSetField(tif, TIFFTAG_JPEGQUALITY, 90);
      if (ycbcr) {
          TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_YCBCR);
          TIFFSetField(tif, TIFFTAG_JPEGCOLORMODE, JPEGCOLORMODE_RGB);
      } else {
          TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
      }
      uint8_t *buf = malloc((size_t)w * h * 3);
      make_rgb(buf, w, h);
      int ok = 1;
      if (tiled) {
          TIFFSetField(tif, TIFFTAG_TILEWIDTH, 16);
          TIFFSetField(tif, TIFFTAG_TILELENGTH, 16);
          uint8_t tile[16 * 16 * 3];
          for (uint32_t ty = 0; ty < h; ty += 16) {
              for (uint32_t tx = 0; tx < w; tx += 16) {
                  for (uint32_t r = 0; r < 16; r++)
                      memcpy(tile + r * 48, buf + ((ty + r) * w + tx) * 3, 48);
                  if (TIFFWriteTile(tif, tile, tx, ty, 0, 0) < 0) ok = 0;
              }
          }
      } else {
          TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, h);
          ok = TIFFWriteEncodedStrip(tif, 0, buf, (tmsize_t)(w * h * 3)) > 0;
      }
      free(buf);
      TIFFClose(tif);
      return ok ? 0 : 1;
  }

  static int write_lossless_ext(const char *path, uint16_t comp) {
      const uint32_t w = 64, h = 24;
      TIFF *tif = TIFFOpen(path, "w");
      if (!tif) return 1;
      TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, w);
      TIFFSetField(tif, TIFFTAG_IMAGELENGTH, h);
      TIFFSetField(tif, TIFFTAG_COMPRESSION, comp);
      TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, h);
      int ok = 0;
      if (comp == COMPRESSION_WEBP) {
          TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 4);
          TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
          TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
          TIFFSetField(tif, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
          uint8_t *buf = malloc((size_t)w * h * 4);
          for (size_t i = 0; i < (size_t)w * h; i++) {
              buf[i * 4 + 0] = (uint8_t)(i * 11u);
              buf[i * 4 + 1] = (uint8_t)(i * 23u);
              buf[i * 4 + 2] = (uint8_t)(i * 37u);
              buf[i * 4 + 3] = 255;
          }
          ok = TIFFWriteEncodedStrip(tif, 0, buf, (tmsize_t)(w * h * 4)) > 0;
          free(buf);
      } else {
          TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
          TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 1);
          TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISWHITE);
          tmsize_t rlen = TIFFScanlineSize(tif);
          uint8_t *buf = malloc((size_t)rlen * h);
          for (uint32_t y = 0; y < h; y++)
              for (tmsize_t x = 0; x < rlen; x++)
                  buf[y * (size_t)rlen + (size_t)x] = (uint8_t)((y * 3u + (uint32_t)x) ^ 0x5Au);
          ok = TIFFWriteEncodedStrip(tif, 0, buf, rlen * (tmsize_t)h) > 0;
          free(buf);
      }
      TIFFClose(tif);
      return ok ? 0 : 1;
  }

  static int verify_jpeg_file(const char *path, int ycbcr_expected) {
      TIFF *tif = TIFFOpen(path, "r");
      if (!tif) return 1;
      uint32_t w = 0, h = 0;
      uint16_t spp = 1;
      TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &w);
      TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &h);
      TIFFGetField(tif, TIFFTAG_SAMPLESPERPIXEL, &spp);
      uint32_t *rgba = calloc((size_t)w * h, sizeof(uint32_t));
      int ok = TIFFReadRGBAImageOriented(tif, w, h, rgba, ORIENTATION_TOPLEFT, 0);
      int max_diff = 0;
      if (ok && spp == 1) {
          for (uint32_t y = 0; y < h; y++) {
              for (uint32_t x = 0; x < w; x++) {
                  int exp = (int)(((x + y) * 255u) / (w + h - 2));
                  int got = (int)TIFFGetR(rgba[y * w + x]);
                  int d = abs(exp - got);
                  if (d > max_diff) max_diff = d;
              }
          }
      } else if (ok && spp == 3) {
          uint8_t *ref = malloc((size_t)w * h * 3);
          make_rgb(ref, w, h);
          for (uint32_t i = 0; i < w * h; i++) {
              uint32_t p = rgba[i];
              int d0 = abs((int)ref[i * 3] - (int)TIFFGetR(p));
              int d1 = abs((int)ref[i * 3 + 1] - (int)TIFFGetG(p));
              int d2 = abs((int)ref[i * 3 + 2] - (int)TIFFGetB(p));
              if (d0 > max_diff) max_diff = d0;
              if (d1 > max_diff) max_diff = d1;
              if (d2 > max_diff) max_diff = d2;
          }
          free(ref);
      }
      (void)ycbcr_expected;
      printf("jpeg path=%s ok=%d max_diff=%d\n", path, ok, max_diff);
      free(rgba);
      TIFFClose(tif);
      return (ok && max_diff <= 15) ? 0 : 1;
  }

  static int verify_lossless_file(const char *path, uint16_t comp) {
      TIFF *tif = TIFFOpen(path, "r");
      if (!tif) return 1;
      uint32_t w = 0, h = 0;
      TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &w);
      TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &h);
      tmsize_t ssz = TIFFStripSize(tif);
      uint8_t *buf = malloc((size_t)ssz);
      tmsize_t n = TIFFReadEncodedStrip(tif, 0, buf, ssz);
      uint32_t got_hash = n > 0 ? fnv1a(buf, (size_t)n) : 0;
      uint32_t exp_hash = 0;
      if (comp == COMPRESSION_WEBP) {
          uint8_t *exp = malloc((size_t)w * h * 4);
          for (size_t i = 0; i < (size_t)w * h; i++) {
              exp[i * 4 + 0] = (uint8_t)(i * 11u);
              exp[i * 4 + 1] = (uint8_t)(i * 23u);
              exp[i * 4 + 2] = (uint8_t)(i * 37u);
              exp[i * 4 + 3] = 255;
          }
          exp_hash = fnv1a(exp, (size_t)w * h * 4);
          free(exp);
      } else {
          tmsize_t rlen = TIFFScanlineSize(tif);
          uint8_t *exp = malloc((size_t)rlen * h);
          for (uint32_t y = 0; y < h; y++)
              for (tmsize_t x = 0; x < rlen; x++)
                  exp[y * (size_t)rlen + (size_t)x] = (uint8_t)((y * 3u + (uint32_t)x) ^ 0x5Au);
          exp_hash = fnv1a(exp, (size_t)rlen * h);
          free(exp);
      }
      printf("lossless comp=%u got=%08x exp=%08x\n", comp, got_hash, exp_hash);
      free(buf);
      TIFFClose(tif);
      return (n == ssz && got_hash == exp_hash) ? 0 : 1;
  }

  static int dump_rgba(const char *src, const char *out_bin) {
      TIFF *tif = TIFFOpen(src, "r");
      if (!tif) return 1;
      uint32_t w = 0, h = 0;
      TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &w);
      TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &h);
      uint32_t *rgba = calloc((size_t)w * h, sizeof(uint32_t));
      int ok = TIFFReadRGBAImageOriented(tif, w, h, rgba, ORIENTATION_TOPLEFT, 0);
      FILE *fp = fopen(out_bin, "wb");
      if (fp && ok) fwrite(rgba, 4, (size_t)w * h, fp);
      if (fp) fclose(fp);
      printf("rgba %s w=%u h=%u ok=%d fnv=%08x\n", src, w, h, ok, fnv1a((uint8_t *)rgba, (size_t)w * h * 4));
      free(rgba);
      TIFFClose(tif);
      return ok ? 0 : 1;
  }

  int main(int argc, char **argv) {
      if (argc < 3) return 2;
      if (strcmp(argv[1], "write_all") == 0) {
          const char *dir = argv[2];
          char p[512];
          int err = 0;
          snprintf(p, sizeof(p), "%s/jpg_gray.tif", dir); err |= write_jpeg_gray(p);
          snprintf(p, sizeof(p), "%s/jpg_rgb.tif", dir);  err |= write_jpeg_color(p, 0, 0);
          snprintf(p, sizeof(p), "%s/jpg_ycbcr.tif", dir); err |= write_jpeg_color(p, 0, 1);
          snprintf(p, sizeof(p), "%s/jpg_tile.tif", dir); err |= write_jpeg_color(p, 1, 1);
          snprintf(p, sizeof(p), "%s/ext_webp.tif", dir); err |= write_lossless_ext(p, COMPRESSION_WEBP);
          snprintf(p, sizeof(p), "%s/ext_rle.tif", dir);  err |= write_lossless_ext(p, COMPRESSION_CCITTRLE);
          snprintf(p, sizeof(p), "%s/ext_fax3.tif", dir); err |= write_lossless_ext(p, COMPRESSION_CCITTFAX3);
          return err;
      }
      if (strcmp(argv[1], "verify_all") == 0) {
          const char *dir = argv[2];
          char p[512];
          int err = 0;
          snprintf(p, sizeof(p), "%s/jpg_gray.tif", dir); err |= verify_jpeg_file(p, 0);
          snprintf(p, sizeof(p), "%s/jpg_rgb.tif", dir);  err |= verify_jpeg_file(p, 0);
          snprintf(p, sizeof(p), "%s/jpg_ycbcr.tif", dir); err |= verify_jpeg_file(p, 1);
          snprintf(p, sizeof(p), "%s/jpg_tile.tif", dir); err |= verify_jpeg_file(p, 1);
          snprintf(p, sizeof(p), "%s/ext_webp.tif", dir); err |= verify_lossless_file(p, COMPRESSION_WEBP);
          snprintf(p, sizeof(p), "%s/ext_rle.tif", dir);  err |= verify_lossless_file(p, COMPRESSION_CCITTRLE);
          snprintf(p, sizeof(p), "%s/ext_fax3.tif", dir); err |= verify_lossless_file(p, COMPRESSION_CCITTFAX3);
          return err;
      }
      if (strcmp(argv[1], "dump_rgba") == 0 && argc >= 4) {
          return dump_rgba(argv[2], argv[3]);
      }
      return 2;
  }
C_CODE

def run_cmd(cmd, env: {}, chdir: ROOT)
  Open3.capture3(env, *cmd, chdir: chdir)
end

def write_tif_config
  inc_dir = File.join(ROOT, 'upstream/libtiff/libtiff')
  conf = File.join(inc_dir, 'tiffconf.h')
  dst = File.join(WORK_DIR, 'tif_config.h')
  body = File.exist?(conf) ? File.read(conf) : ''
  File.write(
    dst,
    "#{body}\n#define HAVE_UNISTD_H 1\n#define HAVE_FCNTL_H 1\n" \
    "#define TIFF_SIZE_FORMAT \"zu\"\n#define TIFF_SSIZE_FORMAT \"zd\"\n"
  )
end

def compile_test(name, srcs)
  test_dir = File.join(ROOT, 'upstream/libtiff/test')
  inc_dir = File.join(ROOT, 'upstream/libtiff/libtiff')
  bin = File.join(WORK_DIR, name)
  src_paths = srcs.map { |s| File.join(test_dir, s) }
  cmd = [
    'gcc', '-O2', "-DSOURCE_DIR=\"#{test_dir}\"",
    "-I#{WORK_DIR}", "-I#{inc_dir}", "-I#{test_dir}",
    *src_paths, '-o', bin, '-ltiff', '-lm'
  ]
  _out, err, st = run_cmd(cmd)
  raise "Compile failed for #{name}: #{err}" unless st.success?

  bin
end

def run_upstream_tests
  preload = { 'LD_PRELOAD' => LIB_PATH }
  UPSTREAM_TESTS.map do |spec|
    bin = compile_test(spec[:name], spec[:srcs])
    out, err, st = run_cmd([bin], env: preload, chdir: WORK_DIR)
    {
      name: spec[:name],
      passed: st.success?,
      exit_code: st.exitstatus,
      tail: (out + err).lines.last(3).join
    }
  end
end

def run_codec_oracle
  src = File.join(WORK_DIR, 'codec_oracle.c')
  bin = File.join(WORK_DIR, 'codec_oracle')
  File.write(src, CODEC_ORACLE_C)
  _o, err, st = run_cmd(['gcc', '-O2', src, '-o', bin, '-ltiff', '-lm'])
  raise "Compile codec_oracle failed: #{err}" unless st.success?

  preload = { 'LD_PRELOAD' => LIB_PATH }
  out_dir = File.join(WORK_DIR, 'out')
  FileUtils.mkdir_p(out_dir)

  _o1, e1, st1 = run_cmd([bin, 'write_all', out_dir], env: preload, chdir: WORK_DIR)
  raise "Rust write_all failed: #{e1}" unless st1.success?

  out_sys, err_sys, st_sys = run_cmd([bin, 'verify_all', out_dir], env: {}, chdir: WORK_DIR)
  out_rust, err_rust, st_rust = run_cmd([bin, 'verify_all', out_dir], env: preload, chdir: WORK_DIR)
  {
    passed: st_sys.success? && st_rust.success?,
    system_reads_rust: (out_sys + err_sys).lines.map(&:strip),
    rust_reads_rust: (out_rust + err_rust).lines.map(&:strip)
  }
end

def compare_corpus_file(bin, filename, max_tol, valid_rows = nil)
  path = File.join(CORPUS_DIR, filename)
  sys_bin = File.join(WORK_DIR, "sys_#{filename}.rgba")
  rust_bin = File.join(WORK_DIR, "rust_#{filename}.rgba")
  _, _, st1 = run_cmd([bin, 'dump_rgba', path, sys_bin], env: {}, chdir: WORK_DIR)
  _, _, st2 = run_cmd([bin, 'dump_rgba', path, rust_bin], env: { 'LD_PRELOAD' => LIB_PATH }, chdir: WORK_DIR)
  return { name: filename, passed: false, max_diff: -1 } unless st1.success? && st2.success?

  sys_bytes = File.binread(sys_bin).bytes
  rust_bytes = File.binread(rust_bin).bytes
  if valid_rows
    cap = valid_rows * 4
    sys_bytes = sys_bytes.first(cap)
    rust_bytes = rust_bytes.first(cap)
  end
  diff = sys_bytes.length == rust_bytes.length ? max_byte_diff(sys_bytes, rust_bytes) : 255
  { name: filename, passed: diff <= max_tol, max_diff: diff, bytes: sys_bytes.length }
end

def max_byte_diff(left, right)
  best = 0
  left.each_index do |i|
    d = (left[i] - right[i]).abs
    best = d if d > best
  end
  best
end

def run_corpus_rgba_checks
  bin = File.join(WORK_DIR, 'codec_oracle')
  # text.tif (1512x359) has a truncated trailing strip starting at scanline 320 in the corpus fixture;
  # verify all 320 valid scanlines (320 * 1512 pixels) match bit-for-bit.
  targets = [
    ['text.tif', 0, 320 * 1512],
    ['quad-tile.tif', 0, nil],
    ['fax2d.tif', 0, nil],
    ['g3test.tif', 0, nil],
    ['off_luv24.tif', 1, nil],
    ['off_luv32.tif', 1, nil]
  ]
  targets.map { |name, tol, rows| compare_corpus_file(bin, name, tol, rows) }
end

def run_pillow_roundtrips
  py = <<~PY
    from PIL import Image
    import io, numpy as np
    rng = np.random.default_rng(7)
    for fmt, mode, size in [
        ("tiff_jpeg", "RGB", (37, 29)),
        ("tiff_jpeg", "L", (33, 21)),
        ("webp", "RGB", (24, 18)),
        ("group4", "1", (64, 32)),
        ("group3", "1", (64, 32)),
        ("tiff_deflate", "RGBA", (32, 24)),
        ("tiff_lzw", "RGB", (32, 24)),
    ]:
        if mode == "1":
            arr = (rng.integers(0, 2, (size[1], size[0])) * 255).astype(np.uint8)
            im = Image.fromarray(arr).convert("1")
        else:
            c = len(mode)
            arr = rng.integers(0, 256, (size[1], size[0], c) if c > 1 else (size[1], size[0]), dtype=np.uint8)
            im = Image.fromarray(arr, mode)
        buf = io.BytesIO()
        im.save(buf, format="TIFF", compression=fmt)
        buf.seek(0)
        im2 = Image.open(buf)
        im2.load()
        assert im2.size == size and im2.mode == mode
        print(f"OK {fmt} {mode}")
  PY
  out, err, st = run_cmd(['python3', '-c', py], env: { 'LD_PRELOAD' => LIB_PATH }, chdir: WORK_DIR)
  { passed: st.success?, lines: out.lines.map(&:strip), stderr: err }
end

FileUtils.rm_rf(WORK_DIR)
FileUtils.mkdir_p(WORK_DIR)
write_tif_config

upstream = run_upstream_tests
codecs = run_codec_oracle
corpus = run_corpus_rgba_checks
pillow = run_pillow_roundtrips

summary = {
  upstream_tests: upstream,
  upstream_passed: upstream.count { |r| r[:passed] },
  upstream_total: upstream.length,
  codec_cross_oracle: codecs,
  corpus_rgba: corpus,
  pillow_roundtrips: pillow
}
File.write(SUMMARY_PATH, "#{JSON.pretty_generate(summary)}\n")

puts "Upstream R4c tests: #{summary[:upstream_passed]}/#{summary[:upstream_total]} passed"
upstream.each { |r| puts "  #{r[:passed] ? 'PASS' : 'FAIL'} #{r[:name]} (exit #{r[:exit_code]})" }
puts "Codec cross-oracle (Rust write -> C & Rust read): #{codecs[:passed] ? 'PASS' : 'FAIL'}"
codecs[:system_reads_rust].each { |l| puts "  #{l}" }
puts 'Corpus RGBA checks:'
corpus.each { |r| puts "  #{r[:passed] ? 'PASS' : 'FAIL'} #{r[:name]} (max_diff=#{r[:max_diff]})" }
puts "Pillow save+load roundtrips: #{pillow[:passed] ? 'PASS' : 'FAIL'} (#{pillow[:lines].length} cases)"

all_ok = summary[:upstream_passed] == summary[:upstream_total] &&
         codecs[:passed] &&
         corpus.all? { |r| r[:passed] } &&
         pillow[:passed]
exit(1) unless all_ok
