#!/usr/bin/env ruby
# frozen_string_literal: true

require 'digest'
require 'fileutils'
require 'json'
require 'open3'

module R8PackageVerify
  ROOT = File.expand_path('..', __dir__).freeze
  STAGE = '/tmp/sariel/libtiff/pkg_stage' # tmp-exempt: project scratch staging prefix
  WORK = '/tmp/sariel/libtiff/pkg_verify' # tmp-exempt: project scratch test directory
  SYS_INC = '/usr/include/x86_64-linux-gnu'
  SYS_SO = '/usr/lib/x86_64-linux-gnu/libtiff.so.6'
  SYS_CXX_SO = '/usr/lib/x86_64-linux-gnu/libtiffxx.so.6'
  INVENTORY = File.join(ROOT, 'compat/r0_abi_inventory.json').freeze
  HEADERS = %w[tiff.h tiffio.h tiffio.hxx tiffvers.h tiffconf.h].freeze

  CMAKE_APP_LISTS = <<~CMAKE
    cmake_minimum_required(VERSION 3.16)
    project(r8_cmake_consumer C CXX)
    find_package(TIFF CONFIG REQUIRED)
    add_executable(cmake_consumer consumer.c)
    target_link_libraries(cmake_consumer PRIVATE TIFF::TIFF)
    add_executable(cmake_cxx_consumer cxx_consumer.cpp)
    target_link_libraries(cmake_cxx_consumer PRIVATE TIFF::CXX)
  CMAKE

  CMAKE_APP_C = <<~'C'
    #include <stdio.h>
    #include <string.h>
    #include "tiffio.h"
    int main(int argc, char** argv) {
      if (argc < 2) return 2;
      const char* ver = TIFFGetVersion();
      if (!ver || !strstr(ver, "4.7.2")) return 3;
      TIFF* w = TIFFOpen(argv[1], "w");
      if (!w) return 4;
      TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 8);
      TIFFSetField(w, TIFFTAG_IMAGELENGTH, 4);
      TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(w, TIFFTAG_COMPRESSION, COMPRESSION_LZW);
      TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      unsigned char row[8] = {10, 20, 30, 40, 50, 60, 70, 80};
      for (uint32_t y = 0; y < 4; y++) {
        if (TIFFWriteScanline(w, row, y, 0) != 1) return 5;
      }
      TIFFClose(w);
      TIFF* r = TIFFOpen(argv[1], "r");
      if (!r) return 6;
      unsigned char out[8] = {0};
      if (TIFFReadScanline(r, out, 2, 0) != 1) return 7;
      TIFFClose(r);
      if (memcmp(row, out, 8) != 0) return 8;
      printf("cmake_ok version_ok=true\n");
      return 0;
    }
  C

  CPP_CONSUMER = <<~'CPP'
    #include <cstdint>
    #include <cstdio>
    #include <cstring>
    #include <sstream>
    #include <vector>
    #include "tiffio.h"
    #include "tiffio.hxx"

    int main() {
      const char* ver = TIFFGetVersion();
      if (!ver || !std::strstr(ver, "LIBTIFF")) return 2;

      std::ostringstream oss(std::ios::binary);
      TIFF* w = TIFFStreamOpen("MemOut", &oss);
      if (!w) return 3;
      TIFFSetField(w, TIFFTAG_IMAGEWIDTH, 16);
      TIFFSetField(w, TIFFTAG_IMAGELENGTH, 8);
      TIFFSetField(w, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(w, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(w, TIFFTAG_PLANARCONFIG, PLANARCONFIG_CONTIG);
      TIFFSetField(w, TIFFTAG_COMPRESSION, COMPRESSION_LZW);
      TIFFSetField(w, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      std::vector<uint8_t> row(16);
      for (uint32_t y = 0; y < 8; ++y) {
        for (uint32_t x = 0; x < 16; ++x) row[x] = uint8_t((x * 7 + y * 13) & 0xff);
        if (TIFFWriteScanline(w, row.data(), y, 0) != 1) return 4;
      }
      TIFFClose(w);

      std::istringstream iss(oss.str(), std::ios::binary);
      TIFF* r = TIFFStreamOpen("MemIn", &iss);
      if (!r) return 5;
      std::vector<uint8_t> out(16);
      if (TIFFReadScanline(r, out.data(), 5, 0) != 1) return 6;
      TIFFClose(r);
      for (uint32_t x = 0; x < 16; ++x) {
        if (out[x] != uint8_t((x * 7 + 5 * 13) & 0xff)) return 7;
      }

      std::stringstream prefixed("PRE4", std::ios::in | std::ios::out | std::ios::binary | std::ios::ate);
      TIFF* pw = TIFFStreamOpen("PrefixedOut", static_cast<std::ostream*>(&prefixed));
      if (!pw) return 8;
      TIFFSetField(pw, TIFFTAG_IMAGEWIDTH, 4);
      TIFFSetField(pw, TIFFTAG_IMAGELENGTH, 2);
      TIFFSetField(pw, TIFFTAG_BITSPERSAMPLE, 8);
      TIFFSetField(pw, TIFFTAG_SAMPLESPERPIXEL, 1);
      TIFFSetField(pw, TIFFTAG_PHOTOMETRIC, PHOTOMETRIC_MINISBLACK);
      uint8_t p_row[4] = {11, 22, 33, 44};
      if (TIFFWriteScanline(pw, p_row, 0, 0) != 1 || TIFFWriteScanline(pw, p_row, 1, 0) != 1) return 9;
      TIFFClose(pw);

      prefixed.seekg(4, std::ios::beg);
      TIFF* pr = TIFFStreamOpen("PrefixedIn", static_cast<std::istream*>(&prefixed));
      if (!pr) return 10;
      uint8_t p_out[4] = {0};
      if (TIFFReadScanline(pr, p_out, 1, 0) != 1) return 11;
      TIFFClose(pr);
      if (std::memcmp(p_row, p_out, 4) != 0) return 12;

      std::printf("cpp_ok\n");
      return 0;
    }
  CPP

  module_function

  def run!(cmd, env: {}, chdir: WORK)
    out, err, st = Open3.capture3(env, *cmd, chdir: chdir)
    return [out, err] if st.success?

    abort("Command failed (#{cmd.join(' ')}):\nSTDOUT:\n#{out}\nSTDERR:\n#{err}")
  end

  def pkg_flags(extra = [])
    env = { 'PKG_CONFIG_PATH' => File.join(STAGE, 'lib/pkgconfig') }
    out, = run!(['pkg-config', *extra, '--cflags', '--libs', 'libtiff-4'], env: env)
    out.split
  end

  def dynsyms_map(so_path, ver_prefix = 'LIBTIFF_')
    out, = run!(['readelf', '--dyn-syms', '-W', so_path])
    syms = {}
    out.each_line do |line|
      parts = line.strip.split(/\s+/)
      next unless parts.size >= 8 && parts[3] == 'FUNC' && parts[6] != 'UND'

      name, ver = parts[7].split('@@', 2)
      next unless ver&.start_with?(ver_prefix)

      syms[name] = ver
    end
    syms
  end

  def verify_shared_pkgconfig
    flags = pkg_flags
    lib_dir = File.join(STAGE, 'lib')
    bin204 = File.join(WORK, 'sym204_dyn')
    run!(['gcc', '-O2', File.join(ROOT, 'compat/r6_204_symbols.c'),
          *flags, "-Wl,-rpath,#{lib_dir}", '-o', bin204])
    ldd_out, = run!(['ldd', bin204])
    abort("Dynamic binary resolved wrong libtiff:\n#{ldd_out}") unless ldd_out.include?(File.join(lib_dir, 'libtiff.so.6'))

    out, = run!([bin204, WORK])
    abort("Unexpected sym204 output: #{out}") unless out.include?('F:tag_matrix=LibTiffR6')

    bin_codecs = File.join(WORK, 'codecs_dyn')
    run!(['gcc', '-O2', File.join(ROOT, 'compat/r6b_codecs_oracle.c'),
          *flags, "-Wl,-rpath,#{lib_dir}", '-lm', '-o', bin_codecs])
    run!([bin_codecs, 'query', WORK, 'rust'])
    run!([bin_codecs, 'write', WORK, 'rust'])
    run!([bin_codecs, 'verify', WORK, 'rust'])

    cpp_src = File.join(WORK, 'cpp_consumer.cpp')
    cpp_bin = File.join(WORK, 'cpp_consumer')
    File.write(cpp_src, CPP_CONSUMER)
    run!(['g++', '-O2', cpp_src, *flags, '-ltiffxx', "-Wl,-rpath,#{lib_dir}", '-o', cpp_bin])
    cpp_ldd, = run!(['ldd', cpp_bin])
    abort("Dynamic C++ resolved wrong libtiffxx:\n#{cpp_ldd}") unless cpp_ldd.include?(File.join(lib_dir, 'libtiffxx.so.6'))

    cpp_out, = run!([cpp_bin])
    abort("C++ consumer failed: #{cpp_out}") unless cpp_out.include?('cpp_ok')
  end

  def verify_static_pkgconfig
    flags = pkg_flags(['--static'])
    mt_bin = File.join(WORK, 'mt_edge_static')
    edge_bin = File.join(WORK, 'edge_static')
    cpp_static_bin = File.join(WORK, 'cpp_static')

    run!(['gcc', '-O2', '-static', File.join(ROOT, 'compat/r6d_mt_edge.c'), *flags, '-o', mt_bin])
    dyn_out, = run!(['readelf', '-d', mt_bin])
    abort("Static binary unexpectedly has dynamic section:\n#{dyn_out}") unless dyn_out.include?('no dynamic section')

    mt_out, = run!([mt_bin, WORK])
    abort("Static mt_edge failed:\n#{mt_out}") unless mt_out.include?('DEFAULTS_PLANAR_HASH=e92ef975')

    run!(['gcc', '-O2', '-static', File.join(ROOT, 'compat/r6d_edge_oracle.c'), *flags, '-o', edge_bin])
    edge_out, = run!([edge_bin, WORK])
    abort("Static edge_oracle failed:\n#{edge_out}") unless edge_out.include?('GEOM def_rps=')

    lib_dir = File.join(STAGE, 'lib')
    inc_dir = File.join(STAGE, 'include')
    run!(['g++', '-O2', File.join(WORK, 'cpp_consumer.cpp'), "-I#{inc_dir}", "-L#{lib_dir}",
          '-Wl,-Bstatic', '-ltiffxx', '-ltiff', '-Wl,-Bdynamic', '-lm', '-lpthread', '-ldl', '-o', cpp_static_bin])
    cxx_ldd, = run!(['ldd', cpp_static_bin])
    abort("Static C++ links shared libtiff/libtiffxx:\n#{cxx_ldd}") if cxx_ldd.match?(/libtiff(xx)?\.so/)

    cxx_out, = run!([cpp_static_bin])
    abort("Static C++ consumer failed: #{cxx_out}") unless cxx_out.include?('cpp_ok')
  end

  def verify_cmake_consumer
    src_dir = File.join(WORK, 'cmake_src')
    bld_dir = File.join(WORK, 'cmake_bld')
    FileUtils.rm_rf([src_dir, bld_dir])
    FileUtils.mkdir_p(src_dir)
    File.write(File.join(src_dir, 'CMakeLists.txt'), CMAKE_APP_LISTS)
    File.write(File.join(src_dir, 'consumer.c'), CMAKE_APP_C)
    File.write(File.join(src_dir, 'cxx_consumer.cpp'), CPP_CONSUMER)

    run!(['cmake', '-S', src_dir, '-B', bld_dir, "-DCMAKE_PREFIX_PATH=#{STAGE}"])
    run!(['cmake', '--build', bld_dir])
    bin = File.join(bld_dir, 'cmake_consumer')
    ldd_out, = run!(['ldd', bin])
    abort("CMake binary resolved wrong libtiff:\n#{ldd_out}") unless ldd_out.include?(File.join(STAGE, 'lib/libtiff.so.6'))

    out, = run!([bin, File.join(WORK, 'cmake_test.tif')])
    abort("CMake consumer output invalid: #{out}") unless out.include?('cmake_ok version_ok=true')

    cxx_bin = File.join(bld_dir, 'cmake_cxx_consumer')
    cxx_ldd, = run!(['ldd', cxx_bin])
    abort("CMake CXX binary resolved wrong libtiffxx:\n#{cxx_ldd}") unless cxx_ldd.include?(File.join(STAGE, 'lib/libtiffxx.so.6'))

    cxx_out, = run!([cxx_bin])
    abort("CMake CXX output invalid: #{cxx_out}") unless cxx_out.include?('cpp_ok')
  end

  def verify_elf_and_headers
    staged_so = File.join(STAGE, 'lib/libtiff.so.6')
    dyn_out, = run!(['readelf', '-d', staged_so])
    abort("SONAME mismatch:\n#{dyn_out}") unless dyn_out.include?('Library soname: [libtiff.so.6]')

    staged_cxx_so = File.join(STAGE, 'lib/libtiffxx.so.6')
    cxx_dyn_out, = run!(['readelf', '-d', staged_cxx_so])
    abort("CXX SONAME mismatch:\n#{cxx_dyn_out}") unless cxx_dyn_out.include?('Library soname: [libtiffxx.so.6]')

    expected = JSON.parse(File.read(INVENTORY)).fetch('symbols').to_h { |s| [s.fetch('name'), s.fetch('version')] }
    rust_syms = dynsyms_map(staged_so)
    mismatches = expected.keys.reject { |name| rust_syms[name] == expected[name] }
    abort("ABI symbol/version mismatches (#{mismatches.size}): #{mismatches.take(10)}") unless mismatches.empty?

    our_cxx_syms = dynsyms_map(staged_cxx_so, 'LIBTIFFXX_')
    expected_cxx = { '_Z14TIFFStreamOpenPKcPSi' => 'LIBTIFFXX_4.0', '_Z14TIFFStreamOpenPKcPSo' => 'LIBTIFFXX_4.0' }
    abort("libtiffxx ABI mismatch: #{our_cxx_syms}") unless our_cxx_syms == expected_cxx

    verify_host_parity_when_matched(expected, rust_syms, our_cxx_syms)

    HEADERS.each do |name|
      s_hash = Digest::SHA256.file(File.join(STAGE, 'include', name)).hexdigest
      r_hash = Digest::SHA256.file(File.join(ROOT, 'include', name)).hexdigest
      abort("Header stage mismatch for #{name}") unless s_hash == r_hash
    end

    [expected.size, our_cxx_syms.size]
  end

  def verify_host_parity_when_matched(expected, rust_syms, our_cxx_syms)
    return unless File.exist?(SYS_SO)

    sys_syms = dynsyms_map(SYS_SO)
    return unless sys_syms['TIFFGetMaxCompressionRatio'] == 'LIBTIFF_4.7.2'

    sys_miss = expected.keys.reject { |name| sys_syms[name] == expected[name] && rust_syms[name] == expected[name] }
    abort("Host 4.7.2 ABI mismatch: #{sys_miss.take(10)}") unless sys_miss.empty?

    sys_cxx_syms = dynsyms_map(SYS_CXX_SO, 'LIBTIFFXX_') if File.exist?(SYS_CXX_SO)
    abort("Host libtiffxx mismatch: #{our_cxx_syms} vs #{sys_cxx_syms}") if sys_cxx_syms && our_cxx_syms != sys_cxx_syms

    HEADERS.each do |name|
      host_hdr = File.join(SYS_INC, name)
      next unless File.exist?(host_hdr)

      s_hash = Digest::SHA256.file(File.join(STAGE, 'include', name)).hexdigest
      u_hash = Digest::SHA256.file(host_hdr).hexdigest
      abort("Host header mismatch for #{name}") unless s_hash == u_hash
    end
  end

  def execute
    FileUtils.rm_rf([STAGE, WORK])
    FileUtils.mkdir_p(WORK)
    run!(['ruby', File.join(ROOT, 'tools/package.rb'), '--prefix', STAGE], chdir: ROOT)
    verify_shared_pkgconfig
    verify_static_pkgconfig
    verify_cmake_consumer
    sym_count, cxx_count = verify_elf_and_headers
    puts "R8_PACKAGE_VERIFY_OK symbols=#{sym_count}/#{sym_count} cxx_symbols=#{cxx_count}/#{cxx_count} " \
         "headers=#{HEADERS.size}/#{HEADERS.size} shared=ok static=ok cmake=ok"
  end
end

R8PackageVerify.execute
