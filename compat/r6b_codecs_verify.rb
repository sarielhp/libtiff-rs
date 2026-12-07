#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'open3'

ROOT = File.expand_path('..', __dir__)
SRC = File.join(ROOT, 'compat/r6b_codecs_oracle.c')
RUST_LIB = '/tmp/sariel/libtiff/libtiff.so.6'
WORK_DIR = '/tmp/sariel/libtiff/r6b'
BIN = File.join(WORK_DIR, 'r6b_codecs_oracle')

def run_cmd(cmd, env: {})
  out, err, st = Open3.capture3(env, *cmd, chdir: WORK_DIR)
  { ok: st.success?, stdout: out.strip, stderr: err.strip }
end

def run_step(label, args, preload)
  env = { 'LD_PRELOAD' => preload }
  res = run_cmd([BIN, *args], env: env)
  puts "#{label}: ok=#{res[:ok]} out=#{res[:stdout]}"
  puts "  stderr:\n#{res[:stderr]}" unless res[:stderr].empty?
  res[:ok]
end

def main
  FileUtils.rm_rf(WORK_DIR)
  FileUtils.mkdir_p(WORK_DIR)

  compile = run_cmd(['gcc', '-O2', '-Wall', '-Wextra', '-Werror', SRC, '-o', BIN, '-ltiff', '-lm'])
  abort("compile failed:\n#{compile[:stderr]}") unless compile[:ok]

  ok = true
  ok &&= run_step('query_sys', ['query', WORK_DIR, 'sys'], '')
  ok &&= run_step('query_rust', ['query', WORK_DIR, 'rust'], RUST_LIB)
  ok &&= run_step('write_sys', ['write', WORK_DIR, 'sys'], '')
  ok &&= run_step('write_rust', ['write', WORK_DIR, 'rust'], RUST_LIB)
  ok &= run_step('verify_sys_on_sys', ['verify', WORK_DIR, 'sys'], '')
  ok &= run_step('verify_rust_on_sys', ['verify', WORK_DIR, 'sys'], RUST_LIB)
  ok &= run_step('verify_sys_on_rust', ['verify', WORK_DIR, 'rust'], '')
  ok &= run_step('verify_rust_on_rust', ['verify', WORK_DIR, 'rust'], RUST_LIB)

  exit(ok ? 0 : 1)
end

main
