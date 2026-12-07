#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'open3'

ROOT = File.expand_path('..', __dir__)
RUST_LIB = '/tmp/sariel/libtiff/libtiff.so.6'
WORK_DIR = '/tmp/sariel/libtiff/r6d_suite'

def run_checked(cmd, env: {}, chdir: WORK_DIR)
  out, err, st = Open3.capture3(env, *cmd, chdir: chdir)
  abort("CMD FAILED #{cmd.join(' ')}: #{err}\n#{out}") unless st.success?
  out
end

def check_headers
  %w[tiff.h tiffio.h tiffvers.h tiffconf.h].each do |hdr|
    ours = File.read(File.join(ROOT, 'include', hdr))
    sys = File.read(File.join('/usr/include/x86_64-linux-gnu', hdr))
    abort("Header mismatch: #{hdr}") unless ours == sys
  end
  puts 'headers_exact_match: ok=true files=4'
end

def build_tag_shim(shim_path)
  src = File.read(File.join(ROOT, 'upstream/libtiff/libtiff/tif_dirinfo.c'))
  src = src.split('static const TIFFField exifFields[]', 2).first
  [
    /extern const TIFFFieldArray exifFieldArray;.*?\n/m,
    /extern const TIFFFieldArray gpsFieldArray;.*?\n/m,
    /static const TIFFFieldArray exifFieldArray;.*?\n/m,
    /static const TIFFFieldArray gpsFieldArray;.*?\n/m
  ].each { |pat| src.sub!(pat, '') }
  src.gsub!('(TIFFFieldArray *)&exifFieldArray', 'NULL')
  src.gsub!('(TIFFFieldArray *)&gpsFieldArray', 'NULL')
  src << "\nstatic const TIFFFieldArray tiffFieldArray = "
  src << "{ tfiatImage, 0, TIFFArrayCount(tiffFields), (TIFFField *)tiffFields };\n"
  src << "const TIFFFieldArray *_TIFFGetFields(void) { return (&tiffFieldArray); }\n"
  File.write(shim_path, src)
end

def verify_write_read_tags
  shim = File.join(WORK_DIR, 'tag_shim.c')
  bin = File.join(WORK_DIR, 'test_write_read_tags')
  build_tag_shim(shim)
  cmd = [
    'gcc', '-O2',
    "-I#{File.join(ROOT, 'upstream/libtiff/libtiff')}",
    "-I#{File.join(ROOT, 'fuzz/build-r3-c-libtiff/libtiff')}",
    File.join(ROOT, 'upstream/libtiff/test/test_write_read_tags.c'),
    shim, '-ltiff', '-lm', '-o', bin
  ]
  run_checked(cmd)
  %w[sys rust].each do |mode|
    sub = File.join(WORK_DIR, "wrt_#{mode}")
    FileUtils.mkdir_p(sub)
    env = mode == 'rust' ? { 'LD_PRELOAD' => RUST_LIB } : { 'LD_PRELOAD' => '' }
    run_checked([bin], env: env, chdir: sub)
    puts "test_write_read_tags_#{mode}: ok=true"
  end
end

def verify_cxx_streams
  src = File.join(WORK_DIR, 'test_cxx_stream.cpp')
  File.write(src, <<~CPP)
    #include <cassert>
    #include <cstdio>
    #include <sstream>
    #include <vector>
    #include "tiff.h"
    #include "tiffio.h"
    #include "tiffio.hxx"
    int main() {
        std::ostringstream oss(std::ios::binary);
        TIFF* w = TIFFStreamOpen("MemOut", &oss);
        assert(w && TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 32));
        assert(TIFFSetField(w, TIFFTAG_IMAGELENGTH, 16));
        assert(TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 8));
        assert(TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 3));
        assert(TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_RGB));
        assert(TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG));
        assert(TIFFSetField(w, TIFFTAG_COMPRESSION, COMPRESSION_LZW));
        std::vector<uint8_t> row(32 * 3);
        for (uint32_t y = 0; y < 16; ++y) {
            for (uint32_t x = 0; x < 32; ++x) {
                row[x * 3] = uint8_t(x * 7); row[x * 3 + 1] = uint8_t(y * 13); row[x * 3 + 2] = uint8_t(x ^ y);
            }
            assert(TIFFWriteScanline(w, row.data(), y, 0) == 1);
        }
        TIFFClose(w);
        std::istringstream iss(oss.str(), std::ios::binary);
        TIFF* r = TIFFStreamOpen("MemIn", &iss);
        assert(r);
        std::vector<uint32_t> rgba(32 * 16, 0);
        assert(TIFFReadRGBAImage(r, 32, 16, rgba.data(), 1) == 1);
        uint32_t h = 2166136261u;
        for (uint32_t v : rgba) { h ^= v; h *= 16777619u; }
        TIFFClose(r);
        std::printf("HASH=%08x\\n", h);
        return 0;
    }
  CPP
  b_sys = File.join(WORK_DIR, 'cxx_sys')
  b_rust = File.join(WORK_DIR, 'cxx_rust')
  run_checked(['g++', '-O2', '-I/usr/include/x86_64-linux-gnu', src, '-ltiff', '-ltiffxx', '-o', b_sys])
  run_checked(['g++', '-O2', "-I#{File.join(ROOT, 'include')}", src, '-L/tmp/sariel/libtiff', '-ltiff', '-ltiffxx',
               '-Wl,-rpath,/tmp/sariel/libtiff', '-o', b_rust])
  outs = [
    run_checked([b_sys], env: { 'LD_PRELOAD' => '' }).strip,
    run_checked([b_rust], env: { 'LD_PRELOAD' => '' }).strip,
    run_checked([b_sys], env: { 'LD_PRELOAD' => RUST_LIB }).strip
  ]
  abort("libtiffxx mismatch: #{outs.inspect}") unless outs.uniq.size == 1
  puts "libtiffxx_streams: ok=true #{outs.first}"
end

def build_gs_verifier
  src = File.join(WORK_DIR, 'verify_gs.c')
  bin = File.join(WORK_DIR, 'verify_gs')
  File.write(src, <<~C)
    #include <stdio.h>
    #include <stdlib.h>
    #include <stdint.h>
    #include "tiffio.h"
    int main(int argc, char** argv) {
        TIFF* t = TIFFOpen(argv[1], "r");
        if (!t) return 1;
        uint32_t hash = 2166136261u; int pages = 0;
        do {
            uint32_t h = 0;
            TIFFGetField(t, TIFFTAG_IMAGELENGTH, &h);
            tsize_t sl = TIFFScanlineSize(t);
            uint8_t* row = (uint8_t*)_TIFFmalloc(sl);
            for (uint32_t y = 0; y < h; ++y) {
                if (TIFFReadScanline(t, row, y, 0) < 0) return 1;
                for (tsize_t i = 0; i < sl; ++i) { hash ^= row[i]; hash *= 16777619u; }
            }
            _TIFFfree(row); pages++;
        } while (TIFFReadDirectory(t));
        TIFFClose(t);
        printf("PAGES=%d HASH=%08x\\n", pages, hash);
        return 0;
    }
  C
  run_checked(['gcc', '-O2', src, '-ltiff', '-o', bin])
  bin
end

def verify_ghostscript_file(vbin, dev, sys_tif, rust_tif)
  vals = [
    run_checked([vbin, sys_tif], env: { 'LD_PRELOAD' => '' }).strip,
    run_checked([vbin, rust_tif], env: { 'LD_PRELOAD' => '' }).strip,
    run_checked([vbin, sys_tif], env: { 'LD_PRELOAD' => RUST_LIB }).strip,
    run_checked([vbin, rust_tif], env: { 'LD_PRELOAD' => RUST_LIB }).strip
  ]
  abort("gs #{dev} 4-way mismatch: #{vals.inspect}") unless vals.uniq.size == 1
  vals.first
end

def verify_ghostscript
  ps_path = File.join(WORK_DIR, 'gs_test.ps')
  File.write(ps_path, <<~PS)
    %!PS-Adobe-3.0
    %%Pages: 2
    %%Page: 1 1
    0.2 0.4 0.8 setrgbcolor 20 20 120 80 rectfill
    0.9 0.1 0.2 setrgbcolor 60 60 90 90 rectfill
    0 setgray 10 10 moveto (Page1 TIFF Test) show showpage
    %%Page: 2 2
    0.1 0.8 0.3 setrgbcolor 10 40 160 60 rectfill
    0 setgray 0.1 0.1 0.1 0.2 setcmykcolor 50 100 70 70 rectfill showpage
  PS
  vbin = build_gs_verifier
  devs = %w[tiffg4 tiffg3 tiffg32d tiffcrle tifflzw tiffpack tiffgray tiff24nc tiff32nc tiff48nc tiff64nc]
  devs.each do |dev|
    s_out = File.join(WORK_DIR, "gs_#{dev}_sys.tif")
    r_out = File.join(WORK_DIR, "gs_#{dev}_rust.tif")
    run_checked(['gs', '-q', '-dNOPAUSE', '-dBATCH', "-sDEVICE=#{dev}", '-g160x160', '-r72',
                 "-sOutputFile=#{s_out}", ps_path], env: { 'LD_PRELOAD' => '' })
    run_checked(['gs', '-q', '-dNOPAUSE', '-dBATCH', "-sDEVICE=#{dev}", '-g160x160', '-r72',
                 "-sOutputFile=#{r_out}", ps_path], env: { 'LD_PRELOAD' => RUST_LIB })
    res = verify_ghostscript_file(vbin, dev, s_out, r_out)
    puts "gs_#{dev}: ok=true #{res}"
  end
  run_checked(['gs', '-q', '-dNOPAUSE', '-dBATCH', '-sDEVICE=tiffsep', '-g160x160', '-r72',
               "-sOutputFile=#{WORK_DIR}/gs_sep_sys_%d.tif", ps_path], env: { 'LD_PRELOAD' => '' })
  run_checked(['gs', '-q', '-dNOPAUSE', '-dBATCH', '-sDEVICE=tiffsep', '-g160x160', '-r72',
               "-sOutputFile=#{WORK_DIR}/gs_sep_rust_%d.tif", ps_path], env: { 'LD_PRELOAD' => RUST_LIB })
  sep_sys = Dir["#{WORK_DIR}/gs_sep_sys_*.tif"]
  sep_rust = Dir["#{WORK_DIR}/gs_sep_rust_*.tif"]
  abort('gs tiffsep file count mismatch') unless sep_sys.size == sep_rust.size && sep_sys.size == 10
  sep_sys.zip(sep_rust).each_with_index { |(sf, rf), idx| verify_ghostscript_file(vbin, "sep#{idx}", sf, rf) }
  puts "gs_tiffsep: ok=true files=#{sep_sys.size}"
end

def verify_c_oracle_binary(name, src_rel, flags)
  bin = File.join(WORK_DIR, name)
  run_checked(['gcc', '-O2', '-Wall', '-Wextra', *flags, File.join(ROOT, src_rel), '-ltiff', '-lm', '-o', bin])
  d_sys = File.join(WORK_DIR, "#{name}_sys")
  d_rust = File.join(WORK_DIR, "#{name}_rust")
  FileUtils.mkdir_p([d_sys, d_rust])
  sys_out = run_checked([bin, d_sys], env: { 'LD_PRELOAD' => '' }).strip
  rust_out = run_checked([bin, d_rust], env: { 'LD_PRELOAD' => RUST_LIB }).strip
  abort("#{name} parity mismatch:\nSYS:\n#{sys_out}\nRUST:\n#{rust_out}") unless sys_out == rust_out
  puts "#{name}: ok=true"
end

def main
  FileUtils.rm_rf(WORK_DIR)
  FileUtils.mkdir_p(WORK_DIR)
  check_headers
  verify_write_read_tags
  verify_cxx_streams
  verify_ghostscript
  verify_c_oracle_binary('r6d_mt_edge', 'compat/r6d_mt_edge.c', ['-pthread'])
  verify_c_oracle_binary('r6d_edge_oracle', 'compat/r6d_edge_oracle.c', [])
  puts 'ALL R6D EXTENDED COMPATIBILITY CHECKS PASSED'
end

main
