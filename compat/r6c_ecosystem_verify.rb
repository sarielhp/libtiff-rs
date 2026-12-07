#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'open3'

ROOT = File.expand_path('..', __dir__)
GEO_SRC = File.join(ROOT, 'compat/r6c_geotiff_gdal.c')
QT_SRC = File.join(ROOT, 'compat/r6c_qtiff.cpp')
RUST_LIB = '/tmp/sariel/libtiff/libtiff.so.6'
WORK_DIR = '/tmp/sariel/libtiff/r6c'
GEO_BIN = File.join(WORK_DIR, 'r6c_geotiff_gdal')
QT_BIN = File.join(WORK_DIR, 'r6c_qtiff')

def run_cmd(cmd, env: {})
  out, err, st = Open3.capture3(env, *cmd, chdir: WORK_DIR)
  { ok: st.success?, stdout: out.strip, stderr: err.strip }
end

def run_check(label, cmd, env: {})
  res = run_cmd(cmd, env: env)
  puts "#{label}: ok=#{res[:ok]} out=#{res[:stdout]}"
  puts "  stderr:\n#{res[:stderr]}" unless res[:stderr].empty?
  res[:ok]
end

def compile_bins
  geo = run_cmd(['gcc', '-O2', '-Wall', '-Wextra', '-Werror', GEO_SRC, '-o', GEO_BIN, '-ltiff', '-ldl', '-lm'])
  abort("compile geo failed:\n#{geo[:stderr]}") unless geo[:ok]

  flags_res = run_cmd(%w[pkg-config --cflags --libs Qt6Gui])
  abort("pkg-config Qt6Gui failed:\n#{flags_res[:stderr]}") unless flags_res[:ok]

  qt_flags = flags_res[:stdout].split
  qt = run_cmd(['g++', '-O2', '-Wall', '-Wextra', '-Werror', '-fPIC', QT_SRC, '-o', QT_BIN, *qt_flags])
  abort("compile qtiff failed:\n#{qt[:stderr]}") unless qt[:ok]
end

def check_imagemagick
  ppm = File.join(WORK_DIR, 'magick_src.ppm')
  File.binwrite(ppm, "P6\n16 12\n255\n#{(0...(16 * 12 * 3)).map { |i| (((i * 19) + 3) & 0xff).chr }.join}")
  ok = true
  %w[LZW Zip WebP].each do |comp|
    tif = File.join(WORK_DIR, "magick_#{comp}.tif")
    out_ppm = File.join(WORK_DIR, "magick_#{comp}.ppm")
    ok &&= run_check("magick_w_#{comp}", ['convert', ppm, '-compress', comp, tif], env: { 'LD_PRELOAD' => RUST_LIB })
    ok &&= run_check("magick_r_#{comp}", ['convert', tif, out_ppm], env: {})
    ok &&= File.binread(out_ppm) == File.binread(ppm) unless comp == 'WebP'
  end
  ok
end

def main
  FileUtils.rm_rf(WORK_DIR)
  FileUtils.mkdir_p(WORK_DIR)
  compile_bins

  pairs = [['sys', 'sys', ''], ['rust', 'rust', RUST_LIB], ['sys', 'rust', RUST_LIB], ['rust', 'sys', '']]
  ok = true
  pairs.each do |wtag, rtag, preload|
    ok &&= run_check("geo_gdal_#{wtag}_#{rtag}", [GEO_BIN, WORK_DIR, wtag, rtag], env: { 'LD_PRELOAD' => preload })
    qt_env = { 'LD_PRELOAD' => preload, 'QT_QPA_PLATFORM' => 'offscreen' }
    ok &&= run_check("qt6_#{wtag}_#{rtag}", [QT_BIN, WORK_DIR, wtag, rtag], env: qt_env)
  end
  ok &&= check_imagemagick
  exit(ok ? 0 : 1)
end

main
