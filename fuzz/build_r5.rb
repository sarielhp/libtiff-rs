#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require_relative 'build_r3'

# Builds the R5 stateful write-path differential oracle, fuzzer, and runner.
module BuildR5
  FUZZ_DIR = __dir__
  ORACLE_C = File.join(FUZZ_DIR, 'r5_stateful_oracle.c')
  ORACLE_MAP = File.join(FUZZ_DIR, 'r5_c_oracle.map')
  ORACLE_SO = File.join(BuildR3::BIN_DIR, 'libr5_c_oracle.so')
  FUZZER_CC = File.join(FUZZ_DIR, 'r5_stateful_fuzzer.cc')
  FUZZER_BIN = File.join(BuildR3::BIN_DIR, 'r5_stateful_fuzzer')
  RUST_FUZZER_BIN = File.join(BuildR3::BIN_DIR, 'r5_rust_fuzzer')
  RUNNER_BIN = File.join(BuildR3::BIN_DIR, 'r5_stateful_runner')

  module_function

  def ensure_c_archive
    return if File.file?(BuildR3::TIFF_A)

    BuildR3.configure_cmake
    BuildR3.build_cmake
  end

  def oracle_argv
    [
      'clang', '-std=gnu11', '-g', '-O1', '-fno-omit-frame-pointer',
      '-Wall', '-Wextra', '-Werror',
      '-shared', '-fsanitize=address,undefined,fuzzer-no-link', '-fPIC',
      '-I', BuildR3::BUILD_TIFF_INCLUDE, '-I', BuildR3::SRC_TIFF_INCLUDE, '-I', FUZZ_DIR,
      ORACLE_C, BuildR3::TIFF_A, *BuildR3.codec_libs,
      '-Wl,-Bsymbolic', "-Wl,--version-script=#{ORACLE_MAP}",
      '-Wl,-soname,libr5_c_oracle.so',
      '-lm', '-lpthread', '-ldl', '-o', ORACLE_SO
    ]
  end

  def link_argv(output, extra_flags)
    [
      'clang++', '-std=c++17', '-g', '-O1', '-fno-omit-frame-pointer',
      '-Wall', '-Wextra', '-Werror',
      *extra_flags, '-I', BuildR3::INCLUDE_DIR, '-I', FUZZ_DIR,
      FUZZER_CC, ORACLE_SO, '-L', BuildR3::RUST_DIR, '-ltiff',
      '-Wl,-rpath,$ORIGIN', '-Wl,-rpath,$ORIGIN/../../target/release',
      '-lm', '-lpthread', '-ldl', '-o', output
    ]
  end

  def run
    if ARGV.include?('-h') || ARGV.include?('--help')
      puts('Usage: ruby fuzz/build_r5.rb [--skip-cargo]')
      return
    end
    FileUtils.mkdir_p(BuildR3::BIN_DIR)
    ensure_c_archive
    BuildR3.build_rust unless ARGV.include?('--skip-cargo')
    BuildR3.ensure_soname_links
    BuildR3.run_cmd(oracle_argv)
    BuildR3.run_cmd(link_argv(FUZZER_BIN, ['-fsanitize=fuzzer,address,undefined']))
    BuildR3.run_cmd(link_argv(RUST_FUZZER_BIN, ['-DR5_RUST_ONLY', '-fsanitize=fuzzer,address,undefined']))
    BuildR3.run_cmd(link_argv(RUNNER_BIN, ['-DR5_STANDALONE', '-fsanitize=address,undefined']))
    puts("Built #{FUZZER_BIN}, #{RUST_FUZZER_BIN}, and #{RUNNER_BIN}")
  end
end

BuildR5.run if __FILE__ == $PROGRAM_NAME
