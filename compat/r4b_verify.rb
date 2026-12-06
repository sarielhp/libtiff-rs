#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'json'
require 'open3'

ROOT = File.expand_path('..', __dir__)
LIB_PATH = '/tmp/sariel/libtiff/libtiff.so.6'
WORK_DIR = '/tmp/sariel/libtiff/r4b_verify'
SUMMARY_PATH = File.join(ROOT, 'compat/r4b_summary.json')

UPSTREAM_TESTS = [
  { name: 'defer_strile_writing', srcs: ['defer_strile_writing.c'] },
  { name: 'test_append_to_strip', srcs: ['test_append_to_strip.c'] },
  { name: 'test_signed_tags', srcs: ['test_signed_tags.c'] },
  { name: 'test_directory', srcs: ['test_directory.c'] },
  { name: 'custom_dir', srcs: ['custom_dir.c'] },
  { name: 'custom_dir_EXIF_231', srcs: ['custom_dir_EXIF_231.c'] }
].freeze

CROSS_ORACLE_C = <<~'C_CODE'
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

  static void fill_gray(uint8_t *buf, size_t n, uint32_t seed) {
      for (size_t i = 0; i < n; i++) {
          buf[i] = (uint8_t)((i * 29u + seed * 17u) & 0xffu);
      }
  }

  static int create_seed_file(const char *path, const char *mode, uint32_t seed) {
      TIFF *tif = TIFFOpen(path, mode);
      if (!tif) return 1;
      for (int page = 0; page < 2; page++) {
          TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 8);
          TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 4);
          TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
          TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
          TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
          TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_NONE);
          TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, 4);
          char desc[64];
          snprintf(desc, sizeof(desc), "seed-p%d-%u", page, seed);
          TIFFSetField(tif, TIFFTAG_IMAGEDESCRIPTION, desc);
          uint8_t buf[32];
          fill_gray(buf, sizeof(buf), seed + (uint32_t)page);
          if (TIFFWriteEncodedStrip(tif, 0, buf, sizeof(buf)) < 0) {
              TIFFClose(tif);
              return 2;
          }
          if (page == 0 && !TIFFWriteDirectory(tif)) {
              TIFFClose(tif);
              return 3;
          }
      }
      TIFFClose(tif);
      return 0;
  }

  static int mutate_append_and_update(const char *classic_path, const char *big_path) {
      TIFF *a = TIFFOpen(classic_path, "a");
      if (!a) return 10;
      TIFFSetField(a, TIFFTAG_IMAGEWIDTH, 8);
      TIFFSetField(a, TIFFTAG_IMAGELENGTH, 4);
      TIFFSetField(a, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(a, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(a, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      TIFFSetField(a, TIFFTAG_COMPRESSION, COMPRESSION_LZW);
      TIFFSetField(a, TIFFTAG_ROWSPERSTRIP, 4);
      TIFFSetField(a, TIFFTAG_IMAGEDESCRIPTION, "appended-p2");
      uint8_t buf[32];
      fill_gray(buf, sizeof(buf), 99);
      if (TIFFWriteEncodedStrip(a, 0, buf, sizeof(buf)) < 0) {
          TIFFClose(a);
          return 11;
      }
      TIFFClose(a);

      TIFF *ab = TIFFOpen(big_path, "a8");
      if (!ab) return 12;
      TIFFSetField(ab, TIFFTAG_IMAGEWIDTH, 8);
      TIFFSetField(ab, TIFFTAG_IMAGELENGTH, 4);
      TIFFSetField(ab, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(ab, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(ab, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      TIFFSetField(ab, TIFFTAG_COMPRESSION, COMPRESSION_ADOBE_DEFLATE);
      TIFFSetField(ab, TIFFTAG_ROWSPERSTRIP, 4);
      TIFFSetField(ab, TIFFTAG_IMAGEDESCRIPTION, "appended-big");
      fill_gray(buf, sizeof(buf), 77);
      if (TIFFWriteEncodedStrip(ab, 0, buf, sizeof(buf)) < 0) {
          TIFFClose(ab);
          return 13;
      }
      TIFFClose(ab);

      TIFF *u = TIFFOpen(classic_path, "r+");
      if (!u) return 14;
      TIFFSetField(u, TIFFTAG_IMAGEDESCRIPTION, "updated-p0");
      if (!TIFFRewriteDirectory(u)) {
          TIFFClose(u);
          return 15;
      }
      if (!TIFFUnlinkDirectory(u, 2)) {
          TIFFClose(u);
          return 16;
      }
      TIFFClose(u);
      return 0;
  }

  static int create_custom_and_exif_file(const char *path) {
      TIFF *tif = TIFFOpen(path, "w+");
      if (!tif) return 20;
      TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 8);
      TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 4);
      TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_NONE);
      TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, 4);
      TIFFDeferStrileArrayWriting(tif);
      TIFFWriteCheck(tif, 0, "cross_custom");
      if (!TIFFWriteDirectory(tif)) {
          TIFFClose(tif);
          return 21;
      }
      if (!TIFFSetDirectory(tif, 0)) {
          TIFFClose(tif);
          return 28;
      }
      uint8_t buf[32];
      fill_gray(buf, sizeof(buf), 55);
      if (TIFFWriteRawStrip(tif, 0, buf, 16) != 16 || TIFFWriteRawStrip(tif, 0, buf + 16, 16) != 16) {
          TIFFClose(tif);
          return 21;
      }
      if (!TIFFForceStrileArrayWriting(tif)) {
          TIFFClose(tif);
          return 22;
      }

      uint64_t exif_off = 0;
      if (TIFFCreateEXIFDirectory(tif) != 0) {
          TIFFClose(tif);
          return 23;
      }
      TIFFSetField(tif, EXIFTAG_EXPOSURETIME, 0.25);
      TIFFSetField(tif, EXIFTAG_SPECTRALSENSITIVITY, "EXIF-R4B");
      if (!TIFFWriteCustomDirectory(tif, &exif_off)) {
          TIFFClose(tif);
          return 24;
      }

      uint64_t gps_off = 0;
      if (TIFFCreateGPSDirectory(tif) != 0) {
          TIFFClose(tif);
          return 25;
      }
      TIFFSetField(tif, GPSTAG_VERSIONID, (uint8_t[]){2, 3, 0, 0});
      TIFFSetField(tif, GPSTAG_LATITUDEREF, "N");
      if (!TIFFWriteCustomDirectory(tif, &gps_off)) {
          TIFFClose(tif);
          return 26;
      }

      TIFFSetDirectory(tif, 0);
      TIFFSetField(tif, TIFFTAG_EXIFIFD, exif_off);
      TIFFSetField(tif, TIFFTAG_GPSIFD, gps_off);
      if (!TIFFRewriteDirectory(tif)) {
          TIFFClose(tif);
          return 27;
      }
      TIFFClose(tif);
      return 0;
  }

  static int verify_files(const char *classic_path, const char *big_path, const char *custom_path) {
      TIFF *c = TIFFOpen(classic_path, "r");
      if (!c) return 30;
      tdir_t nc = TIFFNumberOfDirectories(c);
      char *tmp = NULL;
      TIFFGetField(c, TIFFTAG_IMAGEDESCRIPTION, &tmp);
      char *desc0 = tmp ? strdup(tmp) : strdup("-");
      uint8_t s0[32] = {0}, s1[32] = {0};
      TIFFReadEncodedStrip(c, 0, s0, 32);
      TIFFSetDirectory(c, 1);
      tmp = NULL;
      TIFFGetField(c, TIFFTAG_IMAGEDESCRIPTION, &tmp);
      char *desc1 = tmp ? strdup(tmp) : strdup("-");
      TIFFReadEncodedStrip(c, 0, s1, 32);
      printf("classic dirs=%u d0=%s h0=%08x d1=%s h1=%08x\n",
             nc, desc0, fnv1a(s0, 32), desc1, fnv1a(s1, 32));
      free(desc0);
      free(desc1);
      TIFFClose(c);

      TIFF *b = TIFFOpen(big_path, "r");
      if (!b) return 31;
      tdir_t nb = TIFFNumberOfDirectories(b);
      TIFFSetDirectory(b, 2);
      tmp = NULL;
      uint8_t sb[32] = {0};
      TIFFGetField(b, TIFFTAG_IMAGEDESCRIPTION, &tmp);
      char *db = tmp ? strdup(tmp) : strdup("-");
      TIFFReadEncodedStrip(b, 0, sb, 32);
      printf("big dirs=%u d2=%s h2=%08x\n", nb, db, fnv1a(sb, 32));
      free(db);
      TIFFClose(b);

      TIFF *x = TIFFOpen(custom_path, "r");
      if (!x) return 32;
      uint8_t sx[32] = {0};
      TIFFReadRawStrip(x, 0, sx, 32);
      uint64_t ex_off = 0, gp_off = 0;
      TIFFGetField(x, TIFFTAG_EXIFIFD, &ex_off);
      TIFFGetField(x, TIFFTAG_GPSIFD, &gp_off);
      float exp_time = 0.0f;
      tmp = NULL;
      TIFFReadEXIFDirectory(x, ex_off);
      TIFFGetField(x, EXIFTAG_EXPOSURETIME, &exp_time);
      TIFFGetField(x, EXIFTAG_SPECTRALSENSITIVITY, &tmp);
      char *spec = tmp ? strdup(tmp) : strdup("-");
      tmp = NULL;
      TIFFReadGPSDirectory(x, gp_off);
      TIFFGetField(x, GPSTAG_LATITUDEREF, &tmp);
      char *latref = tmp ? strdup(tmp) : strdup("-");
      printf("custom hx=%08x exp=%.3f spec=%s lat=%s\n",
             fnv1a(sx, 32), (double)exp_time, spec, latref);
      free(spec);
      free(latref);
      TIFFClose(x);
      return 0;
  }

  int main(int argc, char **argv) {
      if (argc < 5) return 99;
      const char *cmd = argv[1];
      if (strcmp(cmd, "seed") == 0) {
          int r = create_seed_file(argv[2], "wl", 10);
          if (r) return r;
          return create_seed_file(argv[3], "w8l", 20);
      }
      if (strcmp(cmd, "mutate") == 0) {
          int r = mutate_append_and_update(argv[2], argv[3]);
          if (r) return r;
          return create_custom_and_exif_file(argv[4]);
      }
      if (strcmp(cmd, "verify") == 0) {
          return verify_files(argv[2], argv[3], argv[4]);
      }
      return 98;
  }
C_CODE

def run_cmd(cmd, env: {}, chdir: ROOT)
  Open3.capture3(env, *cmd, chdir: chdir)
end

def write_tif_config
  cfg = File.join(WORK_DIR, 'tif_config.h')
  File.write(cfg, "#pragma once\n#define HAVE_UNISTD_H 1\n")
end

def compile_upstream_test(spec)
  test_dir = File.join(ROOT, 'upstream/libtiff/test')
  inc_dir = File.join(ROOT, 'upstream/libtiff/libtiff')
  bin = File.join(WORK_DIR, spec[:name])
  srcs = spec[:srcs].map { |s| File.join(test_dir, s) }
  cmd = ['gcc', '-O2', "-I#{WORK_DIR}", "-I#{inc_dir}", "-I#{test_dir}", *srcs, '-o', bin, '-ltiff', '-lm']
  _out, err, st = run_cmd(cmd)
  raise "Compile failed for #{spec[:name]}: #{err}" unless st.success?

  bin
end

def run_upstream_suite
  results = []
  UPSTREAM_TESTS.each do |spec|
    bin = compile_upstream_test(spec)
    env = { 'LD_PRELOAD' => LIB_PATH }
    out, err, st = run_cmd([bin], env: env, chdir: WORK_DIR)
    results << {
      name: spec[:name],
      passed: st.success?,
      exit_code: st.exitstatus,
      stderr_tail: (out + err).lines.last(4).join
    }
  end
  results
end

def run_cross_oracle
  src = File.join(WORK_DIR, 'cross_oracle.c')
  bin = File.join(WORK_DIR, 'cross_oracle')
  File.write(src, CROSS_ORACLE_C)
  _o, err, st = run_cmd(['gcc', '-O2', src, '-o', bin, '-ltiff'])
  raise "Compile cross_oracle failed: #{err}" unless st.success?

  sys_files = %w[sys_classic.tif sys_big.tif sys_custom.tif].map { |f| File.join(WORK_DIR, f) }
  rust_files = %w[rust_classic.tif rust_big.tif rust_custom.tif].map { |f| File.join(WORK_DIR, f) }

  # System generates seed + mutates + verifies as reference
  run_or_fail([bin, 'seed', sys_files[0], sys_files[1], sys_files[2]], {})
  run_or_fail([bin, 'mutate', sys_files[0], sys_files[1], sys_files[2]], {})
  sys_verify = run_or_fail([bin, 'verify', *sys_files], {})

  # System generates seed, Rust (LD_PRELOAD) mutates/creates, System reads & verifies!
  preload = { 'LD_PRELOAD' => LIB_PATH }
  run_or_fail([bin, 'seed', rust_files[0], rust_files[1], rust_files[2]], {})
  run_or_fail([bin, 'mutate', rust_files[0], rust_files[1], rust_files[2]], preload)
  sys_reads_rust = run_or_fail([bin, 'verify', *rust_files], {})
  rust_reads_rust = run_or_fail([bin, 'verify', *rust_files], preload)

  {
    passed: sys_verify == sys_reads_rust && sys_verify == rust_reads_rust,
    system_reference: sys_verify.lines.map(&:strip),
    system_reads_rust: sys_reads_rust.lines.map(&:strip),
    rust_reads_rust: rust_reads_rust.lines.map(&:strip)
  }
end

def run_or_fail(cmd, env)
  out, err, st = run_cmd(cmd, env: env, chdir: WORK_DIR)
  raise "Command #{cmd.join(' ')} failed (#{st.exitstatus}): #{out}\n#{err}" unless st.success?

  out
end

FileUtils.rm_rf(WORK_DIR)
FileUtils.mkdir_p(WORK_DIR)
write_tif_config

upstream = run_upstream_suite
cross = run_cross_oracle

summary = {
  upstream_tests: upstream,
  upstream_passed: upstream.count { |r| r[:passed] },
  upstream_total: upstream.length,
  cross_oracle: cross
}
File.write(SUMMARY_PATH, "#{JSON.pretty_generate(summary)}\n")

puts "Upstream R4b tests: #{summary[:upstream_passed]}/#{summary[:upstream_total]} passed"
upstream.each { |r| puts "  #{r[:passed] ? 'PASS' : 'FAIL'} #{r[:name]} (exit #{r[:exit_code]})" }
puts "Cross-oracle R4b parity (System C <-> Rust LD_PRELOAD): #{cross[:passed] ? 'PASS' : 'FAIL'}"
cross[:system_reads_rust].each { |line| puts "  #{line}" }

exit(1) unless summary[:upstream_passed] == summary[:upstream_total] && cross[:passed]
