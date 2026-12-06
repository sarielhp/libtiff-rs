#!/usr/bin/env ruby
# frozen_string_literal: true

require 'fileutils'
require 'json'
require 'open3'
require 'timeout'

# Verifies Milestone R3+ corpora:
# 1) Historical LibTIFF CVE PoCs (/tmp/sariel/libtiff/r3p_corpora/poc)
#    across system C libtiff, ASan+UBSan C libtiff 4.7.2, and Rust libtiff.so.6
# 2) libtiffpic (61 images) through Pillow 13.0.0 under system vs Rust LD_PRELOAD.
module R3pCorporaCheck
  ROOT = File.expand_path('..', __dir__)
  TMP_DIR = '/tmp/sariel/libtiff/r3p_check'
  POC_DIR = '/tmp/sariel/libtiff/r3p_corpora/poc'
  PIC_DIR = '/tmp/sariel/libtiff/r3p_corpora/libtiffpic'
  RUST_LIB = '/tmp/sariel/libtiff/libtiff.so.6'
  JSON_OUT = File.join(ROOT, 'compat/r3p_corpora_summary.json')
  MD_OUT = File.join(ROOT, 'compat/r3p_corpora_report.md')

  module_function

  def run
    FileUtils.mkdir_p(TMP_DIR)
    compile_probes
    poc_rows = check_all_pocs
    pic_rows = check_all_libtiffpic
    summary = build_summary(poc_rows, pic_rows)
    write_outputs(summary, poc_rows, pic_rows)
    print_summary(summary)
  end

  def compile_probes
    File.write(poc_probe_c_path, poc_probe_c_source)
    File.write(poc_asan_c_path, poc_asan_c_source)
    run_checked(['cc', '-O2', "-I#{File.join(ROOT, 'include')}",
                 poc_probe_c_path, '-ltiff', '-o', poc_probe_bin])
    run_checked(['clang', '-O1', '-g', '-fsanitize=address,undefined',
                 "-I#{File.join(ROOT, 'fuzz')}",
                 poc_asan_c_path,
                 File.join(ROOT, 'fuzz/bin/libr3_c_oracle.so'),
                 "-Wl,-rpath,#{File.join(ROOT, 'fuzz/bin')}",
                 '-o', poc_asan_bin])
  end

  def run_checked(argv)
    out, err, st = Open3.capture3({ 'LD_PRELOAD' => nil }, *argv, chdir: ROOT)
    raise "Command failed (#{argv.join(' ')}):\n#{out}\n#{err}" unless st.success?
  end

  def check_all_pocs
    pocs = Dir.glob(File.join(POC_DIR, '*')).select { |p| File.file?(p) }.sort
    pocs.map { |path| check_single_poc(path) }
  end

  def check_single_poc(path)
    {
      name: File.basename(path),
      system: run_poc_probe({ 'LD_PRELOAD' => nil }, poc_probe_bin, path),
      c_asan: run_poc_probe({ 'LD_PRELOAD' => nil }, poc_asan_bin, path),
      rust: run_poc_probe({ 'LD_PRELOAD' => RUST_LIB }, poc_probe_bin, path)
    }
  end

  def run_poc_probe(env, bin, path)
    status, out, err, timed_out = capture_with_timeout(env, bin, path, 5)
    classify_poc_outcome(status, out, err, timed_out)
  end

  def capture_with_timeout(env, bin, path, limit_s)
    Open3.popen3(env, bin, path) do |stdin, stdout, stderr, wait_thr|
      stdin.close
      unless wait_thr.join(limit_s)
        Process.kill('KILL', wait_thr.pid)
        wait_thr.join
        return [nil, '', 'timeout', true]
      end
      [wait_thr.value, stdout.read, stderr.read, false]
    end
  end

  def classify_poc_outcome(status, out, err, timed_out)
    return { ok: false, kind: 'TIMEOUT', detail: 'killed after 5s' } if timed_out

    combined = "#{out}\n#{err}"
    marker = sanitizer_or_panic_marker(combined)
    return { ok: false, kind: marker, detail: first_line(combined) } if marker
    return { ok: true, kind: 'SAFE', detail: out.strip } if status&.success?

    sig = status&.termsig ? "SIG#{status.termsig}" : "EXIT_#{status&.exitstatus}"
    { ok: false, kind: sig, detail: first_line(combined) }
  end

  def sanitizer_or_panic_marker(text)
    patterns = [
      ['ASAN', /AddressSanitizer/],
      ['UBSAN', /UndefinedBehaviorSanitizer|runtime error:/],
      ['PANIC', /panicked at|fatal runtime error|Rust panic/i]
    ]
    found = patterns.find { |(_k, rx)| text.match?(rx) }
    found&.first
  end

  def first_line(text)
    lines = text.lines.map(&:strip).reject(&:empty?)
    (lines.first || '')[0, 180]
  end

  def check_all_libtiffpic
    imgs = Dir.glob(File.join(PIC_DIR, '**', '*.tif*'))
    sys = run_pillow_batch({ 'LD_PRELOAD' => nil }, imgs)
    rust = run_pillow_batch({ 'LD_PRELOAD' => RUST_LIB }, imgs)
    imgs.map { |path| compare_pillow_pair(path, sys[path], rust[path]) }
  end

  def run_pillow_batch(env, imgs)
    script = pillow_batch_script
    out, err, st = Open3.capture3(env, 'python3', '-c', script, *imgs)
    raise "Pillow batch failed: #{err}" unless st.success?

    JSON.parse(out)
  end

  def compare_pillow_pair(path, sys_r, rust_r)
    rel = path.delete_prefix("#{PIC_DIR}/")
    return { file: rel, status: 'both_failed', sys: sys_r, rust: rust_r } if !sys_r['ok'] && !rust_r['ok']
    return { file: rel, status: 'behavior_mismatch', sys: sys_r, rust: rust_r } if sys_r['ok'] != rust_r['ok']

    meta_same = pillow_meta(sys_r) == pillow_meta(rust_r)
    return { file: rel, status: 'metadata_mismatch', sys: sys_r, rust: rust_r } unless meta_same

    if sys_r['md5'] == rust_r['md5']
      { file: rel, status: 'identical', mode: sys_r['mode'], size: sys_r['size'] }
    else
      diff = pillow_max_abs_diff(path)
      { file: rel, status: 'pixel_mismatch', max_abs_diff: diff, mode: sys_r['mode'], size: sys_r['size'] }
    end
  end

  def pillow_meta(entry)
    [entry['mode'], entry['size'], entry['n_frames'], entry['ntags']]
  end

  def pillow_max_abs_diff(path)
    py = <<~PY
      from PIL import Image
      import sys
      im = Image.open(sys.argv[1]); im.load(); sys.stdout.buffer.write(im.tobytes())
    PY
    a, = Open3.capture3({ 'LD_PRELOAD' => nil }, 'python3', '-c', py, path)
    b, = Open3.capture3({ 'LD_PRELOAD' => RUST_LIB }, 'python3', '-c', py, path)
    a.bytes.zip(b.bytes).map { |x, y| (x - y).abs }.max || 0
  end

  def build_summary(poc_rows, pic_rows)
    {
      poc_count: poc_rows.size,
      poc_outcomes: {
        system: count_by(poc_rows, :system),
        c_asan: count_by(poc_rows, :c_asan),
        rust: count_by(poc_rows, :rust)
      },
      libtiffpic_count: pic_rows.size,
      libtiffpic_pillow: pic_rows.group_by { |r| r[:status] }.transform_values(&:size)
    }
  end

  def count_by(rows, key)
    rows.group_by { |r| r[key][:kind] }.transform_values(&:size)
  end

  def write_outputs(summary, poc_rows, pic_rows)
    File.write(JSON_OUT, JSON.pretty_generate(summary: summary, pocs: poc_rows, libtiffpic: pic_rows))
    File.write(MD_OUT, render_markdown(summary, poc_rows, pic_rows))
  end

  def render_markdown(summary, poc_rows, pic_rows)
    lines = ['# R3+ CVE PoC & `libtiffpic` Report', '', '## CVE PoC Summary (48 files)', '']
    lines << '| Engine | Outcomes |'
    lines << '| --- | --- |'
    summary[:poc_outcomes].each { |eng, counts| lines << "| #{eng} | `#{counts.to_json}` |" }
    append_poc_findings(lines, poc_rows)
    append_pic_summary(lines, summary, pic_rows)
    "#{lines.join("\n")}\n"
  end

  def append_poc_findings(lines, poc_rows)
    findings = poc_rows.reject { |r| r[:system][:ok] && r[:c_asan][:ok] && r[:rust][:ok] }
    lines << '' << "### Non-SAFE PoC Rows (#{findings.size})" << ''
    lines << '| PoC | System | C ASan+UBSan | Rust LD_PRELOAD |'
    lines << '| --- | --- | --- | --- |'
    findings.each do |r|
      lines << "| #{r[:name]} | #{r[:system][:kind]} | #{r[:c_asan][:kind]} | #{r[:rust][:kind]} |"
    end
  end

  def append_pic_summary(lines, summary, pic_rows)
    lines << '' << "## `libtiffpic` Pillow 13.0.0 Parity (#{summary[:libtiffpic_count]} images)" << ''
    summary[:libtiffpic_pillow].each { |k, v| lines << "- `#{k}`: #{v}" }
    mismatches = pic_rows.select { |r| %w[pixel_mismatch behavior_mismatch metadata_mismatch].include?(r[:status]) }
    return if mismatches.empty?

    lines << '' << '### Mismatches' << ''
    mismatches.each { |r| lines << "- `#{r[:file]}`: #{r[:status]} (max_abs_diff=#{r[:max_abs_diff]})" }
  end

  def print_summary(summary)
    puts "Wrote #{JSON_OUT}"
    puts "Wrote #{MD_OUT}"
    puts "CVE PoCs (#{summary[:poc_count]}): #{summary[:poc_outcomes].to_json}"
    puts "libtiffpic Pillow (#{summary[:libtiffpic_count]}): #{summary[:libtiffpic_pillow].to_json}"
  end

  def poc_probe_c_path = File.join(TMP_DIR, 'poc_probe.c')
  def poc_asan_c_path = File.join(TMP_DIR, 'poc_asan.c')
  def poc_probe_bin = File.join(TMP_DIR, 'poc_probe')
  def poc_asan_bin = File.join(TMP_DIR, 'poc_c_asan')

  def poc_probe_c_source
    <<~C
      #include <stdint.h>
      #include <stdio.h>
      #include <stdlib.h>
      #include <stdarg.h>
      #include "tiffio.h"

      static void quiet(const char *m, const char *f, va_list ap) { (void)m; (void)f; (void)ap; }

      int main(int argc, char **argv) {
        if (argc < 2) return 2;
        TIFFSetErrorHandler(quiet);
        TIFFSetWarningHandler(quiet);
        TIFFOpenOptions *opts = TIFFOpenOptionsAlloc();
        if (opts) TIFFOpenOptionsSetMaxCumulatedMemAlloc(opts, 64ULL << 20);
        TIFF *tif = TIFFOpenExt(argv[1], "r", opts);
        if (opts) TIFFOpenOptionsFree(opts);
        if (!tif) { puts("open_err"); return 0; }
        uint32_t w = 0, h = 0;
        TIFFGetField(tif, TIFFTAG_IMAGEWIDTH, &w);
        TIFFGetField(tif, TIFFTAG_IMAGELENGTH, &h);
        (void)TIFFNumberOfDirectories(tif);
        uint64_t ss = TIFFScanlineSize64(tif), ssz = TIFFStripSize64(tif), tsz = TIFFTileSize64(tif);
        if (ss > 0 && ss <= (16ULL << 20)) { void *b = calloc(1, ss); if (b) { (void)TIFFReadScanline(tif, b, 0, 0); free(b); } }
        uint64_t csz = TIFFIsTiled(tif) ? tsz : ssz;
        if (csz > 0 && csz <= (16ULL << 20)) {
          void *b = calloc(1, csz);
          if (b) {
            if (TIFFIsTiled(tif)) (void)TIFFReadEncodedTile(tif, 0, b, (tmsize_t)csz);
            else (void)TIFFReadEncodedStrip(tif, 0, b, (tmsize_t)csz);
            free(b);
          }
        }
        if (w > 0 && h > 0 && (uint64_t)w * (uint64_t)h <= (16ULL << 20)) {
          uint32_t *r = calloc((size_t)w * (size_t)h, 4);
          if (r) { (void)TIFFReadRGBAImageOriented(tif, w, h, r, ORIENTATION_TOPLEFT, 0); free(r); }
        }
        TIFFClose(tif);
        puts("ok");
        return 0;
      }
    C
  end

  def poc_asan_c_source
    <<~C
      #include <stdio.h>
      #include <stdlib.h>
      #include "r3_probe.h"

      int main(int argc, char **argv) {
        if (argc < 2) return 2;
        FILE *f = fopen(argv[1], "rb");
        if (!f) return 2;
        fseek(f, 0, SEEK_END);
        long sz = ftell(f);
        fseek(f, 0, SEEK_SET);
        unsigned char *buf = sz > 0 ? malloc((size_t)sz) : malloc(1);
        size_t n = (sz > 0 && buf) ? fread(buf, 1, (size_t)sz, f) : 0;
        fclose(f);
        R3ProbeResult res;
        int32_t rc = r3_c_probe(buf, n, &res);
        r3_c_probe_free(&res);
        free(buf);
        printf("status=%d\\n", rc);
        return 0;
      }
    C
  end

  def pillow_batch_script
    <<~PY
      import hashlib, json, sys
      from PIL import Image
      out = {}
      for p in sys.argv[1:]:
          try:
              im = Image.open(p)
              im.load()
              out[p] = {
                  "ok": True, "mode": im.mode, "size": list(im.size),
                  "n_frames": getattr(im, "n_frames", 1),
                  "ntags": len(getattr(im, "tag_v2", {})),
                  "md5": hashlib.md5(im.tobytes()).hexdigest(),
              }
          except Exception as e:
              out[p] = {"ok": False, "error": f"{type(e).__name__}: {e}"}
      print(json.dumps(out))
    PY
  end
end

R3pCorporaCheck.run if __FILE__ == $PROGRAM_NAME
