#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'json'
require 'open3'

ROOT = File.expand_path('..', __dir__)
INVENTORY_PATH = File.join(ROOT, 'compat/r0_abi_inventory.json')
SRC_204 = File.join(ROOT, 'compat/r6_204_symbols.c')
UPSTREAM_OPEN_OPTS = File.join(ROOT, 'upstream/libtiff/test/test_open_options.c')
RUST_LIB = '/tmp/sariel/libtiff/libtiff.so.6'
WORK_DIR = '/tmp/sariel/libtiff/r6a'

def run_cmd(cmd, env: {}, chdir: WORK_DIR)
  out, err, st = Open3.capture3(env, *cmd, chdir: chdir)
  { ok: st.success?, code: st.exitstatus, stdout: out, stderr: err }
end

def check_204_linkage(bin_path)
  inventory = JSON.parse(File.read(INVENTORY_PATH))
  expected = inventory.fetch('symbols').map { |entry| entry.fetch('name') }
  res = run_cmd(['nm', '-D', '-u', bin_path])
  abort("nm failed: #{res[:stderr]}") unless res[:ok]

  undefined_syms = {}
  res[:stdout].each_line do |line|
    sym = line.strip.split(/\s+/).last
    next unless sym

    undefined_syms[sym.sub(/@.*$/, '')] = true
  end

  missing = expected.reject { |sym| undefined_syms[sym] }
  { expected: expected.size, linked: expected.size - missing.size, missing: missing }
end

def run_and_diff(bin_path, label)
  sys_dir = File.join(WORK_DIR, "#{label}_sys")
  rust_dir = File.join(WORK_DIR, "#{label}_rust")
  FileUtils.rm_rf([sys_dir, rust_dir])
  FileUtils.mkdir_p([sys_dir, rust_dir])

  sys = run_cmd([bin_path, sys_dir], env: { 'LD_PRELOAD' => '' })
  rust = run_cmd([bin_path, rust_dir], env: { 'LD_PRELOAD' => RUST_LIB })

  diffs = diff_lines(sys[:stdout], rust[:stdout])
  { sys: sys, rust: rust, diffs: diffs }
end

def diff_lines(sys_out, rust_out)
  sys_lines = sys_out.lines(chomp: true)
  rust_lines = rust_out.lines(chomp: true)
  limit = [sys_lines.size, rust_lines.size].max
  diffs = []
  (0...limit).each do |idx|
    next if sys_lines[idx] == rust_lines[idx]

    diffs << { line: idx + 1, sys: sys_lines[idx], rust: rust_lines[idx] }
  end
  diffs
end

def build_open_options_c
  src = File.read(UPSTREAM_OPEN_OPTS)
  adapted = src.sub('#include "tif_config.h"', "#define _POSIX_C_SOURCE 200809L\n#include <stdbool.h>")
               .sub('#include "tiffiop.h" // for struct TIFF', "#include <stdint.h>\n#include <inttypes.h>")
               .gsub('ifdef HAVE_UNISTD_H', 'if 1')
               .gsub('sizeof(TIFF)', '((size_t)1600)')
               .sub('#include "tiffio.h"', "#include <tiffio.h>\n#ifndef FALSE\n#define FALSE 0\n#define TRUE 1\n#endif")
  body_fn = <<~C_FN
    static int test_header_byte_order(TIFF *tif, const char *openModeString)
    {
        (void)openModeString;
        (void)TIFFIsBigEndian(tif);
        (void)TIFFIsBigTIFF(tif);
        return 0;
    }
  C_FN
  adapted.sub(/static int test_header_byte_order\(TIFF \*tif.*?\n\}\n/m, body_fn)
end

def run_open_options_parity
  oo_src = File.join(WORK_DIR, 'r6_open_options.c')
  oo_bin = File.join(WORK_DIR, 'r6_open_options')
  File.write(oo_src, build_open_options_c)

  comp = run_cmd(['gcc', '-O2', "-I#{File.join(ROOT, 'include')}", oo_src, '-o', oo_bin, '-ltiff'])
  abort("compile r6_open_options failed:\n#{comp[:stderr]}") unless comp[:ok]

  sys_dir = File.join(WORK_DIR, 'oo_sys')
  rust_dir = File.join(WORK_DIR, 'oo_rust')
  FileUtils.rm_rf([sys_dir, rust_dir])
  FileUtils.mkdir_p([sys_dir, rust_dir])

  sys = run_cmd([oo_bin], env: { 'LD_PRELOAD' => '' }, chdir: sys_dir)
  rust = run_cmd([oo_bin], env: { 'LD_PRELOAD' => RUST_LIB }, chdir: rust_dir)
  { sys_ok: sys[:ok], rust_ok: rust[:ok], sys_err: sys[:stderr], rust_err: rust[:stderr] }
end

FileUtils.mkdir_p(WORK_DIR)
sym_bin = File.join(WORK_DIR, 'r6_204_symbols')
compile = run_cmd([
                    'gcc', '-O2', '-Wall', '-Wextra', '-Werror',
                    "-I#{File.join(ROOT, 'include')}",
                    SRC_204, '-o', sym_bin, '-ltiff', '-lm'
                  ])
unless compile[:ok]
  warn compile[:stderr]
  exit 1
end

link = check_204_linkage(sym_bin)
puts "symbols_linked=#{link[:linked]}/#{link[:expected]} missing=#{link[:missing].join(',')}"

res = run_and_diff(sym_bin, 'sym204')
puts "sym204: sys_ok=#{res[:sys][:ok]} rust_ok=#{res[:rust][:ok]} diffs=#{res[:diffs].size}"
res[:diffs].each do |d|
  puts "  DIFF line #{d[:line]}:"
  puts "    SYS : #{d[:sys]}"
  puts "    RUST: #{d[:rust]}"
end
puts "  RUST stderr:\n#{res[:rust][:stderr]}" unless res[:rust][:stderr].empty?

oo = run_open_options_parity
puts "open_options: sys_ok=#{oo[:sys_ok]} rust_ok=#{oo[:rust_ok]}"
unless oo[:sys_ok] && oo[:rust_ok]
  puts "  SYS err: #{oo[:sys_err]}"
  puts "  RUST err: #{oo[:rust_err]}"
end

ok = link[:missing].empty? && res[:sys][:ok] && res[:rust][:ok] &&
     res[:diffs].empty? && oo[:sys_ok] && oo[:rust_ok]
exit(ok ? 0 : 1)
