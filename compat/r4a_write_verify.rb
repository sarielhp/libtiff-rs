#!/usr/bin/env ruby
# frozen_string_literal: true

require 'digest'
require 'fileutils'
require 'json'
require 'open3'

ROOT = File.expand_path('..', __dir__)
LIB_PATH = '/tmp/sariel/libtiff/libtiff.so.6'
WORK_DIR = '/tmp/sariel/libtiff/r4a_verify'
SUMMARY_PATH = File.join(ROOT, 'compat/r4a_write_summary.json')

UPSTREAM_TESTS = [
  { name: 'ascii_tag', srcs: ['ascii_tag.c'] },
  { name: 'short_tag', srcs: ['short_tag.c', 'check_tag.c'] },
  { name: 'long_tag', srcs: ['long_tag.c', 'check_tag.c'] },
  { name: 'strip_rw', srcs: ['strip_rw.c', 'strip.c', 'test_arrays.c'] },
  { name: 'transferfunc', srcs: ['test_transferfunction_write_read.c'] }
].freeze

C_ORACLE_SOURCE = <<~'C_CODE'
  #include <fcntl.h>
  #include <stdint.h>
  #include <stdio.h>
  #include <stdlib.h>
  #include <string.h>
  #include <unistd.h>
  #include <tiffio.h>

  typedef struct MemBuf {
      uint8_t *data;
      size_t size;
      size_t cap;
      size_t pos;
  } MemBuf;

  static tmsize_t mem_read(thandle_t h, void *buf, tmsize_t len) {
      MemBuf *m = (MemBuf *)h;
      size_t avail = (m->pos < m->size) ? (m->size - m->pos) : 0;
      size_t n = ((size_t)len < avail) ? (size_t)len : avail;
      if (n > 0) memcpy(buf, m->data + m->pos, n);
      m->pos += n;
      return (tmsize_t)n;
  }

  static tmsize_t mem_write(thandle_t h, void *buf, tmsize_t len) {
      MemBuf *m = (MemBuf *)h;
      size_t need = m->pos + (size_t)len;
      if (need > m->cap) {
          size_t ncap = m->cap ? m->cap * 2 : 4096;
          while (ncap < need) ncap *= 2;
          m->data = (uint8_t *)realloc(m->data, ncap);
          m->cap = ncap;
      }
      memcpy(m->data + m->pos, buf, (size_t)len);
      m->pos += (size_t)len;
      if (m->pos > m->size) m->size = m->pos;
      return len;
  }

  static toff_t mem_seek(thandle_t h, toff_t off, int whence) {
      MemBuf *m = (MemBuf *)h;
      size_t next = 0;
      if (whence == SEEK_SET) next = (size_t)off;
      else if (whence == SEEK_CUR) next = m->pos + (size_t)off;
      else if (whence == SEEK_END) next = m->size + (size_t)off;
      m->pos = next;
      return (toff_t)m->pos;
  }

  static int mem_close(thandle_t h) { (void)h; return 0; }
  static toff_t mem_size(thandle_t h) { return (toff_t)((MemBuf *)h)->size; }

  static uint32_t fnv1a(const uint8_t *p, size_t n) {
      uint32_t h = 2166136261u;
      for (size_t i = 0; i < n; i++) {
          h ^= p[i];
          h *= 16777619u;
      }
      return h;
  }

  static void fill_pattern(uint8_t *buf, size_t n, uint32_t seed) {
      for (size_t i = 0; i < n; i++) {
          buf[i] = (uint8_t)((i * 17u + seed * 31u + (i >> 3)) & 0xffu);
      }
  }

  static int write_strip_file(const char *path, const char *mode,
                              uint16_t comp, uint16_t pred,
                              uint32_t w, uint32_t h, uint16_t spp, uint16_t bps) {
      TIFF *tif = TIFFOpen(path, mode);
      if (!tif) return 1;
      float wp[2] = {0.3127f, 0.3290f};
      float rbw[6] = {0.0f, 255.0f, 0.0f, 255.0f, 0.0f, 255.0f};
      uint16_t extra[1] = {EXTRASAMPLE_UNASSALPHA};
      TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, w);
      TIFFSetField(tif, TIFFTAG_IMAGELENGTH, h);
      TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, bps);
      TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, spp);
      TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, (spp >= 3) ? PHOTOMETRIC_RGB : PHOTOMETRIC_MINISBLACK);
      TIFFSetField(tif, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
      TIFFSetField(tif, TIFFTAG_COMPRESSION, comp);
      if (pred > 1) TIFFSetField(tif, TIFFTAG_PREDICTOR, pred);
      if (spp == 4) TIFFSetField(tif, TIFFTAG_EXTRASAMPLES, 1, extra);
      TIFFSetField(tif, TIFFTAG_ROWSPERSTRIP, 5);
      TIFFSetField(tif, TIFFTAG_IMAGEDESCRIPTION, "c-oracle-write-test");
      TIFFSetField(tif, TIFFTAG_XRESOLUTION, 300.0);
      TIFFSetField(tif, TIFFTAG_WHITEPOINT, wp);
      TIFFSetField(tif, TIFFTAG_REFERENCEBLACKWHITE, rbw);
      TIFFSetField(tif, TIFFTAG_PAGENUMBER, 0, 1);

      tmsize_t rbytes = TIFFScanlineSize(tif);
      uint8_t *row = (uint8_t *)calloc(1, (size_t)rbytes);
      for (uint32_t y = 0; y < h; y++) {
          fill_pattern(row, (size_t)rbytes, y + comp);
          if (TIFFWriteScanline(tif, row, y, 0) < 0) {
              free(row);
              TIFFClose(tif);
              return 2;
          }
      }
      free(row);
      TIFFClose(tif);
      return 0;
  }

  static int write_tiled_multipage(const char *path) {
      TIFF *tif = TIFFOpen(path, "wb");
      if (!tif) return 1;
      /* Page 0: tiled RGB LZW predictor=2 */
      TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 29);
      TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 21);
      TIFFSetField(tif, TIFFTAG_TILEWIDTH, 16);
      TIFFSetField(tif, TIFFTAG_TILELENGTH, 16);
      TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 3);
      TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB);
      TIFFSetField(tif, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
      TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_LZW);
      TIFFSetField(tif, TIFFTAG_PREDICTOR, 2);

      tmsize_t tsz = TIFFTileSize(tif);
      uint8_t *tbuf = (uint8_t *)calloc(1, (size_t)tsz);
      uint32_t nt = TIFFNumberOfTiles(tif);
      for (uint32_t t = 0; t < nt; t++) {
          fill_pattern(tbuf, (size_t)tsz, t + 77);
          if (TIFFWriteEncodedTile(tif, t, tbuf, tsz) != tsz) {
              free(tbuf);
              TIFFClose(tif);
              return 2;
          }
      }
      free(tbuf);
      if (!TIFFWriteDirectory(tif)) { TIFFClose(tif); return 3; }

      /* Page 1: f32 Deflate Predictor=3 + TIFFFlush + UnsetField */
      TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 13);
      TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 9);
      TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 32);
      TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(tif, TIFFTAG_SAMPLEFORMAT, SAMPLEFORMAT_IEEEFP);
      TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_DEFLATE);
      TIFFSetField(tif, TIFFTAG_PREDICTOR, 3);
      TIFFSetField(tif, TIFFTAG_IMAGEDESCRIPTION, "remove-me");
      TIFFUnsetField(tif, TIFFTAG_IMAGEDESCRIPTION);
      float *frow = (float *)calloc(13, sizeof(float));
      for (uint32_t y = 0; y < 9; y++) {
          for (uint32_t x = 0; x < 13; x++) frow[x] = (float)y * 0.5f - (float)x * 0.25f;
          if (TIFFWriteScanline(tif, frow, y, 0) < 0) {
              free(frow);
              TIFFClose(tif);
              return 4;
          }
      }
      free(frow);
      TIFFFlush(tif);
      TIFFClose(tif);
      return 0;
  }

  static int verify_read(const char *path, uint32_t *hash_out) {
      TIFF *tif = TIFFOpen(path, "r");
      if (!tif) return 1;
      uint32_t total_hash = 2166136261u;
      do {
          uint32_t w = 0, h = 0;
          TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &w);
          TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &h);
          total_hash ^= w * 13u + h * 29u;
          if (TIFFIsTiled(tif)) {
              tmsize_t tsz = TIFFTileSize(tif);
              uint8_t *buf = (uint8_t *)calloc(1, (size_t)tsz);
              uint32_t nt = TIFFNumberOfTiles(tif);
              for (uint32_t t = 0; t < nt; t++) {
                  tmsize_t n = TIFFReadEncodedTile(tif, t, buf, tsz);
                  if (n < 0) { free(buf); TIFFClose(tif); return 2; }
                  total_hash ^= fnv1a(buf, (size_t)n);
              }
              free(buf);
          } else {
              tmsize_t rsz = TIFFScanlineSize(tif);
              uint8_t *buf = (uint8_t *)calloc(1, (size_t)rsz);
              for (uint32_t y = 0; y < h; y++) {
                  if (TIFFReadScanline(tif, buf, y, 0) < 0) { free(buf); TIFFClose(tif); return 3; }
                  total_hash ^= fnv1a(buf, (size_t)rsz);
              }
              free(buf);
          }
      } while (TIFFReadDirectory(tif));
      TIFFClose(tif);
      *hash_out = total_hash;
      return 0;
  }

  static int test_client_and_fd(const char *dir) {
      MemBuf mem = {0};
      TIFF *tif = TIFFClientOpen("mem.tif", "w", &mem, mem_read, mem_write, mem_seek, mem_close, mem_size, NULL, NULL);
      if (!tif) return 1;
      TIFFSetField(tif, TIFFTAG_IMAGEWIDTH, 8);
      TIFFSetField(tif, TIFFTAG_IMAGELENGTH, 4);
      TIFFSetField(tif, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(tif, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(tif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      TIFFSetField(tif, TIFFTAG_COMPRESSION, COMPRESSION_PACKBITS);
      uint8_t row[8] = {1, 1, 1, 2, 3, 4, 4, 4};
      for (uint32_t y = 0; y < 4; y++) TIFFWriteScanline(tif, row, y, 0);
      TIFFClose(tif);

      char mem_path[1024];
      snprintf(mem_path, sizeof(mem_path), "%s/client_mem.tif", dir);
      FILE *fp = fopen(mem_path, "wb");
      fwrite(mem.data, 1, mem.size, fp);
      fclose(fp);
      free(mem.data);

      char fd_path[1024];
      snprintf(fd_path, sizeof(fd_path), "%s/fd_open.tif", dir);
      int fd = open(fd_path, O_RDWR | O_CREAT | O_TRUNC, 0644);
      if (fd < 0) return 2;
      TIFF *fdtif = TIFFFdOpen(fd, fd_path, "w");
      if (!fdtif) { close(fd); return 3; }
      TIFFSetField(fdtif, TIFFTAG_IMAGEWIDTH, 8);
      TIFFSetField(fdtif, TIFFTAG_IMAGELENGTH, 4);
      TIFFSetField(fdtif, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(fdtif, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(fdtif, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      TIFFSetField(fdtif, TIFFTAG_COMPRESSION, COMPRESSION_LZW);
      for (uint32_t y = 0; y < 4; y++) TIFFWriteScanline(fdtif, row, y, 0);
      TIFFClose(fdtif);
      return 0;
  }

  int main(int argc, char **argv) {
      if (argc < 3) return 99;
      if (strcmp(argv[1], "write") == 0) {
          const char *dir = argv[2];
          char p[1024];
          struct { const char *name; const char *mode; uint16_t comp; uint16_t pred; uint16_t spp; uint16_t bps; } cases[] = {
              {"strip_none_le", "wl", COMPRESSION_NONE, 1, 3, 8},
              {"strip_lzw_be", "wb", COMPRESSION_LZW, 2, 3, 8},
              {"strip_deflate_w8", "w8", COMPRESSION_DEFLATE, 2, 4, 8},
              {"strip_packbits", "w", COMPRESSION_PACKBITS, 1, 1, 16},
              {"strip_zstd", "wl", COMPRESSION_ZSTD, 1, 3, 8},
          };
          for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
              snprintf(p, sizeof(p), "%s/%s.tif", dir, cases[i].name);
              int rc = write_strip_file(p, cases[i].mode, cases[i].comp, cases[i].pred, 25, 19, cases[i].spp, cases[i].bps);
              if (rc != 0) { fprintf(stderr, "write %s rc=%d\n", cases[i].name, rc); return 10 + (int)i; }
          }
          snprintf(p, sizeof(p), "%s/tiled_multipage.tif", dir);
          if (write_tiled_multipage(p) != 0) { fprintf(stderr, "write tiled_multipage failed\n"); return 20; }
          if (test_client_and_fd(dir) != 0) { fprintf(stderr, "client/fd write failed\n"); return 30; }
          return 0;
      } else if (strcmp(argv[1], "read") == 0) {
          const char *dir = argv[2];
          const char *names[] = {"strip_none_le", "strip_lzw_be", "strip_deflate_w8", "strip_packbits", "strip_zstd", "tiled_multipage", "client_mem", "fd_open"};
          char p[1024];
          for (size_t i = 0; i < sizeof(names) / sizeof(names[0]); i++) {
              uint32_t h = 0;
              snprintf(p, sizeof(p), "%s/%s.tif", dir, names[i]);
              int rc = verify_read(p, &h);
              if (rc != 0) { fprintf(stderr, "read %s rc=%d\n", names[i], rc); return 40 + (int)i; }
              printf("%s=%08x\n", names[i], h);
          }
          return 0;
      }
      return 98;
  }
C_CODE

PILLOW_SAVE_PY = <<~PY
  import hashlib, sys
  from PIL import Image

  out_dir = sys.argv[1]
  rgb = Image.effect_mandelbrot((47, 35), (-2.0, -1.2, 1.0, 1.2), 32).convert("RGB")
  rgba = rgb.convert("RGBA")
  gray = rgb.convert("L")
  bw = gray.point(lambda v: 255 if v > 120 else 0, mode="1")
  pal = rgb.convert("P", palette=Image.Palette.ADAPTIVE, colors=16)

  cases = [
      ("pil_raw_rgb.tif", rgb, {"compression": "raw"}),
      ("pil_lzw_rgb.tif", rgb, {"compression": "tiff_lzw"}),
      ("pil_deflate_rgba.tif", rgba, {"compression": "tiff_deflate"}),
      ("pil_packbits_gray.tif", gray, {"compression": "packbits"}),
      ("pil_g4_bw.tif", bw, {"compression": "group4"}),
      ("pil_lzw_pal.tif", pal, {"compression": "tiff_lzw"}),
  ]
  for name, im, kw in cases:
      im.save(f"{out_dir}/{name}", format="TIFF", **kw)

  frames = [rgb, rgb.transpose(Image.Transpose.FLIP_LEFT_RIGHT), gray.convert("RGB")]
  frames[0].save(
      f"{out_dir}/pil_multipage.tif",
      format="TIFF",
      save_all=True,
      append_images=frames[1:],
      compression="tiff_lzw",
  )
  print("SAVED", len(cases) + 1)
PY

PILLOW_CHECK_PY = <<~PY
  import hashlib, json, sys
  from PIL import Image, ImageSequence

  out_dir = sys.argv[1]
  names = [
      "pil_raw_rgb.tif",
      "pil_lzw_rgb.tif",
      "pil_deflate_rgba.tif",
      "pil_packbits_gray.tif",
      "pil_g4_bw.tif",
      "pil_lzw_pal.tif",
      "pil_multipage.tif",
  ]
  res = {}
  for name in names:
      im = Image.open(f"{out_dir}/{name}")
      frame_hashes = []
      for frame in ImageSequence.Iterator(im):
          frame.load()
          h = hashlib.sha256(frame.tobytes()).hexdigest()
          frame_hashes.append({"mode": frame.mode, "size": list(frame.size), "sha256": h})
      res[name] = frame_hashes
  print(json.dumps(res, sort_keys=True))
PY

def run_cmd(cmd, env: {}, chdir: nil)
  opts = chdir ? { chdir: chdir } : {}
  stdout, stderr, status = Open3.capture3(env, *cmd, **opts)
  { ok: status.success?, code: status.exitstatus, stdout: stdout, stderr: stderr }
end

def build_pdf_bytes
  o1 = "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n"
  o2 = "2 0 obj\n<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>\nendobj\n"
  o3 = "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 80] /Contents 4 0 R >>\nendobj\n"
  s1 = "1 0 0 rg 8 8 64 64 re f\n"
  o4 = "4 0 obj\n<< /Length #{s1.bytesize} >>\nstream\n#{s1}endstream\nendobj\n"
  o5 = "5 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 80] /Contents 6 0 R >>\nendobj\n"
  s2 = "0 0.6 0.2 rg 12 12 56 56 re f\n"
  o6 = "6 0 obj\n<< /Length #{s2.bytesize} >>\nstream\n#{s2}endstream\nendobj\n"
  objs = [o1, o2, o3, o4, o5, o6]
  hdr = "%PDF-1.4\n"
  body = +''
  offs = objs.map do |o|
    pos = hdr.bytesize + body.bytesize
    body << o
    pos
  end
  xref_off = hdr.bytesize + body.bytesize
  xref = "xref\n0 #{objs.size + 1}\n0000000000 65535 f \n"
  offs.each { |off| xref << format("%010d 00000 n \n", off) }
  "#{hdr}#{body}#{xref}trailer\n<< /Size #{objs.size + 1} /Root 1 0 R >>\nstartxref\n#{xref_off}\n%%EOF\n"
end

def check_symbol_map
  res = run_cmd(['ruby', '/tmp/sariel/libtiff/qwen4_bench/check_map.rb'])
  abort("Symbol map check failed:\n#{res[:stdout]}\n#{res[:stderr]}") unless res[:ok]
  res[:stdout].strip
end

def run_upstream_tests
  dir = File.join(WORK_DIR, 'upstream')
  FileUtils.mkdir_p(dir)
  File.write(File.join(dir, 'tif_config.h'), "#define HAVE_UNISTD_H 1\n#define HAVE_STDINT_H 1\n")
  preload = { 'LD_PRELOAD' => LIB_PATH }

  UPSTREAM_TESTS.map do |spec|
    bin = File.join(dir, spec[:name])
    srcs = spec[:srcs].map { |s| File.join(ROOT, 'upstream/libtiff/test', s) }
    comp = run_cmd(['gcc', '-O2', "-I#{dir}", "-I#{File.join(ROOT, 'include')}",
                    "-I#{File.join(ROOT, 'upstream/libtiff/test')}", *srcs, '-ltiff', '-o', bin])
    abort("Compile failed for #{spec[:name]}: #{comp[:stderr]}") unless comp[:ok]
    run = run_cmd([bin], env: preload, chdir: dir)
    { name: spec[:name], ok: run[:ok], code: run[:code] }
  end
end

def run_c_cross_oracle
  dir = File.join(WORK_DIR, 'c_oracle')
  rust_dir = File.join(dir, 'rust_written')
  sys_dir = File.join(dir, 'sys_written')
  FileUtils.mkdir_p([rust_dir, sys_dir])

  src_path = File.join(dir, 'c_oracle_write.c')
  bin_path = File.join(dir, 'c_oracle_write')
  File.write(src_path, C_ORACLE_SOURCE)
  comp = run_cmd(['gcc', '-O2', "-I#{File.join(ROOT, 'include')}", src_path, '-ltiff', '-o', bin_path])
  abort("Compile failed for c_oracle_write: #{comp[:stderr]}") unless comp[:ok]

  preload = { 'LD_PRELOAD' => LIB_PATH }
  w_rust = run_cmd([bin_path, 'write', rust_dir], env: preload)
  w_sys = run_cmd([bin_path, 'write', sys_dir])
  abort("Write oracle failed: rust=#{w_rust} sys=#{w_sys}") unless w_rust[:ok] && w_sys[:ok]

  # Cross-matrix: System reads Rust-written files; Rust reads System-written files!
  sys_reads_rust = run_cmd([bin_path, 'read', rust_dir])
  rust_reads_rust = run_cmd([bin_path, 'read', rust_dir], env: preload)
  rust_reads_sys = run_cmd([bin_path, 'read', sys_dir], env: preload)
  sys_reads_sys = run_cmd([bin_path, 'read', sys_dir])

  ok = [sys_reads_rust, rust_reads_rust, rust_reads_sys, sys_reads_sys].all? { |r| r[:ok] } &&
       sys_reads_rust[:stdout] == sys_reads_sys[:stdout] &&
       rust_reads_rust[:stdout] == sys_reads_sys[:stdout] &&
       rust_reads_sys[:stdout] == sys_reads_sys[:stdout]
  { ok: ok, hashes: sys_reads_rust[:stdout].lines.map(&:strip) }
end

def verify_pillow_writes
  dir = File.join(WORK_DIR, 'pillow')
  rust_dir = File.join(dir, 'rust')
  sys_dir = File.join(dir, 'sys')
  FileUtils.mkdir_p([rust_dir, sys_dir])
  save_py = File.join(dir, 'save.py')
  check_py = File.join(dir, 'check.py')
  File.write(save_py, PILLOW_SAVE_PY)
  File.write(check_py, PILLOW_CHECK_PY)

  preload = { 'LD_PRELOAD' => LIB_PATH }
  s_rust = run_cmd(['python3', save_py, rust_dir], env: preload)
  s_sys = run_cmd(['python3', save_py, sys_dir])
  abort("Pillow save failed: rust=#{s_rust} sys=#{s_sys}") unless s_rust[:ok] && s_sys[:ok]

  # System libtiff opens both outputs cleanly and compares pixel SHA256.
  c_rust = run_cmd(['python3', check_py, rust_dir])
  c_sys = run_cmd(['python3', check_py, sys_dir])
  abort("Pillow check failed: rust=#{c_rust} sys=#{c_sys}") unless c_rust[:ok] && c_sys[:ok]

  rust_map = JSON.parse(c_rust[:stdout])
  sys_map = JSON.parse(c_sys[:stdout])
  mismatches = rust_map.keys.reject { |k| rust_map[k] == sys_map[k] }
  { ok: mismatches.empty?, count: rust_map.size, mismatches: mismatches }
end

def hash_file_pixels(path)
  py = 'import hashlib, json, sys; from PIL import Image; im=Image.open(sys.argv[1]); im.load(); ' \
       "print(json.dumps({'mode':im.mode,'size':list(im.size),'sha':hashlib.sha256(im.tobytes()).hexdigest()}))"
  res = run_cmd(['python3', '-c', py, path])
  abort("Pixel inspect failed on #{path}: #{res[:stderr]}") unless res[:ok]
  JSON.parse(res[:stdout])
end

def verify_imagemagick_writes
  dir = File.join(WORK_DIR, 'imagemagick')
  FileUtils.mkdir_p(dir)
  preload = { 'LD_PRELOAD' => LIB_PATH }
  specs = [
    ['none', ['-size', '41x29', 'gradient:navy-gold', '-compress', 'None']],
    ['lzw', ['-size', '41x29', 'gradient:crimson-white', '-compress', 'LZW']],
    ['zip', ['-size', '41x29', 'gradient:teal-black', '-compress', 'Zip']],
    ['tiled_lzw', ['-size', '45x37', 'gradient:red-blue', '-compress', 'LZW', '-define', 'tiff:tile-geometry=16x16']],
    ['g4_bw', ['-size', '40x30', 'pattern:checkerboard', '-monochrome', '-compress', 'Group4']]
  ]

  results = specs.map do |name, args|
    rust_p = File.join(dir, "rust_#{name}.tif")
    sys_p = File.join(dir, "sys_#{name}.tif")
    r_w = run_cmd(['magick', *args, rust_p], env: preload)
    s_w = run_cmd(['magick', *args, sys_p])
    ok = r_w[:ok] && s_w[:ok] && hash_file_pixels(rust_p) == hash_file_pixels(sys_p)
    { name: name, ok: ok }
  end
  { ok: results.all? { |r| r[:ok] }, cases: results }
end

def verify_poppler_writes
  dir = File.join(WORK_DIR, 'poppler')
  FileUtils.mkdir_p(dir)
  pdf_path = File.join(dir, 'sample.pdf')
  File.binwrite(pdf_path, build_pdf_bytes)
  preload = { 'LD_PRELOAD' => LIB_PATH }

  schemes = [nil, 'lzw', 'deflate', 'packbits']
  results = schemes.map do |comp|
    tag = comp || 'default'
    extra = comp ? ['-tiffcompression', comp] : []
    r_pref = File.join(dir, "rust_#{tag}")
    s_pref = File.join(dir, "sys_#{tag}")
    r_run = run_cmd(['pdftoppm', '-tiff', '-r', '72', *extra, pdf_path, r_pref], env: preload)
    s_run = run_cmd(['pdftoppm', '-tiff', '-r', '72', *extra, pdf_path, s_pref])
    p1_ok = hash_file_pixels("#{r_pref}-1.tif") == hash_file_pixels("#{s_pref}-1.tif")
    p2_ok = hash_file_pixels("#{r_pref}-2.tif") == hash_file_pixels("#{s_pref}-2.tif")
    { compression: tag, ok: r_run[:ok] && s_run[:ok] && p1_ok && p2_ok }
  end
  { ok: results.all? { |r| r[:ok] }, cases: results }
end

FileUtils.rm_rf(WORK_DIR)
FileUtils.mkdir_p(WORK_DIR)

summary = {
  symbol_map: check_symbol_map,
  upstream_c: run_upstream_tests,
  c_oracle: run_c_cross_oracle,
  pillow: verify_pillow_writes,
  imagemagick: verify_imagemagick_writes,
  poppler: verify_poppler_writes
}

File.write(SUMMARY_PATH, "#{JSON.pretty_generate(summary)}\n")
puts JSON.pretty_generate(summary)

all_ok = summary[:upstream_c].all? { |t| t[:ok] } &&
         summary[:c_oracle][:ok] &&
         summary[:pillow][:ok] &&
         summary[:imagemagick][:ok] &&
         summary[:poppler][:ok]
abort('R4a verification failed!') unless all_ok
puts 'ALL R4A CHECKS PASSED'
