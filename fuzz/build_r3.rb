#!/usr/bin/env ruby
# frozen_string_literal: true

#
# Build the R3 C-vs-Rust libtiff.so.6 differential fuzzer.
# Usage: ruby fuzz/build_r3.rb [--help]
# Builds upstream/libtiff (statically, with sanitizers) in
# fuzz/build-r3-c-libtiff/, embeds it in fuzz/bin/libr3_c_oracle.so
# exporting only r3_c_probe/r3_c_probe_free, builds the Rust
# libtiff.so in target/release/, and links fuzz/bin/r3_diff_fuzzer
# and fuzz/bin/r3_diff_runner against both libraries.

require 'etc'
require 'fileutils'
require 'open3'

module BuildR3
  ROOT = File.expand_path('..', __dir__)
  SRC_DIR = File.join(ROOT, 'upstream/libtiff')
  BUILD_DIR = File.join(ROOT, 'fuzz/build-r3-c-libtiff')
  BIN_DIR = File.join(ROOT, 'fuzz/bin')
  PROBE_DIR = File.join(ROOT, 'fuzz')
  INCLUDE_DIR = File.join(ROOT, 'include')
  BUILD_TIFF_INCLUDE = File.join(BUILD_DIR, 'libtiff')
  SRC_TIFF_INCLUDE = File.join(SRC_DIR, 'libtiff')
  TIFF_A = File.join(BUILD_DIR, 'libtiff/libtiff.a')
  ORACLE_C = File.join(PROBE_DIR, 'r3_c_oracle.c')
  ORACLE_MAP = File.join(PROBE_DIR, 'r3_c_oracle.map')
  ORACLE_SO = File.join(BIN_DIR, 'libr3_c_oracle.so')
  FUZZER_CC = File.join(PROBE_DIR, 'r3_diff_fuzzer.cc')
  RUST_DIR = File.join(ROOT, 'target/release')
  RUST_LIB = File.join(RUST_DIR, 'libtiff.so')
  RUST_BIN_LINK = File.join(BIN_DIR, 'libtiff.so.6')
  RUST_RELEASE_LINK = File.join(RUST_DIR, 'libtiff.so.6')
  FUZZER_BIN = File.join(BIN_DIR, 'r3_diff_fuzzer')
  RUNNER_BIN = File.join(BIN_DIR, 'r3_diff_runner')
  CACHE_PATH = File.join(BUILD_DIR, 'CMakeCache.txt')
  RSP_PATH = File.join(BUILD_DIR, 'libtiff/CMakeFiles/tiff.dir/linklibs.rsp')
  SAN_FLAGS = '-fsanitize=address,undefined,fuzzer-no-link -fno-omit-frame-pointer -g -O1'
  CODEC_MAP = {
    'ZLIB::ZLIB' => 'ZLIB_LIBRARY_RELEASE',
    'Deflate::Deflate' => 'Deflate_LIBRARY_RELEASE',
    'JPEG::JPEG' => 'JPEG_LIBRARY_RELEASE',
    'JBIG::JBIG' => 'JBIG_LIBRARY_RELEASE',
    'LERC::LERC' => 'LERC_LIBRARY_RELEASE',
    'liblzma::liblzma' => 'LIBLZMA_LIBRARY_RELEASE',
    'ZSTD::ZSTD' => 'ZSTD_LIBRARY_RELEASE',
    'WebP::webp' => 'WebP_LIBRARY_RELEASE'
  }.freeze
  ENABLED_CODECS = {
    'zlib' => 'ZLIB_LIBRARY_RELEASE',
    'libdeflate' => 'Deflate_LIBRARY_RELEASE',
    'jpeg' => 'JPEG_LIBRARY_RELEASE',
    'jbig' => 'JBIG_LIBRARY_RELEASE',
    'lerc' => 'LERC_LIBRARY_RELEASE',
    'lzma' => 'LIBLZMA_LIBRARY_RELEASE',
    'zstd' => 'ZSTD_LIBRARY_RELEASE',
    'webp' => 'WebP_LIBRARY_RELEASE'
  }.freeze

  def self.clean_env
    { 'LD_PRELOAD' => nil }
  end

  def self.run_cmd(argv, chdir: ROOT)
    puts("+ #{argv.join(' ')}")
    output, error, status = Open3.capture3(clean_env, *argv, chdir: chdir)
    $stdout.write(output) unless output.empty?
    $stderr.write(error) unless error.empty?
    raise "command failed (#{status.exitstatus}): #{argv.first}" unless status.success?

    status
  end

  def self.configure_cmake
    argv = [
      'cmake', '-S', SRC_DIR, '-B', BUILD_DIR,
      '-DCMAKE_C_COMPILER=clang', '-DCMAKE_CXX_COMPILER=clang++',
      '-DCMAKE_POSITION_INDEPENDENT_CODE=ON',
      '-DBUILD_SHARED_LIBS=OFF', '-Dtiff-tools=OFF', '-Dtiff-tests=OFF',
      '-Dtiff-contrib=OFF', '-Dtiff-docs=OFF',
      "-DCMAKE_C_FLAGS=#{SAN_FLAGS}", "-DCMAKE_CXX_FLAGS=#{SAN_FLAGS}"
    ]
    run_cmd(argv)
  end

  def self.build_cmake
    run_cmd(['cmake', '--build', BUILD_DIR, '-j', Etc.nprocessors.to_s])
  end

  def self.build_rust
    run_cmd(['cargo', 'build', '--release', '--offline'])
  end

  def self.ensure_soname_links
    FileUtils.ln_sf(RUST_LIB, RUST_BIN_LINK)
    FileUtils.ln_sf(RUST_LIB, RUST_RELEASE_LINK)
  end

  def self.build_oracle
    run_cmd(oracle_argv)
  end

  def self.oracle_argv
    [
      'clang', '-std=gnu11', '-g', '-O1', '-fno-omit-frame-pointer',
      '-shared', '-fsanitize=address,undefined,fuzzer-no-link', '-fPIC',
      '-I', BUILD_TIFF_INCLUDE, '-I', SRC_TIFF_INCLUDE, '-I', PROBE_DIR,
      ORACLE_C, TIFF_A, *codec_libs,
      '-Wl,-Bsymbolic', "-Wl,--version-script=#{ORACLE_MAP}",
      '-Wl,-soname,libr3_c_oracle.so',
      '-lm', '-lpthread', '-ldl', '-o', ORACLE_SO
    ]
  end

  def self.link_binary(output, extra_flags)
    run_cmd(link_argv(output, extra_flags))
  end

  def self.link_argv(output, extra_flags)
    [
      'clang++', '-std=c++17', '-g', '-O1', '-fno-omit-frame-pointer',
      *extra_flags, '-I', INCLUDE_DIR, '-I', PROBE_DIR,
      FUZZER_CC, ORACLE_SO, '-L', RUST_DIR, '-ltiff',
      '-Wl,-rpath,$ORIGIN', '-Wl,-rpath,$ORIGIN/../../target/release',
      '-lm', '-lpthread', '-ldl', '-o', output
    ]
  end

  def self.link_fuzzer
    link_binary(FUZZER_BIN, ['-fsanitize=fuzzer,address,undefined'])
  end

  def self.link_runner
    flags = ['-DR3_STANDALONE', '-fsanitize=address,undefined']
    link_binary(RUNNER_BIN, flags)
  end

  def self.codec_libs
    libs = libs_from_rsp(RSP_PATH)
    return libs unless libs.empty?

    libs_from_cache(CACHE_PATH)
  end

  def self.libs_from_rsp(path)
    return [] unless File.file?(path)

    tokens = File.read(path).split(/\s+/)
    tokens.select { |token| rsp_token?(token) }.map { |token| clean_token(token) }.uniq
  end

  def self.rsp_token?(token)
    token.end_with?('.so', '.a') || token.start_with?('-l')
  end

  def self.clean_token(token)
    token.strip.delete("\"'")
  end

  def self.libs_from_cache(path)
    cache = parse_cache(path)
    libs = libs_from_depends(cache, cache['tiff_LIB_DEPENDS'])
    return libs unless libs.empty?

    libs_from_enabled(cache)
  end

  def self.parse_cache(path)
    cache = {}
    each_cache_line(path) { |name, value| cache[name] = value }
    cache
  end

  def self.each_cache_line(path)
    return unless File.file?(path)

    File.foreach(path) do |line|
      name, value = cache_entry(line)
      yield(name, value) if name
    end
  end

  def self.cache_entry(line)
    text = line.strip
    return nil if text.empty? || text.start_with?('//', '#')

    key, value = text.split('=', 2)
    return nil if value.nil?

    [key.split(':').first, value.strip]
  end

  def self.libs_from_depends(cache, depends)
    return [] if depends.nil? || depends.empty?

    tokens = depends.split(';')
    tokens.filter_map { |token| lib_from_token(cache, token) }.uniq
  end

  def self.lib_from_token(cache, token)
    return lib_for_codec(cache, token) if CODEC_MAP.key?(token)
    return token if token.end_with?('.so', '.a')

    nil
  end

  def self.lib_for_codec(cache, token)
    value = cache[CODEC_MAP[token]]
    valid_lib?(value) ? value : nil
  end

  def self.libs_from_enabled(cache)
    ENABLED_CODECS.filter_map { |flag, variable| enabled_lib(cache, flag, variable) }
  end

  def self.enabled_lib(cache, flag, variable)
    return nil unless cache[flag] == 'ON'

    value = cache[variable]
    valid_lib?(value) ? value : nil
  end

  def self.valid_lib?(value)
    !value.nil? && !value.empty? && !value.include?('NOTFOUND')
  end

  def self.help_requested?
    ARGV.include?('-h') || ARGV.include?('--help')
  end

  def self.print_help
    puts('Usage: ruby fuzz/build_r3.rb [--help]')
    puts('Builds C libtiff, libr3_c_oracle.so, Rust libtiff, r3_diff_fuzzer, and r3_diff_runner.')
  end

  def self.run
    if help_requested?
      print_help
      return
    end
    FileUtils.mkdir_p(BIN_DIR)
    configure_cmake
    build_cmake
    build_rust
    ensure_soname_links
    build_oracle
    link_fuzzer
    link_runner
    puts("Built #{FUZZER_BIN} and #{RUNNER_BIN}")
  end
end

BuildR3.run if __FILE__ == $PROGRAM_NAME
