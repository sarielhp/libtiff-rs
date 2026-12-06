#!/usr/bin/env ruby
# frozen_string_literal: true

# Run the R1 runner over upstream seed images, copy small seeds into
# /tmp/sariel/libtiff/corpus/, fuzz for 30 seconds, and write
# fuzz/r1_triage_summary.json and fuzz/r1_triage_report.md.
# Usage: ruby fuzz/r1_triage.rb [--help]

require 'fileutils'
require 'json'
require 'open3'

module TriageR1
  ROOT = File.expand_path('..', __dir__)
  RUNNER_BIN = File.join(ROOT, 'fuzz/bin/r1_diff_runner')
  FUZZER_BIN = File.join(ROOT, 'fuzz/bin/r1_diff_fuzzer')
  SUMMARY_JSON = File.join(ROOT, 'fuzz/r1_triage_summary.json')
  REPORT_MD = File.join(ROOT, 'fuzz/r1_triage_report.md')
  SEED_DIRS = [
    File.join(ROOT, 'upstream/libtiff/test/images'),
    File.join(ROOT, 'upstream/image-tiff/tests/images')
  ].freeze
  TMP_ROOT = '/tmp/sariel/libtiff'
  CORPUS_DIR = '/tmp/sariel/libtiff/corpus'
  ARTIFACTS_DIR = '/tmp/sariel/libtiff/artifacts'
  FUZZ_LOG = '/tmp/sariel/libtiff/fuzz.log'
  SEED_MAX_BYTES = 256 * 1024
  OUTCOMES = %w[MATCH BOTH_ERROR UNSUPPORTED_BY_RUST C_OK_RUST_ERROR RUST_OK_C_ERROR TAG_MISMATCH PIXEL_MISMATCH PANIC CRASH ERROR].freeze
  EXAMPLE_OUTCOMES = %w[TAG_MISMATCH PIXEL_MISMATCH C_OK_RUST_ERROR RUST_OK_C_ERROR].freeze
  Result = Struct.new(:path, :outcome, :detail, keyword_init: true)

  def self.clean_env
    { 'LD_PRELOAD' => nil }
  end

  def self.capture_cmd(argv, chdir: ROOT)
    Open3.capture3(clean_env, *argv, chdir: chdir)
  end

  def self.collect_files
    SEED_DIRS.flat_map { |dir| Dir.glob(File.join(dir, '**', '*.{tif,tiff}')) }.uniq.sort
  end

  def self.relative_path(path)
    prefix = "#{ROOT}/"
    return path unless path.start_with?(prefix)

    path[prefix.length..]
  end

  def self.run_all(files)
    files.map { |file| run_runner_one(file) }
  end

  def self.run_runner_one(file)
    output, error, status = capture_cmd([RUNNER_BIN, file])
    parsed = parse_runner_output(output)
    return parsed_result(file, parsed) if parsed

    fallback_result(file, output, error, status)
  end

  def self.parsed_result(file, parsed)
    outcome, detail = parsed
    Result.new(path: relative_path(file), outcome: outcome, detail: sanitize(detail.to_s))
  end

  def self.parse_runner_output(output)
    line = output.lines.find { |text| text.include?("\t") }
    return nil if line.nil?

    parts = line.strip.split("\t", 3)
    return nil if parts.length < 2

    [parts[0], parts[2] || '']
  end

  def self.fallback_result(file, output, error, status)
    combined = sanitize(output + error)
    outcome = fallback_outcome(combined, status)
    Result.new(path: relative_path(file), outcome: outcome, detail: fallback_detail(combined, status))
  end

  def self.fallback_outcome(combined, status)
    return 'PANIC' if combined.include?('R1 PANIC')
    return 'CRASH' unless status.success?

    'ERROR'
  end

  def self.fallback_detail(combined, status)
    return combined unless combined.empty?

    "exit_status=#{status.exitstatus} signal=#{status.termsig}"
  end

  def self.sanitize(text)
    text.gsub(/[\t\r\n]+/, ' ').strip.slice(0, 500).to_s
  end

  def self.counts_for(results)
    counts = {}
    OUTCOMES.each { |outcome| counts[outcome] = 0 }
    results.each do |result|
      counts[result.outcome] = counts.fetch(result.outcome, 0) + 1
    end
    counts
  end

  def self.prepare_dir(path)
    FileUtils.mkdir_p(File.dirname(path))
    FileUtils.rm_rf(path)
    FileUtils.mkdir_p(path)
  end

  def self.copy_corpus(files)
    prepare_dir(CORPUS_DIR)
    copied = files.select { |file| seed_file?(file) }
    copied.each { |file| FileUtils.cp(file, File.join(CORPUS_DIR, corpus_name(file))) }
    copied.length
  end

  def self.seed_file?(file)
    File.file?(file) && File.size(file) < SEED_MAX_BYTES
  end

  def self.corpus_name(file)
    "#{source_label(file)}__#{File.basename(file)}"
  end

  def self.source_label(file)
    return 'image-tiff' if file.include?('upstream/image-tiff')
    return 'libtiff' if file.include?('upstream/libtiff')

    'seed'
  end

  def self.run_fuzzer
    prepare_dir(ARTIFACTS_DIR)
    output, error, status = capture_cmd(fuzzer_argv)
    combined = output + error
    File.write(FUZZ_LOG, combined)
    print_fuzz_tail(combined)
    parse_fuzz_stats(combined, status)
  end

  def self.fuzzer_argv
    [
      FUZZER_BIN, '-max_total_time=30', '-max_len=65536',
      '-rss_limit_mb=2048', "-artifact_prefix=#{ARTIFACTS_DIR}/", CORPUS_DIR
    ]
  end

  def self.fuzzer_command
    parts = ['fuzz/bin/r1_diff_fuzzer', '-max_total_time=30', '-max_len=65536']
    parts += ['-rss_limit_mb=2048', "-artifact_prefix=#{ARTIFACTS_DIR}/", CORPUS_DIR]
    parts.join(' ')
  end

  def self.print_fuzz_tail(combined)
    tail = combined.lines.last(25).join
    puts(tail) unless tail.empty?
  end

  def self.parse_fuzz_stats(combined, status)
    {
      runs: fuzz_runs(combined),
      exec_per_sec: last_int(combined, %r{exec/s:\s*(\d+)}),
      crashes: artifact_count,
      exit_status: status.exitstatus,
      signaled: status.signaled?
    }
  end

  def self.fuzz_runs(combined)
    done = combined[/^Done (\d+) runs/, 1]
    return done.to_i if done

    combined.scan(/#(\d+)\s/).flatten.map(&:to_i).max || 0
  end

  def self.last_int(text, pattern)
    values = text.scan(pattern).flatten
    return 0 if values.empty?

    values.last.to_i
  end

  def self.artifact_count
    return 0 unless Dir.exist?(ARTIFACTS_DIR)

    Dir.children(ARTIFACTS_DIR).count { |name| File.file?(File.join(ARTIFACTS_DIR, name)) }
  end

  def self.examples_by_outcome(results)
    grouped = results.group_by(&:outcome)
    grouped.transform_values { |items| items.first(5).map { |item| example_hash(item) } }
  end

  def self.example_hash(result)
    { path: result.path, outcome: result.outcome, detail: result.detail }
  end

  def self.summary_data(results, counts, stats, seed_count)
    {
      total_files: results.length,
      counts: counts,
      examples: examples_by_outcome(results),
      seed_corpus_count: seed_count,
      seed_corpus_dir: CORPUS_DIR,
      artifacts_dir: ARTIFACTS_DIR,
      fuzzing: stats
    }
  end

  def self.write_summary(results, counts, stats, seed_count)
    data = summary_data(results, counts, stats, seed_count)
    File.write(SUMMARY_JSON, JSON.pretty_generate(data) + "\n")
  end

  def self.report_lines(results, counts, stats, seed_count)
    lines = []
    lines.concat(header_lines(results.length))
    lines.concat(count_lines(counts))
    lines.concat(example_lines(results, counts))
    lines.concat(seed_lines(seed_count))
    lines.concat(fuzz_lines(stats))
    lines
  end

  def self.header_lines(total)
    [
      '# R1 Differential Fuzzer Triage',
      '',
      "- Total files: #{total}",
      '- Runner: `fuzz/bin/r1_diff_runner`',
      '- Fuzzer: `fuzz/bin/r1_diff_fuzzer`'
    ]
  end

  def self.count_lines(counts)
    lines = ['', '## Counts by outcome', '', '| Outcome | Count |', '| --- | ---: |']
    counts.each { |outcome, count| lines << "| #{outcome} | #{count} |" }
    lines
  end

  def self.example_lines(results, counts)
    lines = ['', '## Examples by outcome']
    example_outcomes(counts).each do |outcome|
      lines.concat(example_section_lines(results, outcome))
    end
    lines
  end

  def self.example_outcomes(counts)
    others = counts.keys.select { |outcome| outcome != 'MATCH' && !EXAMPLE_OUTCOMES.include?(outcome) }.sort
    EXAMPLE_OUTCOMES + others
  end

  def self.example_section_lines(results, outcome)
    lines = ['', "### #{outcome}", '']
    examples = results.select { |result| result.outcome == outcome }.first(5)
    return lines + ['- No examples observed.'] if examples.empty?

    lines.concat(example_bullet_lines(examples))
    lines
  end

  def self.example_bullet_lines(examples)
    examples.map { |result| "- `#{result.path}`: #{result.detail}" }
  end

  def self.seed_lines(seed_count)
    [
      '',
      '## Seed corpus',
      '',
      "- Corpus directory: `#{CORPUS_DIR}`",
      "- Seed images copied (<256KB): #{seed_count}"
    ]
  end

  def self.fuzz_lines(stats)
    [
      '',
      '## libFuzzer run',
      '',
      "- Command: `#{fuzzer_command}`",
      "- Runs: #{stats[:runs]}",
      "- Exec/s (last reported): #{stats[:exec_per_sec]}",
      "- Crashes (artifact files): #{stats[:crashes]}",
      "- Exit status: #{stats[:exit_status]}",
      "- Artifacts directory: `#{ARTIFACTS_DIR}`"
    ]
  end

  def self.write_report(results, counts, stats, seed_count)
    lines = report_lines(results, counts, stats, seed_count)
    File.write(REPORT_MD, lines.join("\n") + "\n")
  end

  def self.print_summary(results, counts, stats)
    puts("Triaged #{results.length} files")
    counts.each { |outcome, count| puts("#{outcome}: #{count}") }
    puts("Fuzzing runs=#{stats[:runs]} exec_per_sec=#{stats[:exec_per_sec]} crashes=#{stats[:crashes]}")
    puts("Wrote #{SUMMARY_JSON} and #{REPORT_MD}")
  end

  def self.help_requested?
    ARGV.include?('-h') || ARGV.include?('--help')
  end

  def self.print_help
    puts('Usage: ruby fuzz/r1_triage.rb [--help]')
    puts('Runs r1_diff_runner over seed images, fuzzes for 30 seconds, writes triage outputs.')
  end

  def self.run
    if help_requested?
      print_help
      return
    end
    files = collect_files
    results = run_all(files)
    seed_count = copy_corpus(files)
    stats = run_fuzzer
    counts = counts_for(results)
    write_summary(results, counts, stats, seed_count)
    write_report(results, counts, stats, seed_count)
    print_summary(results, counts, stats)
  end
end

TriageR1.run if __FILE__ == $PROGRAM_NAME
