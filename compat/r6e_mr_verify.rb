#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'open3'

ROOT = File.expand_path('..', __dir__)
RUST_LIB = '/tmp/sariel/libtiff/libtiff.so.6'
WORK_DIR = '/tmp/sariel/libtiff/r6e_suite'

def run_checked(cmd, env: {}, chdir: WORK_DIR)
  out, err, st = Open3.capture3(env, *cmd, chdir: chdir)
  abort("CMD FAILED #{cmd.join(' ')}: #{err}\n#{out}") unless st.success?
  out
end

def run_mr_binary(name, src_rel, allowed_diffs:)
  bin = File.join(WORK_DIR, name)
  run_checked(['gcc', '-O2', '-Wall', '-Wextra', File.join(ROOT, src_rel), '-ltiff', '-lm', '-o', bin])
  sys_dir = File.join(WORK_DIR, "#{name}_sys")
  rust_dir = File.join(WORK_DIR, "#{name}_rust")
  FileUtils.mkdir_p([sys_dir, rust_dir])
  sys_lines = run_checked([bin, sys_dir], env: { 'LD_PRELOAD' => '' }).lines.map(&:strip)
  rust_lines = run_checked([bin, rust_dir], env: { 'LD_PRELOAD' => RUST_LIB }).lines.map(&:strip)
  abort("#{name}: line count mismatch") unless sys_lines.size == rust_lines.size
  diffs = []
  sys_lines.zip(rust_lines).each do |s, r|
    next if s == r

    tag = s.split(/[= ]/, 2).first
    abort("#{name}: unexpected diff:\n  SYS:  #{s}\n  RUST: #{r}") unless allowed_diffs.include?(tag)
    diffs << "#{tag}(sys='#{s}' rust='#{r}')"
  end
  puts "#{name}: ok=true checks=#{rust_lines.size} expected_improvements=#{diffs.size}"
  diffs.each { |d| puts "  #{d}" }
end

def main
  FileUtils.rm_rf(WORK_DIR)
  FileUtils.mkdir_p(WORK_DIR)
  run_mr_binary(
    'r6e_upstream_mrs',
    'compat/r6e_upstream_mrs.c',
    allowed_diffs: %w[MR831_EXCESS_BC_REJECTED MR805_OPEN]
  )
  run_mr_binary(
    'r6e_upstream_mrs_2',
    'compat/r6e_upstream_mrs_2.c',
    allowed_diffs: []
  )
  puts 'ALL R6E UPSTREAM MR REPRODUCER CHECKS PASSED'
end

main
